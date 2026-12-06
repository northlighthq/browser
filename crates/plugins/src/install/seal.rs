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

use super::records::{Record, canonical, digest, hex};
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
    /// made; empty when the file is the one sealed.
    pub fn changed(&self, file: &[u8], records: &[&Record]) -> Result<Vec<String>, String> {
        if sha256(file) == self.records {
            return Ok(Vec::new());
        }
        let mut changed = Vec::new();
        for record in records {
            if self.plugins.get(&record.id) != Some(&sha256(&canonical(record)?)) {
                changed.push(record.id.clone());
            }
        }
        Ok(changed)
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consent::testing::key;
    use crate::install::records::Source;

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
        assert!(back.changed(file, &[&a, &b]).unwrap().is_empty());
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
        let changed = seal.changed(b"new", &[&a, &changed_b, &added]).unwrap();
        assert_eq!(changed, ["org.example.b", "org.example.c"]);
        // A removed plugin is nothing to disable.
        assert!(seal.changed(b"new", &[&a]).unwrap().is_empty());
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
}
