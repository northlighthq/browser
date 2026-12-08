use super::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ::sync::{Secrets, file};
use serde_json::json;
use vault::{
    Enrollment, Kek, Keyring, MethodError, MethodKind, OsRandom, Random, SlotContext, UnlockMethod,
    UnlockedKeyring, Zeroizing,
};

/// Opens test keyrings with a fixed key instead of a slow key derivation.
struct FixedKey;

impl UnlockMethod for FixedKey {
    fn kind(&self) -> MethodKind {
        MethodKind::PASSWORD
    }

    fn enroll(
        &mut self,
        _slot: &SlotContext,
        _random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError> {
        Ok(Enrollment {
            params: vec![1],
            kek: Kek::from_bytes(Zeroizing::new([1; 32])),
        })
    }

    fn derive(&mut self, _slot: &SlotContext, _params: &[u8]) -> Result<Kek, MethodError> {
        Ok(Kek::from_bytes(Zeroizing::new([1; 32])))
    }
}

/// The vault's thread as the worker sees it: one device's copy of the group's keyring,
/// its secrets and its sealed state.
struct FakeVault {
    keyring: UnlockedKeyring,
    secrets: Secrets,
    state: Option<Vec<u8>>,
    locked: bool,
    forgotten: bool,
}

fn vault_of(fake: &Arc<Mutex<FakeVault>>) -> Vault {
    let fake = fake.clone();
    Box::new(move |job| {
        let mut f = fake.lock().unwrap();
        let locked = f.locked;
        let check = || {
            if locked {
                Err(SyncError::Locked)
            } else {
                Ok(())
            }
        };
        match job {
            SyncJob::Session { reply } => {
                let _ = reply.send(check().map(|()| SyncSession {
                    group: f.keyring.id(),
                    device: f.secrets.device,
                    public: *f.secrets.signing_key().public_key().as_bytes(),
                    name: f.secrets.name.clone(),
                    connection: f.secrets.connection.clone(),
                }));
            }
            SyncJob::Open { files, reply } => {
                let _ = reply.send(check().map(|()| {
                    files
                        .into_iter()
                        .map(|(name, bytes)| {
                            let opened = file::open(&f.keyring, &bytes);
                            (name, opened)
                        })
                        .collect()
                }));
            }
            SyncJob::Seal {
                header,
                payload,
                reply,
            } => {
                let sealed = check().map(|()| {
                    let plain = file::encode(&header, &payload, &f.secrets.signing_key()).unwrap();
                    let hash = file::decode(&plain).unwrap().hash;
                    (file::seal(&f.keyring, &mut OsRandom, &plain).unwrap(), hash)
                });
                let _ = reply.send(sealed);
            }
            SyncJob::LoadState { reply } => {
                let _ =
                    reply.send(check().map(|()| f.state.clone().map(|b| Plain(Zeroizing::new(b)))));
            }
            SyncJob::SaveState { plain, reply } => {
                let saved = check().map(|()| f.state = Some(plain.0.to_vec()));
                let _ = reply.send(saved);
            }
            SyncJob::Forget { reply } => {
                f.forgotten = true;
                let _ = reply.send(Ok(()));
            }
            SyncJob::Begin { .. } | SyncJob::Join { .. } => unreachable!(),
        }
        Ok(())
    })
}

/// A test directory standing for the user's storage.
struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Root {
        let dir = std::env::temp_dir().join(format!("sync-worker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Root(dir)
    }

    fn sync_dir(&self) -> PathBuf {
        self.0.join(::sync::group::DIR)
    }

    /// The format's files in the sync folder.
    fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(self.sync_dir())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "nls"))
            .collect();
        files.sort();
        files
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Device {
    worker: Worker,
    vault: Arc<Mutex<FakeVault>>,
}

const T0: u64 = 1_800_000_000_000;

impl Device {
    fn new(keyring: UnlockedKeyring, root: &Path, name: &str, seed: u8) -> Device {
        let secrets = Secrets {
            device: DeviceId::from_bytes([seed; 16]),
            seed: Zeroizing::new([seed; 32]),
            name: name.to_string(),
            connection: Connection::Folder {
                path: root.display().to_string(),
            },
        };
        let vault = Arc::new(Mutex::new(FakeVault {
            keyring,
            secrets,
            state: None,
            locked: false,
            forgotten: false,
        }));
        let clock = Arc::new(Mutex::new(T0));
        let worker = Worker::new(
            vault_of(&vault),
            Box::new(move || {
                let mut t = clock.lock().unwrap();
                *t += 1000;
                *t
            }),
            false,
        );
        Device { worker, vault }
    }

    fn round(&mut self, local: &Local) -> Result<Done, RoundError> {
        self.round_with(local, all(), None)
    }

    fn round_with(
        &mut self,
        local: &Local,
        kinds: BTreeSet<Kind>,
        tabs: Option<serde_json::Value>,
    ) -> Result<Done, RoundError> {
        match self.worker.run(Control::Round {
            local: local.clone(),
            kinds,
            generation: 1,
            tabs,
        }) {
            Some(Outcome::Round { result, .. }) => result.map(|done| *done),
            other => panic!("{other:?}"),
        }
    }
}

fn all() -> BTreeSet<Kind> {
    BTreeSet::from([Kind::Bookmark, Kind::Setting, Kind::Device])
}

fn bookmark(url: &str) -> (Key, BTreeMap<String, serde_json::Value>) {
    (
        Key::new(Kind::Bookmark, url),
        BTreeMap::from([("u".to_string(), json!(url))]),
    )
}

fn group() -> (UnlockedKeyring, UnlockedKeyring) {
    let ring = Keyring::create(&mut OsRandom, &mut FixedKey).unwrap();
    let copy = Keyring::parse(&ring.to_bytes())
        .unwrap()
        .unlock(&mut FixedKey)
        .unwrap();
    (ring, copy)
}

/// Two devices of one group on `root`, the group's keyring copy uploaded.
fn pair(root: &Root) -> (Device, Device) {
    let (ring, copy) = group();
    let upload = ring.to_bytes();
    let mut a = Device::new(ring, &root.0, "laptop", 1);
    let b = Device::new(copy, &root.0, "desktop", 2);
    let Some(Outcome::Probed(Ok(probe))) = a.worker.run(Control::Probe {
        connection: a.vault.lock().unwrap().secrets.connection.clone(),
    }) else {
        panic!("probe failed")
    };
    assert_eq!(probe.copy, None, "an empty storage has no group yet");
    let Some(Outcome::Uploaded(result)) = a.worker.run(Control::Upload { bytes: upload }) else {
        panic!()
    };
    result.unwrap();
    (a, b)
}

#[test]
fn open_tabs_reach_devices_that_sync_tabs_and_a_hostile_value_is_refused() {
    let root = Root::new("tabs");
    let (mut a, mut b) = pair(&root);
    let with_tabs = || {
        let mut kinds = all();
        kinds.insert(Kind::Tabs);
        kinds
    };
    let value = json!({"w": ["Home"], "t": [{"u": "https://a.example/", "t": "A", "w": 0}]});
    let done = a.round_with(&Vec::new(), with_tabs(), Some(value)).unwrap();
    assert!(
        done.remote_tabs.is_empty(),
        "a device's own tabs are not another's"
    );

    // B does not sync tabs: it gets none, and sends none of its own.
    let done = b
        .round_with(&Vec::new(), all(), Some(json!({"w": [], "t": []})))
        .unwrap();
    assert!(done.remote_tabs.is_empty());
    assert!(!done.records.keys().any(|k| k.kind == Kind::Tabs));

    let done = b.round_with(&Vec::new(), with_tabs(), None).unwrap();
    assert_eq!(done.remote_tabs.len(), 1);
    let laptop = &done.remote_tabs[0];
    assert_eq!(laptop.name, "laptop");
    assert_eq!(laptop.device, DeviceId::from_bytes([1; 16]));
    assert!(laptop.last_ms.is_some());
    let tabs = laptop.tabs.as_ref().unwrap();
    assert_eq!(tabs.workspaces, vec!["Home"]);
    assert_eq!(tabs.tabs[0].url, "https://a.example/");

    // A value no browser writes, from a device holding the key, is shown as refused.
    let hostile = json!({"w": ["Home"], "t": [{"u": "javascript:alert(1)", "t": "", "w": 0}]});
    a.round_with(&Vec::new(), with_tabs(), Some(hostile))
        .unwrap();
    let done = b.round_with(&Vec::new(), with_tabs(), None).unwrap();
    assert!(done.remote_tabs[0].tabs.is_err());
}

#[test]
fn a_device_that_stops_sync_takes_its_open_tabs_out_of_the_group() {
    let root = Root::new("tabs-stop");
    let (mut a, mut b) = pair(&root);
    let mut kinds = all();
    kinds.insert(Kind::Tabs);
    let value = json!({"w": ["Home"], "t": [{"u": "https://a.example/", "t": "A", "w": 0}]});
    a.round_with(&Vec::new(), kinds.clone(), Some(value))
        .unwrap();
    assert_eq!(
        b.round_with(&Vec::new(), kinds.clone(), None)
            .unwrap()
            .remote_tabs
            .len(),
        1
    );
    let Some(Outcome::Stopped { result, .. }) = a.worker.run(Control::Stop { delete_data: false })
    else {
        panic!()
    };
    result.unwrap();
    assert!(a.vault.lock().unwrap().forgotten);
    let done = b.round_with(&Vec::new(), kinds, None).unwrap();
    assert!(done.remote_tabs.is_empty(), "{:?}", done.remote_tabs);
}

#[test]
fn a_bookmark_reaches_the_other_device_through_a_folder() {
    let root = Root::new("pair");
    let (mut a, mut b) = pair(&root);
    a.round(&vec![bookmark("https://a.example/")]).unwrap();
    assert_eq!(root.files().len(), 1);
    let done = b.round(&Vec::new()).unwrap();
    assert!(!done.report.alarming(), "{:?}", done.report);
    assert!(
        done.records
            .contains_key(&Key::new(Kind::Bookmark, "https://a.example/"))
    );
    let names: Vec<(&str, bool)> = done
        .devices
        .iter()
        .map(|d| (d.name.as_str(), d.this))
        .collect();
    assert_eq!(names, vec![("desktop", true), ("laptop", false)]);
    // The state is sealed by the vault, never written by the worker itself.
    assert!(b.vault.lock().unwrap().state.is_some());
}

#[test]
fn a_probe_of_a_storage_with_a_group_returns_its_keyring_copy() {
    let root = Root::new("probe");
    let (a, _) = pair(&root);
    let mut worker = Worker::new(vault_of(&a.vault), Box::new(|| T0), false);
    let connection = a.vault.lock().unwrap().secrets.connection.clone();
    let Some(Outcome::Probed(Ok(probe))) = worker.run(Control::Probe { connection }) else {
        panic!()
    };
    let copy = probe.copy.unwrap();
    assert_eq!(
        ::sync::group::read_storage_copy(&copy).unwrap().id(),
        a.vault.lock().unwrap().keyring.id()
    );
    let Some(Outcome::Uploaded(result)) = worker.run(Control::Upload { bytes: copy }) else {
        panic!()
    };
    assert!(
        result
            .unwrap_err()
            .contains("another device turned sync on")
    );
}

#[test]
fn a_locked_keyring_stops_a_round_before_the_storage_is_touched() {
    // The folder does not exist: a round that reached the storage would fail otherwise.
    let missing = std::env::temp_dir().join(format!("sync-worker-missing-{}", std::process::id()));
    let (ring, _) = group();
    let mut a = Device::new(ring, &missing, "laptop", 1);
    a.vault.lock().unwrap().locked = true;
    assert_eq!(
        a.round(&vec![bookmark("https://a.example/")]).unwrap_err(),
        RoundError::Locked
    );
    assert!(!missing.exists());
    assert!(a.vault.lock().unwrap().state.is_none());
}

#[test]
fn a_tampered_file_is_reported_and_not_applied() {
    let root = Root::new("tamper");
    let (mut a, mut b) = pair(&root);
    a.round(&vec![bookmark("https://a.example/")]).unwrap();
    let files = root.files();
    assert_eq!(files.len(), 1);
    let mut bytes = std::fs::read(&files[0]).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&files[0], &bytes).unwrap();
    let done = b.round(&Vec::new()).unwrap();
    assert!(done.report.alarming());
    assert_eq!(done.report.damaged.len(), 1);
    assert!(
        !done
            .records
            .contains_key(&Key::new(Kind::Bookmark, "https://a.example/"))
    );
}

#[cfg(unix)]
#[test]
fn a_failed_write_loses_no_change() {
    use std::os::unix::fs::PermissionsExt;
    let root = Root::new("readonly");
    let (mut a, mut b) = pair(&root);
    let dir = root.sync_dir();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let failed = a.round(&vec![bookmark("https://a.example/")]);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(failed, Err(RoundError::Failed(_))), "{failed:?}");
    assert!(root.files().is_empty());
    // The same browser values again: the change the failed round recorded is written.
    a.round(&vec![bookmark("https://a.example/")]).unwrap();
    assert_eq!(root.files().len(), 1);
    let done = b.round(&Vec::new()).unwrap();
    assert!(
        done.records
            .contains_key(&Key::new(Kind::Bookmark, "https://a.example/"))
    );
}

#[test]
fn a_deleted_group_is_reported_as_gone() {
    let root = Root::new("gone");
    let (mut a, _) = pair(&root);
    a.round(&Vec::new()).unwrap();
    std::fs::remove_file(root.sync_dir().join(KEYRING_FILE)).unwrap();
    assert_eq!(a.round(&Vec::new()).unwrap_err(), RoundError::Gone);
    std::fs::remove_dir_all(root.sync_dir()).unwrap();
    assert_eq!(a.round(&Vec::new()).unwrap_err(), RoundError::Gone);
}

#[test]
fn stopping_with_deletion_removes_only_the_browsers_files() {
    let root = Root::new("stop");
    let (mut a, mut b) = pair(&root);
    a.round(&vec![bookmark("https://a.example/")]).unwrap();
    b.round(&vec![bookmark("https://b.example/")]).unwrap();
    std::fs::write(root.0.join("holiday.jpg"), b"user's own").unwrap();
    std::fs::write(root.sync_dir().join("notes.txt"), b"not ours").unwrap();
    let Some(Outcome::Stopped { result, .. }) = a.worker.run(Control::Stop { delete_data: true })
    else {
        panic!()
    };
    result.unwrap();
    assert!(a.vault.lock().unwrap().forgotten);
    assert!(root.files().is_empty());
    assert!(!root.sync_dir().join(KEYRING_FILE).exists());
    assert!(root.sync_dir().join("notes.txt").exists());
    assert!(root.0.join("holiday.jpg").exists());
    assert_eq!(b.round(&Vec::new()).unwrap_err(), RoundError::Gone);
}

#[test]
fn deleting_the_synced_data_needs_the_keyring_unlocked() {
    let root = Root::new("stop-locked");
    let (mut a, _) = pair(&root);
    a.vault.lock().unwrap().locked = true;
    let Some(Outcome::Stopped { result, .. }) = a.worker.run(Control::Stop { delete_data: true })
    else {
        panic!()
    };
    assert!(result.unwrap_err().contains("unlock"));
    assert!(!a.vault.lock().unwrap().forgotten);
    assert!(root.sync_dir().join(KEYRING_FILE).exists());
}

#[test]
fn a_confirmed_value_the_browser_refused_is_not_written_back() {
    let root = Root::new("confirm");
    let (mut a, mut b) = pair(&root);
    let setting = |v| {
        (
            Key::new(Kind::Setting, "compact"),
            BTreeMap::from([("v".to_string(), v)]),
        )
    };
    a.round(&vec![setting(json!("unusable"))]).unwrap();
    b.round(&vec![setting(json!(false))]).unwrap();
    // B could not use A's value and kept its own; confirming it is not a change.
    let Some(Outcome::Confirmed(result)) = b.worker.run(Control::Confirm {
        actual: vec![setting(json!(false))],
        kinds: all(),
    }) else {
        panic!()
    };
    result.unwrap();
    let before = root.files().len();
    b.round(&vec![setting(json!(false))]).unwrap();
    assert_eq!(root.files().len(), before);
}
