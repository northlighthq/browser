use super::*;
use crate::file;
use crate::testing::{copy_of, keyring, other_keyring};
use package::key::SigningKey;
use serde_json::json;
use vault::{OsRandom, UnlockedKeyring};

/// A storage directory: file name to bytes.
type Storage = BTreeMap<String, Vec<u8>>;

/// A simulated device: its keyring copy, signing key and state.
struct Device {
    ring: UnlockedKeyring,
    key: SigningKey,
    state: State,
}

const T0: u64 = 1_800_000_000_000;

fn kinds(list: &[Kind]) -> BTreeSet<Kind> {
    list.iter().copied().collect()
}

fn all() -> BTreeSet<Kind> {
    Kind::ALL.into_iter().collect()
}

fn bookmark(url: &str, title: &str) -> (Key, BTreeMap<String, Value>) {
    (
        Key::new(Kind::Bookmark, url),
        BTreeMap::from([
            ("u".to_string(), json!(url)),
            ("title".to_string(), json!(title)),
        ]),
    )
}

/// `device`'s open tabs record, as one value.
fn tabs(device: DeviceId, value: Value) -> (Key, BTreeMap<String, Value>) {
    (
        Key::new(Kind::Tabs, device.to_string()),
        BTreeMap::from([("v".to_string(), value)]),
    )
}

/// The value of each device's tabs record that `state` holds.
fn tabs_seen(state: &State) -> BTreeMap<String, Value> {
    state
        .projection(&kinds(&[Kind::Tabs]))
        .into_iter()
        .map(|(key, fields)| (key.id, fields["v"].value.clone()))
        .collect()
}

fn setting(name: &str, value: Value) -> (Key, BTreeMap<String, Value>) {
    (
        Key::new(Kind::Setting, name),
        BTreeMap::from([("v".to_string(), value)]),
    )
}

impl Device {
    fn new(ring: UnlockedKeyring, seed: u8) -> Device {
        let key = SigningKey::from_seed(&[seed; 32]);
        let device = DeviceId::from_bytes([seed; 16]);
        let state = State::new(device, *key.public_key().as_bytes(), ring.id());
        Device { ring, key, state }
    }

    /// A holder of the sync key writing in `device`'s name with a key of its own.
    fn impersonating(ring: UnlockedKeyring, seed: u8, of: &Device) -> Device {
        let key = SigningKey::from_seed(&[seed; 32]);
        let mut state = State::new(of.state.device, *key.public_key().as_bytes(), ring.id());
        state.counter = of.state.counter;
        state.hash = of.state.hash;
        Device { ring, key, state }
    }

    fn read(&mut self, storage: &Storage, visible: &dyn Fn(&str) -> bool, now: u64) -> Report {
        let listing: Vec<String> = storage.keys().filter(|n| visible(n)).cloned().collect();
        let opened = self
            .state
            .to_read(&listing)
            .into_iter()
            .map(|name| {
                let result = file::open(&self.ring, &storage[&name]);
                (name, result)
            })
            .collect();
        self.state.ingest(&listing, opened, now)
    }

    fn write(&mut self, storage: &mut Storage, kind: FileKind, payload: &[u8]) -> String {
        let header = self.state.next_header(kind);
        let plain = file::encode(&header, payload, &self.key).unwrap();
        let sealed = file::seal(&self.ring, &mut OsRandom, &plain).unwrap();
        let opened = file::open(&self.ring, &sealed).unwrap();
        let name = file_name(&mut OsRandom).unwrap();
        storage.insert(name.clone(), sealed);
        self.state.wrote(name.clone(), &header, opened.hash);
        name
    }

    /// A whole round as the browser runs it: read, record local changes, write them,
    /// compact, apply the projection and confirm it.
    fn round(
        &mut self,
        storage: &mut Storage,
        local: &Local,
        enabled: &BTreeSet<Kind>,
        now: u64,
    ) -> (Report, Local) {
        let report = self.read(storage, &|_| true, now);
        let ops = self.state.record_local(local, enabled, now);
        if !ops.is_empty() {
            let payload = payload::encode_changes(self.state.device, &ops).unwrap();
            self.write(storage, FileKind::Change, &payload);
        }
        if self.state.needs_snapshot() {
            let payload = self.state.snapshot_payload().unwrap();
            let name = self.write(storage, FileKind::Snapshot, &payload);
            let counter = self.state.seen[&name].counter;
            for old in self.state.superseded(counter) {
                storage.remove(&old);
                self.state.deleted(&old);
            }
        }
        let applied = local_of(&self.state.projection(enabled));
        self.state.confirm(&applied, enabled);
        (report, applied)
    }
}

/// The records as the browser would hold them after applying a projection: records
/// that belong to one device are shown apart, never applied.
fn local_of(projection: &BTreeMap<Key, BTreeMap<String, Register>>) -> Local {
    projection
        .iter()
        .filter(|(k, _)| !k.kind.per_device())
        .map(|(k, f)| {
            (
                k.clone(),
                f.iter()
                    .map(|(n, r)| (n.clone(), r.value.clone()))
                    .collect(),
            )
        })
        .collect()
}

fn values(local: &Local) -> BTreeMap<Key, BTreeMap<String, Value>> {
    local.iter().cloned().collect()
}

#[test]
fn a_bookmark_written_on_one_device_reaches_another() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let local = vec![bookmark("https://a.example/", "A")];
    let (report, _) = a.round(&mut storage, &local, &all(), T0);
    assert!(!report.alarming());
    let (report, applied) = b.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    assert!(!report.alarming(), "{report:?}");
    assert_eq!(values(&applied), values(&local));
    assert_eq!(report.applied, 1);
}

#[test]
fn a_joining_device_takes_the_synced_settings_and_adds_its_own_bookmarks() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    a.round(
        &mut storage,
        &vec![
            setting("compact", json!(true)),
            bookmark("https://a.example/", "A"),
        ],
        &all(),
        T0,
    );
    // B starts with its defaults and a bookmark of its own, a minute later.
    let (_, applied) = b.round(
        &mut storage,
        &vec![
            setting("compact", json!(false)),
            bookmark("https://b.example/", "B"),
        ],
        &all(),
        T0 + 60_000,
    );
    let applied = values(&applied);
    assert_eq!(
        applied[&Key::new(Kind::Setting, "compact")]["v"],
        json!(true)
    );
    assert!(applied.contains_key(&Key::new(Kind::Bookmark, "https://a.example/")));
    assert!(applied.contains_key(&Key::new(Kind::Bookmark, "https://b.example/")));
    // A gets B's bookmark and keeps its setting.
    let (_, applied) = a.round(
        &mut storage,
        &vec![
            setting("compact", json!(true)),
            bookmark("https://a.example/", "A"),
        ],
        &all(),
        T0 + 120_000,
    );
    assert_eq!(values(&applied).len(), 3);
}

#[test]
fn a_deletion_reaches_every_device() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let both = vec![
        bookmark("https://a.example/", "A"),
        bookmark("https://b.example/", "B"),
    ];
    a.round(&mut storage, &both, &all(), T0);
    let (_, on_b) = b.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    assert_eq!(on_b.len(), 2);
    a.round(&mut storage, &vec![both[1].clone()], &all(), T0 + 2);
    let (_, on_b) = b.round(&mut storage, &on_b, &all(), T0 + 3);
    assert_eq!(values(&on_b), values(&vec![both[1].clone()]));
}

#[test]
fn a_kind_turned_off_is_neither_written_nor_applied() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let local = vec![
        bookmark("https://a.example/", "A"),
        setting("compact", json!(true)),
    ];
    a.round(
        &mut storage,
        &local,
        &kinds(&[Kind::Setting, Kind::Device]),
        T0,
    );
    let (_, applied) = b.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    assert_eq!(applied.len(), 1, "only the setting was written");
    // B does not sync settings: A's setting is not applied there.
    let mut c = Device::new(copy_of(&ring), 3);
    let (_, applied) = c.round(&mut storage, &Vec::new(), &kinds(&[Kind::Bookmark]), T0 + 2);
    assert!(applied.is_empty());
}

#[test]
fn values_the_browser_refused_are_not_written_back() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    a.round(
        &mut storage,
        &vec![setting("compact", json!("not a bool"))],
        &all(),
        T0,
    );
    b.read(&storage, &|_| true, T0 + 1);
    b.state
        .record_local(&vec![setting("compact", json!(false))], &all(), T0 + 1);
    // The browser refuses the value and keeps its own.
    b.state
        .confirm(&vec![setting("compact", json!(false))], &all());
    let ops = b
        .state
        .record_local(&vec![setting("compact", json!(false))], &all(), T0 + 2);
    assert!(ops.is_empty(), "{ops:?}");
}

#[test]
fn a_tampered_file_is_reported_and_not_applied() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0,
    );
    for bytes in storage.values_mut() {
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x40;
    }
    let (report, applied) = b.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    assert_eq!(report.damaged.len(), 1);
    assert!(report.alarming());
    assert!(applied.is_empty());
    // Not read again in the next round, and still not applied.
    let (report, _) = b.round(&mut storage, &Vec::new(), &all(), T0 + 2);
    assert!(report.damaged.is_empty());
}

#[test]
fn a_file_of_other_synced_data_is_reported_and_not_applied() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut stranger = Device::new(other_keyring(), 9);
    stranger.round(
        &mut storage,
        &vec![bookmark("https://evil.example/", "X")],
        &all(),
        T0,
    );
    let mut b = Device::new(copy_of(&ring), 2);
    let (report, applied) = b.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    assert_eq!(report.foreign, 1);
    assert!(applied.is_empty());
}

#[test]
fn a_replayed_file_under_a_new_name_is_ignored() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0,
    );
    let first = storage.values().next().unwrap().clone();
    a.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    b.round(&mut storage, &Vec::new(), &all(), T0 + 2);
    // The storage brings back A's first file (adding the bookmark) under a new name.
    storage.insert(file_name(&mut OsRandom).unwrap(), first);
    let (report, applied) = b.round(&mut storage, &Vec::new(), &all(), T0 + 3);
    assert_eq!(report.replayed, 1);
    assert!(applied.is_empty(), "the deletion stands");
}

#[test]
fn a_device_whose_newest_files_disappear_is_reported_even_after_a_restart() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0,
    );
    let before = storage.clone();
    a.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    b.round(&mut storage, &Vec::new(), &all(), T0 + 2);
    // B restarts: its state is written and read back.
    b.state = State::decode(&b.state.encode().unwrap()).unwrap();
    // The storage goes back to before A's second file, which is withheld.
    let a_id = a.state.device;
    let mut rolled = before.clone();
    for (name, bytes) in &storage {
        if b.state.seen.get(name).is_some_and(|s| s.device != a_id) {
            rolled.insert(name.clone(), bytes.clone());
        }
    }
    let (report, applied) = b.round(&mut rolled, &Vec::new(), &all(), T0 + 3);
    assert!(report.rollback.contains(&a_id), "{report:?}");
    assert!(report.alarming());
    assert!(applied.is_empty(), "the deletion stands");
}

#[test]
fn a_device_notices_its_own_files_going_back() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0,
    );
    storage.clear();
    let (report, _) = a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0 + 1,
    );
    assert!(report.rollback.contains(&a.state.device));
}

#[test]
fn files_after_a_missing_one_wait_until_it_arrives() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let first = vec![bookmark("https://a.example/", "A")];
    a.round(&mut storage, &first, &all(), T0);
    let first_name = storage.keys().next().unwrap().clone();
    let second = vec![first[0].clone(), bookmark("https://b.example/", "B")];
    a.round(&mut storage, &second, &all(), T0 + 1);
    let hidden = first_name.clone();
    let report = b.read(&storage, &|n| n != hidden, T0 + 2);
    assert_eq!(report.waiting.get(&a.state.device), Some(&1));
    assert!(!report.alarming());
    assert!(b.state.merged.live().is_empty());
    let report = b.read(&storage, &|_| true, T0 + 3);
    assert_eq!(report.applied, 2);
    assert_eq!(b.state.projection(&kinds(&[Kind::Bookmark])).len(), 2);
}

#[test]
fn changes_stamped_too_far_ahead_wait_for_the_clock() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let ahead = T0 + crate::hlc::MAX_AHEAD_MS + 10_000;
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        ahead,
    );
    let report = b.read(&storage, &|_| true, T0);
    assert!(report.ahead.contains(&a.state.device));
    assert!(b.state.merged.live().is_empty());
    let report = b.read(&storage, &|_| true, ahead);
    assert_eq!(report.applied, 1);
}

#[test]
fn a_file_in_this_devices_name_it_did_not_write_is_an_impostor() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0,
    );
    // Another holder of the sync key writes in A's name with a key of its own.
    let mut fake = Device::impersonating(copy_of(&ring), 9, &a);
    fake.round(
        &mut storage,
        &vec![bookmark("https://evil.example/", "X")],
        &all(),
        T0 + 1,
    );
    let (report, applied) = a.round(&mut storage, &Vec::new(), &kinds(&[Kind::Device]), T0 + 2);
    assert!(report.impostor);
    assert!(applied.is_empty());
}

#[test]
fn the_file_written_before_a_lost_state_is_taken_back() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0,
    );
    let saved = a.state.clone();
    a.round(
        &mut storage,
        &vec![
            bookmark("https://a.example/", "A"),
            bookmark("https://b.example/", "B"),
        ],
        &all(),
        T0 + 1,
    );
    // The browser stopped before saving the state of the second round.
    a.state = saved;
    let report = a.read(&storage, &|_| true, T0 + 2);
    assert!(!report.alarming(), "{report:?}");
    assert_eq!(a.state.counter, 2);
    assert_eq!(a.state.projection(&kinds(&[Kind::Bookmark])).len(), 2);
}

#[test]
fn a_changed_device_key_and_a_fork_are_reported() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    a.round(
        &mut storage,
        &vec![bookmark("https://a.example/", "A")],
        &all(),
        T0,
    );
    b.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    // Two different second files from A: a fork.
    let saved = a.state.clone();
    a.round(
        &mut storage,
        &vec![bookmark("https://b.example/", "B")],
        &all(),
        T0 + 2,
    );
    b.round(&mut storage, &Vec::new(), &all(), T0 + 3);
    // A's state goes back and A writes again without reading first.
    a.state = saved;
    let ops = a
        .state
        .record_local(&vec![bookmark("https://c.example/", "C")], &all(), T0 + 4);
    let payload = payload::encode_changes(a.state.device, &ops).unwrap();
    a.write(&mut storage, FileKind::Change, &payload);
    let (report, _) = b.round(&mut storage, &Vec::new(), &all(), T0 + 5);
    assert!(report.forked.contains(&a.state.device), "{report:?}");
    // A's id with another key.
    let mut other = Device::impersonating(copy_of(&ring), 7, &a);
    other.round(
        &mut storage,
        &vec![bookmark("https://d.example/", "D")],
        &all(),
        T0 + 6,
    );
    let (report, _) = b.round(&mut storage, &Vec::new(), &all(), T0 + 7);
    assert!(report.key_changed.contains(&a.state.device), "{report:?}");
}

#[test]
fn a_device_record_about_another_device_is_skipped() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let lie = (
        Key::new(Kind::Device, DeviceId::from_bytes([2; 16]).to_string()),
        BTreeMap::from([("name".to_string(), json!("not B"))]),
    );
    let mine = (
        Key::new(Kind::Device, a.state.device.to_string()),
        BTreeMap::from([("name".to_string(), json!("A"))]),
    );
    a.round(&mut storage, &vec![mine, lie], &all(), T0);
    let report = b.read(&storage, &|_| true, T0 + 1);
    assert_eq!(report.skipped, 1);
    let devices = b.state.projection(&kinds(&[Kind::Device]));
    assert_eq!(devices.len(), 1);
}

#[test]
fn a_tabs_record_about_another_device_is_skipped() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let b_id = b.state.device;
    let local = vec![
        tabs(a.state.device, json!(["https://a.example/"])),
        tabs(b_id, json!(["https://planted.example/"])),
    ];
    a.round(&mut storage, &local, &all(), T0);
    let report = b.read(&storage, &|_| true, T0 + 1);
    assert_eq!(report.skipped, 1);
    assert_eq!(
        tabs_seen(&b.state),
        BTreeMap::from([(a.state.device.to_string(), json!(["https://a.example/"]))])
    );
}

#[test]
fn each_device_sends_its_own_tabs_and_takes_no_other_devices_tabs_as_its_own() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let (a_id, b_id) = (a.state.device, b.state.device);
    a.round(
        &mut storage,
        &vec![tabs(a_id, json!(["https://a.example/"]))],
        &all(),
        T0,
    );
    // B turns tabs on with A's already synced: its own still go out, and A's record is
    // neither applied to B's browser nor written again in B's name.
    let (_, applied) = b.round(
        &mut storage,
        &vec![tabs(b_id, json!(["https://b.example/"]))],
        &all(),
        T0 + 1,
    );
    assert!(applied.is_empty(), "applied {applied:?}");
    a.round(
        &mut storage,
        &vec![tabs(a_id, json!(["https://a.example/"]))],
        &all(),
        T0 + 2,
    );
    let expected = BTreeMap::from([
        (a_id.to_string(), json!(["https://a.example/"])),
        (b_id.to_string(), json!(["https://b.example/"])),
    ]);
    assert_eq!(tabs_seen(&a.state), expected);
    assert_eq!(tabs_seen(&b.state), expected);
}

#[test]
fn turning_tabs_off_deletes_this_devices_record_and_turning_them_on_sends_it_again() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let a_id = a.state.device;
    let open = vec![tabs(a_id, json!(["https://a.example/"]))];
    a.round(&mut storage, &open, &all(), T0);
    b.round(&mut storage, &Vec::new(), &all(), T0 + 1);
    assert_eq!(tabs_seen(&b.state).len(), 1);

    let without_tabs: BTreeSet<Kind> = all().into_iter().filter(|k| *k != Kind::Tabs).collect();
    a.round(&mut storage, &Vec::new(), &without_tabs, T0 + 2);
    b.round(&mut storage, &Vec::new(), &all(), T0 + 3);
    assert!(tabs_seen(&b.state).is_empty(), "A's tabs are still shown");

    a.round(&mut storage, &open, &all(), T0 + 4);
    b.round(&mut storage, &Vec::new(), &all(), T0 + 5);
    assert_eq!(
        tabs_seen(&b.state),
        BTreeMap::from([(a_id.to_string(), json!(["https://a.example/"]))])
    );
}

#[test]
fn unchanged_tabs_are_not_written_again_and_a_later_change_is() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let a_id = a.state.device;
    let first = vec![tabs(a_id, json!(["https://a.example/"]))];
    a.round(&mut storage, &first, &all(), T0);
    let files = storage.len();
    a.round(&mut storage, &first, &all(), T0 + 1);
    assert_eq!(
        storage.len(),
        files,
        "a round with the same tabs wrote a file"
    );
    // What the browser holds after applying a round says nothing about this device's
    // own tabs: a change made meanwhile is still written by the next round.
    let second = vec![tabs(
        a_id,
        json!(["https://a.example/", "https://c.example/"]),
    )];
    a.state.confirm(&second, &all());
    let ops = a.state.record_local(&second, &all(), T0 + 2);
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].key, Key::new(Kind::Tabs, a_id.to_string()));
}

#[test]
fn snapshots_replace_a_devices_older_files_and_carry_everything() {
    let ring = keyring();
    let mut storage = Storage::new();
    let mut a = Device::new(copy_of(&ring), 1);
    let mut b = Device::new(copy_of(&ring), 2);
    let mut local = Vec::new();
    let mut on_b = Vec::new();
    for i in 0..(SNAPSHOT_EVERY as u64 + 3) {
        local.push(bookmark(&format!("https://{i}.example/"), "t"));
        if i == 5 {
            on_b = b.round(&mut storage, &on_b, &all(), T0 + i).1;
        }
        a.round(&mut storage, &local, &all(), T0 + i);
    }
    let own_files = storage.len();
    assert!(own_files < 6, "older files were deleted: {own_files}");
    // A device that read some of the old files and one that read none agree.
    let (report, on_b) = b.round(&mut storage, &on_b, &all(), T0 + 100);
    assert!(!report.alarming(), "{report:?}");
    let mut c = Device::new(copy_of(&ring), 3);
    let (report, on_c) = c.round(&mut storage, &Vec::new(), &all(), T0 + 101);
    assert!(!report.alarming(), "{report:?}");
    assert_eq!(values(&on_b), values(&local));
    assert_eq!(values(&on_c), values(&local));
}

/// A small deterministic generator for the property test (xorshift64*).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// One random edit of a device's local values.
fn edit(rng: &mut Rng, local: &mut Local) {
    let url = format!("https://{}.example/", rng.below(6));
    match rng.below(4) {
        0 | 1 => {
            local.retain(|(k, _)| k.id != url);
            local.push(bookmark(&url, &format!("t{}", rng.below(100))));
        }
        2 => local.retain(|(k, _)| k.id != url),
        _ => {
            let name = ["compact", "address_bar", "link_tabs"][rng.below(3) as usize];
            local.retain(|(k, _)| k.id != name);
            local.push(setting(name, json!(rng.below(5))));
        }
    }
}

#[test]
fn devices_converge_whatever_the_order_of_edits_rounds_and_file_arrivals() {
    for seed in 1..=40u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let ring = keyring();
        let mut storage = Storage::new();
        let count = 2 + rng.below(3) as usize;
        let mut devices: Vec<Device> = (0..count)
            .map(|i| Device::new(copy_of(&ring), i as u8 + 1))
            .collect();
        let mut locals: Vec<Local> = vec![Vec::new(); count];
        // The round at which each file becomes visible to each device: files arrive
        // late and out of order, as through a folder another program synchronises.
        let mut arrival: BTreeMap<(String, usize), u64> = BTreeMap::new();
        let mut now = T0;
        for step in 0..60u64 {
            now += 1 + rng.below(3_000);
            let d = rng.below(count as u64) as usize;
            if rng.below(3) > 0 {
                edit(&mut rng, &mut locals[d]);
            }
            let before: BTreeSet<String> = storage.keys().cloned().collect();
            let visible = |name: &str| {
                arrival
                    .get(&(name.to_string(), d))
                    .is_none_or(|&at| at <= step)
            };
            let report = devices[d].read(&storage, &visible, now);
            assert!(!report.alarming(), "seed {seed}: {report:?}");
            let ops = devices[d].state.record_local(&locals[d], &all(), now);
            if !ops.is_empty() {
                let payload = payload::encode_changes(devices[d].state.device, &ops).unwrap();
                devices[d].write(&mut storage, FileKind::Change, &payload);
            }
            for name in storage.keys().filter(|n| !before.contains(*n)) {
                // The writer sees its own files at once.
                for other in (0..count).filter(|&o| o != d) {
                    arrival.insert((name.clone(), other), step + rng.below(8));
                }
            }
            locals[d] = local_of(&devices[d].state.projection(&all()));
            devices[d].state.confirm(&locals[d], &all());
        }
        // Everything arrives; two quiet rounds each.
        for _ in 0..2 {
            for device in devices.iter_mut() {
                now += 1;
                let report = device.read(&storage, &|_| true, now);
                assert!(!report.alarming(), "seed {seed}: {report:?}");
                assert!(report.waiting.is_empty(), "seed {seed}: {report:?}");
            }
        }
        let first = devices[0].state.merged.live();
        for device in &devices[1..] {
            assert_eq!(device.state.merged.live(), first, "seed {seed}");
        }
    }
}
