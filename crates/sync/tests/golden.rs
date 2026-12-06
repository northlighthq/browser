//! Golden test: files written by an independent implementation of the format
//! (`fixtures/make_golden.py`: libsodium's Ed25519 and XChaCha20-Poly1305) must open,
//! verify and read exactly, and the crate must write the same plaintexts.

use package::key::SigningKey;
use serde_json::json;
use sync::file::{self, EPOCH, FileKind, Header};
use sync::payload;
use sync::{Change, DeviceId, Key, Kind};
use vault::{Keyring, KeyringId, Password, Zeroizing};

/// The vault's own golden keyring and its passphrase (`crates/vault/tests/golden.rs`).
const KEYRING: &[u8] = include_bytes!("../../vault/tests/fixtures/password-v1.keyring");
const PASSPHRASE: &str = "correct horse battery staple été";

const CHANGE: &[u8] = include_bytes!("fixtures/change-v1.nls");
const CHANGE_PLAIN: &[u8] = include_bytes!("fixtures/change-v1.plain");
const SNAPSHOT: &[u8] = include_bytes!("fixtures/snapshot-v1.nls");
const SNAPSHOT_PLAIN: &[u8] = include_bytes!("fixtures/snapshot-v1.plain");

fn pattern<const N: usize>(start: u8) -> [u8; N] {
    std::array::from_fn(|i| start.wrapping_add(i as u8))
}

fn device() -> DeviceId {
    DeviceId::from_bytes(pattern(0x30))
}

fn key() -> SigningKey {
    SigningKey::from_seed(&pattern(0x50))
}

#[test]
fn the_independently_written_files_open_verify_and_chain() {
    let keyring = Keyring::parse(KEYRING)
        .unwrap()
        .unlock(&mut Password::new(Zeroizing::new(PASSPHRASE.into())))
        .unwrap();
    let group = KeyringId::from_hex("000102030405060708090a0b0c0d0e0f").unwrap();

    let change = file::open(&keyring, CHANGE).unwrap();
    assert_eq!(
        change.header,
        Header {
            kind: FileKind::Change,
            epoch: EPOCH,
            group,
            device: device(),
            public: *key().public_key().as_bytes(),
            counter: 1,
            prev: [0; 32],
        }
    );
    let snapshot = file::open(&keyring, SNAPSHOT).unwrap();
    assert_eq!(snapshot.header.kind, FileKind::Snapshot);
    assert_eq!(snapshot.header.counter, 2);
    assert_eq!(snapshot.header.prev, change.hash);

    let ops = payload::decode_changes(device(), &change.payload).unwrap();
    assert_eq!(
        ops.skipped, 1,
        "the history operation is of an unknown kind"
    );
    let read: Vec<(Key, u64, u32, Change)> = ops
        .items
        .into_iter()
        .map(|op| {
            assert_eq!(op.stamp.device, device());
            (op.key, op.stamp.ms, op.stamp.counter, op.change)
        })
        .collect();
    assert_eq!(
        read,
        vec![
            (
                Key::new(Kind::Bookmark, "https://example.org/"),
                1_800_000_000_000,
                0,
                Change::Set {
                    field: "title".into(),
                    value: json!("Example é"),
                },
            ),
            (
                Key::new(Kind::Setting, "compact"),
                1_800_000_000_000,
                1,
                Change::Set {
                    field: "v".into(),
                    value: json!(true),
                },
            ),
            (
                Key::new(Kind::Bookmark, "https://old.example/"),
                1_800_000_000_001,
                0,
                Change::Delete,
            ),
        ]
    );

    let records = payload::decode_snapshot(device(), &snapshot.payload)
        .unwrap()
        .items;
    let live = records.live();
    assert_eq!(live.len(), 1);
    let fields = &live[&Key::new(Kind::Bookmark, "https://example.org/")];
    assert_eq!(fields["title"].value, json!("Example é"));
    let old = records
        .get(&Key::new(Kind::Bookmark, "https://old.example/"))
        .unwrap();
    assert_eq!(old.deleted.map(|s| s.ms), Some(1_800_000_000_001));
}

#[test]
fn the_crate_writes_the_same_plaintexts() {
    let group = KeyringId::from_hex("000102030405060708090a0b0c0d0e0f").unwrap();
    let opened = file::decode(CHANGE_PLAIN).unwrap();
    let written = file::encode(&opened.header, &opened.payload, &key()).unwrap();
    assert_eq!(written.as_slice(), CHANGE_PLAIN);
    assert_eq!(opened.header.group, group);
    let opened = file::decode(SNAPSHOT_PLAIN).unwrap();
    let written = file::encode(&opened.header, &opened.payload, &key()).unwrap();
    assert_eq!(written.as_slice(), SNAPSHOT_PLAIN);
}

/// A hand-written change and snapshot of a device's open tabs: the kind is `tabs`, the
/// id the device's own, and the value whatever the browser put in field `v`.
#[test]
fn hand_written_tabs_records_are_read_as_tabs() {
    // device() is the bytes 0x30, 0x31, …, 0x3f.
    let id = "303132333435363738393a3b3c3d3e3f";
    assert_eq!(device().to_string(), id);
    let value = r#"{"w":["Home"],"t":[{"u":"https://example.org/","t":"Example","w":0}]}"#;
    let change = format!(
        r#"{{"ops":[{{"k":"tabs","i":"{id}","t":[1800000000000,3],"set":["v",{value}]}}]}}"#
    );
    let ops = payload::decode_changes(device(), change.as_bytes()).unwrap();
    assert_eq!(ops.skipped, 0);
    assert_eq!(ops.items.len(), 1);
    assert_eq!(ops.items[0].key, Key::new(Kind::Tabs, id));
    assert_eq!(
        ops.items[0].change,
        Change::Set {
            field: "v".into(),
            value: json!({"w": ["Home"], "t": [{"u": "https://example.org/", "t": "Example", "w": 0}]}),
        }
    );

    let snapshot = format!(
        r#"{{"records":[{{"k":"tabs","i":"{id}","f":{{"v":[[1800000000000,3],{value}]}}}}]}}"#
    );
    let records = payload::decode_snapshot(device(), snapshot.as_bytes())
        .unwrap()
        .items;
    let live = records.live();
    assert_eq!(
        live[&Key::new(Kind::Tabs, id)]["v"].value,
        json!({"w": ["Home"], "t": [{"u": "https://example.org/", "t": "Example", "w": 0}]})
    );
}
