//! Sessions: which cookie jar, storage and cache a tab uses.
//!
//! Every tab belongs to one session for its whole life; a session never changes under a
//! loaded page, because cookies and storage cannot be moved between CEF request contexts
//! and a silent move would mix what the user meant to keep apart. Each session other than
//! the default one is a CEF request context of its own (created in `shell.rs`); this
//! module holds the rules, free of CEF so they can be tested: which session a new tab
//! gets, which groups a tab may join, when a session ends, and which containers exist.
//! See `docs/adr/0007-session-isolation.md`.
//!
//! Container definitions come from `settings.json`, a profile file other programs can
//! write, so they are validated like external input. A container's data lives in a
//! directory named only after its numeric id, never after user text.

use crate::spaces::{COLORS, Color};
use crate::tabs;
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

/// Directory of the profile root holding one directory per container.
pub const CONTAINERS_DIR: &str = "containers";

/// Most containers kept, so a hostile `settings.json` cannot make the UI unusable.
pub const MAX_CONTAINERS: usize = 32;

/// Where a container keeps its cookies, storage and cache: below the profile root, as
/// CEF requires every context's `cache_path` to be inside `root_cache_path`.
pub fn container_dir(root: &Path, id: ContainerId) -> PathBuf {
    root.join(CONTAINERS_DIR).join(id.to_string())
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
    /// definition (they could not be removed); new containers never take them. Returns a
    /// warning for each entry dropped.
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
                (None, Some(name)) => containers.list.push(Container {
                    name,
                    ..entry.clone()
                }),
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

    /// The gate every container passes before its request context is created. A
    /// protected container stays closed: its keyring has to be unlocked with the
    /// container's passphrase first, the browser cannot do that until the key vault is
    /// wired in, and opening it without would store its data unprotected.
    pub fn unlock(&self, id: ContainerId) -> Result<(), String> {
        let container = self.get(id).ok_or_else(|| format!("no container {id}"))?;
        match container.keyring {
            None => Ok(()),
            Some(_) => Err(format!(
                "the container \"{}\" is protected by a passphrase and cannot be opened \
                 until the key vault is available",
                container.name
            )),
        }
    }

    /// Whether a workspace may open its new tabs in container `id`: it exists and opens
    /// without a passphrase, so the workspace never has a default that cannot be opened.
    pub fn bindable(&self, id: ContainerId) -> Result<(), String> {
        self.unlock(id)
    }
}

/// What to do with an entry of the containers directory at startup, given the ids of
/// the containers defined. `Some(id)`: the directory of a container that no longer
/// exists, to be removed. `None`: in use, or not a name the browser gives (left alone).
pub fn leftover(name: &str, defined: &[ContainerId]) -> Option<ContainerId> {
    let id: ContainerId = name.parse().ok()?;
    // Only the canonical spelling: "07" or "+7" were not made by the browser.
    (id > 0 && id.to_string() == name && !defined.contains(&id)).then_some(id)
}

/// Removes the directories of containers that were deleted, in the browser process
/// before CEF starts, when no request context can be using them. Directories and links
/// named like a container id that is not defined are removed (links themselves, never
/// their targets); anything else is left with a warning. With `defined` unknown (the
/// settings could not be read) nothing is removed. Returns the ids of container
/// directories left in place without a definition, which new containers must not reuse
/// since those directories still hold cookies, and the warnings to print.
pub fn remove_leftovers(
    root: &Path,
    defined: Option<&[ContainerId]>,
) -> (Vec<ContainerId>, Vec<String>) {
    let dir = root.join(CONTAINERS_DIR);
    let mut reserved = Vec::new();
    let mut warnings = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (reserved, warnings),
        Err(e) => {
            warnings.push(format!(
                "cannot list {}: {e}; data of deleted containers is not removed",
                dir.display()
            ));
            return (reserved, warnings);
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
        let name = name.to_str().unwrap_or_default();
        let Some(id) = leftover(name, defined.unwrap_or_default()) else {
            if !defined
                .unwrap_or_default()
                .iter()
                .any(|id| id.to_string() == name)
            {
                warnings.push(format!(
                    "leaving {}: not a container directory",
                    path.display()
                ));
            }
            continue;
        };
        if defined.is_none() {
            reserved.push(id);
            continue;
        }
        // `symlink_metadata` and `remove_dir_all` never follow a link at `path`.
        let removed = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) => Err(e),
        };
        if let Err(e) = removed {
            warnings.push(format!(
                "cannot remove {} of a deleted container: {e}",
                path.display()
            ));
            reserved.push(id);
        }
    }
    (reserved, warnings)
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
        }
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
        assert!(containers.unlock(1).is_ok());
        let refused = containers.unlock(2).unwrap_err();
        assert!(
            refused.contains("Bank") && refused.contains("passphrase"),
            "{refused}"
        );
        assert!(containers.unlock(3).is_err(), "unknown");
        assert!(containers.bindable(1).is_ok());
        assert!(containers.bindable(2).is_err());
    }

    #[test]
    fn container_data_lives_below_the_profile_root() {
        let root = Path::new("/home/u/.local/share/northlight-browser");
        let dir = container_dir(root, 12);
        assert!(dir.starts_with(root));
        assert_eq!(dir, root.join("containers/12"));
    }

    #[test]
    fn only_canonical_ids_of_deleted_containers_are_leftovers() {
        let defined = [1, 2];
        assert_eq!(leftover("3", &defined), Some(3));
        assert_eq!(leftover("2", &defined), None, "in use");
        for name in ["0", "03", "+3", "-3", "3 ", "..", "a", "", "99999999999"] {
            assert_eq!(leftover(name, &defined), None, "{name:?}");
        }
    }

    #[test]
    fn leftover_container_directories_are_removed_without_following_links() {
        let root = std::env::temp_dir().join(format!("session-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(CONTAINERS_DIR);
        let outside = root.join("outside");
        std::fs::create_dir_all(dir.join("1")).unwrap();
        std::fs::create_dir_all(dir.join("5/Cookies")).unwrap();
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, dir.join("6")).unwrap();
        let (reserved, warnings) = remove_leftovers(&root, None);
        let mut reserved = reserved;
        reserved.sort_unstable();
        let expected = if cfg!(unix) {
            vec![1, 5, 6]
        } else {
            vec![1, 5]
        };
        assert_eq!(
            reserved, expected,
            "every container directory is kept and reserved"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            dir.join("5").exists(),
            "nothing is removed without the definitions"
        );
        let (reserved, warnings) = remove_leftovers(&root, Some(&[1]));
        assert!(reserved.is_empty());
        assert!(dir.join("1").exists(), "defined");
        assert!(!dir.join("5").exists(), "deleted container");
        assert!(dir.join("notes").exists(), "not ours");
        assert!(outside.join("keep").exists(), "link target");
        assert!(
            std::fs::symlink_metadata(dir.join("6")).is_err(),
            "link itself"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            remove_leftovers(&root.join("none"), Some(&[])),
            (vec![], vec![])
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
