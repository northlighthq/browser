//! Sessions: which cookie jar, storage and cache a tab uses.
//!
//! Every tab belongs to one session for its whole life; a session never changes under a
//! loaded page, because cookies and storage cannot be moved between CEF request contexts
//! and a silent move would mix what the user meant to keep apart. Each session other than
//! the default one is a CEF request context of its own (created in `shell/tab_views.rs`); this
//! module holds the rules, free of CEF so they can be tested: which session a new tab
//! gets, which groups a tab may join, when a session ends, and which containers exist.
//! See `docs/adr/0007-session-isolation.md`.
//!
//! Container definitions come from `settings.json`, a profile file other programs can
//! write, so they are validated like external input. A container's data lives in a
//! directory named only after its numeric id, never after user text.

use crate::navigation::downloads;
use crate::workspace::spaces::{COLORS, Color};
use crate::workspace::tabs;
use plugins::scope::Scope;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Identifies a private session for the life of the browser process; never reused.
pub type PrivateId = u32;

/// Identifies a container in the profile; never reused, since a deleted container's
/// directory keeps its cookies until the next start removes it.
pub type ContainerId = u32;

/// The storage partition of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Session {
    /// The profile's own session (CEF's global request context).
    Default,
    /// A temporary session kept in memory only. It ends, with its cookies, storage,
    /// cache and permissions, when its last tab closes.
    Private { id: PrivateId },
    /// A named session kept in the profile (see `Container`).
    Container { id: ContainerId },
}

impl Session {
    /// Whether the session's pages may appear in the address bar's suggestions and the
    /// reopen-closed-tab list. Private pages leave no trace in either.
    pub fn records_history(self) -> bool {
        !matches!(self, Session::Private { .. })
    }

    /// The private session a group created from a tab of this session shares, if any.
    pub fn private_id(self) -> Option<PrivateId> {
        match self {
            Session::Private { id } => Some(id),
            Session::Default | Session::Container { .. } => None,
        }
    }
}

/// How a new tab comes to be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    /// A new tab from the user: Ctrl+T, the new-tab row, the first tab of a workspace.
    /// It opens in the workspace's container when the workspace has one.
    Normal,
    /// A link or popup opened from a page: it keeps that page's session, or a page could
    /// carry its cookies out of a private tab just by opening a window.
    FromOpener(Session),
    /// A new private tab: a private session of its own.
    Private,
    /// A new tab in a group whose tabs share the private session `id`.
    InPrivateGroup(PrivateId),
    /// A new tab in a container chosen by the user.
    InContainer(ContainerId),
}

/// The session of a new tab. `workspace_container` is the container the tab's workspace
/// opens new tabs in, if any; `new_private` hands out a fresh private session id and is
/// called only when the tab needs one.
pub fn session_for(
    open: Open,
    workspace_container: Option<ContainerId>,
    new_private: impl FnOnce() -> PrivateId,
) -> Session {
    match open {
        Open::Normal => {
            workspace_container.map_or(Session::Default, |id| Session::Container { id })
        }
        Open::InContainer(id) => Session::Container { id },
        Open::FromOpener(session) => session,
        Open::Private => Session::Private { id: new_private() },
        Open::InPrivateGroup(id) => Session::Private { id },
    }
}

/// Whether a tab of `session` may join a group whose tabs share the private session
/// `group_private` (`None`: an ordinary group). A private group holds only tabs of its
/// own session, and private tabs join no ordinary group, so a group header never hides
/// which session its tabs are in; ordinary groups may mix default and container tabs.
/// Every tab may stand outside any group.
pub fn may_join(session: Session, group_private: Option<PrivateId>) -> Result<(), String> {
    match (session, group_private) {
        (Session::Private { id }, Some(group)) if id == group => Ok(()),
        (_, Some(_)) => Err("only tabs of its private session can join a private group".into()),
        (Session::Private { .. }, None) => {
            Err("a private tab can only join a group of its own private session".into())
        }
        (Session::Default | Session::Container { .. }, None) => Ok(()),
    }
}

/// Whether closing a tab of `closed` ends that session, given the sessions of the tabs
/// left (discarded tabs included: their session must survive until they are reloaded).
/// Only private sessions end; the default one lasts as long as the browser.
pub fn ends_with(closed: Session, remaining: impl IntoIterator<Item = Session>) -> bool {
    matches!(closed, Session::Private { .. }) && !remaining.into_iter().any(|s| s == closed)
}

/// Start of the name of a container's directory in the profile root
/// (`container-<id>`).
pub const CONTAINER_DIR_PREFIX: &str = "container-";

/// Directory of the profile root that held one directory per container before they
/// moved to the root itself. CEF never created a profile there (see [`container_dir`]),
/// so what is found in it is moved or removed at start ([`migrate_legacy`]).
pub const LEGACY_CONTAINERS_DIR: &str = "containers";

/// Most containers kept, so a hostile `settings.json` cannot make the UI unusable.
pub const MAX_CONTAINERS: usize = 32;

/// Where a container keeps its cookies, storage and cache: a direct child of the profile
/// root. CEF 158 accepts a request context's `cache_path` only when it is
/// `root_cache_path` itself or a direct child of it; for anything deeper it logs
/// "Cannot create profile at path" and silently gives the context an in-memory profile
/// (`chrome_browser_context.cc`), which [`cache_path_matches`] detects.
pub fn container_dir(root: &Path, id: ContainerId) -> PathBuf {
    root.join(format!("{CONTAINER_DIR_PREFIX}{id}"))
}

/// Whether the request context CEF initialized uses the `cache_path` it was asked
/// for: `expected` is `None` for a memory-only context, `actual` is what the context
/// reports. CEF falls back to an in-memory profile without telling the caller when it
/// refuses a path, so a container would silently lose its data at exit; a difference
/// is an error.
pub fn cache_path_matches(expected: Option<&Path>, actual: &str) -> Result<(), String> {
    match expected {
        None if actual.is_empty() => Ok(()),
        None => Err(format!(
            "a memory-only session got the profile directory {actual}"
        )),
        Some(path) if !actual.is_empty() && Path::new(actual) == path => Ok(()),
        Some(path) if actual.is_empty() => Err(format!(
            "CEF did not open the profile directory {} and kept the session in memory only",
            path.display()
        )),
        Some(path) => Err(format!(
            "CEF opened the profile directory {actual} instead of {}",
            path.display()
        )),
    }
}

/// The id of the key vault keyring that protects a container: 32 lowercase hex digits,
/// the one spelling the vault's `KeyringId` accepts. The id is not secret; the vault
/// keeps no names, so which container a keyring belongs to is known only from here.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct KeyringRef(String);

impl Serialize for KeyringRef {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for KeyringRef {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<String> for KeyringRef {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let canonical = text.len() == 32
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if canonical {
            Ok(Self(text))
        } else {
            Err(format!(
                "{text:?} is not a keyring id (32 lowercase hex digits)"
            ))
        }
    }
}

impl From<KeyringRef> for String {
    fn from(keyring: KeyringRef) -> String {
        keyring.0
    }
}

/// What a protected container keeps sealed under its keyring (see
/// `docs/adr/0025-protected-container-encryption-levels.md`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    /// Only its saved logins; its cookies and site data are on disk in plain form,
    /// like a plain container's.
    Passwords,
    /// Its saved logins, cookies and tab session; other site data is kept in memory
    /// and lost when it locks or the browser closes. The level of protected containers
    /// defined before levels existed, which were memory-only.
    #[default]
    Cookies,
    /// As `Cookies`, and the local storage, IndexedDB, Cache Storage and private files
    /// of the sites it used are sealed too (`container_site_data`).
    Everything,
}

impl Protection {
    /// Whether the container's context is memory-only: its cookies and storage never
    /// reach the disk in plain form, and what is kept is sealed apart.
    pub fn memory_only(self) -> bool {
        match self {
            Protection::Passwords => false,
            Protection::Cookies | Protection::Everything => true,
        }
    }

    /// Whether its site data is sealed when it locks or the browser exits.
    pub fn keeps_site_data(self) -> bool {
        self == Protection::Everything
    }
}

/// A named, coloured, persistent session, as kept in `settings.json` and shown in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct Container {
    pub id: ContainerId,
    pub name: String,
    pub color: Color,
    /// The keyring whose key protects the container's data, unlocked by the container's
    /// own passphrase; `None`: unprotected, like the main profile. Set when the container
    /// is defined, never on an existing one, whose data would already be on disk in plain
    /// form. A protected container cannot be opened until the key vault is wired in (see
    /// `Containers::unlock`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyring: Option<KeyringRef>,
    /// What is sealed under `keyring`; only with a keyring. Absent: `Cookies`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protection: Option<Protection>,
    /// The folder its tabs' downloads go to, an absolute path; absent: the browser's
    /// download folder. Text, like every path in `settings.json`, so that a folder the
    /// user chose is kept as chosen. Downloaded files are ordinary files there, never
    /// sealed, even for a protected container.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_dir: Option<String>,
}

impl Container {
    /// The container's level, `None` when it is not protected.
    pub fn protection(&self) -> Option<Protection> {
        self.keyring
            .as_ref()
            .map(|_| self.protection.unwrap_or_default())
    }
}

/// The containers of the profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Containers {
    list: Vec<Container>,
    /// Highest id in use or reserved; new containers take the next one.
    last_id: ContainerId,
}

impl Containers {
    /// The containers kept in `settings.json`, validated: ids are positive and unique,
    /// names are cleaned like workspace names and must not be empty, at most
    /// `MAX_CONTAINERS` are kept. `reserved` are ids whose directories exist without a
    /// definition (they could not be removed); new containers never take them. A
    /// download folder that cannot be one (`downloads::spelling_problem`) is dropped,
    /// never the container, whose data would lose its definition. Returns a warning for
    /// each entry or folder dropped.
    pub fn restore(saved: &[Container], reserved: &[ContainerId]) -> (Self, Vec<String>) {
        let mut containers = Self::default();
        let mut warnings = Vec::new();
        for entry in saved {
            let problem = if entry.id == 0 {
                Some("its id is 0".to_string())
            } else if containers.get(entry.id).is_some() {
                Some(format!("id {} is used twice", entry.id))
            } else if containers.list.len() >= MAX_CONTAINERS {
                Some(format!("at most {MAX_CONTAINERS} containers are kept"))
            } else if entry.protection.is_some() && entry.keyring.is_none() {
                Some("it has a protection level but no keyring".to_string())
            } else {
                None
            };
            let name = tabs::workspace_name(&entry.name);
            match (problem, name) {
                (Some(problem), _) => warnings.push(format!(
                    "ignoring the container {:?}: {problem}",
                    entry.name
                )),
                (None, None) => warnings.push(format!(
                    "ignoring the container with id {}: its name is empty",
                    entry.id
                )),
                (None, Some(name)) => {
                    let mut kept = Container {
                        name,
                        ..entry.clone()
                    };
                    if let Some(problem) = kept
                        .download_dir
                        .as_deref()
                        .and_then(|dir| downloads::spelling_problem(Path::new(dir)))
                    {
                        warnings.push(format!(
                            "ignoring the download folder of the container {:?}: {problem}",
                            kept.name
                        ));
                        kept.download_dir = None;
                    }
                    containers.list.push(kept);
                }
            }
        }
        containers.last_id = containers
            .list
            .iter()
            .map(|c| c.id)
            .chain(reserved.iter().copied())
            .max()
            .unwrap_or(0);
        (containers, warnings)
    }

    /// The containers to keep in `settings.json`.
    pub fn saved(&self) -> Vec<Container> {
        self.list.clone()
    }

    pub fn list(&self) -> &[Container] {
        &self.list
    }

    pub fn get(&self, id: ContainerId) -> Option<&Container> {
        self.list.iter().find(|c| c.id == id)
    }

    fn get_mut(&mut self, id: ContainerId) -> Result<&mut Container, String> {
        self.list
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or_else(|| format!("no container {id}"))
    }

    /// Adds an unprotected container named after its position, with the first colour no
    /// other container uses, and returns its id.
    pub fn add(&mut self) -> Result<ContainerId, String> {
        if self.list.len() >= MAX_CONTAINERS {
            return Err(format!("at most {MAX_CONTAINERS} containers"));
        }
        let id = self
            .last_id
            .checked_add(1)
            .ok_or("no container id is left")?;
        let n = self.list.len();
        let color = COLORS
            .into_iter()
            .find(|c| !self.list.iter().any(|x| x.color == *c))
            .unwrap_or(COLORS[n % COLORS.len()]);
        self.list.push(Container {
            id,
            name: format!("Container {}", n + 1),
            color,
            keyring: None,
            protection: None,
            download_dir: None,
        });
        self.last_id = id;
        Ok(id)
    }

    pub fn rename(&mut self, id: ContainerId, name: &str) -> Result<(), String> {
        let name = tabs::workspace_name(name).ok_or("the name is empty")?;
        self.get_mut(id)?.name = name;
        Ok(())
    }

    pub fn recolor(&mut self, id: ContainerId, color: Color) -> Result<(), String> {
        self.get_mut(id)?.color = color;
        Ok(())
    }

    /// Sets the folder container `id`'s downloads go to; `None`: the browser's. The
    /// caller checked the folder (`downloads::folder_problem`, where it really is).
    ///
    /// # Errors
    /// No such container, or a folder whose spelling cannot be one.
    pub fn set_download_dir(&mut self, id: ContainerId, dir: Option<String>) -> Result<(), String> {
        if let Some(problem) = dir
            .as_deref()
            .and_then(|d| downloads::spelling_problem(Path::new(d)))
        {
            return Err(problem);
        }
        self.get_mut(id)?.download_dir = dir;
        Ok(())
    }

    /// The folder a download from a tab of `session` goes to: a container's own, else
    /// `browser`, the browser's download folder (private sessions always use it).
    pub fn download_folder(&self, session: Session, browser: Option<&Path>) -> Option<PathBuf> {
        let own = match session {
            Session::Container { id } => self.get(id).and_then(|c| c.download_dir.as_deref()),
            Session::Default | Session::Private { .. } => None,
        };
        own.map(PathBuf::from)
            .or_else(|| browser.map(Path::to_path_buf))
    }

    /// Where a tab of `session` and its files live for plugins
    /// (`plugins::scope`): private sessions are private, protected containers at
    /// every level are protected, and so is a container that is not defined (it may
    /// have been protected), so that nothing of it reaches a plugin.
    pub fn plugin_scope(&self, session: Session) -> Scope {
        match session {
            Session::Default => Scope::Open,
            Session::Private { .. } => Scope::Private,
            Session::Container { id } => match self.get(id) {
                Some(container) if container.protection().is_none() => Scope::Open,
                _ => Scope::Protected(id),
            },
        }
    }

    /// Forgets a container; its id stays used. The caller closes its tabs; its directory
    /// is removed at the next start (see `remove_leftovers`).
    pub fn remove(&mut self, id: ContainerId) -> Result<(), String> {
        let before = self.list.len();
        self.list.retain(|c| c.id != id);
        if self.list.len() == before {
            return Err(format!("no container {id}"));
        }
        Ok(())
    }

    /// The gate every container passes before its request context is created: a
    /// protected container opens only while its keyring is unlocked. `unlocked` holds
    /// the ids of the keyrings that are unlocked now.
    pub fn unlock(&self, id: ContainerId, unlocked: &[String]) -> Result<(), Closed> {
        let container = self.get(id).ok_or(Closed::Unknown(id))?;
        match &container.keyring {
            None => Ok(()),
            Some(keyring) if unlocked.contains(&keyring.0) => Ok(()),
            Some(keyring) => Err(Closed::Locked {
                name: container.name.clone(),
                keyring: keyring.clone(),
            }),
        }
    }

    /// Whether a workspace may open its new tabs in container `id`: it exists and opens
    /// now, so the workspace never gets a default that cannot be opened.
    pub fn bindable(&self, id: ContainerId, unlocked: &[String]) -> Result<(), String> {
        self.unlock(id, unlocked).map_err(|e| e.to_string())
    }

    /// Changes the level of protected container `id`. Only "cookies" to "everything" (or
    /// to its own level) is allowed: both keep the context in memory, so no data of the
    /// container on disk changes form. Moving data a container keeps on disk ("passwords")
    /// into the sealed store, and dropping a level, are not offered.
    ///
    /// # Errors
    /// No such container, an unprotected one, or a change that is not allowed.
    pub fn set_protection(
        &mut self,
        id: ContainerId,
        protection: Protection,
    ) -> Result<(), String> {
        let container = self.get_mut(id)?;
        let current = container
            .protection()
            .ok_or("the container is not protected")?;
        match (current, protection) {
            (a, b) if a == b => Ok(()),
            (Protection::Cookies, Protection::Everything) => {
                container.protection = Some(Protection::Everything);
                Ok(())
            }
            _ => Err(format!(
                "a protected container cannot change from {current:?} to {protection:?}"
            )),
        }
    }

    /// Adds a container protected by `keyring` (a keyring created for it just now, so
    /// no data of the container exists unprotected), named after its position, and
    /// returns its id.
    pub fn add_protected(
        &mut self,
        keyring: &str,
        protection: Protection,
    ) -> Result<ContainerId, String> {
        let keyring = KeyringRef::try_from(keyring.to_string())?;
        let id = self.add()?;
        let container = self.get_mut(id)?;
        container.keyring = Some(keyring);
        container.protection = Some(protection);
        container.name = format!("Protected {}", container.name);
        Ok(id)
    }
}

/// Why a container cannot be opened now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// No container has this id.
    Unknown(ContainerId),
    /// The container is protected and its keyring is locked.
    Locked { name: String, keyring: KeyringRef },
}

impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Closed::Unknown(id) => write!(f, "no container {id}"),
            Closed::Locked { name, .. } => write!(
                f,
                "the container \"{name}\" is protected and its keyring is locked; unlock it first"
            ),
        }
    }
}

/// Most deleted containers whose data is still waiting to be removed that
/// `settings.json` keeps; more are dropped from the list, and their directories are
/// then left in place like any directory no container defines.
pub const MAX_DELETED_CONTAINERS: usize = 256;

/// What an entry of the profile root named like a container's directory is, at
/// startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leftover {
    /// The directory of a defined container. A definition always wins, also over a
    /// deletion recorded for the same id.
    InUse,
    /// The directory of a container the user deleted: it is removed.
    Deleted(ContainerId),
    /// A container directory nothing defines or deleted, for example because
    /// `settings.json` could not be read or lost its containers: it is kept, with its
    /// id reserved, since only an explicit deletion may remove a container's data.
    Unknown(ContainerId),
    /// Starts like a container's name but is not one the browser gives
    /// (`container-07`): left alone, with a warning.
    Foreign,
}

/// The container id a directory name spells, in the one canonical spelling the browser
/// writes (`"07"`, `"+7"` and `"0"` were not made by the browser).
fn canonical_id(digits: &str) -> Option<ContainerId> {
    digits
        .parse::<ContainerId>()
        .ok()
        .filter(|id| *id != 0 && id.to_string() == digits)
}

/// Classifies an entry of the profile root by its name, given the ids of the
/// containers defined and of those the user deleted (see [`Leftover`]). `None`: the
/// name is not a container's (the root is mostly Chromium's own).
pub fn leftover(name: &str, defined: &[ContainerId], deleted: &[ContainerId]) -> Option<Leftover> {
    let digits = name.strip_prefix(CONTAINER_DIR_PREFIX)?;
    let Some(id) = canonical_id(digits) else {
        return Some(Leftover::Foreign);
    };
    Some(if defined.contains(&id) {
        Leftover::InUse
    } else if deleted.contains(&id) {
        Leftover::Deleted(id)
    } else {
        Leftover::Unknown(id)
    })
}

/// Empties the legacy containers directory (`<root>/containers/<id>`), in the browser
/// process before CEF starts and before [`remove_leftovers`]. CEF never opened a
/// profile there, so the directories are normally empty and are removed. One that holds
/// something is moved to the container's current directory, unless the user deleted the
/// container (it is removed), the container is protected (its plaintext is never put
/// where a context could use it: kept with a warning), or the current directory exists
/// already (kept with a warning). Links are removed, never followed; names the browser
/// does not give are left alone. Returns warnings.
pub fn migrate_legacy(
    root: &Path,
    protected: &[ContainerId],
    deleted: &[ContainerId],
) -> Vec<String> {
    let dir = root.join(LEGACY_CONTAINERS_DIR);
    let mut warnings = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return warnings,
        Err(e) => {
            warnings.push(format!("cannot list {}: {e}", dir.display()));
            return warnings;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                warnings.push(format!("cannot list {}: {e}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(canonical_id) else {
            warnings.push(format!(
                "leaving {}: not a container directory",
                path.display()
            ));
            continue;
        };
        // `symlink_metadata` never follows a link at `path`.
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) => {
                warnings.push(format!("cannot read {}: {e}", path.display()));
                continue;
            }
        };
        let result = if !meta.is_dir() {
            std::fs::remove_file(&path)
        } else if deleted.contains(&id) {
            std::fs::remove_dir_all(&path)
        } else if is_empty_dir(&path) {
            std::fs::remove_dir(&path)
        } else if protected.contains(&id) {
            warnings.push(format!(
                "keeping {}: it holds unencrypted data of a protected container; remove it by hand",
                path.display()
            ));
            continue;
        } else {
            let target = container_dir(root, id);
            if std::fs::symlink_metadata(&target).is_ok() {
                warnings.push(format!(
                    "keeping {}: {} exists already",
                    path.display(),
                    target.display()
                ));
                continue;
            }
            std::fs::rename(&path, &target)
        };
        if let Err(e) = result {
            warnings.push(format!("cannot move or remove {}: {e}", path.display()));
        }
    }
    match std::fs::remove_dir(&dir) {
        Ok(()) => {}
        // Something was kept in it: the warnings above say what.
        Err(_) if dir.exists() => {}
        Err(e) => warnings.push(format!("cannot remove {}: {e}", dir.display())),
    }
    warnings
}

fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// What [`remove_leftovers`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cleanup {
    /// Ids new containers must not take: directories kept without a definition (they
    /// still hold cookies) and deletions whose data could not be removed yet.
    pub reserved: Vec<ContainerId>,
    /// Deletions to keep recording, because their data could not be removed; the others
    /// are done and drop out of `settings.json` at its next save.
    pub pending: Vec<ContainerId>,
    pub warnings: Vec<String>,
}

/// Removes the data of containers the user deleted (`deleted`, as recorded in
/// `settings.json`), in the browser process before CEF starts, when no request context
/// can be using it. Only an explicit deletion removes anything: a directory no
/// container defines is kept and its id reserved, so settings that could not be read
/// (pass no ids then) or that lost their containers never cost a container's data.
/// Links named like a deleted container are removed themselves, never their targets.
/// Only `container-<id>` entries of the profile root are looked at; the rest of the
/// root belongs to Chromium.
pub fn remove_leftovers(root: &Path, defined: &[ContainerId], deleted: &[ContainerId]) -> Cleanup {
    let dir = root;
    let mut cleanup = Cleanup::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return cleanup,
        Err(e) => {
            cleanup.warnings.push(format!(
                "cannot list {}: {e}; data of deleted containers is not removed",
                dir.display()
            ));
            cleanup.pending = deleted.to_vec();
            cleanup.reserved = deleted.to_vec();
            return cleanup;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                cleanup
                    .warnings
                    .push(format!("cannot list {}: {e}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_str().unwrap_or_default();
        let id = match leftover(name, defined, deleted) {
            None | Some(Leftover::InUse) => continue,
            Some(Leftover::Foreign) => {
                cleanup.warnings.push(format!(
                    "leaving {}: not a container directory",
                    path.display()
                ));
                continue;
            }
            Some(Leftover::Unknown(id)) => {
                cleanup.warnings.push(format!(
                    "keeping {}: no container is defined for it and it was not deleted",
                    path.display()
                ));
                cleanup.reserved.push(id);
                continue;
            }
            Some(Leftover::Deleted(id)) => id,
        };
        // `symlink_metadata` and `remove_dir_all` never follow a link at `path`.
        let removed = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) => Err(e),
        };
        if let Err(e) = removed {
            cleanup.warnings.push(format!(
                "cannot remove {} of a deleted container: {e}; trying again at the next start",
                path.display()
            ));
            cleanup.reserved.push(id);
            cleanup.pending.push(id);
        }
    }
    cleanup
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn private(id: PrivateId) -> Session {
        Session::Private { id }
    }

    #[test]
    fn new_tabs_from_the_user_use_the_default_session() {
        let session = session_for(Open::Normal, None, || panic!("no private session needed"));
        assert_eq!(session, Session::Default);
    }

    #[test]
    fn new_tabs_open_in_the_workspace_container_unless_another_is_asked_for() {
        let not_needed = || panic!("no private session needed");
        assert_eq!(
            session_for(Open::Normal, Some(4), not_needed),
            Session::Container { id: 4 }
        );
        assert_eq!(
            session_for(Open::InContainer(2), Some(4), not_needed),
            Session::Container { id: 2 }
        );
        let opener = Session::Default;
        assert_eq!(
            session_for(Open::FromOpener(opener), Some(4), not_needed),
            opener,
            "a link keeps its opener's session, not the workspace's"
        );
        assert_eq!(session_for(Open::Private, Some(4), || 9), private(9));
    }

    #[test]
    fn opened_pages_keep_their_openers_session() {
        for opener in [Session::Default, private(3), Session::Container { id: 2 }] {
            let session = session_for(Open::FromOpener(opener), None, || panic!("not needed"));
            assert_eq!(session, opener);
        }
    }

    #[test]
    fn each_private_tab_gets_a_new_session_and_group_tabs_share_theirs() {
        let mut next = 0;
        let mut fresh = || {
            next += 1;
            next
        };
        let a = session_for(Open::Private, None, &mut fresh);
        let b = session_for(Open::Private, None, &mut fresh);
        assert_ne!(a, b);
        assert_eq!(a, private(1));
        let grouped = session_for(Open::InPrivateGroup(1), Some(3), || {
            panic!("shares the group's")
        });
        assert_eq!(grouped, a);
    }

    #[test]
    fn private_groups_hold_only_their_own_session() {
        assert!(may_join(private(1), Some(1)).is_ok());
        assert!(may_join(private(2), Some(1)).is_err());
        assert!(may_join(Session::Default, Some(1)).is_err());
        assert!(may_join(private(1), None).is_err(), "ordinary group");
        assert!(may_join(Session::Default, None).is_ok());
        assert!(may_join(Session::Container { id: 1 }, None).is_ok());
        assert!(may_join(Session::Container { id: 1 }, Some(1)).is_err());
    }

    #[test]
    fn a_private_session_ends_with_its_last_tab_only() {
        assert!(ends_with(private(1), []));
        assert!(ends_with(private(1), [Session::Default, private(2)]));
        assert!(!ends_with(private(1), [private(2), private(1)]));
        assert!(!ends_with(Session::Default, []));
        assert!(
            !ends_with(Session::Container { id: 1 }, []),
            "containers last"
        );
    }

    #[test]
    fn private_pages_leave_no_history() {
        assert!(Session::Default.records_history());
        assert!(!private(1).records_history());
        assert_eq!(private(4).private_id(), Some(4));
        assert_eq!(Session::Default.private_id(), None);
        assert!(Session::Container { id: 1 }.records_history());
    }

    fn container(id: ContainerId, name: &str) -> Container {
        Container {
            id,
            name: name.to_string(),
            color: Color::Blue,
            keyring: None,
            protection: None,
            download_dir: None,
        }
    }

    #[test]
    fn a_definition_without_a_download_folder_reads_and_writes_as_before() {
        // As every build before container download folders wrote it.
        let old = r#"{"id":2,"name":"Work","color":"green","keyring":"0123456789abcdef0123456789abcdef","protection":"everything"}"#;
        let parsed: Container = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.download_dir, None);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), old);
        let (containers, warnings) = Containers::restore(&[parsed], &[]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(serde_json::to_string(&containers.saved()[0]).unwrap(), old);
        // With a folder, written back as read.
        let new = r#"{"id":3,"name":"Bank","color":"blue","download_dir":"/home/u/Bank files"}"#;
        let parsed: Container = serde_json::from_str(new).unwrap();
        assert_eq!(parsed.download_dir.as_deref(), Some("/home/u/Bank files"));
        assert_eq!(serde_json::to_string(&parsed).unwrap(), new);
        assert!(
            serde_json::from_str::<Container>(
                r#"{"id":3,"name":"B","color":"blue","download_dir":7}"#
            )
            .is_err()
        );
    }

    #[test]
    fn a_container_with_a_bad_download_folder_keeps_everything_but_the_folder() {
        let folder = |dir: &str| Container {
            download_dir: Some(dir.to_string()),
            ..container(4, "Work")
        };
        for bad in [
            "relative/dir",
            "",
            "/",
            "/etc/x",
            "/home/u/../../usr/bin",
            "/proc/self/cwd",
        ] {
            let (containers, warnings) = Containers::restore(&[folder(bad)], &[]);
            assert_eq!(containers.list().len(), 1, "{bad:?}");
            assert_eq!(containers.list()[0].download_dir, None, "{bad:?}");
            assert_eq!(containers.list()[0].name, "Work");
            assert_eq!(warnings.len(), 1, "{bad:?}: {warnings:?}");
            assert!(warnings[0].contains("download folder"), "{warnings:?}");
        }
        let (containers, warnings) = Containers::restore(&[folder("/home/u/work")], &[]);
        assert!(warnings.is_empty());
        assert_eq!(
            containers.list()[0].download_dir.as_deref(),
            Some("/home/u/work")
        );
    }

    #[test]
    fn downloads_go_to_the_containers_own_folder_else_the_browsers() {
        let (mut containers, _) =
            Containers::restore(&[container(1, "Work"), container(2, "Home")], &[]);
        containers
            .set_download_dir(1, Some("/home/u/work".to_string()))
            .unwrap();
        let browser = Some(Path::new("/home/u/Downloads"));
        let downloads = PathBuf::from("/home/u/Downloads");
        let work = PathBuf::from("/home/u/work");
        let folder =
            |containers: &Containers, session| containers.download_folder(session, browser);
        assert_eq!(
            folder(&containers, Session::Container { id: 1 }),
            Some(work.clone())
        );
        assert_eq!(
            folder(&containers, Session::Container { id: 2 }),
            Some(downloads.clone())
        );
        // A container deleted meanwhile, the profile's session and private tabs.
        for session in [Session::Container { id: 9 }, Session::Default, private(1)] {
            assert_eq!(
                folder(&containers, session),
                Some(downloads.clone()),
                "{session:?}"
            );
        }
        // A container's own folder is used even while the browser's is still unknown.
        assert_eq!(
            containers.download_folder(Session::Container { id: 1 }, None),
            Some(work)
        );
        assert_eq!(containers.download_folder(Session::Default, None), None);
        // Back to the browser's folder; a bad folder or container is refused.
        containers.set_download_dir(1, None).unwrap();
        assert_eq!(
            folder(&containers, Session::Container { id: 1 }),
            Some(downloads)
        );
        for bad in ["relative", "/usr/share"] {
            assert!(
                containers
                    .set_download_dir(1, Some(bad.to_string()))
                    .is_err()
            );
        }
        assert!(
            containers
                .set_download_dir(9, Some("/home/u/x".to_string()))
                .is_err()
        );
        assert_eq!(containers.get(1).unwrap().download_dir, None);
    }

    #[test]
    fn restored_containers_drop_hostile_entries_with_a_warning() {
        let long = "x".repeat(200);
        let saved = [
            container(3, " Work\n\tmail "),
            container(0, "zero"),
            container(3, "again"),
            container(4, " \u{7} "),
            container(5, &long),
        ];
        let (containers, warnings) = Containers::restore(&saved, &[]);
        let kept: Vec<(ContainerId, &str)> = containers
            .list()
            .iter()
            .map(|c| (c.id, c.name.as_str()))
            .collect();
        assert_eq!(
            kept,
            vec![
                (3, "Work mail"),
                (5, &*"x".repeat(tabs::MAX_WORKSPACE_NAME))
            ]
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        let many: Vec<Container> = (1..=100).map(|i| container(i, "c")).collect();
        let (containers, warnings) = Containers::restore(&many, &[]);
        assert_eq!(containers.list().len(), MAX_CONTAINERS);
        assert_eq!(warnings.len(), 100 - MAX_CONTAINERS);
    }

    #[test]
    fn container_definitions_reject_unknown_fields_and_bad_ids() {
        let parse = |json: &str| serde_json::from_str::<Container>(json);
        let ok = parse(r#"{"id":2,"name":"Work","color":"green"}"#).unwrap();
        assert_eq!(ok.keyring, None);
        let locked = parse(r#"{"id":2,"name":"Work","color":"green","keyring":"0123456789abcdef0123456789abcdef"}"#).unwrap();
        assert_eq!(
            locked.keyring.map(String::from).as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        for bad in [
            "",
            "0123",
            "0123456789ABCDEF0123456789ABCDEF",
            "../../../../../../../etc/passwd!!",
        ] {
            let json = format!(r#"{{"id":2,"name":"Work","color":"green","keyring":"{bad}"}}"#);
            assert!(parse(&json).is_err(), "{bad:?}");
        }
        assert!(parse(r#"{"id":2,"name":"Work","color":"green","keyring":7}"#).is_err());
        assert!(parse(r#"{"id":2,"name":"Work","color":"green","path":"/tmp"}"#).is_err());
        assert!(parse(r#"{"id":"../../x","name":"Work","color":"green"}"#).is_err());
        assert!(parse(r#"{"id":-1,"name":"Work","color":"green"}"#).is_err());
    }

    #[test]
    fn protection_levels_need_a_keyring_and_default_to_cookies() {
        let parse = |json: &str| serde_json::from_str::<Container>(json);
        let keyring = r#""keyring":"0123456789abcdef0123456789abcdef""#;
        // Protected before levels existed: memory-only then, so never on disk now.
        let old = parse(&format!(
            r#"{{"id":2,"name":"Bank","color":"green",{keyring}}}"#
        ))
        .unwrap();
        assert_eq!(old.protection(), Some(Protection::Cookies));
        let level = parse(&format!(
            r#"{{"id":2,"name":"Bank","color":"green",{keyring},"protection":"passwords"}}"#
        ))
        .unwrap();
        assert_eq!(level.protection(), Some(Protection::Passwords));
        let everything = parse(&format!(
            r#"{{"id":2,"name":"Bank","color":"green",{keyring},"protection":"everything"}}"#
        ))
        .unwrap();
        assert_eq!(everything.protection(), Some(Protection::Everything));
        let unknown = parse(&format!(
            r#"{{"id":2,"name":"Bank","color":"green",{keyring},"protection":"nothing"}}"#
        ));
        assert!(unknown.is_err(), "a level this build does not have");
        assert_eq!(container(1, "Work").protection(), None);
        let mut stray = container(3, "Stray");
        stray.protection = Some(Protection::Passwords);
        let (containers, warnings) = Containers::restore(&[stray], &[]);
        assert!(containers.list().is_empty(), "a level without a keyring");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn container_ids_are_never_reused() {
        let (mut containers, _) = Containers::restore(&[container(2, "a")], &[7]);
        let first = containers.add().unwrap();
        assert_eq!(first, 8, "past the reserved directory");
        containers.remove(first).unwrap();
        assert_eq!(containers.add().unwrap(), 9);
        assert!(containers.remove(first).is_err());
    }

    #[test]
    fn new_containers_take_unused_colours_and_clean_names() {
        let mut containers = Containers::default();
        let a = containers.add().unwrap();
        let b = containers.add().unwrap();
        assert_eq!(containers.get(a).unwrap().color, COLORS[0]);
        assert_eq!(containers.get(b).unwrap().color, COLORS[1]);
        assert_eq!(containers.get(b).unwrap().name, "Container 2");
        containers.rename(a, "  Bank\u{0}ing ").unwrap();
        assert_eq!(containers.get(a).unwrap().name, "Bank ing");
        assert!(containers.rename(a, "\t").is_err());
        assert!(containers.rename(99, "x").is_err());
        containers.recolor(a, Color::Red).unwrap();
        assert_eq!(containers.get(a).unwrap().color, Color::Red);
        while containers.list().len() < MAX_CONTAINERS {
            containers.add().unwrap();
        }
        assert!(containers.add().is_err());
    }

    #[test]
    fn protected_containers_stay_closed_and_cannot_be_a_workspace_default() {
        let mut locked = container(2, "Bank");
        locked.keyring =
            Some(KeyringRef::try_from("0123456789abcdef0123456789abcdef".to_string()).unwrap());
        let (containers, _) = Containers::restore(&[container(1, "Work"), locked], &[]);
        assert!(containers.unlock(1, &[]).is_ok());
        let refused = containers.unlock(2, &[]).unwrap_err();
        let text = refused.to_string();
        assert!(text.contains("Bank") && text.contains("locked"), "{text}");
        assert!(matches!(refused, Closed::Locked { ref keyring, .. }
            if String::from(keyring.clone()) == "0123456789abcdef0123456789abcdef"));
        assert!(containers.unlock(3, &[]).is_err(), "unknown");
        assert!(containers.bindable(1, &[]).is_ok());
        assert!(containers.bindable(2, &[]).is_err());
        // Another keyring being open changes nothing; its own keyring opens it.
        let other = "ffffffffffffffffffffffffffffffff".to_string();
        assert!(containers.unlock(2, std::slice::from_ref(&other)).is_err());
        let own = "0123456789abcdef0123456789abcdef".to_string();
        assert!(containers.unlock(2, std::slice::from_ref(&own)).is_ok());
        assert!(containers.bindable(2, &[own]).is_ok());
    }

    #[test]
    fn protected_containers_at_every_level_and_unknown_ones_are_protected_for_plugins() {
        let keyring = "00112233445566778899aabbccddeeff";
        let mut containers = Containers::default();
        let plain = containers.add().unwrap();
        assert_eq!(
            containers.plugin_scope(Session::Container { id: plain }),
            Scope::Open
        );
        for level in [
            Protection::Passwords,
            Protection::Cookies,
            Protection::Everything,
        ] {
            let id = containers.add_protected(keyring, level).unwrap();
            assert_eq!(
                containers.plugin_scope(Session::Container { id }),
                Scope::Protected(id),
                "{level:?}"
            );
        }
        // A container that is not defined (deleted meanwhile) counts as protected.
        assert_eq!(
            containers.plugin_scope(Session::Container { id: 99 }),
            Scope::Protected(99)
        );
        assert_eq!(containers.plugin_scope(Session::Default), Scope::Open);
        assert_eq!(containers.plugin_scope(private(2)), Scope::Private);
    }

    #[test]
    fn only_the_passwords_level_keeps_data_on_disk_and_only_everything_keeps_site_data() {
        for level in [
            Protection::Passwords,
            Protection::Cookies,
            Protection::Everything,
        ] {
            assert_eq!(
                level.memory_only(),
                level != Protection::Passwords,
                "{level:?}"
            );
            assert_eq!(
                level.keeps_site_data(),
                level == Protection::Everything,
                "{level:?}"
            );
        }
    }

    #[test]
    fn a_protected_container_only_moves_from_cookies_to_everything() {
        let keyring = "00112233445566778899aabbccddeeff";
        let mut containers = Containers::default();
        let cookies = containers
            .add_protected(keyring, Protection::Cookies)
            .unwrap();
        let passwords = containers
            .add_protected(keyring, Protection::Passwords)
            .unwrap();
        let plain = containers.add().unwrap();
        // Its own level is no change.
        assert!(
            containers
                .set_protection(cookies, Protection::Cookies)
                .is_ok()
        );
        containers
            .set_protection(cookies, Protection::Everything)
            .unwrap();
        assert_eq!(
            containers.get(cookies).unwrap().protection(),
            Some(Protection::Everything)
        );
        // Back down, from disk into the sealed store, or onto an unprotected container:
        // refused.
        for level in [Protection::Cookies, Protection::Passwords] {
            assert!(
                containers.set_protection(cookies, level).is_err(),
                "{level:?}"
            );
        }
        for level in [Protection::Cookies, Protection::Everything] {
            assert!(
                containers.set_protection(passwords, level).is_err(),
                "{level:?}"
            );
            assert!(
                containers.set_protection(plain, level).is_err(),
                "{level:?}"
            );
        }
        assert!(
            containers
                .set_protection(99, Protection::Everything)
                .is_err()
        );
        // A container from before levels existed is at "cookies" and may move too.
        let mut old = containers.get(cookies).unwrap().clone();
        old.id = 50;
        old.protection = None;
        let (mut restored, _) = Containers::restore(&[old], &[]);
        restored.set_protection(50, Protection::Everything).unwrap();
        assert_eq!(
            restored.get(50).unwrap().protection(),
            Some(Protection::Everything)
        );
    }

    #[test]
    fn a_protected_container_is_added_with_its_keyring_and_a_bad_id_is_refused() {
        let (mut containers, _) = Containers::restore(&[container(1, "Work")], &[]);
        let id = containers
            .add_protected("00112233445566778899aabbccddeeff", Protection::Passwords)
            .unwrap();
        let added = containers.get(id).unwrap();
        assert_eq!(added.protection(), Some(Protection::Passwords));
        assert_eq!(
            added.keyring.clone().map(String::from).as_deref(),
            Some("00112233445566778899aabbccddeeff")
        );
        let before = containers.list().len();
        assert!(
            containers
                .add_protected("../../etc", Protection::Cookies)
                .is_err()
        );
        assert!(
            containers
                .add_protected("00112233445566778899AABBCCDDEEFF", Protection::Cookies)
                .is_err()
        );
        assert_eq!(
            containers.list().len(),
            before,
            "nothing added for a bad id"
        );
    }

    #[test]
    fn container_data_lives_in_a_direct_child_of_the_profile_root() {
        let root = Path::new("/home/u/.local/share/northlight-browser");
        let dir = container_dir(root, 12);
        // CEF 158 refuses anything deeper than a direct child (see `container_dir`).
        assert_eq!(dir.parent(), Some(root));
        assert_eq!(dir, root.join("container-12"));
    }

    #[test]
    fn a_context_must_use_the_directory_it_was_asked_for() {
        let dir = Path::new("/p/container-3");
        assert!(cache_path_matches(Some(dir), "/p/container-3").is_ok());
        assert!(cache_path_matches(None, "").is_ok());
        // CEF's silent fallback to an in-memory profile.
        let fallback = cache_path_matches(Some(dir), "").unwrap_err();
        assert!(fallback.contains("memory only"), "{fallback}");
        assert!(cache_path_matches(Some(dir), "/p/container-4").is_err());
        assert!(cache_path_matches(Some(dir), "/p/containers/3").is_err());
        assert!(cache_path_matches(None, "/p/container-3").is_err());
    }

    #[test]
    fn only_explicitly_deleted_containers_lose_their_data() {
        let (defined, deleted) = ([1, 2], [3, 2]);
        let of = |name: &str, deleted: &[ContainerId]| leftover(name, &defined, deleted);
        assert_eq!(of("container-1", &deleted), Some(Leftover::InUse));
        assert_eq!(
            of("container-2", &deleted),
            Some(Leftover::InUse),
            "a definition wins over a deletion"
        );
        assert_eq!(of("container-3", &deleted), Some(Leftover::Deleted(3)));
        assert_eq!(
            of("container-4", &deleted),
            Some(Leftover::Unknown(4)),
            "neither defined nor deleted: kept"
        );
        // Settings that could not be read define and delete nothing: everything is kept.
        assert_eq!(
            leftover("container-3", &[], &[]),
            Some(Leftover::Unknown(3))
        );
        for name in [
            "container-0",
            "container-03",
            "container-+3",
            "container--3",
            "container-3 ",
            "container-..",
            "container-a",
            "container-",
            "container-99999999999",
            "container-3/..",
            "container-\u{0663}",
        ] {
            assert_eq!(of(name, &[3]), Some(Leftover::Foreign), "{name:?}");
        }
        // The rest of the root is Chromium's: not looked at.
        for name in [
            "Default",
            "Local State",
            "3",
            "containers",
            "Container-3",
            "xcontainer-3",
            "",
        ] {
            assert_eq!(of(name, &[3]), None, "{name:?}");
        }
    }

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn leftover_container_directories_are_removed_without_following_links() {
        let root = temporary_root("leftovers");
        let dir = |id: &str| root.join(format!("container-{id}"));
        let outside = root.join("outside");
        std::fs::create_dir_all(dir("1")).unwrap();
        std::fs::create_dir_all(dir("5").join("Cookies")).unwrap();
        std::fs::create_dir_all(dir("8").join("Cookies")).unwrap();
        std::fs::create_dir_all(dir("07")).unwrap();
        std::fs::create_dir_all(root.join("Default")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, dir("6")).unwrap();

        // Unreadable settings: nothing defined, nothing deleted, nothing removed.
        let mut cleanup = remove_leftovers(&root, &[], &[]);
        cleanup.reserved.sort_unstable();
        let every = if cfg!(unix) {
            vec![1, 5, 6, 8]
        } else {
            vec![1, 5, 8]
        };
        assert_eq!(
            cleanup.reserved, every,
            "every container directory is kept and reserved"
        );
        assert!(cleanup.pending.is_empty());
        assert!(dir("5").exists() && dir("1").exists());

        // Deleted 5 and 6 (a link) and 9 (already gone); 8 is neither defined nor deleted.
        let mut cleanup = remove_leftovers(&root, &[1], &[5, 6, 9]);
        cleanup.reserved.sort_unstable();
        assert_eq!(
            cleanup.reserved,
            vec![8],
            "only the unknown directory is reserved"
        );
        assert!(cleanup.pending.is_empty(), "all deletions are done");
        assert!(dir("1").exists(), "defined");
        assert!(!dir("5").exists(), "deleted container");
        assert!(dir("8").exists(), "kept without an explicit deletion");
        assert!(dir("07").exists(), "not a name the browser gives");
        assert!(root.join("Default").exists(), "Chromium's");
        assert!(outside.join("keep").exists(), "link target");
        assert!(std::fs::symlink_metadata(dir("6")).is_err(), "link itself");
        // A warning for "container-07" and one for 8; none for Chromium's entries.
        assert_eq!(cleanup.warnings.len(), 2, "{:?}", cleanup.warnings);
        assert_eq!(
            remove_leftovers(&root.join("none"), &[], &[3]),
            Cleanup::default()
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn legacy_container_directories_are_moved_or_removed() {
        let root = temporary_root("legacy");
        let legacy = |id: &str| root.join(LEGACY_CONTAINERS_DIR).join(id);
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        // Empty, as CEF left every one of them.
        std::fs::create_dir_all(legacy("1")).unwrap();
        // Data of a plain container, of a deleted one, of a protected one, and of one
        // whose current directory exists already.
        for id in ["2", "3", "4", "5"] {
            std::fs::create_dir_all(legacy(id)).unwrap();
            std::fs::write(legacy(id).join("Cookies"), id).unwrap();
        }
        std::fs::create_dir_all(container_dir(&root, 5)).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, legacy("6")).unwrap();

        let warnings = migrate_legacy(&root, &[4], &[3]);
        assert!(!legacy("1").exists(), "empty: removed");
        assert_eq!(
            std::fs::read_to_string(container_dir(&root, 2).join("Cookies")).unwrap(),
            "2",
            "moved to the current place"
        );
        assert!(
            !legacy("3").exists() && !container_dir(&root, 3).exists(),
            "deleted"
        );
        assert!(
            legacy("4").exists(),
            "a protected container's plaintext is kept"
        );
        assert!(!container_dir(&root, 4).exists(), "and never put to use");
        assert!(legacy("5").exists(), "the current directory wins");
        assert!(
            std::fs::symlink_metadata(legacy("6")).is_err(),
            "link removed"
        );
        assert!(outside.join("keep").exists(), "link target");
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            root.join(LEGACY_CONTAINERS_DIR).exists(),
            "still holds 4 and 5"
        );

        std::fs::remove_dir_all(legacy("4")).unwrap();
        std::fs::remove_dir_all(legacy("5")).unwrap();
        assert!(migrate_legacy(&root, &[], &[]).is_empty());
        assert!(
            !root.join(LEGACY_CONTAINERS_DIR).exists(),
            "removed once empty"
        );
        assert!(migrate_legacy(&root, &[], &[]).is_empty(), "nothing to do");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
