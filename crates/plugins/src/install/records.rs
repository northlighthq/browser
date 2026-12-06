//! Install records (`<profile>/plugins/installed.json`, `docs/plugins/packages.md`,
//! section 6.1): which plugins the user installed, the publisher key pinned for each,
//! the digest of the package kept for it, the user's non-sensitive grants and the
//! protected containers the user allowed for it (`containers.protected`, ADR 0065).
//!
//! The file is in the profile, which any program of the user can write, so it is read
//! as hostile input: the outer shape strictly (format version, a bounded list), then
//! each record on its own, strictly too. A record that does not validate disables that
//! plugin, with the reason, and leaves the others. Nothing here is trusted for more
//! than the file can prove: the package must still verify against the pinned key and
//! digest when it is loaded, sensitive grants are never taken from this file
//! (permissions, section 4.4), and the plugin-set seal (`seal`) detects changes made
//! outside the browser once a keyring is unlocked.
//!
//! Format 1:
//!
//! ```json
//! { "format": 1,
//!   "plugins": [{
//!     "id": "org.example.weather", "version": "1.2.0",
//!     "key": "<64 lowercase hex: the pinned Ed25519 key>",
//!     "package_sha256": "<64 lowercase hex: SHA-256 of <id>/<version>.package>",
//!     "source": { "file": true },
//!     "installed": 1764691200000, "updated": 1764691200000,
//!     "enabled": true, "auto_update": false,
//!     "grants": ["tabs.read", "net:api.example.org"],
//!     "event_switches": { "tab.created": false },
//!     "previous": { "version": "1.1.0", "package_sha256": "<64 hex>" },
//!     "containers": [3] }] }
//! ```
//!
//! `containers` is written only when it lists a container, so a record without one has
//! the bytes it had before the field existed and the plugin-set seal still matches it.

use crate::capabilities::{Capability, Grade};
use crate::events::EventKind;
use crate::scope::ContainerId;
use package::key::PublicKey;
use package::manifest::check_id;
use package::version::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The format this browser writes and reads.
pub const FORMAT: u32 = 1;
/// The largest `installed.json` read, in bytes.
pub const MAX_FILE: usize = 1024 * 1024;
/// Most plugins installed.
pub const MAX_PLUGINS: usize = 256;
/// Most grants and event switches per record: more than a manifest can list.
const MAX_GRANTS: usize = 128;
const MAX_SWITCHES: usize = 128;
/// Most allowed containers per record: more than the browser keeps containers.
const MAX_CONTAINERS: usize = 128;
/// Longest grant name, in bytes (`net:` and a host of at most 253 bytes).
const MAX_GRANT: usize = 260;

/// Where an installed plugin came from. Only package files the user chose exist so
/// far (`{"file": true}`); links and marketplaces add their own fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Installed from a package file ("Install from file"); always `true`.
    pub file: bool,
}

impl Source {
    pub const FILE: Source = Source { file: true };
}

/// The version kept for "Roll back".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Previous {
    pub version: String,
    pub package_sha256: String,
}

/// One installed plugin, as written in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub version: String,
    /// The pinned publisher key, lowercase hex.
    pub key: String,
    /// SHA-256 of the package file kept for this version, lowercase hex.
    pub package_sha256: String,
    pub source: Source,
    /// Milliseconds since the Unix epoch.
    pub installed: i64,
    pub updated: i64,
    /// The user's switch; a plugin that fails verification is disabled whatever this
    /// says, without changing it.
    pub enabled: bool,
    pub auto_update: bool,
    /// Non-sensitive grants, as the manifest names them.
    pub grants: BTreeSet<String>,
    /// The user's event switches, by kind; kinds without one follow the bus' default.
    pub event_switches: BTreeMap<String, bool>,
    pub previous: Option<Previous>,
    /// The protected containers the user allowed for it, by id; they open only while
    /// it holds `containers.protected`. Left out of the file when empty (see the
    /// module docs).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub containers: BTreeSet<ContainerId>,
}

/// Why a record was refused, with the plugin id when the record has a readable one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordError {
    pub id: Option<String>,
    pub why: String,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.id {
            Some(id) => write!(f, "the install record of {id} is invalid: {}", self.why),
            None => write!(f, "an install record is invalid: {}", self.why),
        }
    }
}

/// A record that validated, with what it holds already parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub record: Record,
    pub version: Version,
    pub key: PublicKey,
    pub package_sha256: [u8; 32],
    /// Grants of the catalog (sensitive ones excluded) and `net:` hosts.
    pub grants: BTreeSet<Capability>,
    pub net_hosts: BTreeSet<String>,
    pub switches: BTreeMap<EventKind, bool>,
    /// The protected containers allowed for it: the record's, or none when it does not
    /// hold `containers.protected`.
    pub containers: BTreeSet<ContainerId>,
    /// Problems that did not refuse the record but were dropped from it (a sensitive
    /// grant written in plain text, an unknown event kind), to report.
    pub dropped: Vec<String>,
}

/// The file as read: the records that validated and the problems with the others.
#[derive(Debug, Default)]
pub struct Records {
    pub installed: Vec<Installed>,
    pub refused: Vec<RecordError>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: u32,
    plugins: Vec<Value>,
}

#[derive(Serialize)]
struct FileOut<'a> {
    format: u32,
    plugins: &'a [&'a Record],
}

/// Parses `installed.json`. Fails as a whole only when the outer shape is wrong (not
/// JSON, another format, too many plugins); a bad record is refused on its own.
pub fn parse(bytes: &[u8]) -> Result<Records, String> {
    if bytes.len() > MAX_FILE {
        return Err(format!("is larger than {} KiB", MAX_FILE / 1024));
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("is not valid: {e}"))?;
    // serde reads a struct from an array of its values too; only objects are accepted.
    if !value.is_object() {
        return Err("is not valid: not a JSON object".to_string());
    }
    let file: File = serde_json::from_value(value).map_err(|e| format!("is not valid: {e}"))?;
    if file.format != FORMAT {
        return Err(format!(
            "has format {}, and this browser reads format {FORMAT}",
            file.format
        ));
    }
    if file.plugins.len() > MAX_PLUGINS {
        return Err(format!("lists more than {MAX_PLUGINS} plugins"));
    }
    let mut records = Records::default();
    let mut ids = BTreeSet::new();
    for value in file.plugins {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| check_id(id).is_ok())
            .map(str::to_string);
        let refuse = |why: String| RecordError {
            id: id.clone(),
            why,
        };
        if !only_listed_arrays(&value, false) {
            records
                .refused
                .push(refuse("an object is written as an array".to_string()));
            continue;
        }
        let record: Record = match serde_json::from_value(value) {
            Ok(record) => record,
            Err(e) => {
                records.refused.push(refuse(e.to_string()));
                continue;
            }
        };
        if !ids.insert(record.id.clone()) {
            records
                .refused
                .push(refuse("the plugin is listed twice".to_string()));
            continue;
        }
        match validate(record) {
            Ok(installed) => records.installed.push(installed),
            Err(why) => records.refused.push(refuse(why)),
        }
    }
    Ok(records)
}

/// Whether `value` holds arrays only as the value of `grants` or `containers`
/// (`list`), so that no object is read from an array of its values.
fn only_listed_arrays(value: &Value, list: bool) -> bool {
    match value {
        Value::Array(items) => list && items.iter().all(|v| !v.is_array() && !v.is_object()),
        Value::Object(map) => map
            .iter()
            .all(|(key, v)| only_listed_arrays(v, key == "grants" || key == "containers")),
        _ => true,
    }
}

/// Checks a record and parses what it holds.
pub fn validate(record: Record) -> Result<Installed, String> {
    check_id(&record.id).map_err(|e| format!("id {e}"))?;
    let version = Version::parse(&record.version).map_err(|e| format!("version {e}"))?;
    let key = PublicKey::from_hex(&record.key).map_err(|e| format!("key: {e}"))?;
    let package_sha256 =
        digest(&record.package_sha256).map_err(|e| format!("package_sha256 {e}"))?;
    if !record.source.file {
        return Err("its source is not one this browser knows".to_string());
    }
    if record.installed < 0 || record.updated < record.installed {
        return Err("its times are not in order".to_string());
    }
    if record.grants.len() > MAX_GRANTS {
        return Err(format!("has more than {MAX_GRANTS} grants"));
    }
    if record.event_switches.len() > MAX_SWITCHES {
        return Err(format!("has more than {MAX_SWITCHES} event switches"));
    }
    if record.containers.len() > MAX_CONTAINERS {
        return Err(format!("allows more than {MAX_CONTAINERS} containers"));
    }
    if let Some(previous) = &record.previous {
        Version::parse(&previous.version).map_err(|e| format!("previous.version {e}"))?;
        digest(&previous.package_sha256).map_err(|e| format!("previous.package_sha256 {e}"))?;
    }
    let mut grants = BTreeSet::new();
    let mut net_hosts = BTreeSet::new();
    let mut dropped = Vec::new();
    for grant in &record.grants {
        if grant.len() > MAX_GRANT
            || !grant.is_ascii()
            || grant.chars().any(|c| c.is_ascii_control())
        {
            return Err("has a grant that is not a capability name".to_string());
        }
        if let Some(host) = grant.strip_prefix("net:") {
            net_hosts.insert(host.to_string());
            continue;
        }
        match Capability::from_name(grant) {
            Some(c) if c.grade() == Grade::Sensitive => dropped.push(format!(
                "a grant of {grant}, which is valid only when sealed under a keyring, was ignored"
            )),
            Some(c) => {
                grants.insert(c);
            }
            None => dropped.push(format!("the unknown grant {grant:?} was ignored")),
        }
    }
    let mut switches = BTreeMap::new();
    for (kind, on) in &record.event_switches {
        match EventKind::ALL.iter().find(|k| k.name() == kind) {
            Some(k) => {
                switches.insert(*k, *on);
            }
            None => dropped.push(format!(
                "the switch of the unknown event kind {:?} was ignored",
                kind.chars().take(64).collect::<String>()
            )),
        }
    }
    // Containers allowed without the grant open nothing (`scope::Reach::of`); the
    // browser clears them when it revokes the grant, so they were written elsewhere.
    let containers = if grants.contains(&Capability::ContainersProtected) {
        record.containers.clone()
    } else {
        if !record.containers.is_empty() {
            dropped
                .push("containers allowed without containers.protected were ignored".to_string());
        }
        BTreeSet::new()
    };
    Ok(Installed {
        version,
        key,
        package_sha256,
        grants,
        net_hosts,
        switches,
        containers,
        dropped,
        record,
    })
}

/// 64 lowercase hex digits as 32 bytes.
pub fn digest(hex: &str) -> Result<[u8; 32], String> {
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("is not 64 lowercase hex digits".to_string());
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
            .map_err(|_| "is not 64 lowercase hex digits".to_string())?;
    }
    Ok(out)
}

/// `bytes` as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes the records, in the order given, as format [`FORMAT`]. Records refused when
/// the file was read are not written back: the browser cannot vouch for them.
pub fn serialize(records: &[&Record]) -> Result<Vec<u8>, String> {
    let mut out = serde_json::to_vec_pretty(&FileOut {
        format: FORMAT,
        plugins: records,
    })
    .map_err(|e| format!("cannot serialize the install records: {e}"))?;
    out.push(b'\n');
    Ok(out)
}

/// The record as one canonical byte string, for the plugin-set seal: its JSON with the
/// fields in their declared order and the maps sorted.
pub fn canonical(record: &Record) -> Result<Vec<u8>, String> {
    serde_json::to_vec(record).map_err(|e| format!("cannot serialize an install record: {e}"))
}

#[cfg(test)]
mod tests;
