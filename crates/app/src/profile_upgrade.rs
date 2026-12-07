//! A profile written by an older build opens in this one without loss, refusal or a
//! reset (`tests/fixtures/README.md`).
//!
//! Testers move between builds, and every state file of the profile has a strict
//! parser: `settings.json` refuses unknown fields, install records and the plugin-set
//! seal are checked against each other, and keyrings, saved logins, protected
//! containers' states, the session of open tabs and sync's files are sealed formats
//! with versions. The fixture was written by the pinned commit's own writers
//! (`tools/upgrade-fixture/generator.rs`); these tests run this build's start-up steps
//! and readers on a copy of it and check that every value the generator wrote comes
//! back. The values are repeated here by hand from the generator.
//!
//! The reverse, a newer profile in an older build, loses data: the readers refuse
//! what they do not know (unknown fields), and
//! `a_settings_file_from_a_newer_build_is_set_aside_and_restored` records what builds
//! from before the profile's format stamp do then. From the stamp on, a build does not
//! open a profile of a newer generation at all (`system::generation`); the fixture
//! predates the stamp and opens as a legacy profile.
//!
//! The fixture is also the realistic profile, with a keyring and an installed plugin,
//! on which the plugin-set seal is checked across a restart after a session in which
//! the keyring stayed locked (ADR 0067).

use crate::backup::snapshots;
use crate::installed::{self, Store};
use crate::passwords::keys::{
    Event, Hardware, Job, Keys, LoginJob, Method, Paths, PluginFile, Secret, StoreRef, SyncJob,
};
use crate::passwords::logins::origin::Origin;
use crate::passwords::logins::store::Scope;
use crate::settings::{self, Settings};
use crate::syncing::records;
use crate::workspace::saved_session::files::{self, RestoreMode};
use crate::workspace::session::{Container, Containers, migrate_legacy, remove_leftovers};
use crate::workspace::spaces::{Color, Spaces};
use plugins::install::records as installed_records;
use plugins::install::seal::Seal;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use vault::{
    DirStore, Enrollment, Kek, KeyringId, MethodError, MethodKind, OsRandom, Prompter, Random,
    SlotContext, UnlockMethod, Vault,
};

/// The fixture: a profile and the folder its sync group writes to.
const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/profile-8ca9e486"
);

const PASSWORDS_PASSWORD: &str = "upgrade fixture passwords";
const CONTAINER_PASSWORD: &str = "upgrade fixture container";
const SYNC_PASSWORD: &str = "upgrade fixture sync";
const LOGIN_ORIGIN: &str = "https://login.example.test";
const LOGIN_USER: &str = "alpha-tester";
const LOGIN_PASSWORD: &str = "fixture login password";
const PLUGIN: &str = "org.example.e2e.upgrade";
const PROTECTED_CONTAINER: u32 = 2;
/// A time after the fixture was written, in seconds.
const NOW: u64 = 1_796_100_000;

/// A copy of the fixture, removed on drop: start-up steps may write to the profile.
struct Copy(PathBuf);

impl Copy {
    fn new(name: &str) -> Copy {
        let dir = std::env::temp_dir().join(format!(
            "profile-upgrade-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        copy_private(Path::new(FIXTURE), &dir);
        Copy(dir)
    }

    fn profile(&self) -> PathBuf {
        self.0.join("profile")
    }

    fn storage(&self) -> PathBuf {
        self.0.join("storage")
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copies `from` to `to`, private to the user as the browser writes its profile: git
/// keeps no permissions, and the sealed files' readers refuse files others can read.
fn copy_private(from: &Path, to: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(to).unwrap();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_private(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
}

/// No hardware: the fixture's keyrings have passwords and recovery codes only.
struct NoHardware;

struct Missing(MethodKind);

impl UnlockMethod for Missing {
    fn kind(&self) -> MethodKind {
        self.0
    }
    fn enroll(&mut self, _: &SlotContext, _: &mut dyn Random) -> Result<Enrollment, MethodError> {
        Err(MethodError::NoDevice("no hardware in this test".into()))
    }
    fn derive(&mut self, _: &SlotContext, _: &[u8]) -> Result<Kek, MethodError> {
        Err(MethodError::NoDevice("no hardware in this test".into()))
    }
}

impl Hardware for NoHardware {
    fn security_key<'a>(&self, _: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a> {
        Box::new(Missing(MethodKind::FIDO2))
    }
    fn tpm<'a>(&self, _: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a> {
        Box::new(Missing(MethodKind::TPM))
    }
}

/// The vault's logic on the copy, run directly, as the browser's vault thread runs it.
struct Vaults {
    keys: Keys,
    answers: Receiver<(u32, Option<Secret>)>,
    _answer: Sender<(u32, Option<Secret>)>,
}

impl Vaults {
    fn open(root: &Path) -> Vaults {
        let paths = Paths::of_profile(root);
        let store = DirStore::open(&paths.vault).unwrap();
        let (answer, answers) = mpsc::channel();
        Vaults {
            keys: Keys::new(Vault::new(store, OsRandom), paths, Box::new(NoHardware)),
            answers,
            _answer: answer,
        }
    }

    /// Runs `job`; returns its events, or the failure its end reported.
    fn run(&mut self, job: Job) -> Result<Vec<Event>, String> {
        let events = std::cell::RefCell::new(Vec::new());
        self.keys
            .run(job, &|e| events.borrow_mut().push(e), &self.answers);
        let events = events.into_inner();
        for event in &events {
            if let Event::Done { result: Err(e), .. } = event {
                return Err(e.to_string());
            }
        }
        Ok(events)
    }

    fn unlock(&mut self, keyring: KeyringId, password: &str) {
        self.run(Job::Unlock {
            op: 1,
            keyring,
            method: Method::Password,
            secret: Some(Secret::new(password.into())),
        })
        .unwrap_or_else(|e| panic!("keyring {keyring} does not unlock: {e}"));
    }

    /// The Passwords keyring, every keyring and the sync keyring, as the settings see
    /// them at start.
    fn keyrings(&mut self) -> (Option<KeyringId>, Vec<KeyringId>, Option<KeyringId>) {
        let events = std::cell::RefCell::new(Vec::new());
        self.keys.describe(&|e| events.borrow_mut().push(e));
        let mut found = (None, Vec::new(), None);
        for event in events.into_inner() {
            match event {
                Event::Keyrings {
                    passwords,
                    keyrings,
                } => {
                    found.0 = passwords;
                    found.1 = keyrings.iter().map(|k| k.id).collect();
                }
                Event::SyncKeyring(sync) => found.2 = sync,
                Event::Warning(w) => panic!("warning: {w}"),
                _ => {}
            }
        }
        found
    }

    /// Asks a sync job with a reply and returns the answer.
    fn ask<T>(&mut self, job: impl FnOnce(Sender<T>) -> SyncJob) -> T {
        let (reply, answer) = mpsc::channel();
        self.run(Job::Sync(job(reply))).unwrap();
        answer.try_recv().expect("the job answered")
    }
}

/// The keyring of a protected container.
fn keyring_of(container: &Container) -> KeyringId {
    let text = String::from(container.keyring.clone().expect("a protected container"));
    KeyringId::from_hex(&text).unwrap()
}

/// The settings as the browser reads them at start: snapshots restored first, then the
/// file parsed and checked.
fn start_settings(root: &Path) -> Settings {
    let broken = snapshots::restore_broken(root, NOW);
    assert!(
        broken.is_empty(),
        "{:?}",
        broken.iter().map(|b| b.message()).collect::<Vec<_>>()
    );
    let (settings, warnings) = settings::load(&settings::path(root)).unwrap().sanitized();
    assert!(warnings.is_empty(), "{warnings:?}");
    settings
}

#[test]
fn settings_of_an_older_build_keep_containers_workspaces_and_bookmarks() {
    let copy = Copy::new("settings");
    let root = copy.profile();
    let settings = start_settings(&root);
    assert!(settings.onboarded);
    assert_eq!(settings.auto_lock_minutes, 30);
    assert_eq!(settings.restore_session, RestoreMode::EveryStart);
    let bookmarks: Vec<_> = settings
        .bookmarks
        .iter()
        .map(|b| (b.url.as_str(), b.title.as_str()))
        .collect();
    assert_eq!(
        bookmarks,
        [
            ("https://docs.example.test/guide", "Guide"),
            ("https://news.example.test/", "News")
        ]
    );
    // From before folders (ADR 0069): at the top level, in the order they were listed.
    let top = crate::navigation::bookmarks::tree::children(
        &settings.bookmarks,
        &settings.bookmark_folders,
        None,
    );
    assert_eq!(
        top,
        [
            crate::navigation::bookmarks::Node::Bookmark(
                "https://docs.example.test/guide".to_string()
            ),
            crate::navigation::bookmarks::Node::Bookmark("https://news.example.test/".to_string())
        ]
    );
    assert!(settings.bookmark_folders.is_empty() && settings.read_later.is_empty());
    // The containers, validated as the window takes them; the protected one keeps its
    // keyring, which the vault has.
    let (containers, warnings) = Containers::restore(&settings.containers, &[]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let listed: Vec<_> = containers
        .list()
        .iter()
        .map(|c| {
            (
                c.id,
                c.name.as_str(),
                c.keyring.is_some(),
                c.download_dir.clone(),
            )
        })
        .collect();
    assert_eq!(listed, [(1, "Work", false, None), (2, "Bank", true, None)]);
    let protected = containers.get(PROTECTED_CONTAINER).unwrap();
    let keyring = keyring_of(protected);
    let (_, keyrings, _) = Vaults::open(&root).keyrings();
    assert!(keyrings.contains(&keyring));
    // The workspaces, with the plain container as the second one's default.
    let spaces = Spaces::restore(&settings.workspaces);
    let workspaces: Vec<_> = spaces
        .workspaces()
        .iter()
        .map(|w| (w.name.as_str(), w.color, w.container))
        .collect();
    assert_eq!(
        workspaces,
        [
            ("Personal", Color::Blue, None),
            ("Work", Color::Green, Some(1))
        ]
    );
    // Nothing of the containers' data is moved or deleted at start.
    let protected_ids = [PROTECTED_CONTAINER];
    assert_eq!(
        migrate_legacy(&root, &protected_ids, &settings.deleted_containers),
        Vec::<String>::new()
    );
    let cleanup = remove_leftovers(&root, &[1, 2], &settings.deleted_containers);
    assert!(cleanup.warnings.is_empty(), "{:?}", cleanup.warnings);
    assert!(cleanup.pending.is_empty() && cleanup.reserved.is_empty());
    // Saved again by this build, the settings read back the same.
    settings::save(&settings::path(&root), &settings).unwrap();
    let (again, warnings) = settings::load(&settings::path(&root)).unwrap().sanitized();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(again, settings);
}

#[test]
fn a_generation_2_profile_keeps_its_bookmarks_and_gets_the_new_tab_page_it_had() {
    use crate::landing::{Background, Kind, Landing};
    use crate::navigation::bookmarks::{Node, tree};
    use crate::system::generation::{self, GENERATION};
    // Generation 3 added bookmark folders (ADR 0069), 4 the Search engine and 5 the new
    // tab page's board (ADR 0071) to `settings.json`. The fixture's settings have none of
    // them, as every build up to generation 2 wrote them: stamped as such, the profile
    // opens in this build, is raised to its generation, and the bookmarks and the new
    // tab page start from what the profile held.
    let copy = Copy::new("generation-2");
    let root = copy.profile();
    generation::write(&root, 2).unwrap();
    assert_eq!(generation::check(&root, GENERATION), Ok(2));
    crate::raise_generation(&root).unwrap();
    assert_eq!(generation::check(&root, GENERATION), Ok(GENERATION));
    let settings = start_settings(&root);
    // The bookmarks stay at the top level, in their order, with no folders.
    let top = tree::children(&settings.bookmarks, &settings.bookmark_folders, None);
    assert_eq!(
        top,
        [
            Node::Bookmark("https://docs.example.test/guide".to_string()),
            Node::Bookmark("https://news.example.test/".to_string())
        ]
    );
    assert!(settings.bookmark_folders.is_empty());
    // The new tab page is the one these builds showed: clock, search, favourites and
    // the shield's counts over the photo, shared by every workspace.
    assert_eq!(settings.landing, Landing::default());
    let kinds: Vec<Kind> = settings
        .landing
        .board
        .widgets
        .iter()
        .map(|w| w.kind)
        .collect();
    assert_eq!(
        kinds,
        [Kind::Clock, Kind::Search, Kind::Favourites, Kind::Stats]
    );
    assert_eq!(settings.landing.board.background, Background::Photo);
    assert_eq!(settings.workspaces.len(), 2);
    assert!(settings.workspaces.iter().all(|w| w.landing.is_none()));
    // Saved by this build, both read back.
    settings::save(&settings::path(&root), &settings).unwrap();
    let (again, warnings) = settings::load(&settings::path(&root)).unwrap().sanitized();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(again, settings);
}

#[test]
fn keyrings_and_the_saved_login_of_an_older_build_unlock() {
    let copy = Copy::new("logins");
    let root = copy.profile();
    let settings = start_settings(&root);
    let mut vaults = Vaults::open(&root);
    let (passwords, keyrings, sync) = vaults.keyrings();
    let passwords = passwords.expect("the Passwords keyring is recorded");
    assert_eq!(keyrings.len(), 3, "Passwords, the container's and sync's");
    assert!(sync.is_some());
    vaults.unlock(passwords, PASSWORDS_PASSWORD);
    let store = StoreRef {
        keyring: passwords,
        scope: Scope::Main,
    };
    let origin = Origin::from_url(LOGIN_ORIGIN).unwrap();
    let events = vaults
        .run(Job::Logins {
            op: 2,
            store,
            job: LoginJob::Usernames { origin },
        })
        .unwrap();
    let logins = events
        .into_iter()
        .find_map(|e| match e {
            Event::Usernames { logins, .. } => Some(logins),
            _ => None,
        })
        .unwrap();
    assert_eq!(logins.len(), 1);
    assert_eq!(logins[0].1, LOGIN_USER);
    let events = vaults
        .run(Job::Logins {
            op: 3,
            store,
            job: LoginJob::Password {
                id: logins[0].0,
                filled: None,
                origin: Some(Origin::from_url(LOGIN_ORIGIN).unwrap()),
            },
        })
        .unwrap();
    let password = events
        .into_iter()
        .find_map(|e| match e {
            Event::Password { password, .. } => Some(password.as_str().to_string()),
            _ => None,
        })
        .unwrap();
    assert_eq!(password, LOGIN_PASSWORD);
    // The protected container's state opens with its own keyring.
    let (containers, _) = Containers::restore(&settings.containers, &[]);
    let keyring = keyring_of(containers.get(PROTECTED_CONTAINER).unwrap());
    vaults.unlock(keyring, CONTAINER_PASSWORD);
    let events = vaults
        .run(Job::OpenContainer {
            op: 4,
            keyring,
            container: PROTECTED_CONTAINER,
        })
        .unwrap();
    let state = events
        .into_iter()
        .find_map(|e| match e {
            Event::ContainerState { state, .. } => state,
            _ => None,
        })
        .expect("the container's sealed state");
    assert_eq!(state.tabs.len(), 1);
    assert_eq!(state.tabs[0].url, "https://bank.example.test/statements");
    assert_eq!(state.cookies.len(), 1);
    assert_eq!(state.cookies[0].domain, "bank.example.test");
}

#[test]
fn the_session_of_an_older_build_is_offered_with_its_groups() {
    let copy = Copy::new("session");
    let root = copy.profile();
    let settings = start_settings(&root);
    let prepared = files::prepare(&root, settings.restore_session, false);
    assert!(prepared.warnings.is_empty(), "{:?}", prepared.warnings);
    assert_eq!((prepared.waiting, prepared.dropped), (1, 0));
    let mut vaults = Vaults::open(&root);
    let (passwords, _, _) = vaults.keyrings();
    let passwords = passwords.unwrap();
    vaults.unlock(passwords, PASSWORDS_PASSWORD);
    let events = vaults
        .run(Job::OpenSessions {
            op: 2,
            keyring: passwords,
        })
        .unwrap();
    let (opened, failed) = events
        .into_iter()
        .find_map(|e| match e {
            Event::Sessions { opened, failed, .. } => Some((opened, failed)),
            _ => None,
        })
        .unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(opened.len(), 1);
    let session = &opened[0].1;
    assert_eq!(session.workspaces, ["Personal", "Work"]);
    let groups: Vec<_> = session
        .groups
        .iter()
        .map(|g| (g.workspace, g.name.as_str(), g.color, g.collapsed))
        .collect();
    assert_eq!(groups, [(1, "Research", Color::Purple, false)]);
    let tabs: Vec<_> = session
        .tabs
        .iter()
        .map(|t| (t.workspace, t.container, t.url.as_str(), t.pinned, t.group))
        .collect();
    assert_eq!(
        tabs,
        [
            (0, None, "https://news.example.test/", true, None),
            (
                1,
                Some(1),
                "https://docs.example.test/guide",
                false,
                Some(0)
            )
        ]
    );
    assert_eq!(session.active, Some(1));
    assert_eq!(session.windows.len(), 1);
    assert_eq!(session.windows[0].bounds, Some((10, 20, 1200, 800)));
}

#[test]
fn a_plugin_installed_by_an_older_build_loads_and_its_seal_matches() {
    let copy = Copy::new("plugin");
    let root = copy.profile();
    start_settings(&root);
    let loaded = installed::load(&Store::of_profile(&root));
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.entries.len(), 1);
    let entry = &loaded.entries[0];
    assert_eq!(entry.installed.record.id, PLUGIN);
    assert_eq!(entry.state, installed::State::On);
    assert!(
        entry.installed.dropped.is_empty(),
        "{:?}",
        entry.installed.dropped
    );
    assert_eq!(
        entry.installed.record.grants.iter().collect::<Vec<_>>(),
        ["tabs.read"]
    );
    assert_eq!(
        entry.installed.record.event_switches.get("tab.closed"),
        Some(&false)
    );
    assert!(entry.spec.is_some(), "its logic is ready to run");
    // The first unlock compares the seal with the records read at start: nothing may
    // count as changed, or the plugin would be turned off.
    let mut vaults = Vaults::open(&root);
    let passwords = vaults.keyrings().0.unwrap();
    vaults.unlock(passwords, PASSWORDS_PASSWORD);
    let events = vaults
        .run(Job::OpenPluginFile {
            op: 2,
            file: PluginFile::Set,
        })
        .unwrap();
    let plain = events
        .into_iter()
        .find_map(|e| match e {
            Event::PluginFile { plain, .. } => plain,
            _ => None,
        })
        .expect("the plugin-set seal");
    let records: Vec<_> = loaded.entries.iter().map(|e| &e.installed.record).collect();
    let changed = Seal::decode(&plain.0)
        .and_then(|seal| seal.changed(&loaded.file, &records, loaded.sealed_file.as_deref()))
        .unwrap();
    assert!(changed.is_empty(), "{changed:?}");
}

impl Vaults {
    /// Opens `file` under the unlocked Passwords keyring.
    fn open_plugin_file(&mut self, file: PluginFile) -> Option<Vec<u8>> {
        let events = self.run(Job::OpenPluginFile { op: 3, file }).unwrap();
        events.into_iter().find_map(|e| match e {
            Event::PluginFile { plain, .. } => plain.map(|p| p.0.to_vec()),
            _ => None,
        })
    }

    /// Seals `plain` as `file` under the unlocked Passwords keyring.
    fn seal_plugin_file(&mut self, file: PluginFile, plain: Vec<u8>) {
        self.run(Job::SealPluginFile {
            op: 4,
            file,
            plain: crate::passwords::keys::Plain(vault::Zeroizing::new(plain)),
        })
        .unwrap();
    }
}

/// The records as this build writes and seals them with the keyring open
/// (`shell::plugin_install::sealing::after_save`): the file, the seal, and the copy of
/// what was sealed.
fn save_and_seal(store: &Store, vaults: &mut Vaults, records: &[&installed_records::Record]) {
    let file = store.write_records(records).unwrap();
    let seal = Seal::of(&file, records).unwrap().encode().unwrap();
    vaults.seal_plugin_file(PluginFile::Set, seal);
    store.write_sealed_records(&file).unwrap();
}

/// What the first unlock after a start finds changed (`sealing::compare`).
fn changed_at_unlock(root: &Path, with_copy: bool) -> Vec<String> {
    let loaded = installed::load(&Store::of_profile(root));
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let mut vaults = Vaults::open(root);
    let passwords = vaults.keyrings().0.unwrap();
    vaults.unlock(passwords, PASSWORDS_PASSWORD);
    let plain = vaults.open_plugin_file(PluginFile::Set).expect("the seal");
    let records: Vec<_> = loaded.entries.iter().map(|e| &e.installed.record).collect();
    let copy = loaded.sealed_file.as_deref().filter(|_| with_copy);
    Seal::decode(&plain)
        .and_then(|seal| seal.changed(&loaded.file, &records, copy))
        .unwrap()
}

#[test]
fn a_plugin_narrowed_while_the_keyring_stayed_locked_stays_on_after_a_restart() {
    let copy = Copy::new("narrowed");
    let root = copy.profile();
    start_settings(&root);
    let store = Store::of_profile(&root);
    let loaded = installed::load(&store);
    let record = loaded.entries[0].installed.record.clone();
    // A session with the keyring open: this build seals the records and keeps the copy.
    {
        let mut vaults = Vaults::open(&root);
        let passwords = vaults.keyrings().0.unwrap();
        vaults.unlock(passwords, PASSWORDS_PASSWORD);
        save_and_seal(&store, &mut vaults, &[&record]);
    }
    assert!(changed_at_unlock(&root, true).is_empty());
    // A session that never unlocks: the grant is revoked and the plugin turned off,
    // written without a seal, as the browser does then.
    let mut narrowed = record.clone();
    assert!(narrowed.grants.remove("tabs.read"));
    narrowed.enabled = false;
    store.write_records(&[&narrowed]).unwrap();
    // Without the copy the plugin would be turned off as changed outside the browser.
    assert_eq!(changed_at_unlock(&root, false), [PLUGIN]);
    assert!(changed_at_unlock(&root, true).is_empty());
    // Another program that adds a grant instead is still found.
    let mut widened = record.clone();
    widened.grants.insert("tabs.urls".to_string());
    store.write_records(&[&widened]).unwrap();
    assert_eq!(changed_at_unlock(&root, true), [PLUGIN]);
    // And so is one that also rewrites the copy to match.
    store
        .write_sealed_records(&installed_records::serialize(&[&widened]).unwrap())
        .unwrap();
    assert_eq!(changed_at_unlock(&root, true), [PLUGIN]);
}

#[test]
fn a_sensitive_grant_revoked_while_the_keyring_stayed_locked_stays_revoked() {
    use plugins::capabilities::Capability;
    use plugins::install::seal::{decode_grants, encode_grants, encode_revoked};
    use std::collections::BTreeSet;
    let copy = Copy::new("revoked");
    let root = copy.profile();
    start_settings(&root);
    let store = Store::of_profile(&root);
    let key = installed::load(&store).entries[0].installed.key;
    let granted = BTreeSet::from([Capability::Automation]);
    let grants = PluginFile::Grants {
        id: PLUGIN.to_string(),
        key,
    };
    {
        let mut vaults = Vaults::open(&root);
        let passwords = vaults.keyrings().0.unwrap();
        vaults.unlock(passwords, PASSWORDS_PASSWORD);
        vaults.seal_plugin_file(
            grants.clone(),
            encode_grants(PLUGIN, &key, &granted).unwrap(),
        );
    }
    // Revoked while locked: only the tombstone can be written.
    store
        .write_revoked(PLUGIN, Some(&encode_revoked(PLUGIN, &granted).unwrap()))
        .unwrap();
    // After a restart the sealed grants still hold it, and the tombstone takes it away
    // (`sealing::grants_after_check`).
    let loaded = installed::load(&store);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.entries[0].revoked, granted);
    let mut vaults = Vaults::open(&root);
    let passwords = vaults.keyrings().0.unwrap();
    vaults.unlock(passwords, PASSWORDS_PASSWORD);
    let sealed = decode_grants(&vaults.open_plugin_file(grants).unwrap(), PLUGIN, &key).unwrap();
    assert_eq!(sealed, granted);
    assert!((&sealed - &loaded.entries[0].revoked).is_empty());
    // Once the grants are sealed again, the tombstone goes.
    store.write_revoked(PLUGIN, None).unwrap();
    assert!(installed::load(&store).entries[0].revoked.is_empty());
    // A tombstone that does not parse revokes every sensitive grant, and says so.
    store.write_revoked(PLUGIN, Some(b"{")).unwrap();
    let loaded = installed::load(&store);
    assert!(loaded.entries[0].revoked.contains(&Capability::Automation));
    assert_eq!(loaded.problems.len(), 1, "{:?}", loaded.problems);
}

#[test]
fn sync_of_an_older_build_opens_its_state_and_files() {
    let copy = Copy::new("sync");
    let root = copy.profile();
    let settings = start_settings(&root);
    let mut vaults = Vaults::open(&root);
    let sync = vaults.keyrings().2.expect("sync is set up");
    vaults.unlock(sync, SYNC_PASSWORD);
    let session = vaults.ask(|reply| SyncJob::Session { reply }).unwrap();
    assert_eq!(session.name, "fixture laptop");
    assert_eq!(session.group, sync);
    let plain = vaults
        .ask(|reply| SyncJob::LoadState { reply })
        .unwrap()
        .expect("the merge state");
    let state = ::sync::State::decode(&plain.0).unwrap();
    assert_eq!(
        (state.device, state.public, state.group),
        (session.device, session.public, session.group)
    );
    // The storage's files: the group's keyring copy and this device's change file,
    // which the state records as already read.
    let dir = copy.storage().join("northlight-sync");
    let copy_bytes = std::fs::read(dir.join(::sync::group::KEYRING_FILE)).unwrap();
    assert_eq!(
        ::sync::group::read_storage_copy(&copy_bytes).unwrap().id(),
        sync
    );
    let files: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|name| ::sync::is_file_name(name))
        .map(|name| {
            let bytes = std::fs::read(dir.join(&name)).unwrap();
            (name, bytes)
        })
        .collect();
    assert_eq!(files.len(), 1);
    assert!(state.seen.contains_key(&files[0].0));
    let opened = vaults.ask(|reply| SyncJob::Open { files, reply }).unwrap();
    let file = opened[0].1.as_ref().unwrap();
    assert_eq!(file.header.device, session.device);
    ::sync::payload::decode_changes(file.header.device, &file.payload).unwrap();
    // The merged records give back the settings' synced values.
    let kinds = settings.sync.kinds();
    let empty = Settings {
        bookmarks: Vec::new(),
        ..settings.clone()
    };
    let (applied, warnings) = records::apply(&empty, &state.projection(&kinds), &kinds);
    assert!(warnings.is_empty(), "{warnings:?}");
    // When each was added is every device's own (ADR 0069).
    let without_added = |list: &[crate::navigation::bookmarks::Bookmark]| {
        list.iter()
            .map(|b| crate::navigation::bookmarks::Bookmark {
                added: 0,
                ..b.clone()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        without_added(&applied.bookmarks),
        without_added(&settings.bookmarks)
    );
}

#[test]
fn the_fixture_opens_as_a_legacy_profile_and_is_stamped() {
    use crate::system::generation::{self, GENERATION, LEGACY, Refusal};
    let copy = Copy::new("stamp");
    let root = copy.profile();
    // Written before the stamp existed: no stamp, and it opens.
    assert!(!root.join(generation::FILE).exists());
    assert_eq!(generation::check(&root, GENERATION), Ok(LEGACY));
    // The run that holds the lock raises it to this build's generation...
    crate::raise_generation(&root).unwrap();
    assert_eq!(generation::check(&root, GENERATION), Ok(GENERATION));
    // ...which a build of an earlier generation then refuses.
    assert_eq!(
        generation::check(&root, GENERATION - 1),
        Err(Refusal::Newer {
            profile: GENERATION.to_string(),
            this: GENERATION - 1
        })
    );
    // Raised only: a stamp of a newer build is not lowered, and this run is refused.
    generation::write(&root, GENERATION + 1).unwrap();
    let refused = crate::raise_generation(&root).unwrap_err();
    assert!(
        refused.starts_with("error: this profile was used by a newer version"),
        "{refused}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join(generation::FILE)).unwrap(),
        format!("{}\n", GENERATION + 1)
    );
}

#[test]
fn a_settings_file_from_a_newer_build_is_set_aside_and_restored() {
    // What a build from before the format stamp does with a newer build's settings (a
    // build with the stamp does not open the profile, see
    // `the_fixture_opens_as_a_legacy_profile_and_is_stamped`): a field it does not know
    // makes the whole file fail its parser (`deny_unknown_fields`). At start the file
    // is moved to `backups/broken/` and replaced by its newest snapshot that parses;
    // without one it stays, the browser runs with the defaults, and the next save of a
    // setting replaces it. Shown here with this build's parser and a field it does not
    // know, as a newer build would write it.
    let copy = Copy::new("newer");
    let root = copy.profile();
    let file = settings::path(&root);
    let older = std::fs::read_to_string(&file).unwrap();
    // A snapshot taken by this build, then a file from a "newer" one.
    assert!(snapshots::take(&root, NOW).unwrap().is_some());
    let mut newer: serde_json::Value = serde_json::from_str(&older).unwrap();
    newer["containers"][0]["added_by_a_newer_build"] = true.into();
    std::fs::write(&file, newer.to_string()).unwrap();
    let error = settings::parse(&newer.to_string()).unwrap_err();
    assert!(
        error.contains("unknown field `added_by_a_newer_build`"),
        "{error}"
    );
    let broken = snapshots::restore_broken(&root, NOW + 60);
    assert_eq!(broken.len(), 1);
    assert_eq!(broken[0].restored_from, Some(NOW));
    let kept = broken[0].kept.as_ref().unwrap();
    assert_eq!(std::fs::read_to_string(kept).unwrap(), newer.to_string());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), older);
}
