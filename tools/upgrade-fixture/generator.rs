//! Writes a profile with an older build's own code, for the profile upgrade test
//! (`crates/app/src/profile_upgrade.rs`).
//!
//! Not compiled in this repository: `tools/upgrade-fixture/generate.sh` copies it into a
//! worktree of the pinned older commit as `crates/app/src/upgrade_fixture.rs`, adds it
//! to that tree's `lib.rs` as a test module and runs [`write_upgrade_fixture`] there,
//! so every file is written by that commit's writers: the settings file, the keyrings
//! and their labels, a saved login, a protected container's sealed state, the sealed
//! session of open tabs, an installed plugin with its records and the plugin-set seal,
//! and a sync group with its sealed secrets, state and storage files. It only has to
//! compile against the pinned commit.
//!
//! The values written here are repeated by hand in the upgrade test, which checks that
//! the current build reads every one of them back.

use crate::installed::{self, Store};
use crate::passwords::keys::{
    Event, Hardware, Job, Keys, LoginJob, Method, Paths, Plain, PluginFile, Purpose, Secret,
    StoreRef, SyncJob,
};
use crate::passwords::logins::origin::Origin;
use crate::passwords::logins::store::Scope;
use crate::settings;
use crate::syncing::records;
use crate::syncing::worker::{Control, Outcome, Worker};
use crate::workspace::container_state::{self, State};
use crate::workspace::saved_session::{SavedGroup, SavedSession, SavedTab, SavedWindow, files};
use crate::workspace::spaces::Color;
use plugins::install::records::{Record, Source};
use plugins::install::seal::Seal;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use vault::{
    DirStore, Enrollment, Kek, MethodError, MethodKind, OsRandom, Prompter, Random, SlotContext,
    UnlockMethod, Vault, Zeroizing,
};

/// The test passwords of the fixture's keyrings. They protect nothing else.
const PASSWORDS_PASSWORD: &str = "upgrade fixture passwords";
const CONTAINER_PASSWORD: &str = "upgrade fixture container";
const SYNC_PASSWORD: &str = "upgrade fixture sync";

/// The saved login.
const LOGIN_ORIGIN: &str = "https://login.example.test";
const LOGIN_USER: &str = "alpha-tester";
const LOGIN_PASSWORD: &str = "fixture login password";

/// The plain and the protected container.
const PLAIN_CONTAINER: u32 = 1;
const PROTECTED_CONTAINER: u32 = 2;

/// A fixed time, milliseconds since the Unix epoch (2026-12-01).
const NOW_MS: u64 = 1_796_083_200_000;

/// No hardware: the fixture's keyrings use passwords only.
struct NoHardware;

struct Missing(MethodKind);

impl UnlockMethod for Missing {
    fn kind(&self) -> MethodKind {
        self.0
    }
    fn enroll(&mut self, _: &SlotContext, _: &mut dyn Random) -> Result<Enrollment, MethodError> {
        Err(MethodError::NoDevice("no hardware in the fixture".into()))
    }
    fn derive(&mut self, _: &SlotContext, _: &[u8]) -> Result<Kek, MethodError> {
        Err(MethodError::NoDevice("no hardware in the fixture".into()))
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

/// The vault's thread, as the browser runs it: jobs in, events out.
struct VaultThread {
    jobs: Sender<Job>,
    events: Receiver<Event>,
    thread: std::thread::JoinHandle<()>,
}

impl VaultThread {
    fn start(root: &Path) -> VaultThread {
        let paths = Paths::of_profile(root);
        let store = DirStore::open(&paths.vault).unwrap();
        let (jobs, job_rx) = mpsc::channel::<Job>();
        let (event_tx, events) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut keys = Keys::new(Vault::new(store, OsRandom), paths, Box::new(NoHardware));
            let (_answers, answer_rx) = mpsc::channel();
            let out = |e: Event| {
                let _ = event_tx.send(e);
            };
            while let Ok(job) = job_rx.recv() {
                keys.run(job, &out, &answer_rx);
            }
        });
        VaultThread {
            jobs,
            events,
            thread,
        }
    }

    /// Runs a job with `op` and returns the events up to its end; panics if it failed.
    fn run(&self, op: u32, job: Job) -> Vec<Event> {
        self.jobs.send(job).unwrap();
        let mut seen = Vec::new();
        loop {
            let event = self.events.recv().unwrap();
            if let Event::Done { op: done, result } = &event
                && *done == op
            {
                result.as_ref().unwrap_or_else(|e| panic!("job {op}: {e}"));
                return seen;
            }
            seen.push(event);
        }
    }

    fn create(&self, op: u32, purpose: Purpose, password: &str) -> Vec<Event> {
        self.run(
            op,
            Job::Create {
                op,
                purpose,
                method: Method::Password,
                secret: Some(Secret::new(password.into())),
            },
        )
    }

    fn stop(self) {
        self.jobs.send(Job::Lock { keyring: None }).unwrap();
        drop(self.jobs);
        self.thread.join().unwrap();
    }
}

fn created(events: &[Event]) -> vault::KeyringId {
    events
        .iter()
        .find_map(|e| match e {
            Event::Created { keyring, .. } => Some(*keyring),
            _ => None,
        })
        .expect("a keyring was created")
}

/// The settings a tester would have chosen, written by this build's own writer after
/// its own parser and checks.
fn settings_json(protected_keyring: &str) -> String {
    serde_json::json!({
        "onboarded": true,
        "auto_lock_minutes": 30,
        "restore_session": "every_start",
        "bookmarks": [
            { "url": "https://docs.example.test/guide", "title": "Guide" },
            { "url": "https://news.example.test/", "title": "News" }
        ],
        "workspaces": [
            { "name": "Personal", "icon": "home", "color": "blue" },
            { "name": "Work", "icon": "briefcase", "color": "green", "container": PLAIN_CONTAINER }
        ],
        "containers": [
            { "id": PLAIN_CONTAINER, "name": "Work", "color": "green" },
            { "id": PROTECTED_CONTAINER, "name": "Bank", "color": "red", "keyring": protected_keyring }
        ]
    })
    .to_string()
}

fn protected_state() -> State {
    State {
        cookies: vec![container_state::SavedCookie {
            name: "sid".into(),
            value: Zeroizing::new("fixture-cookie".into()),
            domain: "bank.example.test".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: 2,
            priority: 1,
            creation: 1,
            last_access: 2,
            expires: None,
        }],
        groups: vec![],
        tabs: vec![container_state::SavedTab {
            url: "https://bank.example.test/statements".into(),
            title: "Statements".into(),
            pinned: false,
            group: None,
        }],
        active: Some(0),
    }
}

fn session() -> SavedSession {
    SavedSession {
        saved_at: (NOW_MS / 1000) as i64,
        workspaces: vec!["Personal".into(), "Work".into()],
        groups: vec![SavedGroup {
            workspace: 1,
            name: "Research".into(),
            color: Color::Purple,
            collapsed: false,
        }],
        tabs: vec![
            SavedTab {
                workspace: 0,
                container: None,
                url: "https://news.example.test/".into(),
                title: "News".into(),
                pinned: true,
                group: None,
                window: 0,
            },
            SavedTab {
                workspace: 1,
                container: Some(PLAIN_CONTAINER),
                url: "https://docs.example.test/guide".into(),
                title: "Guide".into(),
                pinned: false,
                group: Some(0),
                window: 0,
            },
        ],
        active: Some(1),
        windows: vec![SavedWindow {
            bounds: Some((10, 20, 1200, 800)),
            workspace: Some(1),
            active: Some(1),
        }],
    }
}

#[test]
#[ignore = "writes the upgrade fixture; run by tools/upgrade-fixture/generate.sh"]
fn write_upgrade_fixture() {
    let out = PathBuf::from(std::env::var("UPGRADE_FIXTURE_OUT").expect("UPGRADE_FIXTURE_OUT"));
    let package = std::fs::read(std::env::var("UPGRADE_FIXTURE_PACKAGE").expect("package"))
        .expect("the signed plugin package");
    let root = out.join("profile");
    let storage = out.join("storage");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&storage).unwrap();
    let vault = VaultThread::start(&root);

    // The Passwords keyring, with a saved login.
    let passwords = created(&vault.create(1, Purpose::Passwords, PASSWORDS_PASSWORD));
    vault.run(
        2,
        Job::Logins {
            op: 2,
            store: StoreRef {
                keyring: passwords,
                scope: Scope::Main,
            },
            job: LoginJob::Save {
                origin: Origin::from_url(LOGIN_ORIGIN).unwrap(),
                username: LOGIN_USER.into(),
                password: Secret::new(LOGIN_PASSWORD.into()),
                now: (NOW_MS / 1000) as i64,
            },
        },
    );

    // A protected container: its keyring and its sealed state.
    let container = created(&vault.create(3, Purpose::Container, CONTAINER_PASSWORD));
    vault.run(
        4,
        Job::SealContainer {
            op: 4,
            keyring: container,
            container: PROTECTED_CONTAINER,
            plain: Plain(protected_state().encode().unwrap()),
        },
    );

    // The settings.
    let parsed = settings::parse(&settings_json(&container.to_string())).unwrap();
    let (settings, warnings) = parsed.sanitized();
    assert!(warnings.is_empty(), "{warnings:?}");
    settings::save(&settings::path(&root), &settings).unwrap();

    // The open tabs, sealed to the key file the Passwords keyring's creation wrote, as
    // the session's thread does.
    let key = files::read_key(&files::key_path(&root), passwords)
        .unwrap()
        .expect("the session key file");
    let sealed = files::seal(&key, &mut OsRandom, &session().encode().unwrap()).unwrap();
    files::write(&files::current_path(&root), &sealed).unwrap();

    // An installed plugin, recorded as "Install from file" records it, with an
    // optional capability granted and an event switched off, and the plugin-set seal.
    let candidate = installed::candidate_of(
        package,
        plugins::install::update::Kind::Update,
        &|_| vec![],
        &|_| None,
    )
    .unwrap();
    let record = Record {
        id: candidate.manifest.id.clone(),
        version: candidate.manifest.version.to_string(),
        key: candidate.key.to_hex(),
        package_sha256: candidate.sha256.clone(),
        source: Source::FILE,
        installed: NOW_MS as i64,
        updated: NOW_MS as i64,
        enabled: true,
        auto_update: false,
        grants: BTreeSet::from(["tabs.read".to_string()]),
        event_switches: BTreeMap::from([("tab.closed".to_string(), false)]),
        previous: None,
    };
    let store = Store::of_profile(&root);
    store
        .write_package(&record.id, &record.version, &candidate.bytes)
        .unwrap();
    let file = store.write_records(&[&record]).unwrap();
    let seal = Seal::of(&file, &[&record]).unwrap().encode().unwrap();
    vault.run(
        5,
        Job::SealPluginFile {
            op: 5,
            file: PluginFile::Set,
            plain: Plain(Zeroizing::new(seal)),
        },
    );

    // Sync to a folder: a new group, its keyring copy uploaded, and one round with the
    // settings' records.
    vault
        .jobs
        .send(Job::Sync(SyncJob::Begin {
            connection: ::sync::Connection::Folder {
                path: storage.display().to_string(),
            },
            name: "fixture laptop".into(),
        }))
        .unwrap();
    let events = vault.create(6, Purpose::Sync, SYNC_PASSWORD);
    let upload = events
        .into_iter()
        .find_map(|e| match e {
            Event::SyncCreated { upload, .. } => upload,
            _ => None,
        })
        .expect("a new group's keyring copy");
    let jobs = vault.jobs.clone();
    let mut worker = Worker::new(
        Box::new(move |job| jobs.send(Job::Sync(job)).map_err(|e| e.to_string())),
        Box::new(|| NOW_MS),
        false,
    );
    match worker.run(Control::Upload { bytes: upload }) {
        Some(Outcome::Uploaded(Ok(()))) => {}
        other => panic!("upload: {other:?}"),
    }
    let kinds = settings.sync.kinds();
    match worker.run(Control::Round {
        local: records::local(&settings, &kinds),
        kinds,
        generation: 1,
        tabs: None,
    }) {
        Some(Outcome::Round { result: Ok(_), .. }) => {}
        other => panic!("round: {other:?}"),
    }
    drop(worker);
    vault.stop();

    // What this build does with a settings file of a newer build: a container with a
    // download folder, a field added after this commit.
    let mut newer: serde_json::Value =
        serde_json::from_str(&settings_json(&container.to_string())).unwrap();
    newer["containers"][0]["download_dir"] = "/srv/downloads".into();
    match settings::parse(&newer.to_string()) {
        Ok(_) => println!("newer settings: read"),
        Err(e) => println!("newer settings: refused: {e}"),
    }
}
