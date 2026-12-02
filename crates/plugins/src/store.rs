//! A plugin's key-value store (`docs/plugins/storage-and-network.md`, section 1): the
//! `storage_*` requests, their quota, and the file format of a kept store.
//!
//! The store lives in the browser, on the `plugin-io` thread, for as long as the browser
//! runs, whatever the plugin's mode: a host that restarts or an instance that unloads
//! finds its values again. The mode only decides whether and how it is kept on disk
//! (`session`: never; `local`: a plain file; `sealed`: a blob sealed under the plugins
//! keyring), which the caller does with what [`Store::encode`] returns. A sealed store is
//! [`Availability::Locked`] until the caller opens it, and every request then gets 423.
//!
//! Sizes count the key's bytes and the value's serialized bytes, so a quota means the
//! same on disk and in memory.

use ipc::json::Json;
use ipc::limits::{MAX_STORAGE_LIST, MAX_STORAGE_VALUE_BYTES};
use ipc::names::StorageKey;
use ipc::request::{Error, ErrorCode, Response};
use ipc::text::{List, Text};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Keys one store may hold (storage-and-network, section 1.3).
pub const MAX_KEYS: u32 = 10_000;
/// The format version of a kept store.
const FORMAT: u32 = 1;

/// Whether the store's contents are at hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Open,
    /// Sealed and not opened yet: the plugins keyring is locked.
    Locked,
}

/// A plugin's store.
#[derive(Debug, Clone)]
pub struct Store {
    entries: BTreeMap<String, Json>,
    bytes: u64,
    quota_bytes: u64,
    availability: Availability,
    /// Changed since the caller last took [`Store::encode`].
    dirty: bool,
}

fn error(code: ErrorCode, detail: &str) -> Error {
    Error {
        code,
        detail: Text::truncated(detail),
    }
}

fn entry_size(key: &str, value: &Json) -> u64 {
    (key.len() + value.serialized_len()) as u64
}

/// The file format: entries as pairs, so that a key given twice is visible rather than
/// silently decided by a JSON parser.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    version: u32,
    entries: Vec<(StorageKey, Json)>,
}

impl Store {
    /// An empty, open store with a quota of `quota_mib` MiB.
    pub fn new(quota_mib: u32) -> Self {
        Self {
            entries: BTreeMap::new(),
            bytes: 0,
            quota_bytes: u64::from(quota_mib) * 1024 * 1024,
            availability: Availability::Open,
            dirty: false,
        }
    }

    /// An empty store that stays locked until [`Store::open`].
    pub fn locked(quota_mib: u32) -> Self {
        Self {
            availability: Availability::Locked,
            ..Self::new(quota_mib)
        }
    }

    pub fn availability(&self) -> Availability {
        self.availability
    }

    /// Opens a locked store with the kept contents (`None`: nothing was kept yet).
    pub fn open(&mut self, kept: Option<&[u8]>) -> Result<(), String> {
        let decoded = match kept {
            Some(bytes) => Self::decode(bytes, self.quota_bytes)?,
            None => Self::new(0),
        };
        self.entries = decoded.entries;
        self.bytes = decoded.bytes;
        self.availability = Availability::Open;
        self.dirty = false;
        Ok(())
    }

    /// Reads a kept store, refusing anything this crate would not have written: another
    /// format version, unknown fields, a key of the wrong form or given twice, a value
    /// over 64 KiB, or more than the quota or [`MAX_KEYS`] (never silently cut).
    pub fn decode(bytes: &[u8], quota_bytes: u64) -> Result<Store, String> {
        let kept: Kept = serde_json::from_slice(bytes).map_err(|e| format!("not a store: {e}"))?;
        if kept.version != FORMAT {
            return Err(format!("store format {} is not {FORMAT}", kept.version));
        }
        if kept.entries.len() > MAX_KEYS as usize {
            return Err(format!("more than {MAX_KEYS} keys"));
        }
        let mut store = Store::new(0);
        store.quota_bytes = quota_bytes;
        for (key, value) in kept.entries {
            if value.serialized_len() > MAX_STORAGE_VALUE_BYTES {
                return Err("a value over 64 KiB".to_string());
            }
            store.bytes += entry_size(key.as_str(), &value);
            if store
                .entries
                .insert(key.as_str().to_string(), value)
                .is_some()
            {
                return Err("a key given twice".to_string());
            }
        }
        if store.bytes > quota_bytes {
            return Err(format!(
                "{} bytes, over the quota of {quota_bytes}",
                store.bytes
            ));
        }
        Ok(store)
    }

    /// The contents in the kept format, and marks them as taken. `None` while locked:
    /// a locked store has nothing to keep and must not overwrite what is kept.
    pub fn encode(&mut self) -> Option<Vec<u8>> {
        if self.availability == Availability::Locked {
            return None;
        }
        let entries = self
            .entries
            .iter()
            .filter_map(|(k, v)| Some((StorageKey::new(k).ok()?, v.clone())))
            .collect();
        let bytes = serde_json::to_vec(&Kept {
            version: FORMAT,
            entries,
        })
        .ok()?;
        self.dirty = false;
        Some(bytes)
    }

    /// Whether the contents changed since the last [`Store::encode`].
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Empties the store ("Clear data"); a locked store stays locked.
    pub fn clear(&mut self) {
        if self.availability == Availability::Open && !self.entries.is_empty() {
            self.entries.clear();
            self.bytes = 0;
            self.dirty = true;
        }
    }

    fn open_or_locked(&self) -> Result<(), Error> {
        match self.availability {
            Availability::Open => Ok(()),
            Availability::Locked => Err(error(
                ErrorCode::Locked,
                "the store is sealed and the plugins keyring is locked",
            )),
        }
    }

    /// `storage_get`: the value, or 404.
    pub fn get(&self, key: &StorageKey) -> Result<Response, Error> {
        self.open_or_locked()?;
        match self.entries.get(key.as_str()) {
            Some(value) => Ok(Response::Value {
                value: value.clone(),
            }),
            None => Err(error(
                ErrorCode::NotFound,
                "no value is stored under the key",
            )),
        }
    }

    /// `storage_set`: 507 when the store would exceed its quota or key count; the
    /// store is then unchanged.
    pub fn set(&mut self, key: &StorageKey, value: Json) -> Result<Response, Error> {
        self.open_or_locked()?;
        let added = entry_size(key.as_str(), &value);
        let (removed, new_key) = match self.entries.get(key.as_str()) {
            Some(old) => (entry_size(key.as_str(), old), false),
            None => (0, true),
        };
        if new_key && self.entries.len() >= MAX_KEYS as usize {
            return Err(error(
                ErrorCode::Quota,
                "the store holds 10000 keys already",
            ));
        }
        let after = self.bytes - removed + added;
        if after > self.quota_bytes {
            return Err(error(
                ErrorCode::Quota,
                "the store's quota would be exceeded",
            ));
        }
        self.entries.insert(key.as_str().to_string(), value);
        self.bytes = after;
        self.dirty = true;
        Ok(Response::Done {})
    }

    /// `storage_delete`: done whether or not the key held a value.
    pub fn delete(&mut self, key: &StorageKey) -> Result<Response, Error> {
        self.open_or_locked()?;
        if let Some(old) = self.entries.remove(key.as_str()) {
            self.bytes -= entry_size(key.as_str(), &old);
            self.dirty = true;
        }
        Ok(Response::Done {})
    }

    /// `storage_list`: keys in byte order that start with `prefix`, after `after`, at
    /// most `limit` (which `validate` held to 1 to 1,000).
    pub fn list(
        &self,
        prefix: Option<&StorageKey>,
        after: Option<&StorageKey>,
        limit: u32,
    ) -> Result<Response, Error> {
        self.open_or_locked()?;
        let limit = limit.clamp(1, MAX_STORAGE_LIST) as usize;
        let prefix = prefix.map_or("", |p| p.as_str());
        let start = match after {
            Some(after) => std::ops::Bound::Excluded(after.as_str().to_string()),
            None => std::ops::Bound::Included(prefix.to_string()),
        };
        let mut matching = self
            .entries
            .range((start, std::ops::Bound::Unbounded))
            .map(|(k, _)| k)
            .skip_while(|k| k.as_str() < prefix)
            .take_while(|k| k.starts_with(prefix));
        let mut keys = Vec::new();
        for key in matching.by_ref().take(limit) {
            if let Ok(key) = StorageKey::new(key) {
                keys.push(key);
            }
        }
        let more = matching.next().is_some();
        Ok(Response::Keys {
            keys: List::new(keys).map_err(|_| error(ErrorCode::Invalid, "too many keys"))?,
            more,
        })
    }

    /// `storage_usage`.
    pub fn usage(&self) -> Result<Response, Error> {
        self.open_or_locked()?;
        Ok(Response::Usage {
            bytes: self.bytes,
            keys: self.entries.len() as u32,
            quota_bytes: self.quota_bytes,
            max_keys: MAX_KEYS,
        })
    }

    /// Bytes used, for the plugin's page.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(s: &str) -> StorageKey {
        StorageKey::new(s).unwrap()
    }

    fn value(v: serde_json::Value) -> Json {
        Json::new(v).unwrap()
    }

    fn keys(response: Response) -> (Vec<String>, bool) {
        match response {
            Response::Keys { keys, more } => {
                (keys.iter().map(|k| k.as_str().to_string()).collect(), more)
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn values_come_back_as_stored_and_missing_keys_are_404() {
        let mut store = Store::new(1);
        assert_eq!(store.get(&key("a")).unwrap_err().code, ErrorCode::NotFound);
        store.set(&key("a"), value(json!({"n": 1}))).unwrap();
        store.set(&key("null"), value(json!(null))).unwrap();
        assert_eq!(
            store.get(&key("a")).unwrap(),
            Response::Value {
                value: value(json!({"n": 1}))
            }
        );
        // A stored null is a value, not an absence.
        assert_eq!(
            store.get(&key("null")).unwrap(),
            Response::Value {
                value: value(json!(null))
            }
        );
        store.delete(&key("a")).unwrap();
        assert_eq!(store.get(&key("a")).unwrap_err().code, ErrorCode::NotFound);
        // Deleting what is not there is done all the same.
        assert_eq!(store.delete(&key("a")).unwrap(), Response::Done {});
    }

    #[test]
    fn the_quota_counts_keys_and_serialized_values_and_refuses_with_507() {
        let mut store = Store::new(1);
        let quota = 1024 * 1024;
        let big = |n: usize| value(json!("x".repeat(n)));
        // "k1" (2 bytes) + a string of n characters serialized with its quotes.
        let first = quota / 2;
        store.set(&key("k1"), big(first - 4)).unwrap();
        assert_eq!(store.bytes(), first as u64);
        let rest = quota - first;
        let refused = store.set(&key("k2"), big(rest - 4 + 1)).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Quota);
        assert_eq!(store.bytes(), first as u64, "unchanged after a refusal");
        store.set(&key("k2"), big(rest - 4)).unwrap();
        assert_eq!(store.bytes(), quota as u64);
        // Replacing a value counts the difference, not both.
        store.set(&key("k2"), big(10)).unwrap();
        assert_eq!(store.bytes(), (first + 2 + 12) as u64);
        match store.usage().unwrap() {
            Response::Usage {
                bytes,
                keys,
                quota_bytes,
                max_keys,
            } => {
                assert_eq!((bytes, keys), ((first + 14) as u64, 2));
                assert_eq!((quota_bytes, max_keys), (quota as u64, MAX_KEYS));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn at_most_ten_thousand_keys() {
        let mut store = Store::new(16);
        for i in 0..MAX_KEYS {
            store.set(&key(&format!("k{i}")), value(json!(1))).unwrap();
        }
        let refused = store.set(&key("one-more"), value(json!(1))).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Quota);
        // Replacing an existing key is not a new key.
        store.set(&key("k0"), value(json!(2))).unwrap();
    }

    #[test]
    fn lists_keys_by_prefix_in_order_with_paging() {
        let mut store = Store::new(1);
        for k in ["notes/b", "notes/a", "notes/c", "note", "other", "notes0"] {
            store.set(&key(k), value(json!(0))).unwrap();
        }
        assert_eq!(
            keys(store.list(Some(&key("notes/")), None, 2).unwrap()),
            (vec!["notes/a".into(), "notes/b".into()], true)
        );
        assert_eq!(
            keys(
                store
                    .list(Some(&key("notes/")), Some(&key("notes/b")), 2)
                    .unwrap()
            ),
            (vec!["notes/c".into()], false)
        );
        assert_eq!(
            keys(store.list(None, None, 1000).unwrap()).0,
            ["note", "notes/a", "notes/b", "notes/c", "notes0", "other"]
        );
        // `after` before the prefix still lists only the prefix's keys.
        assert_eq!(
            keys(
                store
                    .list(Some(&key("notes/")), Some(&key("a")), 10)
                    .unwrap()
            )
            .0,
            ["notes/a", "notes/b", "notes/c"]
        );
        assert_eq!(
            keys(store.list(Some(&key("zzz")), None, 10).unwrap()),
            (vec![], false)
        );
    }

    #[test]
    fn a_locked_store_answers_423_to_everything_until_opened() {
        let mut store = Store::locked(1);
        let locked =
            |r: Result<Response, Error>| assert_eq!(r.unwrap_err().code, ErrorCode::Locked);
        locked(store.get(&key("a")));
        locked(store.set(&key("a"), value(json!(1))));
        locked(store.delete(&key("a")));
        locked(store.list(None, None, 10));
        locked(store.usage());
        assert_eq!(
            store.encode(),
            None,
            "a locked store never overwrites the kept one"
        );
        let mut kept = Store::new(1);
        kept.set(&key("a"), value(json!([1, 2]))).unwrap();
        let bytes = kept.encode().unwrap();
        store.open(Some(&bytes)).unwrap();
        assert_eq!(
            store.get(&key("a")).unwrap(),
            Response::Value {
                value: value(json!([1, 2]))
            }
        );
    }

    #[test]
    fn a_kept_store_reads_back_and_tracks_changes() {
        let mut store = Store::new(1);
        assert!(!store.dirty());
        store.set(&key("b"), value(json!({"x": [true]}))).unwrap();
        store.set(&key("a"), value(json!(1.5))).unwrap();
        assert!(store.dirty());
        let bytes = store.encode().unwrap();
        assert!(!store.dirty());
        let back = Store::decode(&bytes, 1024 * 1024).unwrap();
        assert_eq!(back.entries, store.entries);
        assert_eq!(back.bytes, store.bytes);
    }

    #[test]
    fn hostile_kept_stores_are_refused() {
        let quota = 1024 * 1024;
        let cases = [
            r#"{"version":2,"entries":[]}"#,
            r#"{"version":1,"entries":[],"extra":1}"#,
            r#"{"version":1}"#,
            r#"{"version":1,"entries":[["a b",1]]}"#,
            r#"{"version":1,"entries":[["",1]]}"#,
            r#"{"version":1,"entries":[["a",1],["a",2]]}"#,
            r#"{"version":1,"entries":[["a",{"x":1,"x":2}]]}"#,
            r#"{"version":1,"entries":[["a",9007199254740993]]}"#,
            r#"{"version":1,"entries":[["a",1,2]]}"#,
            r#"{"version":1,"entries":{"a":1}}"#,
            "not json",
            "",
        ];
        for case in cases {
            assert!(Store::decode(case.as_bytes(), quota).is_err(), "{case}");
        }
        let over = format!(
            r#"{{"version":1,"entries":[["a","{}"]]}}"#,
            "x".repeat(MAX_STORAGE_VALUE_BYTES)
        );
        assert!(Store::decode(over.as_bytes(), quota).is_err());
        let fits = format!(r#"{{"version":1,"entries":[["a","{}"]]}}"#, "x".repeat(97));
        assert!(
            Store::decode(fits.as_bytes(), 99).is_err(),
            "over a quota of 99"
        );
        assert!(Store::decode(fits.as_bytes(), 100).is_ok());
    }
}
