//! What is synced, as records of fields, and how changes from several devices merge.
//!
//! A record (a bookmark, one setting, one shortcut) is named by its kind and an id and
//! holds fields; each field is a last-writer-wins register: the value with the latest
//! [`Stamp`] is kept. Deleting a record keeps a tombstone, the stamp of the deletion,
//! which hides every field written before it; a field written after it brings the
//! record back. Merging is therefore the field-by-field maximum, which is commutative,
//! associative and idempotent: devices that saw the same changes hold the same records
//! whatever order the changes arrived in, and seeing a change twice changes nothing.
//!
//! Tombstones are kept for ever: a device that has been away for any length of time
//! must still learn that a record was deleted.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::hlc::Stamp;

/// What a record is. Each kind is a separate choice of what to sync, except
/// [`Kind::Device`], which every device writes about itself. Kinds whose records belong
/// to one device ([`Kind::per_device`]) are written only by that device, under its own
/// id, and never merged into another device's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A bookmark, by address.
    Bookmark,
    /// One preference of the settings allowed to sync, by name.
    Setting,
    /// The chosen theme and its overrides, by setting name.
    Theme,
    /// The user's shortcuts of one action, by action name.
    Shortcut,
    /// The user's binding of one sidebar gesture, by gesture name.
    Gesture,
    /// A device's name and when it joined, by device id; only that device writes it.
    Device,
    /// A device's open tabs and workspaces of its default session, by device id; only
    /// that device writes it, and the others show it apart from their own tabs.
    Tabs,
}

impl Kind {
    /// Every kind, in a fixed order.
    pub const ALL: [Kind; 7] = [
        Kind::Bookmark,
        Kind::Setting,
        Kind::Theme,
        Kind::Shortcut,
        Kind::Gesture,
        Kind::Device,
        Kind::Tabs,
    ];

    /// The kind's name in files.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Bookmark => "bookmark",
            Kind::Setting => "setting",
            Kind::Theme => "theme",
            Kind::Shortcut => "shortcut",
            Kind::Gesture => "gesture",
            Kind::Device => "device",
            Kind::Tabs => "tabs",
        }
    }

    /// Whether a record of this kind belongs to one device: named by that device's id,
    /// written by it alone, about itself. Another device's file that writes one about
    /// someone else is skipped; this device's own is always its own current value, never
    /// taken from the synced data, and is deleted when the kind is turned off here.
    pub fn per_device(self) -> bool {
        matches!(self, Kind::Device | Kind::Tabs)
    }

    /// The kind named `name`; `None` for a name this build does not know (a later
    /// version may sync more kinds, which this one leaves alone).
    pub fn parse(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.as_str() == name)
    }
}

/// A record's name: its kind and its id within the kind.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub kind: Kind,
    pub id: String,
}

impl Key {
    pub fn new(kind: Kind, id: impl Into<String>) -> Key {
        Key {
            kind,
            id: id.into(),
        }
    }
}

/// A field's value and the stamp of the change that wrote it.
#[derive(Debug, Clone, PartialEq)]
pub struct Register {
    pub stamp: Stamp,
    pub value: Value,
}

impl Register {
    /// Whether `self` wins over `other`: the later stamp, and for the same stamp (which
    /// only a misbehaving device can produce) the greater value in its JSON text, so
    /// every device still picks the same one.
    fn wins_over(&self, other: &Register) -> bool {
        match self.stamp.cmp(&other.stamp) {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => *self.value.to_string() > *other.value.to_string(),
        }
    }
}

/// One record: its fields and, if it was ever deleted, the latest deletion.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Record {
    pub deleted: Option<Stamp>,
    pub fields: BTreeMap<String, Register>,
}

impl Record {
    /// The fields written after the latest deletion.
    pub fn live_fields(&self) -> impl Iterator<Item = (&String, &Register)> {
        self.fields
            .iter()
            .filter(|(_, register)| self.deleted.is_none_or(|d| register.stamp > d))
    }

    /// Whether any field was written after the latest deletion.
    pub fn is_live(&self) -> bool {
        self.live_fields().next().is_some()
    }

    fn set(&mut self, field: &str, register: Register) {
        match self.fields.get_mut(field) {
            Some(current) => {
                if register.wins_over(current) {
                    *current = register;
                }
            }
            None => {
                self.fields.insert(field.to_string(), register);
            }
        }
    }

    fn delete(&mut self, stamp: Stamp) {
        if self.deleted.is_none_or(|d| stamp > d) {
            self.deleted = Some(stamp);
        }
    }
}

/// What a change does to a record.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Writes one field.
    Set { field: String, value: Value },
    /// Deletes the record.
    Delete,
}

/// One change to one record.
#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    pub key: Key,
    pub stamp: Stamp,
    pub change: Change,
}

/// A set of records: everything merged so far, or what one device wrote.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Replica {
    records: BTreeMap<Key, Record>,
}

impl Replica {
    /// Merges one change.
    pub fn apply(&mut self, op: &Op) {
        let record = self.records.entry(op.key.clone()).or_default();
        match &op.change {
            Change::Set { field, value } => record.set(
                field,
                Register {
                    stamp: op.stamp,
                    value: value.clone(),
                },
            ),
            Change::Delete => record.delete(op.stamp),
        }
    }

    /// Merges another replica's records into this one.
    pub fn join(&mut self, other: &Replica) {
        for (key, theirs) in &other.records {
            let ours = self.records.entry(key.clone()).or_default();
            if let Some(stamp) = theirs.deleted {
                ours.delete(stamp);
            }
            for (field, register) in &theirs.fields {
                ours.set(field, register.clone());
            }
        }
    }

    /// Inserts a record as read from a snapshot, merging with what is there.
    pub fn merge_record(&mut self, key: Key, record: Record) {
        let mut one = Replica::default();
        one.records.insert(key, record);
        self.join(&one);
    }

    /// Every record, live or deleted.
    pub fn records(&self) -> &BTreeMap<Key, Record> {
        &self.records
    }

    /// The record named `key`.
    pub fn get(&self, key: &Key) -> Option<&Record> {
        self.records.get(key)
    }

    /// The live records' live fields.
    pub fn live(&self) -> BTreeMap<Key, BTreeMap<String, Register>> {
        self.records
            .iter()
            .filter(|(_, record)| record.is_live())
            .map(|(key, record)| {
                let fields = record
                    .live_fields()
                    .map(|(name, register)| (name.clone(), register.clone()))
                    .collect();
                (key.clone(), fields)
            })
            .collect()
    }

    /// The same records without the fields a deletion hides: what a snapshot keeps.
    /// Merging the result gives the same live records as merging `self`.
    pub fn compacted(&self) -> Replica {
        let records = self
            .records
            .iter()
            .map(|(key, record)| {
                let fields = record
                    .live_fields()
                    .map(|(name, register)| (name.clone(), register.clone()))
                    .collect();
                (
                    key.clone(),
                    Record {
                        deleted: record.deleted,
                        fields,
                    },
                )
            })
            .collect();
        Replica { records }
    }

    /// Number of records, live or deleted.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether there are no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::DeviceId;
    use serde_json::json;

    fn stamp(ms: u64, device: u8) -> Stamp {
        Stamp {
            ms,
            counter: 0,
            device: DeviceId::from_bytes([device; 16]),
        }
    }

    fn set(id: &str, field: &str, value: Value, at: Stamp) -> Op {
        Op {
            key: Key::new(Kind::Bookmark, id),
            stamp: at,
            change: Change::Set {
                field: field.into(),
                value,
            },
        }
    }

    fn delete(id: &str, at: Stamp) -> Op {
        Op {
            key: Key::new(Kind::Bookmark, id),
            stamp: at,
            change: Change::Delete,
        }
    }

    fn title(replica: &Replica, id: &str) -> Option<Value> {
        replica
            .live()
            .get(&Key::new(Kind::Bookmark, id))
            .and_then(|fields| fields.get("title"))
            .map(|r| r.value.clone())
    }

    #[test]
    fn the_later_write_wins_whatever_the_order() {
        let a = set("x", "title", json!("old"), stamp(1, 1));
        let b = set("x", "title", json!("new"), stamp(2, 2));
        let mut one = Replica::default();
        one.apply(&a);
        one.apply(&b);
        let mut two = Replica::default();
        two.apply(&b);
        two.apply(&a);
        assert_eq!(one, two);
        assert_eq!(title(&one, "x"), Some(json!("new")));
    }

    #[test]
    fn fields_merge_independently() {
        let mut replica = Replica::default();
        replica.apply(&set("x", "title", json!("t"), stamp(5, 1)));
        replica.apply(&set("x", "favicon", json!("f"), stamp(3, 2)));
        let live = replica.live();
        let fields = &live[&Key::new(Kind::Bookmark, "x")];
        assert_eq!(fields.len(), 2);
    }

    #[test]
    fn a_deletion_hides_earlier_writes_and_a_later_write_revives() {
        let mut replica = Replica::default();
        replica.apply(&set("x", "title", json!("t"), stamp(1, 1)));
        replica.apply(&delete("x", stamp(2, 2)));
        assert!(replica.live().is_empty());
        // The tombstone stays.
        assert!(replica.get(&Key::new(Kind::Bookmark, "x")).is_some());
        replica.apply(&set("x", "title", json!("again"), stamp(3, 1)));
        assert_eq!(title(&replica, "x"), Some(json!("again")));
    }

    #[test]
    fn a_write_older_than_the_deletion_arriving_late_stays_hidden() {
        let mut replica = Replica::default();
        replica.apply(&delete("x", stamp(5, 2)));
        replica.apply(&set("x", "title", json!("t"), stamp(4, 1)));
        assert!(replica.live().is_empty());
    }

    #[test]
    fn equal_stamps_pick_the_same_value_on_every_device() {
        let a = set("x", "title", json!("a"), stamp(1, 1));
        let b = set("x", "title", json!("b"), stamp(1, 1));
        let mut one = Replica::default();
        one.apply(&a);
        one.apply(&b);
        let mut two = Replica::default();
        two.apply(&b);
        two.apply(&a);
        assert_eq!(one, two);
        assert_eq!(title(&one, "x"), Some(json!("b")));
    }

    #[test]
    fn applying_a_change_twice_changes_nothing() {
        let op = set("x", "title", json!("t"), stamp(1, 1));
        let mut once = Replica::default();
        once.apply(&op);
        let mut twice = once.clone();
        twice.apply(&op);
        assert_eq!(once, twice);
    }

    #[test]
    fn a_compacted_replica_merges_to_the_same_live_records() {
        let mut replica = Replica::default();
        replica.apply(&set("x", "title", json!("t"), stamp(1, 1)));
        replica.apply(&set("x", "favicon", json!("f"), stamp(4, 1)));
        replica.apply(&delete("x", stamp(2, 1)));
        replica.apply(&set("y", "title", json!("y"), stamp(1, 1)));
        let compacted = replica.compacted();
        assert_eq!(
            compacted
                .get(&Key::new(Kind::Bookmark, "x"))
                .unwrap()
                .fields
                .len(),
            1
        );
        let mut other = Replica::default();
        other.apply(&set("x", "title", json!("other"), stamp(3, 2)));
        let mut a = other.clone();
        a.join(&replica);
        let mut b = other;
        b.join(&compacted);
        assert_eq!(a.live(), b.live());
    }

    #[test]
    fn kinds_have_one_name_each() {
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(Kind::parse("history"), None);
        assert_eq!(Kind::parse("Bookmark"), None);
    }

    #[test]
    fn only_device_and_tabs_records_belong_to_one_device() {
        let per_device: Vec<Kind> = Kind::ALL.into_iter().filter(|k| k.per_device()).collect();
        assert_eq!(per_device, vec![Kind::Device, Kind::Tabs]);
        assert_eq!(Kind::Tabs.as_str(), "tabs");
    }
}
