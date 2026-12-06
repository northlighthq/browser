//! What the browser seals under a vault keyring about installed plugins
//! (`docs/plugins/packages.md`, section 9; `permissions.md`, section 4.4): the
//! plugin-set seal and each plugin's sensitive grants. Only the plaintext formats and
//! the comparisons are here; sealing and opening are the vault's, in the browser.
//!
//! The plugin-set seal (`<profile>/plugins/seal`, context [`SET_CONTEXT`]), format 1:
//!
//! ```json
//! { "format": 1, "records": "<SHA-256 of installed.json, hex>",
//!   "plugins": { "org.example.weather": "<SHA-256 of its canonical record, hex>" } }
//! ```
//!
//! The whole file's digest says whether anything changed; the per-plugin digests say
//! which plugins were added or changed since the browser last sealed, which are the
//! ones disabled when the file changed outside the browser.
//!
//! The browser changes records while the keyring is locked only to take something
//! away: a revoked grant, a container no longer allowed or deleted, a plugin turned
//! off. It cannot seal those changes, so it keeps the file as it was last sealed beside
//! it (`sealed_records.json`), unsealed: the seal's digest of the whole file proves that
//! copy, and a plugin whose record only [`narrows`] its record there is not taken for
//! changed. Anyone who can write the files can narrow a record too, which takes nothing
//! from the user that deleting the plugin would not; widening one still needs the
//! keyring.
//!
//! Sensitive grants (`<profile>/plugins/<id>/grants.sealed`, context
//! [`grants_context`], which names the plugin and its key), format 1:
//!
//! ```json
//! { "format": 1, "id": "org.example.agent", "key": "<pinned key, hex>",
//!   "grants": ["automation"] }
//! ```
//!
//! A grant sealed for another plugin or key does not open under this context; one whose
//! plaintext names another plugin or key is refused as well.

use super::records::{Record, canonical, digest, hex, parse};
use crate::capabilities::{Capability, Grade};
use package::key::PublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// The sealing context of the plugin-set seal.
pub const SET_CONTEXT: &[u8] = b"plugin set v1";
/// The format of both plaintexts.
pub const FORMAT: u32 = 1;
/// The largest plaintext opened, in bytes.
pub const MAX_PLAIN: usize = 64 * 1024;

/// The plugin-set seal's plaintext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seal {
    pub records: [u8; 32],
    pub plugins: BTreeMap<String, [u8; 32]>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SealFile {
    format: u32,
    records: String,
    plugins: BTreeMap<String, String>,
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl Seal {
    /// The seal of `file`, the bytes of `installed.json` as written, holding `records`.
    pub fn of(file: &[u8], records: &[&Record]) -> Result<Seal, String> {
        let mut plugins = BTreeMap::new();
        for record in records {
            plugins.insert(record.id.clone(), sha256(&canonical(record)?));
        }
        Ok(Seal {
            records: sha256(file),
            plugins,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&SealFile {
            format: FORMAT,
            records: hex(&self.records),
            plugins: self
                .plugins
                .iter()
                .map(|(id, d)| (id.clone(), hex(d)))
                .collect(),
        })
        .map_err(|e| format!("cannot serialize the plugin seal: {e}"))
    }

    pub fn decode(plain: &[u8]) -> Result<Seal, String> {
        if plain.len() > MAX_PLAIN {
            return Err("the plugin seal is too large".to_string());
        }
        let file: SealFile = serde_json::from_slice(plain)
            .map_err(|e| format!("the plugin seal is invalid: {e}"))?;
        if file.format != FORMAT {
            return Err(format!("the plugin seal has format {}", file.format));
        }
        let mut plugins = BTreeMap::new();
        for (id, d) in file.plugins {
            plugins.insert(id, digest(&d)?);
        }
        Ok(Seal {
            records: digest(&file.records)?,
            plugins,
        })
    }

    /// The plugins of `records` (read from `file`) added or changed since this seal was
    /// made; empty when the file is the one sealed. `sealed_file` is the copy of the
    /// file as last sealed, when one was kept: used only when this seal's digest proves
    /// it, a record that only [`narrows`] its record there is not changed.
    pub fn changed(
        &self,
        file: &[u8],
        records: &[&Record],
        sealed_file: Option<&[u8]>,
    ) -> Result<Vec<String>, String> {
        if sha256(file) == self.records {
            return Ok(Vec::new());
        }
        let sealed: BTreeMap<String, Record> = sealed_file
            .filter(|copy| sha256(copy) == self.records)
            .and_then(|copy| parse(copy).ok())
            .map(|read| {
                read.installed
                    .into_iter()
                    .map(|i| (i.record.id.clone(), i.record))
                    .collect()
            })
            .unwrap_or_default();
        let mut changed = Vec::new();
        for record in records {
            if self.plugins.get(&record.id) == Some(&sha256(&canonical(record)?)) {
                continue;
            }
            if sealed
                .get(&record.id)
                .is_some_and(|before| narrows(record, before))
            {
                continue;
            }
            changed.push(record.id.clone());
        }
        Ok(changed)
    }
}

/// Whether `now` gives its plugin nothing that `before` did not: the same plugin,
/// version, key, package, source, times and rollback version; no grant, container or
/// event switch more; not turned on, and automatic updates not turned on. An event
/// switch may only be turned off or added turned off: a kind without one follows the
/// bus' default, which may be on.
pub fn narrows(now: &Record, before: &Record) -> bool {
    let same = now.id == before.id
        && now.version == before.version
        && now.key == before.key
        && now.package_sha256 == before.package_sha256
        && now.source == before.source
        && now.installed == before.installed
        && now.updated == before.updated
        && now.previous == before.previous;
    let switches = before
        .event_switches
        .keys()
        .all(|kind| now.event_switches.contains_key(kind))
        && now
            .event_switches
            .iter()
            .all(|(kind, on)| !on || before.event_switches.get(kind) == Some(&true));
    same && (!now.enabled || before.enabled)
        && (!now.auto_update || before.auto_update)
        && now.grants.is_subset(&before.grants)
        && now.containers.is_subset(&before.containers)
        && switches
}

/// The sealing context of `id`'s sensitive grants, bound to its pinned `key`.
pub fn grants_context(id: &str, key: &PublicKey) -> Vec<u8> {
    format!("plugin grant v1|{id}|{}", key.fingerprint().full()).into_bytes()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantsFile {
    format: u32,
    id: String,
    key: String,
    grants: BTreeSet<String>,
}

/// The plaintext of `id`'s sensitive grants.
pub fn encode_grants(
    id: &str,
    key: &PublicKey,
    grants: &BTreeSet<Capability>,
) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&GrantsFile {
        format: FORMAT,
        id: id.to_string(),
        key: key.to_hex(),
        grants: grants
            .iter()
            .filter(|c| c.grade() == Grade::Sensitive)
            .map(|c| c.name().to_string())
            .collect(),
    })
    .map_err(|e| format!("cannot serialize sensitive grants: {e}"))
}

/// The sensitive grants in `plain`, opened for `id` and `key`. Refused when the
/// plaintext is about another plugin or key; names that are not sensitive capabilities
/// of the catalog are dropped.
pub fn decode_grants(
    plain: &[u8],
    id: &str,
    key: &PublicKey,
) -> Result<BTreeSet<Capability>, String> {
    if plain.len() > MAX_PLAIN {
        return Err("the sealed grants are too large".to_string());
    }
    let file: GrantsFile =
        serde_json::from_slice(plain).map_err(|e| format!("the sealed grants are invalid: {e}"))?;
    if file.format != FORMAT {
        return Err(format!("the sealed grants have format {}", file.format));
    }
    if file.id != id || file.key != key.to_hex() {
        return Err("the sealed grants are for another plugin or publisher key".to_string());
    }
    Ok(file
        .grants
        .iter()
        .filter_map(|name| Capability::from_name(name))
        .filter(|c| c.grade() == Grade::Sensitive)
        .collect())
}

/// The tombstone of sensitive grants revoked while the keyring was locked
/// (`<profile>/plugins/<id>/grants.revoked`), unsealed, format 1:
///
/// ```json
/// { "format": 1, "id": "org.example.agent", "revoked": ["automation"] }
/// ```
///
/// It can only take grants away, so it needs no seal: whoever writes it can do no more
/// than revoke.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokedFile {
    format: u32,
    id: String,
    revoked: BTreeSet<String>,
}

/// The tombstone of `id`'s sensitive grants `revoked`.
pub fn encode_revoked(id: &str, revoked: &BTreeSet<Capability>) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&RevokedFile {
        format: FORMAT,
        id: id.to_string(),
        revoked: revoked
            .iter()
            .filter(|c| c.grade() == Grade::Sensitive)
            .map(|c| c.name().to_string())
            .collect(),
    })
    .map_err(|e| format!("cannot serialize revoked grants: {e}"))
}

/// The sensitive grants `id`'s tombstone `bytes` revokes. One that does not parse, has
/// another format or names another plugin revokes every sensitive capability: what it
/// was meant to revoke is unknown, and revoking more can only take access away. Returns
/// why it was not read, to report, with that set.
pub fn decode_revoked(bytes: &[u8], id: &str) -> (BTreeSet<Capability>, Option<String>) {
    let every = || {
        Capability::ALL
            .iter()
            .copied()
            .filter(|c| c.grade() == Grade::Sensitive)
            .collect()
    };
    if bytes.len() > MAX_PLAIN {
        return (every(), Some("it is too large".to_string()));
    }
    let file: RevokedFile = match serde_json::from_slice(bytes) {
        Ok(file) => file,
        Err(e) => return (every(), Some(format!("it is invalid: {e}"))),
    };
    if file.format != FORMAT {
        return (every(), Some(format!("it has format {}", file.format)));
    }
    if file.id != id {
        return (every(), Some("it is about another plugin".to_string()));
    }
    let revoked = file
        .revoked
        .iter()
        .filter_map(|name| Capability::from_name(name))
        .filter(|c| c.grade() == Grade::Sensitive)
        .collect();
    (revoked, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consent::testing::key;
    use crate::install::records::{Previous, Source, serialize};

    fn record(id: &str, version: &str) -> Record {
        Record {
            id: id.to_string(),
            version: version.to_string(),
            key: key(1).public_key().to_hex(),
            package_sha256: "a".repeat(64),
            source: Source::FILE,
            installed: 1,
            updated: 1,
            enabled: true,
            auto_update: false,
            grants: BTreeSet::new(),
            event_switches: BTreeMap::new(),
            previous: None,
            containers: Default::default(),
        }
    }

    #[test]
    fn an_unchanged_file_changes_nothing() {
        let (a, b) = (
            record("org.example.a", "1.0.0"),
            record("org.example.b", "1.0.0"),
        );
        let file = b"installed";
        let seal = Seal::of(file, &[&a, &b]).unwrap();
        let back = Seal::decode(&seal.encode().unwrap()).unwrap();
        assert_eq!(back, seal);
        assert!(back.changed(file, &[&a, &b], None).unwrap().is_empty());
    }

    #[test]
    fn plugins_added_or_changed_outside_the_browser_are_named() {
        let (a, b) = (
            record("org.example.a", "1.0.0"),
            record("org.example.b", "1.0.0"),
        );
        let seal = Seal::of(b"old", &[&a, &b]).unwrap();
        let mut changed_b = b.clone();
        changed_b.grants.insert("tabs.urls".to_string());
        let added = record("org.example.c", "1.0.0");
        let changed = seal
            .changed(b"new", &[&a, &changed_b, &added], None)
            .unwrap();
        assert_eq!(changed, ["org.example.b", "org.example.c"]);
        // A removed plugin is nothing to disable.
        assert!(seal.changed(b"new", &[&a], None).unwrap().is_empty());
    }

    #[test]
    fn a_seal_of_another_format_or_shape_is_refused() {
        for bad in [
            &br#"{"format":2,"records":"00","plugins":{}}"#[..],
            br#"{"format":1,"records":"00","plugins":{}}"#,
            br#"{"format":1,"plugins":{}}"#,
            b"[]",
        ] {
            assert!(Seal::decode(bad).is_err());
        }
    }

    #[test]
    fn grants_are_bound_to_the_plugin_and_its_key() {
        let k = key(1).public_key();
        let grants = BTreeSet::from([Capability::Automation, Capability::TabsRead]);
        let plain = encode_grants("org.example.a", &k, &grants).unwrap();
        assert_eq!(
            decode_grants(&plain, "org.example.a", &k).unwrap(),
            BTreeSet::from([Capability::Automation])
        );
        assert!(decode_grants(&plain, "org.example.b", &k).is_err());
        assert!(decode_grants(&plain, "org.example.a", &key(2).public_key()).is_err());
        assert_ne!(
            grants_context("org.example.a", &k),
            grants_context("org.example.b", &k)
        );
        assert_ne!(
            grants_context("org.example.a", &k),
            grants_context("org.example.a", &key(2).public_key())
        );
    }

    /// A record with something of everything that can be narrowed.
    fn granted(id: &str) -> Record {
        let mut r = record(id, "1.0.0");
        r.grants = ["tabs.read", "containers.protected", "net:api.example.org"]
            .map(String::from)
            .into();
        r.containers = [3, 7].into();
        r.auto_update = true;
        r.event_switches = [("tab.created".to_string(), true)].into();
        r
    }

    #[test]
    fn a_record_narrowed_while_locked_is_not_changed_when_the_sealed_copy_proves_it() {
        let (a, b) = (granted("org.example.a"), granted("org.example.b"));
        let sealed_file = serialize(&[&a, &b]).unwrap();
        let seal = Seal::of(&sealed_file, &[&a, &b]).unwrap();
        // What the browser writes while the keyring is locked: a grant revoked, a
        // container turned off, the plugin and an event kind turned off, automatic
        // updates off.
        let mut narrowed = a.clone();
        narrowed.grants.remove("tabs.read");
        narrowed.containers.remove(&3);
        narrowed.enabled = false;
        narrowed.auto_update = false;
        narrowed.event_switches.insert("tab.created".into(), false);
        narrowed.event_switches.insert("tab.closed".into(), false);
        let file = serialize(&[&narrowed, &b]).unwrap();
        // Without the copy, the narrowed plugin counts as changed outside the browser.
        assert_eq!(
            seal.changed(&file, &[&narrowed, &b], None).unwrap(),
            ["org.example.a"]
        );
        // With the copy the seal proves, it does not.
        assert!(
            seal.changed(&file, &[&narrowed, &b], Some(&sealed_file))
                .unwrap()
                .is_empty()
        );
        // Every container forgotten with the grant, as revoking it does.
        let mut revoked = a.clone();
        revoked.grants.remove("containers.protected");
        revoked.containers.clear();
        let file = serialize(&[&revoked, &b]).unwrap();
        assert!(
            seal.changed(&file, &[&revoked, &b], Some(&sealed_file))
                .unwrap()
                .is_empty()
        );
        // A plugin uninstalled while locked is nothing to disable either.
        let file = serialize(&[&b]).unwrap();
        assert!(
            seal.changed(&file, &[&b], Some(&sealed_file))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_widened_record_or_an_unproven_copy_still_counts_as_changed() {
        let (a, b) = (granted("org.example.a"), granted("org.example.b"));
        let sealed_file = serialize(&[&a, &b]).unwrap();
        let seal = Seal::of(&sealed_file, &[&a, &b]).unwrap();
        let mut widened = a.clone();
        widened.grants.insert("tabs.urls".into());
        let added = record("org.example.c", "1.0.0");
        let file = serialize(&[&widened, &b, &added]).unwrap();
        assert_eq!(
            seal.changed(&file, &[&widened, &b, &added], Some(&sealed_file))
                .unwrap(),
            ["org.example.a", "org.example.c"]
        );
        // A copy the seal does not prove proves nothing, even one that holds the
        // widened record.
        let forged = serialize(&[&widened, &b]).unwrap();
        let mut narrowed = widened.clone();
        narrowed.enabled = false;
        let file = serialize(&[&narrowed, &b]).unwrap();
        assert_eq!(
            seal.changed(&file, &[&narrowed, &b], Some(&forged))
                .unwrap(),
            ["org.example.a"]
        );
        // Nor does a copy that does not parse, even when the seal is of those bytes.
        let unparsable = b"not json".to_vec();
        let other_seal = Seal::of(&unparsable, &[&a, &b]).unwrap();
        let mut off = a.clone();
        off.enabled = false;
        let file = serialize(&[&off, &b]).unwrap();
        assert_eq!(
            other_seal
                .changed(&file, &[&off, &b], Some(&unparsable))
                .unwrap(),
            ["org.example.a"]
        );
    }

    #[test]
    fn only_a_record_that_gives_nothing_more_narrows() {
        let before = granted("org.example.a");
        assert!(narrows(&before, &before));
        let narrowing: [fn(&mut Record); 7] = [
            |r| r.enabled = false,
            |r| r.auto_update = false,
            |r| r.grants.clear(),
            |r| r.containers = [7].into(),
            |r| {
                r.event_switches.insert("tab.created".into(), false);
            },
            |r| {
                r.event_switches.insert("tab.closed".into(), false);
            },
            |r| {
                r.grants.remove("net:api.example.org");
                r.containers.clear();
                r.enabled = false;
            },
        ];
        for (i, change) in narrowing.iter().enumerate() {
            let mut now = before.clone();
            change(&mut now);
            assert!(narrows(&now, &before), "narrowing change {i}");
        }
        let mut off = before.clone();
        off.enabled = false;
        off.auto_update = false;
        off.event_switches.insert("tab.created".into(), false);
        let widening: [fn(&mut Record); 15] = [
            |r| r.enabled = true,
            |r| r.auto_update = true,
            |r| {
                r.grants.insert("tabs.urls".into());
            },
            |r| {
                r.grants.insert("net:other.example.org".into());
            },
            |r| {
                r.containers.insert(4);
            },
            |r| {
                r.event_switches.insert("tab.created".into(), true);
            },
            |r| {
                r.event_switches.insert("tab.closed".into(), true);
            },
            // A kind without a switch follows the bus' default, which may be on.
            |r| {
                r.event_switches.remove("tab.created");
            },
            |r| r.id = "org.example.b".into(),
            |r| r.version = "1.0.1".into(),
            |r| r.key = key(2).public_key().to_hex(),
            |r| r.package_sha256 = "b".repeat(64),
            |r| r.updated = 2,
            |r| r.installed = 2,
            |r| {
                r.previous = Some(Previous {
                    version: "0.9.0".into(),
                    package_sha256: "c".repeat(64),
                })
            },
        ];
        for (i, change) in widening.iter().enumerate() {
            let mut now = off.clone();
            change(&mut now);
            assert!(!narrows(&now, &off), "widening change {i}");
        }
    }

    #[test]
    fn revoked_grants_round_trip_and_a_bad_tombstone_revokes_every_sensitive_grant() {
        let revoked = BTreeSet::from([Capability::Automation, Capability::TabsRead]);
        let bytes = encode_revoked("org.example.a", &revoked).unwrap();
        assert_eq!(
            decode_revoked(&bytes, "org.example.a"),
            (BTreeSet::from([Capability::Automation]), None)
        );
        let every: BTreeSet<Capability> = Capability::ALL
            .into_iter()
            .filter(|c| c.grade() == Grade::Sensitive)
            .collect();
        assert!(!every.is_empty());
        for bad in [
            &b"not json"[..],
            br#"{"format":2,"id":"org.example.a","revoked":[]}"#,
            br#"{"format":1,"id":"org.example.a","revoked":[],"granted":["automation"]}"#,
            br#"{"format":1,"revoked":[]}"#,
        ] {
            let (set, why) = decode_revoked(bad, "org.example.a");
            assert_eq!(set, every, "{}", String::from_utf8_lossy(bad));
            assert!(why.is_some());
        }
        let (set, why) = decode_revoked(&bytes, "org.example.b");
        assert_eq!(set, every);
        assert_eq!(why.as_deref(), Some("it is about another plugin"));
        let too_large = vec![b' '; MAX_PLAIN + 1];
        assert_eq!(decode_revoked(&too_large, "org.example.a").0, every);
        // Unknown names and capabilities that are not sensitive revoke nothing more.
        let (set, why) = decode_revoked(
            br#"{"format":1,"id":"org.example.a","revoked":["automation","tabs.read","no.such"]}"#,
            "org.example.a",
        );
        assert_eq!((set, why), (BTreeSet::from([Capability::Automation]), None));
    }
}
