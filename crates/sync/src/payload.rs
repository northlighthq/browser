//! The changes a file carries, as JSON.
//!
//! A change file lists operations; a snapshot lists one device's records with the
//! stamps of their fields. Stamps are written without the device: every operation in
//! a file is the signing device's own, so a device cannot pass its changes off as
//! another's, and the reader fills the device in from the file's header.
//!
//! The text is parsed into types that refuse unknown and duplicate fields, and every
//! length is bounded, since another device's file is input this one did not write.
//! Operations on kinds this build does not know are skipped and counted: a later
//! version may sync more.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hlc::Stamp;
use crate::id::DeviceId;
use crate::replica::{Change, Key, Kind, Op, Record, Register, Replica};

/// Longest record id, in bytes: bookmark addresses are at most 4096 bytes.
pub const MAX_ID_BYTES: usize = 8 * 1024;
/// Longest field name, in bytes.
pub const MAX_FIELD_BYTES: usize = 64;
/// Longest value, in bytes of its JSON text.
pub const MAX_VALUE_BYTES: usize = 256 * 1024;
/// Most operations or records in one file.
pub const MAX_ITEMS: usize = 100_000;

/// Why a payload was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadError(pub String);

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the changes in the file are not readable: {}", self.0)
    }
}

impl std::error::Error for PayloadError {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangesWire {
    ops: Vec<OpWire>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpWire {
    k: String,
    i: String,
    t: (u64, u32),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    set: Option<(String, Value)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    del: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotWire {
    records: Vec<RecordWire>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordWire {
    k: String,
    i: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    del: Option<(u64, u32)>,
    #[serde(default)]
    f: BTreeMap<String, ((u64, u32), Value)>,
}

/// Operations decoded from a change file.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded<T> {
    pub items: T,
    /// Operations or records of kinds this build does not know, skipped.
    pub skipped: usize,
}

fn stamp((ms, counter): (u64, u32), device: DeviceId) -> Stamp {
    Stamp {
        ms,
        counter,
        device,
    }
}

fn check_key(kind: &str, id: &str) -> Result<Option<Key>, PayloadError> {
    if id.len() > MAX_ID_BYTES {
        return Err(PayloadError(format!(
            "a record id is {} bytes long, more than {MAX_ID_BYTES}",
            id.len()
        )));
    }
    Ok(Kind::parse(kind).map(|kind| Key::new(kind, id)))
}

fn check_field(field: &str, value: &Value) -> Result<(), PayloadError> {
    if field.is_empty() || field.len() > MAX_FIELD_BYTES {
        return Err(PayloadError(format!(
            "a field name is {} bytes long, it must have 1 to {MAX_FIELD_BYTES}",
            field.len()
        )));
    }
    let len = value.to_string().len();
    if len > MAX_VALUE_BYTES {
        return Err(PayloadError(format!(
            "a value is {len} bytes long, more than {MAX_VALUE_BYTES}"
        )));
    }
    Ok(())
}

fn count(len: usize) -> Result<(), PayloadError> {
    if len > MAX_ITEMS {
        return Err(PayloadError(format!(
            "the file holds {len} items, more than {MAX_ITEMS}"
        )));
    }
    Ok(())
}

/// Encodes `ops`, all of which the writing device stamped.
///
/// # Errors
/// An operation breaks a limit the reader enforces, or was stamped by another device.
pub fn encode_changes(device: DeviceId, ops: &[Op]) -> Result<Vec<u8>, PayloadError> {
    count(ops.len())?;
    let mut wire = Vec::with_capacity(ops.len());
    for op in ops {
        if op.stamp.device != device {
            return Err(PayloadError(
                "an operation carries another device's stamp".into(),
            ));
        }
        check_key(op.key.kind.as_str(), &op.key.id)?;
        let (set, del) = match &op.change {
            Change::Set { field, value } => {
                check_field(field, value)?;
                (Some((field.clone(), value.clone())), false)
            }
            Change::Delete => (None, true),
        };
        wire.push(OpWire {
            k: op.key.kind.as_str().to_string(),
            i: op.key.id.clone(),
            t: (op.stamp.ms, op.stamp.counter),
            set,
            del,
        });
    }
    serde_json::to_vec(&ChangesWire { ops: wire }).map_err(|e| PayloadError(e.to_string()))
}

/// Decodes the operations of a change file signed by `device`.
///
/// # Errors
/// The text is not the expected JSON, an operation both sets and deletes or does
/// neither, or a limit is broken.
pub fn decode_changes(device: DeviceId, bytes: &[u8]) -> Result<Decoded<Vec<Op>>, PayloadError> {
    let wire: ChangesWire =
        serde_json::from_slice(bytes).map_err(|e| PayloadError(e.to_string()))?;
    count(wire.ops.len())?;
    let mut items = Vec::with_capacity(wire.ops.len());
    let mut skipped = 0;
    for op in wire.ops {
        let change = match (op.set, op.del) {
            (Some((field, value)), false) => {
                check_field(&field, &value)?;
                Change::Set { field, value }
            }
            (None, true) => Change::Delete,
            _ => {
                return Err(PayloadError(
                    "an operation must either set a field or delete the record".into(),
                ));
            }
        };
        match check_key(&op.k, &op.i)? {
            Some(key) => items.push(Op {
                key,
                stamp: stamp(op.t, device),
                change,
            }),
            None => skipped += 1,
        }
    }
    Ok(Decoded { items, skipped })
}

/// Encodes a snapshot of `replica`, which holds only `device`'s own changes.
///
/// # Errors
/// A record breaks a limit the reader enforces, or holds another device's stamp.
pub fn encode_snapshot(device: DeviceId, replica: &Replica) -> Result<Vec<u8>, PayloadError> {
    count(replica.len())?;
    let foreign = || PayloadError("a snapshot record carries another device's stamp".into());
    let mut records = Vec::with_capacity(replica.len());
    for (key, record) in replica.records() {
        check_key(key.kind.as_str(), &key.id)?;
        let del = match record.deleted {
            Some(s) if s.device != device => return Err(foreign()),
            Some(s) => Some((s.ms, s.counter)),
            None => None,
        };
        let mut f = BTreeMap::new();
        for (name, register) in &record.fields {
            if register.stamp.device != device {
                return Err(foreign());
            }
            check_field(name, &register.value)?;
            f.insert(
                name.clone(),
                (
                    (register.stamp.ms, register.stamp.counter),
                    register.value.clone(),
                ),
            );
        }
        records.push(RecordWire {
            k: key.kind.as_str().to_string(),
            i: key.id.clone(),
            del,
            f,
        });
    }
    serde_json::to_vec(&SnapshotWire { records }).map_err(|e| PayloadError(e.to_string()))
}

/// Decodes a snapshot signed by `device`.
///
/// # Errors
/// The text is not the expected JSON, or a limit is broken.
pub fn decode_snapshot(device: DeviceId, bytes: &[u8]) -> Result<Decoded<Replica>, PayloadError> {
    let wire: SnapshotWire =
        serde_json::from_slice(bytes).map_err(|e| PayloadError(e.to_string()))?;
    count(wire.records.len())?;
    let mut replica = Replica::default();
    let mut skipped = 0;
    for record in wire.records {
        let mut fields = BTreeMap::new();
        for (name, (at, value)) in record.f {
            check_field(&name, &value)?;
            fields.insert(
                name,
                Register {
                    stamp: stamp(at, device),
                    value,
                },
            );
        }
        match check_key(&record.k, &record.i)? {
            Some(key) => replica.merge_record(
                key,
                Record {
                    deleted: record.del.map(|at| stamp(at, device)),
                    fields,
                },
            ),
            None => skipped += 1,
        }
    }
    Ok(Decoded {
        items: replica,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn device(n: u8) -> DeviceId {
        DeviceId::from_bytes([n; 16])
    }

    fn op(id: &str, ms: u64, change: Change) -> Op {
        Op {
            key: Key::new(Kind::Bookmark, id),
            stamp: stamp((ms, 0), device(1)),
            change,
        }
    }

    #[test]
    fn changes_survive_a_round_trip() {
        let ops = vec![
            op(
                "https://a.example/",
                5,
                Change::Set {
                    field: "title".into(),
                    value: json!("A"),
                },
            ),
            op("https://b.example/", 6, Change::Delete),
        ];
        let bytes = encode_changes(device(1), &ops).unwrap();
        let decoded = decode_changes(device(1), &bytes).unwrap();
        assert_eq!(decoded.items, ops);
        assert_eq!(decoded.skipped, 0);
    }

    #[test]
    fn the_reader_stamps_operations_with_the_signing_device() {
        let bytes = br#"{"ops":[{"k":"setting","i":"compact","t":[1,2],"set":["v",true]}]}"#;
        let decoded = decode_changes(device(9), bytes).unwrap();
        assert_eq!(decoded.items[0].stamp.device, device(9));
        assert_eq!(
            (decoded.items[0].stamp.ms, decoded.items[0].stamp.counter),
            (1, 2)
        );
    }

    #[test]
    fn a_device_cannot_encode_another_devices_operations() {
        let mut foreign = op("x", 1, Change::Delete);
        foreign.stamp.device = device(2);
        assert!(encode_changes(device(1), &[foreign]).is_err());
    }

    #[test]
    fn unknown_kinds_are_skipped_and_counted() {
        let bytes = br#"{"ops":[{"k":"history","i":"x","t":[1,0],"del":true},{"k":"bookmark","i":"y","t":[1,1],"del":true}]}"#;
        let decoded = decode_changes(device(1), bytes).unwrap();
        assert_eq!(decoded.items.len(), 1);
        assert_eq!(decoded.skipped, 1);
    }

    #[test]
    fn hostile_operations_are_refused() {
        let cases: &[&[u8]] = &[
            b"",
            b"{}",
            b"[]",
            br#"{"ops":[{"k":"bookmark","i":"x","t":[1,0]}]}"#,
            br#"{"ops":[{"k":"bookmark","i":"x","t":[1,0],"set":["f",1],"del":true}]}"#,
            br#"{"ops":[{"k":"bookmark","i":"x","t":[1,0],"set":["",1]}]}"#,
            br#"{"ops":[{"k":"bookmark","i":"x","t":[-1,0],"del":true}]}"#,
            br#"{"ops":[{"k":"bookmark","i":"x","t":[1,4294967296],"del":true}]}"#,
            br#"{"ops":[{"k":"bookmark","i":"x","t":[1,0],"del":true,"extra":1}]}"#,
            br#"{"ops":[{"k":"bookmark","i":"x","i":"y","t":[1,0],"del":true}]}"#,
            br#"{"ops":[],"more":[]}"#,
            br#"{"ops":[{"k":"bookmark","i":"x","t":[1,0],"del":true}"#,
        ];
        for case in cases {
            assert!(
                decode_changes(device(1), case).is_err(),
                "{}",
                String::from_utf8_lossy(case)
            );
        }
    }

    #[test]
    fn oversized_ids_fields_and_values_are_refused() {
        let long_id = format!(
            r#"{{"ops":[{{"k":"bookmark","i":"{}","t":[1,0],"del":true}}]}}"#,
            "a".repeat(MAX_ID_BYTES + 1)
        );
        assert!(decode_changes(device(1), long_id.as_bytes()).is_err());
        let long_field = format!(
            r#"{{"ops":[{{"k":"bookmark","i":"x","t":[1,0],"set":["{}",1]}}]}}"#,
            "f".repeat(MAX_FIELD_BYTES + 1)
        );
        assert!(decode_changes(device(1), long_field.as_bytes()).is_err());
        let long_value = format!(
            r#"{{"ops":[{{"k":"bookmark","i":"x","t":[1,0],"set":["f","{}"]}}]}}"#,
            "v".repeat(MAX_VALUE_BYTES)
        );
        assert!(decode_changes(device(1), long_value.as_bytes()).is_err());
    }

    #[test]
    fn snapshots_survive_a_round_trip_without_hidden_fields() {
        let mut replica = Replica::default();
        replica.apply(&op(
            "x",
            1,
            Change::Set {
                field: "title".into(),
                value: json!("t"),
            },
        ));
        replica.apply(&op("x", 2, Change::Delete));
        replica.apply(&op(
            "y",
            3,
            Change::Set {
                field: "title".into(),
                value: json!(null),
            },
        ));
        let compacted = replica.compacted();
        let bytes = encode_snapshot(device(1), &compacted).unwrap();
        let decoded = decode_snapshot(device(1), &bytes).unwrap();
        assert_eq!(decoded.items, compacted);
    }

    #[test]
    fn hostile_snapshots_are_refused() {
        let cases: &[&[u8]] = &[
            b"{}",
            br#"{"records":[{"k":"bookmark"}]}"#,
            br#"{"records":[{"k":"bookmark","i":"x","f":{"t":[1,"v"]}}]}"#,
            br#"{"records":[{"k":"bookmark","i":"x","f":{"":[[1,0],"v"]}}]}"#,
            br#"{"records":[{"k":"bookmark","i":"x","del":[1]}]}"#,
            br#"{"records":[],"ops":[]}"#,
        ];
        for case in cases {
            assert!(
                decode_snapshot(device(1), case).is_err(),
                "{}",
                String::from_utf8_lossy(case)
            );
        }
    }
}
