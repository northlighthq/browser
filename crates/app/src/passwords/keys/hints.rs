//! The user-name hints' own thread: it derives each site's lookup key (Argon2id, tens of
//! milliseconds), reads hint files for the login dropdown while the saved passwords are
//! locked, and writes them when the vault's thread changes a store.
//!
//! Design constraints:
//! - A lookup must not wait behind the vault's thread, which can block for minutes on a
//!   PIN or a touch, and the vault's thread must not spend Argon2id time per site when
//!   hints are turned on for many logins. Hints need no master secret, so they get a
//!   thread of their own; the vault's thread sends it the user names of a site after it
//!   changed them, in order, so a write never overtakes a later one or a `Clear`.
//! - Derived keys are kept in memory per keyring, salt and site for the session, so a
//!   site costs one derivation per session; they are dropped with `Clear`.
//! - Nothing is logged about sites or user names.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use vault::{KeyringId, LookupKey, OsRandom};

use super::Event;
use crate::passwords::logins::hints::{self, Hint, Salt};
use crate::passwords::logins::queue::read_small;
use crate::passwords::logins::record::LoginId;
use crate::passwords::logins::store::write_private;

/// Work for the hints' thread.
pub enum HintJob {
    /// The hints of a site (`hints::input`), answered with [`Event::Hints`].
    Lookup {
        op: u32,
        keyring: KeyringId,
        input: String,
    },
    /// Replaces a site's hints with those of `logins` (id and user name); none removes
    /// the site's file.
    Write {
        keyring: KeyringId,
        input: String,
        logins: Vec<(LoginId, String)>,
    },
    /// Deletes every hint of the keyring, salt included.
    Clear { keyring: KeyringId },
}

impl std::fmt::Debug for HintJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HintJob::Lookup { op, keyring, .. } => write!(f, "Lookup({op}, {keyring})"),
            HintJob::Write { keyring, .. } => write!(f, "Write({keyring})"),
            HintJob::Clear { keyring } => write!(f, "Clear({keyring})"),
        }
    }
}

/// The hints directory of `keyring` in the logins directory `dir`.
pub fn dir_of(dir: &Path, keyring: KeyringId) -> PathBuf {
    dir.join(format!("{keyring}.hints"))
}

/// Whether `keyring` has hints on disk (its salt file exists).
pub fn present(dir: &Path, keyring: KeyringId) -> bool {
    dir_of(dir, keyring).join("salt").is_file()
}

/// The hints' thread's state.
pub struct Hints {
    dir: PathBuf,
    keys: HashMap<(KeyringId, [u8; 32], String), LookupKey>,
}

impl Hints {
    pub fn new(dir: PathBuf) -> Hints {
        Hints {
            dir,
            keys: HashMap::new(),
        }
    }

    fn salt(&self, keyring: KeyringId) -> Result<Option<Salt>, String> {
        let file = dir_of(&self.dir, keyring).join("salt");
        match read_small(&file, hints::SALT_FILE_LEN) {
            Ok(Some(bytes)) => Salt::decode(&bytes).map(Some),
            Ok(None) => Ok(None),
            Err(e) => Err(format!("cannot read the hints' salt file: {e}")),
        }
    }

    fn key(&mut self, keyring: KeyringId, salt: &Salt, input: &str) -> Result<&LookupKey, String> {
        let entry = (keyring, salt.salt, input.to_string());
        if !self.keys.contains_key(&entry) {
            let key = salt.key(input)?;
            self.keys.insert(entry.clone(), key);
        }
        self.keys
            .get(&entry)
            .ok_or_else(|| "the hint key was not kept".to_string())
    }

    /// Carries out one job.
    pub fn run(&mut self, job: HintJob, out: &dyn Fn(Event)) {
        match job {
            HintJob::Lookup { op, keyring, input } => {
                let hints = match self.lookup(keyring, &input) {
                    Ok(hints) => hints,
                    Err(e) => {
                        out(Event::Warning(format!(
                            "user-name hints cannot be shown: {e}"
                        )));
                        Vec::new()
                    }
                };
                out(Event::Hints {
                    op,
                    hints: hints.iter().map(|h| (h.login, h.label())).collect(),
                });
            }
            HintJob::Write {
                keyring,
                input,
                logins,
            } => {
                if let Err(e) = self.write(keyring, &input, &logins) {
                    out(Event::Warning(format!(
                        "a user-name hint could not be written: {e}"
                    )));
                }
            }
            HintJob::Clear { keyring } => {
                self.keys.retain(|(k, _, _), _| *k != keyring);
                match fs::remove_dir_all(dir_of(&self.dir, keyring)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => out(Event::Warning(format!(
                        "the user-name hints could not all be deleted: {e}"
                    ))),
                }
            }
        }
    }

    fn lookup(&mut self, keyring: KeyringId, input: &str) -> Result<Vec<Hint>, String> {
        let Some(salt) = self.salt(keyring)? else {
            return Ok(Vec::new());
        };
        let dir = dir_of(&self.dir, keyring);
        let key = self.key(keyring, &salt, input)?;
        let file = dir.join(hints::file_name(key.name()));
        match read_small(&file, hints::MAX_HINT_FILE_LEN) {
            Ok(Some(bytes)) => hints::open(key, &bytes),
            Ok(None) => Ok(Vec::new()),
            Err(e) => Err(format!("cannot read a hint file: {e}")),
        }
    }

    fn write(
        &mut self,
        keyring: KeyringId,
        input: &str,
        logins: &[(LoginId, String)],
    ) -> Result<(), String> {
        let dir = dir_of(&self.dir, keyring);
        let salt = match self.salt(keyring)? {
            Some(salt) => salt,
            None if logins.is_empty() => return Ok(()),
            None => {
                let salt = Salt::new(&mut OsRandom)?;
                write_private(&dir.join("salt"), &salt.encode())
                    .map_err(|e| format!("cannot write the hints' salt file: {e}"))?;
                salt
            }
        };
        let key = self.key(keyring, &salt, input)?;
        let file = dir.join(hints::file_name(key.name()));
        if logins.is_empty() {
            return match fs::remove_file(&file) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("cannot delete a hint file: {e}")),
            };
        }
        let mut shown = Vec::with_capacity(logins.len().min(hints::MAX_HINTS));
        for (login, username) in logins.iter().take(hints::MAX_HINTS) {
            shown.push(hints::hint_of(
                *login,
                username,
                hints::random_mask(&mut OsRandom)?,
            ));
        }
        let bytes = hints::seal(key, &mut OsRandom, &shown)?;
        write_private(&file, &bytes).map_err(|e| format!("cannot write a hint file: {e}"))
    }
}
