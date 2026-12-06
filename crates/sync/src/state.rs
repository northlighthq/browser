//! What a device remembers between sync rounds, and its encoding.
//!
//! The state holds the merged records, the device's own records (for its snapshots),
//! the values last applied to the browser (`base`, to find local changes by comparing),
//! and per device the counter and hash of the last file applied: that memory is what
//! lets a device notice that the storage went back to older files. The caller seals the
//! encoded state under the sync keyring, so it can be neither read nor changed without
//! the sync key.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use vault::KeyringId;

use crate::file::FileKind;
use crate::hlc::{Clock, Stamp};
use crate::id::{DeviceId, hex, hex_array};
use crate::replica::{Key, Kind, Op, Record, Register, Replica};

/// The values of the records as the browser holds them, in the order changes to them
/// are stamped (oldest first, so that newer local records get later stamps).
pub type Local = Vec<(Key, BTreeMap<String, Value>)>;

/// Another device as this one knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// Its public key, pinned when its first file was seen.
    pub public: [u8; 32],
    /// The counter of its last file applied (0: none yet).
    pub counter: u64,
    /// The hash of that file.
    pub hash: [u8; 32],
    /// The latest stamp of its changes, in milliseconds.
    pub last_ms: u64,
}

/// A file on the storage this device has read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub device: DeviceId,
    pub counter: u64,
    pub kind: FileKind,
}

/// One device's sync state.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub device: DeviceId,
    /// This device's public key.
    pub public: [u8; 32],
    pub group: KeyringId,
    pub clock: Clock,
    /// The counter and hash of this device's last file.
    pub counter: u64,
    pub hash: [u8; 32],
    /// Own change files written since the last snapshot.
    pub since_snapshot: u32,
    /// This device's own changes, merged.
    pub own: Replica,
    /// Every device's changes, merged.
    pub merged: Replica,
    /// The values last applied to the browser, of the kinds in `based`.
    pub base: BTreeMap<Key, BTreeMap<String, Value>>,
    /// The kinds being synced since the last round.
    pub based: BTreeSet<Kind>,
    pub peers: BTreeMap<DeviceId, Peer>,
    /// Files read or written, by name.
    pub seen: BTreeMap<String, Seen>,
    /// Files refused, by name, so they are not read again.
    pub bad: BTreeSet<String>,
}

impl State {
    /// The state of a device that just joined.
    pub fn new(device: DeviceId, public: [u8; 32], group: KeyringId) -> State {
        State {
            device,
            public,
            group,
            clock: Clock::new(device, 0, 0),
            counter: 0,
            hash: [0; 32],
            since_snapshot: 0,
            own: Replica::default(),
            merged: Replica::default(),
            base: BTreeMap::new(),
            based: BTreeSet::new(),
            peers: BTreeMap::new(),
            seen: BTreeMap::new(),
            bad: BTreeSet::new(),
        }
    }
}

/// Why a stored state could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateError(pub String);

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the sync state is not readable: {}", self.0)
    }
}

impl std::error::Error for StateError {}

/// The format version this build writes and reads.
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u32,
    device: String,
    public: String,
    group: String,
    clock: (u64, u32),
    counter: u64,
    hash: String,
    since_snapshot: u32,
    own: Vec<RecordWire>,
    merged: Vec<RecordWire>,
    base: Vec<(String, String, BTreeMap<String, Value>)>,
    based: Vec<String>,
    peers: Vec<PeerWire>,
    seen: Vec<(String, String, u64, u8)>,
    bad: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordWire {
    k: String,
    i: String,
    del: Option<StampWire>,
    f: BTreeMap<String, (StampWire, Value)>,
}

type StampWire = (u64, u32, String);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PeerWire {
    device: String,
    public: String,
    counter: u64,
    hash: String,
    last_ms: u64,
}

fn stamp_out(s: &Stamp) -> StampWire {
    (s.ms, s.counter, s.device.to_string())
}

fn err(what: &str) -> StateError {
    StateError(format!("unreadable {what}"))
}

fn stamp_in(w: &StampWire) -> Result<Stamp, StateError> {
    Ok(Stamp {
        ms: w.0,
        counter: w.1,
        device: DeviceId::from_hex(&w.2).ok_or_else(|| err("stamp"))?,
    })
}

fn replica_out(replica: &Replica) -> Vec<RecordWire> {
    replica
        .records()
        .iter()
        .map(|(key, record)| RecordWire {
            k: key.kind.as_str().into(),
            i: key.id.clone(),
            del: record.deleted.as_ref().map(stamp_out),
            f: record
                .fields
                .iter()
                .map(|(n, r)| (n.clone(), (stamp_out(&r.stamp), r.value.clone())))
                .collect(),
        })
        .collect()
}

fn kind_in(name: &str) -> Result<Kind, StateError> {
    Kind::parse(name).ok_or_else(|| err("kind"))
}

fn replica_in(records: Vec<RecordWire>) -> Result<Replica, StateError> {
    let mut replica = Replica::default();
    for record in records {
        let mut fields = BTreeMap::new();
        for (name, (stamp, value)) in record.f {
            fields.insert(
                name,
                Register {
                    stamp: stamp_in(&stamp)?,
                    value,
                },
            );
        }
        let deleted = record.del.as_ref().map(stamp_in).transpose()?;
        replica.merge_record(
            Key::new(kind_in(&record.k)?, record.i),
            Record { deleted, fields },
        );
    }
    Ok(replica)
}

fn kind_byte(kind: FileKind) -> u8 {
    match kind {
        FileKind::Change => 1,
        FileKind::Snapshot => 2,
    }
}

impl State {
    /// The state as bytes, for the caller to seal.
    ///
    /// # Errors
    /// The JSON encoder failed.
    pub fn encode(&self) -> Result<Vec<u8>, StateError> {
        let wire = Wire {
            version: VERSION,
            device: self.device.to_string(),
            public: hex(&self.public),
            group: self.group.to_string(),
            clock: self.clock.last(),
            counter: self.counter,
            hash: hex(&self.hash),
            since_snapshot: self.since_snapshot,
            own: replica_out(&self.own),
            merged: replica_out(&self.merged),
            base: self
                .base
                .iter()
                .map(|(k, f)| (k.kind.as_str().into(), k.id.clone(), f.clone()))
                .collect(),
            based: self.based.iter().map(|k| k.as_str().into()).collect(),
            peers: self
                .peers
                .iter()
                .map(|(d, p)| PeerWire {
                    device: d.to_string(),
                    public: hex(&p.public),
                    counter: p.counter,
                    hash: hex(&p.hash),
                    last_ms: p.last_ms,
                })
                .collect(),
            seen: self
                .seen
                .iter()
                .map(|(n, s)| {
                    (
                        n.clone(),
                        s.device.to_string(),
                        s.counter,
                        kind_byte(s.kind),
                    )
                })
                .collect(),
            bad: self.bad.iter().cloned().collect(),
        };
        serde_json::to_vec(&wire).map_err(|e| StateError(e.to_string()))
    }

    /// Reads a state [`State::encode`] wrote.
    ///
    /// # Errors
    /// The bytes are not such a state, or of another version.
    pub fn decode(bytes: &[u8]) -> Result<State, StateError> {
        let wire: Wire = serde_json::from_slice(bytes).map_err(|e| StateError(e.to_string()))?;
        if wire.version != VERSION {
            return Err(StateError(format!("unknown version {}", wire.version)));
        }
        let device = DeviceId::from_hex(&wire.device).ok_or_else(|| err("device"))?;
        let mut base = BTreeMap::new();
        for (kind, id, fields) in wire.base {
            base.insert(Key::new(kind_in(&kind)?, id), fields);
        }
        let mut peers = BTreeMap::new();
        for p in wire.peers {
            peers.insert(
                DeviceId::from_hex(&p.device).ok_or_else(|| err("peer"))?,
                Peer {
                    public: hex_array(&p.public).ok_or_else(|| err("peer key"))?,
                    counter: p.counter,
                    hash: hex_array(&p.hash).ok_or_else(|| err("peer hash"))?,
                    last_ms: p.last_ms,
                },
            );
        }
        let mut seen = BTreeMap::new();
        for (name, d, counter, kind) in wire.seen {
            let kind = match kind {
                1 => FileKind::Change,
                2 => FileKind::Snapshot,
                _ => return Err(err("file kind")),
            };
            seen.insert(
                name,
                Seen {
                    device: DeviceId::from_hex(&d).ok_or_else(|| err("file device"))?,
                    counter,
                    kind,
                },
            );
        }
        Ok(State {
            device,
            public: hex_array(&wire.public).ok_or_else(|| err("public key"))?,
            group: KeyringId::from_hex(&wire.group).ok_or_else(|| err("group"))?,
            clock: Clock::new(device, wire.clock.0, wire.clock.1),
            counter: wire.counter,
            hash: hex_array(&wire.hash).ok_or_else(|| err("hash"))?,
            since_snapshot: wire.since_snapshot,
            own: replica_in(wire.own)?,
            merged: replica_in(wire.merged)?,
            base,
            based: wire
                .based
                .iter()
                .map(|k| kind_in(k))
                .collect::<Result<_, _>>()?,
            peers,
            seen,
            bad: wire.bad.into_iter().collect(),
        })
    }

    /// Applies an operation to both the merged and the own records (for operations this
    /// device stamped).
    pub(crate) fn apply_own(&mut self, op: &Op) {
        self.own.apply(op);
        self.merged.apply(op);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::Change;
    use serde_json::json;

    #[test]
    fn a_state_survives_a_round_trip() {
        let device = DeviceId::from_bytes([1; 16]);
        let group = KeyringId::from_hex(&"ab".repeat(16)).unwrap();
        let mut state = State::new(device, [2; 32], group);
        let stamp = state.clock.tick(5);
        state.apply_own(&Op {
            key: Key::new(Kind::Bookmark, "https://a.example/"),
            stamp,
            change: Change::Set {
                field: "title".into(),
                value: json!("A"),
            },
        });
        state.merged.apply(&Op {
            key: Key::new(Kind::Setting, "compact"),
            stamp: Stamp {
                ms: 9,
                counter: 1,
                device: DeviceId::from_bytes([3; 16]),
            },
            change: Change::Delete,
        });
        state.base.insert(
            Key::new(Kind::Bookmark, "https://a.example/"),
            BTreeMap::from([("title".to_string(), json!("A"))]),
        );
        state.based.insert(Kind::Bookmark);
        state.peers.insert(
            DeviceId::from_bytes([3; 16]),
            Peer {
                public: [4; 32],
                counter: 7,
                hash: [5; 32],
                last_ms: 9,
            },
        );
        state.seen.insert(
            "f".repeat(32),
            Seen {
                device,
                counter: 1,
                kind: FileKind::Snapshot,
            },
        );
        state.bad.insert("0".repeat(32));
        state.counter = 1;
        state.hash = [6; 32];
        let decoded = State::decode(&state.encode().unwrap()).unwrap();
        assert_eq!(decoded, state);
    }

    #[test]
    fn unreadable_states_are_refused() {
        assert!(State::decode(b"").is_err());
        assert!(State::decode(b"{}").is_err());
        let device = DeviceId::from_bytes([1; 16]);
        let group = KeyringId::from_hex(&"ab".repeat(16)).unwrap();
        let text = String::from_utf8(State::new(device, [2; 32], group).encode().unwrap()).unwrap();
        let other_version = text.replace("\"version\":1", "\"version\":2");
        assert!(State::decode(other_version.as_bytes()).is_err());
    }
}
