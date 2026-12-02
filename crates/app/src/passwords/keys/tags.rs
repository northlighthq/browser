//! The saved-password tags' own thread (`logins::tags`): it derives tags when the
//! vault's thread saves or changes a login, keeps the tags file in line with the
//! stores at each unlock, and compares a typed or submitted password with the tags
//! while the saved passwords are locked.
//!
//! Design constraints:
//! - A derivation takes tens of milliseconds; a whole profile's at the first unlock can
//!   take minutes. None of it may hold up the vault's thread (which serves fills and
//!   unlocks) or the UI thread, so tags get a thread of their own, like the hints. The
//!   vault's thread sends it work in order, so a later change never loses to an
//!   earlier one.
//! - The file is read for every job, never kept in memory between jobs: it is small,
//!   and what is on disk is what counts.
//! - A refused file is reported once per session and treated as absent: nothing is
//!   compared, and the next write starts a new file under a new salt.
//! - Nothing is logged about sites or passwords.

use std::collections::HashMap;
use std::path::PathBuf;

use vault::{KeyringId, OsRandom, Zeroizing};

use super::{Event, Secret};
use crate::passwords::logins::queue::read_small;
use crate::passwords::logins::record::LoginId;
use crate::passwords::logins::store::{Scope, write_private};
use crate::passwords::logins::tags::{self, Entry, SiteId, Tags};

/// A saved login as the tags' thread needs it.
pub struct Plain {
    pub scope: Scope,
    pub login: LoginId,
    /// The login's site (registrable domain).
    pub site: String,
    pub password: Zeroizing<String>,
}

/// Work for the tags' thread.
pub enum TagJob {
    /// These logins were added or their password changed: their tags are derived anew.
    Put {
        keyring: KeyringId,
        logins: Vec<Plain>,
    },
    /// These logins were deleted.
    Remove {
        keyring: KeyringId,
        logins: Vec<(Scope, LoginId)>,
    },
    /// Every login of the keyring, at an unlock: tags are derived for those without
    /// one, and dropped for logins that are gone.
    Reconcile {
        keyring: KeyringId,
        logins: Vec<Plain>,
    },
    /// Whether `typed`, on a page of `site`, may be a password saved in `scope` for
    /// another site, answered with [`Event::MaybeReused`].
    Check {
        op: u32,
        keyring: KeyringId,
        scope: Scope,
        site: String,
        typed: Secret,
    },
    /// Deletes the keyring's tags file, salt included (the check was turned off).
    Forget { keyring: KeyringId },
}

impl std::fmt::Debug for TagJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TagJob::Put { keyring, logins } => write!(f, "Put({keyring}, {})", logins.len()),
            TagJob::Remove { keyring, logins } => {
                write!(f, "Remove({keyring}, {})", logins.len())
            }
            TagJob::Reconcile { keyring, logins } => {
                write!(f, "Reconcile({keyring}, {})", logins.len())
            }
            TagJob::Check { op, keyring, .. } => write!(f, "Check({op}, {keyring})"),
            TagJob::Forget { keyring } => write!(f, "Forget({keyring})"),
        }
    }
}

/// The tags' thread's state.
pub struct TagFiles {
    dir: PathBuf,
    /// A refused file was reported this session.
    warned: bool,
}

impl TagFiles {
    pub fn new(dir: PathBuf) -> TagFiles {
        TagFiles { dir, warned: false }
    }

    /// The keyring's tags; `None` when there is no file, or it was refused (reported
    /// once as a warning).
    fn load(&mut self, keyring: KeyringId, out: &dyn Fn(Event)) -> Option<Tags> {
        let file = tags::path(&self.dir, keyring);
        let refused = match read_small(&file, tags::MAX_FILE_LEN) {
            Ok(None) => return None,
            Ok(Some(bytes)) => match Tags::decode(&bytes) {
                Ok(tags) => return Some(tags),
                Err(e) => e,
            },
            Err(e) => e.to_string(),
        };
        if !self.warned {
            self.warned = true;
            out(Event::Warning(format!(
                "the saved-password tags file {} was refused ({refused}); saved passwords are not compared while locked until the next unlock writes a new one",
                file.display()
            )));
        }
        None
    }

    /// The keyring's tags, or a new file under a new salt.
    fn load_or_new(&mut self, keyring: KeyringId, out: &dyn Fn(Event)) -> Result<Tags, String> {
        match self.load(keyring, out) {
            Some(tags) => Ok(tags),
            None => Tags::new(&mut OsRandom),
        }
    }

    fn save(&self, keyring: KeyringId, tags: &Tags) -> Result<(), String> {
        let file = tags::path(&self.dir, keyring);
        let bytes = tags.encode()?;
        write_private(&file, &bytes).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }

    /// Derives and puts the tag of each login; logins too short to compare lose theirs.
    /// Each site's id is derived once per job.
    fn put_all(tags: &mut Tags, logins: &[Plain]) -> Result<(), String> {
        let mut sites: HashMap<&str, SiteId> = HashMap::new();
        for login in logins {
            if !tags::taggable(&login.password) {
                tags.remove(login.scope, login.login);
                continue;
            }
            let site = match sites.get(login.site.as_str()) {
                Some(id) => *id,
                None => {
                    let id = tags.site_id(&login.site)?;
                    sites.insert(&login.site, id);
                    id
                }
            };
            let tag = tags.tag(&login.password)?;
            tags.put(Entry {
                scope: login.scope,
                login: login.login,
                site,
                tag,
            });
        }
        Ok(())
    }

    /// Carries out one job.
    pub fn run(&mut self, job: TagJob, out: &dyn Fn(Event)) {
        let result = match job {
            TagJob::Check {
                op,
                keyring,
                scope,
                site,
                typed,
            } => {
                let foreign = self
                    .check(keyring, scope, &site, &typed, out)
                    .unwrap_or_else(|e| {
                        out(Event::Warning(format!(
                            "a typed password could not be compared with the saved-password tags: {e}"
                        )));
                        false
                    });
                out(Event::MaybeReused { op, foreign });
                Ok(())
            }
            TagJob::Put { keyring, logins } => self.load_or_new(keyring, out).and_then(|mut t| {
                Self::put_all(&mut t, &logins)?;
                self.save(keyring, &t)
            }),
            TagJob::Remove { keyring, logins } => match self.load(keyring, out) {
                Some(mut t) => {
                    for (scope, login) in logins {
                        t.remove(scope, login);
                    }
                    self.save(keyring, &t)
                }
                None => Ok(()),
            },
            TagJob::Reconcile { keyring, logins } => {
                self.load_or_new(keyring, out).and_then(|mut t| {
                    // A login keeps its origin for life (an edit changes its user name,
                    // password and note), so its id says whether its tag is current.
                    t.entries.retain(|e| {
                        logins
                            .iter()
                            .any(|l| l.scope == e.scope && l.login == e.login)
                    });
                    let missing: Vec<Plain> = logins
                        .into_iter()
                        .filter(|l| !t.has(l.scope, l.login))
                        .collect();
                    Self::put_all(&mut t, &missing)?;
                    self.save(keyring, &t)
                })
            }
            TagJob::Forget { keyring } => {
                let file = tags::path(&self.dir, keyring);
                match std::fs::remove_file(&file) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(format!("cannot delete {}: {e}", file.display())),
                }
            }
        };
        if let Err(e) = result {
            out(Event::Warning(format!(
                "the saved-password tags were not updated: {e}"
            )));
        }
    }

    /// Whether `typed` has the tag of a login in `scope` and no login of `site` has it
    /// (`tags::may_be_foreign`); false for text too short to be compared or without a
    /// tags file. The page's site is derived only after a tag matched.
    fn check(
        &mut self,
        keyring: KeyringId,
        scope: Scope,
        site: &str,
        typed: &Secret,
        out: &dyn Fn(Event),
    ) -> Result<bool, String> {
        if !tags::taggable(typed.as_str()) {
            return Ok(false);
        }
        let Some(t) = self.load(keyring, out) else {
            return Ok(false);
        };
        let tag = t.tag(typed.as_str())?;
        let matching = t.sites_with(scope, tag);
        if matching.is_empty() {
            return Ok(false);
        }
        Ok(tags::may_be_foreign(&matching, &t.site_id(site)?))
    }
}
