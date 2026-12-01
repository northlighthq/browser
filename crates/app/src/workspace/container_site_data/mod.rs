//! The sealed site data of a protected container at level "everything": the local
//! storage, IndexedDB, Cache Storage and origin private file system of every origin the
//! container used, kept on disk only as one blob sealed under the container's keyring
//! (see `docs/adr/0026-sealed-site-data-of-protected-containers.md`).
//!
//! The container's context is memory-only, like at level "cookies". When it locks (or
//! the browser exits), the browser exports each origin's storage through an isolated
//! world of a document it serves itself on that origin ([`CODEC`]), and seals the
//! result; when it is unlocked, the data is put back the same way before any page of
//! the container exists (`shell::passwords::site_sealing`).
//!
//! Design constraints:
//! - The export is produced by a renderer, which a compromised page controls. It is
//!   parsed strictly here ([`parse_export`]): every field's type, every tag of the value
//!   encoding and its arity, nesting depth and sizes. What does not follow the grammar is
//!   refused whole, never half-kept.
//! - Each export is labelled with the origin of the document the browser created, never
//!   with anything the page returned; the export carries no origin of its own.
//! - Site data is a file of its own, apart from the cookies and tabs
//!   (`container_state`), so a lock that runs out of time or a container that stores
//!   too much loses only its site data, never its cookies and tabs.
//! - Pure: CEF and DevTools are at the edge, so the format and the parser are tested
//!   without them.
//!
//! ```text
//! magic         8   "NLSITEDT"
//! version       2   1
//! origin count  2   0..=MAX_ORIGINS
//! origin × count, sorted by origin, each origin once
//!   origin      2 + n   UTF-8, an origin as `logins::origin::Origin` writes it
//!   data        4 + n   UTF-8 JSON, the origin's storage (see `parse_export`)
//! padding       4 + n   zero bytes, so the whole is a multiple of BUCKET
//! ```
//!
//! All integers are little-endian.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use vault::{Error, KeyringId, OsRandom, UnlockedKeyring, Vault, Zeroizing};

use crate::passwords::logins::origin::Origin;
use crate::passwords::logins::store::{read_private_up_to, write_private};
use crate::workspace::container_state::{self, SEALED_DIR, StateError};
use crate::workspace::session::ContainerId;

const MAGIC: &[u8; 8] = b"NLSITEDT";
const VERSION: u16 = 1;

/// The plaintext is padded to a multiple of this many bytes, like the container's state.
pub const BUCKET: usize = container_state::BUCKET;

/// Largest plaintext accepted, in bytes. Exporting runs inside the lock's 5 s deadline:
/// the site-data spike exported 3.5 MB in 0.3-0.4 s and 93.5 MB in 3.7 s
/// (`results/site-data-spike-2026-12-01/`), so 64 MiB leaves about 2.5 s of export
/// (estimated, not measured) plus parsing and sealing. A container that stores more
/// loses its site data at that lock, and the window says so.
pub const MAX_PLAINTEXT_LEN: usize = 64 * 1024 * 1024;

/// Most origins kept for one container. A container that used more keeps the first
/// ones it recorded, and the window says how many were left out.
pub const MAX_ORIGINS: usize = 1000;

/// Deepest nesting of the export's JSON. Below `serde_json`'s own recursion limit
/// (128), so this check, not the parser's, names what is wrong; deep enough for values
/// nested about 30 levels (each level of a value takes two or three levels of JSON).
pub const MAX_DEPTH: usize = 100;

/// Longest string kept for a short field that is not data: a name in `lost`, a
/// constructor or a key path's part.
const MAX_SHORT: usize = 256;

/// The script run in the isolated world of the browser's own document of each origin:
/// `async function siteData(mode, origin, arg)`, given to DevTools'
/// `Runtime.callFunctionOn` as is.
pub const CODEC: &str = include_str!("codec.js");

/// The site data of one container, origin by origin. Printed as counts only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SiteData {
    /// Sorted by origin, each origin once; the data is JSON checked by
    /// [`check_stored`].
    origins: Vec<(Origin, Zeroizing<Vec<u8>>)>,
}

impl std::fmt::Debug for SiteData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SiteData({} origins)", self.origins.len())
    }
}

impl SiteData {
    /// Adds the checked data of `origin`, replacing what it had.
    ///
    /// # Errors
    /// More than [`MAX_ORIGINS`] origins.
    pub fn insert(&mut self, origin: Origin, data: Zeroizing<Vec<u8>>) -> Result<(), String> {
        match self.origins.binary_search_by(|(o, _)| o.cmp(&origin)) {
            Ok(at) => self.origins[at].1 = data,
            Err(at) => {
                if self.origins.len() >= MAX_ORIGINS {
                    return Err(format!("more than {MAX_ORIGINS} origins"));
                }
                self.origins.insert(at, (origin, data));
            }
        }
        Ok(())
    }

    /// The origins and their data, sorted by origin.
    pub fn origins(&self) -> &[(Origin, Zeroizing<Vec<u8>>)] {
        &self.origins
    }

    /// The origins and their data, sorted by origin, taken out.
    pub fn into_origins(self) -> Vec<(Origin, Zeroizing<Vec<u8>>)> {
        self.origins
    }

    /// How many bytes [`SiteData::encode`] takes before padding.
    pub fn unpadded_len(&self) -> usize {
        let entries: usize = self
            .origins
            .iter()
            .map(|(o, d)| 2 + o.to_string().len() + 4 + d.len())
            .sum();
        MAGIC.len() + 2 + 2 + entries + 4
    }

    /// The plaintext to seal, padded to a multiple of [`BUCKET`].
    ///
    /// # Errors
    /// More than [`MAX_ORIGINS`] origins, or more than [`MAX_PLAINTEXT_LEN`] bytes.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        if self.origins.len() > MAX_ORIGINS {
            return Err(format!("more than {MAX_ORIGINS} origins"));
        }
        let unpadded = self.unpadded_len();
        let padded = unpadded.div_ceil(BUCKET) * BUCKET;
        if padded > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the site data would take {padded} bytes, more than {MAX_PLAINTEXT_LEN}"
            ));
        }
        let mut out = Zeroizing::new(Vec::with_capacity(padded));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(self.origins.len() as u16).to_le_bytes());
        for (origin, data) in &self.origins {
            let origin = origin.to_string();
            // An origin is at most a scheme, a host of 254 bytes and a port; the data is
            // below MAX_PLAINTEXT_LEN, checked above.
            out.extend_from_slice(&(origin.len() as u16).to_le_bytes());
            out.extend_from_slice(origin.as_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        out.extend_from_slice(&((padded - unpadded) as u32).to_le_bytes());
        out.resize(padded, 0);
        Ok(out)
    }

    /// Parses a plaintext strictly (see the module documentation); every origin's data
    /// is checked again like an export.
    ///
    /// # Errors
    /// Anything that does not follow the format, named by field; never the contents.
    pub fn decode(bytes: &[u8]) -> Result<SiteData, String> {
        if bytes.len() > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the site data takes {} bytes, more than {MAX_PLAINTEXT_LEN}",
                bytes.len()
            ));
        }
        if !bytes.len().is_multiple_of(BUCKET) {
            return Err(format!("the site data is not padded to {BUCKET} bytes"));
        }
        let mut r = Reader { rest: bytes };
        if r.take(8, "magic")? != MAGIC {
            return Err("the site data does not start with its magic".into());
        }
        let version = r.u16("version")?;
        if version != VERSION {
            return Err(format!(
                "the site data has format version {version}, which this build does not read"
            ));
        }
        let count = r.u16("origin count")? as usize;
        if count > MAX_ORIGINS {
            return Err(format!("{count} origins, more than {MAX_ORIGINS}"));
        }
        let mut data = SiteData::default();
        for _ in 0..count {
            let len = r.u16("origin")? as usize;
            let text = std::str::from_utf8(r.take(len, "origin")?)
                .map_err(|_| "an origin is not UTF-8".to_string())?;
            let origin = Origin::parse_canonical(text)
                .map_err(|_| "an origin is not one the browser keeps site data for")?;
            if data.origins.last().is_some_and(|(last, _)| *last >= origin) {
                return Err("the origins are not sorted, or one is there twice".into());
            }
            let len = r.u32("origin data")? as usize;
            let json = r.take(len, "origin data")?;
            check_stored(json)?;
            data.origins.push((origin, Zeroizing::new(json.to_vec())));
        }
        let padding = r.u32("padding length")? as usize;
        let zeros = r.take(padding, "padding")?;
        if zeros.iter().any(|&b| b != 0) {
            return Err("the padding is not zero".into());
        }
        if !r.rest.is_empty() {
            return Err(format!("{} bytes after the padding", r.rest.len()));
        }
        Ok(data)
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], String> {
        if self.rest.len() < len {
            return Err(format!("the site data is truncated at {field}"));
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(head)
    }

    fn u16(&mut self, field: &str) -> Result<u16, String> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self, field: &str) -> Result<u32, String> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

// ---------------------------------------------------------------------------
// The export: what the codec returns, checked
// ---------------------------------------------------------------------------

/// One origin's export, checked.
pub enum Export {
    /// The origin's storage as JSON to keep (the checked export without `lost`), and how
    /// many items could not be kept (a key that cannot be exported, an opaque cached
    /// response, a name the encoding cannot hold).
    Data {
        json: Zeroizing<Vec<u8>>,
        lost: usize,
    },
    /// The origin stores more than the bytes the codec was allowed.
    TooLarge,
}

impl std::fmt::Debug for Export {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Export::Data { json, lost } => {
                write!(f, "Export({} bytes, {lost} lost)", json.len())
            }
            Export::TooLarge => f.write_str("Export(too large)"),
        }
    }
}

/// Parses the result of DevTools' `Runtime.callFunctionOn` running the codec's export:
/// `{"result": {"type": "string", "value": "<JSON>"}}`. The JSON is checked against the
/// grammar below and kept in a compact form; `lost` is counted and dropped.
///
/// ```text
/// export   {"localStorage": [[str, str]...], "indexedDB": [db...], "caches": [cache...],
///           "opfs": [file...], "lost": [short string...]}
///          or {"tooLarge": true}
/// str      a string, or ["u16", base64 of UTF-16LE] for one that is not well formed
/// db       {"name": str, "version": integer >= 1, "stores": [store...]}
/// store    {"name": str, "keyPath": null | str | [str...], "autoIncrement": bool,
///           "indexes": [index...], "records": [[value, value]...],
///           "nextKey": null | number}
/// index    {"name": str, "keyPath": str | [str...], "unique": bool, "multiEntry": bool}
/// cache    {"name": str, "entries": [{"url": string, "method": string,
///           "requestHeaders": [[string, string]...], "status": 0..=999,
///           "statusText": string, "headers": [[string, string]...], "body": base64}...]}
/// file     {"path": path, "dir": true} | {"path": path, "body": base64}
/// path     "/" followed by names separated by "/"; no empty name, ".", ".." or NUL
/// value    see `check_value`
/// ```
///
/// # Errors
/// The page threw, or anything that does not follow the grammar, named by what is
/// wrong; never the contents.
pub fn parse_export(result: &[u8]) -> Result<Export, String> {
    let outer: Value =
        serde_json::from_slice(result).map_err(|e| format!("the export is not JSON: {e}"))?;
    if outer.get("exceptionDetails").is_some() {
        return Err("the export failed in the page".into());
    }
    let text = outer
        .get("result")
        .filter(|r| r.get("type").and_then(Value::as_str) == Some("string"))
        .and_then(|r| r.get("value"))
        .and_then(Value::as_str)
        .ok_or("the export did not return a string")?;
    // More than the limit is too large whatever the page meant: it is not parsed.
    if text.len() > MAX_PLAINTEXT_LEN {
        return Ok(Export::TooLarge);
    }
    let mut export: Value =
        serde_json::from_str(text).map_err(|e| format!("the export's data is not JSON: {e}"))?;
    if let Some(object) = export.as_object()
        && object.len() == 1
        && object.get("tooLarge") == Some(&Value::Bool(true))
    {
        return Ok(Export::TooLarge);
    }
    let lost = check_export(&export)?;
    if let Some(object) = export.as_object_mut() {
        object.remove("lost");
    }
    let json = Zeroizing::new(
        serde_json::to_vec(&export).map_err(|e| format!("cannot write the export: {e}"))?,
    );
    Ok(Export::Data { json, lost })
}

/// Checks the JSON of one origin as it is kept in the sealed file: an export without
/// `lost`.
fn check_stored(json: &[u8]) -> Result<(), String> {
    let value: Value = serde_json::from_slice(json)
        .map_err(|e| format!("an origin's site data is not JSON: {e}"))?;
    let mut with_lost = value;
    match with_lost.as_object_mut() {
        Some(object) if !object.contains_key("lost") => {
            object.insert("lost".into(), Value::Array(Vec::new()));
        }
        _ => return Err("an origin's site data is not an export".into()),
    }
    check_export(&with_lost).map(|_| ())
}

fn fields<'a>(
    value: &'a Value,
    keys: &[&str],
    what: &str,
) -> Result<&'a Map<String, Value>, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object"))?;
    if object.len() != keys.len() || !keys.iter().all(|k| object.contains_key(*k)) {
        return Err(format!("{what} does not have exactly the fields {keys:?}"));
    }
    Ok(object)
}

fn array<'a>(value: &'a Value, what: &str) -> Result<&'a Vec<Value>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("{what} is not an array"))
}

fn string<'a>(value: &'a Value, what: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("{what} is not a string"))
}

fn boolean(value: &Value, what: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("{what} is not true or false"))
}

/// A string that may not be well formed: a JSON string, or `["u16", base64]` holding
/// its UTF-16 code units (JSON cannot hold a lone surrogate).
fn check_str(value: &Value, what: &str) -> Result<(), String> {
    if value.is_string() {
        return Ok(());
    }
    match value.as_array().map(Vec::as_slice) {
        Some([tag, b64]) if tag == "u16" => {
            let len = check_base64(b64, what)?;
            if len % 2 != 0 {
                return Err(format!("{what} has an odd number of UTF-16 bytes"));
            }
            Ok(())
        }
        _ => Err(format!("{what} is not a string")),
    }
}

/// Checks that `value` is standard base64 with padding; returns the decoded length.
fn check_base64(value: &Value, what: &str) -> Result<usize, String> {
    let text = string(value, what)?.as_bytes();
    let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'+' || b == b'/';
    if !text.len().is_multiple_of(4) {
        return Err(format!("{what} is not base64"));
    }
    let padding = text.iter().rev().take_while(|&&b| b == b'=').count();
    if padding > 2 || !text[..text.len() - padding].iter().all(|&b| valid(b)) {
        return Err(format!("{what} is not base64"));
    }
    Ok(text.len() / 4 * 3 - padding)
}

fn check_key_path(value: &Value, nullable: bool, what: &str) -> Result<(), String> {
    match value {
        Value::Null if nullable => Ok(()),
        Value::Array(parts) => parts.iter().try_for_each(|p| check_str(p, what)),
        _ => check_str(value, what),
    }
}

fn check_opfs_path(value: &Value) -> Result<(), String> {
    let path = string(value, "a private file's path")?;
    let rest = path
        .strip_prefix('/')
        .ok_or("a private file's path does not start with /")?;
    if rest
        .split('/')
        .any(|name| name.is_empty() || name == "." || name == ".." || name.contains('\0'))
    {
        return Err("a private file's path has an empty, . or .. name".into());
    }
    Ok(())
}

fn check_headers(value: &Value, what: &str) -> Result<(), String> {
    for pair in array(value, what)? {
        match pair.as_array().map(Vec::as_slice) {
            Some([name, value]) if name.is_string() && value.is_string() => {}
            _ => return Err(format!("{what} holds something other than name and value")),
        }
    }
    Ok(())
}

/// Checks a whole export; returns how many items it lists as lost.
fn check_export(export: &Value) -> Result<usize, String> {
    depth_within(export, MAX_DEPTH)?;
    let top = fields(
        export,
        &["localStorage", "indexedDB", "caches", "opfs", "lost"],
        "the export",
    )?;
    for pair in array(&top["localStorage"], "local storage")? {
        match pair.as_array().map(Vec::as_slice) {
            Some([key, value]) => {
                check_str(key, "a local storage key")?;
                check_str(value, "a local storage value")?;
            }
            _ => return Err("local storage holds something other than key and value".into()),
        }
    }
    for db in array(&top["indexedDB"], "IndexedDB")? {
        let db = fields(db, &["name", "version", "stores"], "a database")?;
        check_str(&db["name"], "a database's name")?;
        if !db["version"].as_u64().is_some_and(|v| v >= 1) {
            return Err("a database's version is not a whole number from 1".into());
        }
        for store in array(&db["stores"], "a database's stores")? {
            let store = fields(
                store,
                &[
                    "name",
                    "keyPath",
                    "autoIncrement",
                    "indexes",
                    "records",
                    "nextKey",
                ],
                "an object store",
            )?;
            check_str(&store["name"], "a store's name")?;
            check_key_path(&store["keyPath"], true, "a store's key path")?;
            boolean(&store["autoIncrement"], "a store's autoIncrement")?;
            if !(store["nextKey"].is_null() || store["nextKey"].is_number()) {
                return Err("a store's next key is not a number".into());
            }
            for index in array(&store["indexes"], "a store's indexes")? {
                let index = fields(
                    index,
                    &["name", "keyPath", "unique", "multiEntry"],
                    "an index",
                )?;
                check_str(&index["name"], "an index's name")?;
                check_key_path(&index["keyPath"], false, "an index's key path")?;
                boolean(&index["unique"], "an index's unique")?;
                boolean(&index["multiEntry"], "an index's multiEntry")?;
            }
            for record in array(&store["records"], "a store's records")? {
                match record.as_array().map(Vec::as_slice) {
                    Some([key, value]) => {
                        check_value(key)?;
                        check_value(value)?;
                    }
                    _ => return Err("a record is not a key and a value".into()),
                }
            }
        }
    }
    for cache in array(&top["caches"], "Cache Storage")? {
        let cache = fields(cache, &["name", "entries"], "a cache")?;
        check_str(&cache["name"], "a cache's name")?;
        for entry in array(&cache["entries"], "a cache's entries")? {
            let entry = fields(
                entry,
                &[
                    "url",
                    "method",
                    "requestHeaders",
                    "status",
                    "statusText",
                    "headers",
                    "body",
                ],
                "a cache entry",
            )?;
            string(&entry["url"], "a cache entry's address")?;
            string(&entry["method"], "a cache entry's method")?;
            check_headers(&entry["requestHeaders"], "a cache entry's request headers")?;
            if !entry["status"].as_u64().is_some_and(|s| s <= 999) {
                return Err("a cache entry's status is not 0 to 999".into());
            }
            string(&entry["statusText"], "a cache entry's status text")?;
            check_headers(&entry["headers"], "a cache entry's headers")?;
            check_base64(&entry["body"], "a cache entry's body")?;
        }
    }
    for file in array(&top["opfs"], "the private files")? {
        let object = file.as_object().ok_or("a private file is not an object")?;
        if object.contains_key("dir") {
            let dir = fields(file, &["path", "dir"], "a private directory")?;
            if dir["dir"] != Value::Bool(true) {
                return Err("a private directory's dir is not true".into());
            }
            check_opfs_path(&dir["path"])?;
        } else {
            let file = fields(file, &["path", "body"], "a private file")?;
            check_opfs_path(&file["path"])?;
            check_base64(&file["body"], "a private file's body")?;
        }
    }
    let lost = array(&top["lost"], "the lost items")?;
    for item in lost {
        if string(item, "a lost item")?.len() > MAX_SHORT {
            return Err("a lost item's description is too long".into());
        }
    }
    Ok(lost.len())
}

/// Fails when `value` nests deeper than `max` levels of arrays and objects. Iterative,
/// so a hostile depth cannot overflow the stack here.
fn depth_within(value: &Value, max: usize) -> Result<(), String> {
    let mut stack = vec![(value, 0usize)];
    while let Some((value, depth)) = stack.pop() {
        let children: Box<dyn Iterator<Item = &Value>> = match value {
            Value::Array(items) => Box::new(items.iter()),
            Value::Object(map) => Box::new(map.values()),
            _ => continue,
        };
        if depth >= max {
            return Err(format!("the export nests deeper than {max} levels"));
        }
        stack.extend(children.map(|c| (c, depth + 1)));
    }
    Ok(())
}

/// The constructors a typed array view may name; nothing else is called by name.
pub const VIEWS: &[&str] = &[
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
    "DataView",
];

/// The error constructors a stored error may name.
pub const ERRORS: &[&str] = &[
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
];

/// Checks one encoded value (a stored key or value). The encoding keeps what JSON cannot
/// hold in tagged arrays; objects get ids in the order they are first met, and `ref`
/// names an earlier one:
///
/// ```text
/// value  string | true | false | null | finite number
///        ["num", "NaN" | "Infinity" | "-Infinity" | "-0"]   ["undef"]
///        ["bigint", digits]   ["u16", base64]   ["lost", kind]   ["ref", id]
///        ["array", id, length, [[str, value]...]]   ["object", id, [[str, value]...]]
///        ["view", id, VIEWS entry, value, offset, length]
///        ["date", id, number text]   ["regexp", id, str, flags]
///        ["map", id, [[value, value]...]]   ["set", id, [value...]]
///        ["ab", id, base64]   ["boxed", id, "Boolean" | "Number" | "String" | "BigInt", value]
///        ["error", id, ERRORS entry, str, str]   ["blob", id, type, base64]
///        ["file", id, type, base64, name, number]
///        ["cryptokey", id, object, [usage...], object]
/// ```
fn check_value(value: &Value) -> Result<(), String> {
    let mut next_id = 0u64;
    check_node(value, &mut next_id)
}

fn check_node(value: &Value, next_id: &mut u64) -> Result<(), String> {
    let items = match value {
        Value::String(_) | Value::Bool(_) | Value::Null => return Ok(()),
        Value::Number(n) => {
            return if n.as_f64().is_some_and(f64::is_finite) {
                Ok(())
            } else {
                Err("a stored number is not finite".into())
            };
        }
        Value::Object(_) => return Err("a stored value is an untagged object".into()),
        Value::Array(items) => items.as_slice(),
    };
    let tag = items
        .first()
        .and_then(Value::as_str)
        .ok_or("a stored value has no tag")?;
    let short = |v: &Value, what: &str| -> Result<(), String> {
        if string(v, what)?.len() > MAX_SHORT {
            return Err(format!("{what} is too long"));
        }
        Ok(())
    };
    // Tags without an id.
    match (tag, items.len()) {
        ("num", 2) => {
            return match items[1].as_str() {
                Some("NaN" | "Infinity" | "-Infinity" | "-0") => Ok(()),
                _ => Err("a stored special number is not one".into()),
            };
        }
        ("undef", 1) => return Ok(()),
        ("bigint", 2) => {
            let digits = string(&items[1], "a stored BigInt")?;
            let digits = digits.strip_prefix('-').unwrap_or(digits);
            return if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                Ok(())
            } else {
                Err("a stored BigInt is not digits".into())
            };
        }
        ("u16", 2) => return check_str(value, "a stored string"),
        ("lost", 2) => return short(&items[1], "a lost value's kind"),
        ("ref", 2) => {
            return if items[1].as_u64().is_some_and(|id| id < *next_id) {
                Ok(())
            } else {
                Err("a stored reference names no earlier value".into())
            };
        }
        _ => {}
    }
    // Tags with an id: ids are given in the order values are first met.
    if items.get(1).and_then(Value::as_u64) != Some(*next_id) {
        return Err(format!("a stored {tag} does not have the next id"));
    }
    *next_id += 1;
    let fields_ok = match (tag, items.len()) {
        ("array", 4) => {
            if items[2].as_u64().is_none_or(|n| n > u64::from(u32::MAX)) {
                return Err("a stored array's length is not one".into());
            }
            for pair in array(&items[3], "a stored array's items")? {
                match pair.as_array().map(Vec::as_slice) {
                    Some([key, value]) => {
                        check_str(key, "a stored array's key")?;
                        check_node(value, next_id)?;
                    }
                    _ => return Err("a stored array's item is not a key and a value".into()),
                }
            }
            true
        }
        ("object", 3) => {
            for pair in array(&items[2], "a stored object's properties")? {
                match pair.as_array().map(Vec::as_slice) {
                    Some([key, value]) => {
                        check_str(key, "a stored property's name")?;
                        check_node(value, next_id)?;
                    }
                    _ => return Err("a stored property is not a name and a value".into()),
                }
            }
            true
        }
        ("view", 6) => {
            let ctor = string(&items[2], "a stored view's type")?;
            if !VIEWS.contains(&ctor) {
                return Err("a stored view names an unknown type".into());
            }
            let buffer = array(&items[3], "a stored view's buffer")?;
            if !matches!(buffer.first().and_then(Value::as_str), Some("ab" | "ref")) {
                return Err("a stored view's buffer is not a buffer".into());
            }
            check_node(&items[3], next_id)?;
            items[4].is_u64() && items[5].is_u64()
        }
        ("date", 3) => string(&items[2], "a stored date")?
            .parse::<f64>()
            .is_ok_and(|t| t.is_finite() || t.is_nan()),
        ("regexp", 4) => {
            check_str(&items[2], "a stored pattern")?;
            string(&items[3], "a stored pattern's flags")?
                .bytes()
                .all(|b| b"dgimsuvy".contains(&b))
        }
        ("map", 3) => {
            for pair in array(&items[2], "a stored map's entries")? {
                match pair.as_array().map(Vec::as_slice) {
                    Some([key, value]) => {
                        check_node(key, next_id)?;
                        check_node(value, next_id)?;
                    }
                    _ => return Err("a stored map entry is not a key and a value".into()),
                }
            }
            true
        }
        ("set", 3) => {
            for item in array(&items[2], "a stored set's items")? {
                check_node(item, next_id)?;
            }
            true
        }
        ("ab", 3) => {
            check_base64(&items[2], "a stored buffer")?;
            true
        }
        ("boxed", 4) => {
            let kind = string(&items[2], "a stored wrapper's type")?;
            let inner = &items[3];
            match kind {
                "Boolean" => inner.is_boolean(),
                "Number" => {
                    check_node(inner, next_id)?;
                    inner.is_number() || inner.get(0) == Some(&Value::from("num"))
                }
                "String" => {
                    check_str(inner, "a stored wrapped string")?;
                    true
                }
                "BigInt" => {
                    check_node(inner, next_id)?;
                    inner.get(0) == Some(&Value::from("bigint"))
                }
                _ => false,
            }
        }
        ("error", 5) => {
            let name = string(&items[2], "a stored error's type")?;
            check_str(&items[3], "a stored error's message")?;
            check_str(&items[4], "a stored error's stack")?;
            ERRORS.contains(&name)
        }
        ("blob", 4) => {
            string(&items[2], "a stored blob's type")?;
            check_base64(&items[3], "a stored blob")?;
            true
        }
        ("file", 6) => {
            string(&items[2], "a stored file's type")?;
            check_base64(&items[3], "a stored file")?;
            string(&items[4], "a stored file's name")?;
            items[5].is_number()
        }
        ("cryptokey", 5) => {
            for usage in array(&items[3], "a stored key's usages")? {
                short(usage, "a stored key's usage")?;
            }
            items[2].is_object() && items[4].is_object()
        }
        _ => false,
    };
    if fields_ok {
        Ok(())
    } else {
        Err(format!("a stored {tag} is malformed"))
    }
}

// ---------------------------------------------------------------------------
// Origins the container used
// ---------------------------------------------------------------------------

/// The origins a container's pages were on, in the order they were first recorded, at
/// most [`MAX_ORIGINS`]. Only origins site data can be kept for take part: `https`, and
/// `http` on loopback hosts (see `logins::origin`).
#[derive(Clone, Default)]
pub struct OriginLog {
    origins: Vec<Origin>,
    /// Origins not recorded because the log was full.
    dropped: usize,
}

impl std::fmt::Debug for OriginLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OriginLog({} origins)", self.origins.len())
    }
}

impl OriginLog {
    /// Records the origin of `url`, the address the browser committed for a main
    /// frame. Returns whether it was recorded now.
    pub fn record(&mut self, url: &str) -> bool {
        match Origin::from_url(url) {
            Ok(origin) => self.add(origin),
            Err(_) => false,
        }
    }

    /// Records `origin`. Returns whether it was recorded now.
    pub fn add(&mut self, origin: Origin) -> bool {
        if self.origins.contains(&origin) {
            return false;
        }
        if self.origins.len() >= MAX_ORIGINS {
            self.dropped += 1;
            return false;
        }
        self.origins.push(origin);
        true
    }

    pub fn origins(&self) -> &[Origin] {
        &self.origins
    }

    /// How many origins were not recorded because there were already [`MAX_ORIGINS`].
    pub fn dropped(&self) -> usize {
        self.dropped
    }
}

// ---------------------------------------------------------------------------
// Deadlines
// ---------------------------------------------------------------------------

/// Time kept back from a deadline for what follows the last origin's export: parsing it
/// off the UI thread, encoding, and handing the plaintext to the vault's thread, in ms.
/// The 93.5 MB export of the spike arrived in one piece; parsing 64 MiB of JSON is
/// estimated at well under a second (not measured).
pub const EXPORT_RESERVE_MS: u64 = 1_000;

/// What an export does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Export the next origin.
    Next,
    /// Every origin was exported: parse, seal.
    Finish,
    /// Stop; nothing of this export is sealed and the previous file stays.
    GiveUp(Why),
}

/// Why an export gave up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The lock or exit deadline would pass before it could be sealed.
    Deadline,
    /// The container stores more than [`MAX_PLAINTEXT_LEN`].
    TooLarge,
}

/// What an export does after `elapsed_ms` of a deadline of `deadline_ms`, with `left`
/// origins still to export and `kept` bytes exported so far. An export that cannot finish
/// in time gives up before it starts another origin; one that is already too large gives
/// up at once.
pub fn next_step(elapsed_ms: u64, deadline_ms: u64, left: usize, kept: usize) -> Step {
    if kept > MAX_PLAINTEXT_LEN {
        return Step::GiveUp(Why::TooLarge);
    }
    if elapsed_ms.saturating_add(EXPORT_RESERVE_MS) >= deadline_ms {
        return Step::GiveUp(Why::Deadline);
    }
    if left == 0 { Step::Finish } else { Step::Next }
}

/// How many bytes the codec may return for the next origin, when `kept` were exported
/// before: what the plaintext limit leaves, less what the format adds per origin.
pub fn budget_for_next(kept: usize) -> usize {
    MAX_PLAINTEXT_LEN.saturating_sub(kept.saturating_add(BUCKET))
}

// ---------------------------------------------------------------------------
// The internal document and its file
// ---------------------------------------------------------------------------

/// The empty document the browser serves itself on an origin to run the codec in: no
/// script, nothing loaded (`default-src 'none'`), and `nonce` for the browser to check
/// that the document it reaches is this one and not a site's (a service worker's, say).
pub fn internal_document(nonce: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><title></title><meta name=nl-nonce content={nonce}>"
    )
}

/// The response headers of the internal document.
pub const INTERNAL_HEADERS: &[(&str, &str)] = &[
    ("content-type", "text/html; charset=utf-8"),
    ("content-security-policy", "default-src 'none'"),
    ("cache-control", "no-store"),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
];

/// The path of an internal document: `/__nl_<kind>_<token>`. Fresh `token` for each
/// navigation; it is not a secret (a site's service worker can see it) and nothing
/// depends on it staying one.
pub fn internal_path(kind: &str, token: &str) -> String {
    format!("/__nl_{kind}_{token}")
}

/// Standard base64 with padding, for DevTools' `Fetch.fulfillRequest` body.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The sealing context of a container's site data: binds the blob to the container (the
/// vault binds it to the keyring) and tells it apart from the container's state.
pub fn context(container: ContainerId) -> Vec<u8> {
    format!("container site data v1|container-{container}").into_bytes()
}

/// The suffix of site-data files in the sealed directory.
const SUFFIX: &str = ".sitedata";

/// The site-data file of `container`, sealed under `keyring`.
pub fn path(root: &Path, keyring: KeyringId, container: ContainerId) -> PathBuf {
    root.join(SEALED_DIR)
        .join(format!("{keyring}.container-{container}{SUFFIX}"))
}

fn read(file: &Path) -> std::io::Result<Vec<u8>> {
    read_private_up_to(file, MAX_PLAINTEXT_LEN)
}

/// Opens the site data in `file`; `None` when there is none. An interrupted rotation of
/// the keyring is finished like the container's state (`container_state::load`).
///
/// # Errors
/// See [`StateError`]. A file that fails to open is never replaced or removed.
pub fn load(
    file: &Path,
    keyring: &UnlockedKeyring,
    container: ContainerId,
) -> Result<Option<SiteData>, StateError> {
    container_state::load_rotated(file, read, StateError::Io, |bytes: &[u8]| {
        let plain = keyring
            .open(&context(container), bytes)
            .map_err(StateError::Vault)?;
        SiteData::decode(&plain).map_err(StateError::Format)
    })
}

/// Seals encoded site data under `keyring` for `container` and writes it to `file`.
///
/// # Errors
/// See [`StateError`].
pub fn save(
    file: &Path,
    vault: &mut Vault<vault::DirStore, OsRandom>,
    keyring: &UnlockedKeyring,
    container: ContainerId,
    plain: &[u8],
) -> Result<(), StateError> {
    if plain.len() > MAX_PLAINTEXT_LEN {
        return Err(StateError::Format(format!(
            "the site data takes {} bytes, more than {MAX_PLAINTEXT_LEN}",
            plain.len()
        )));
    }
    let sealed = vault
        .seal(keyring, &context(container), plain)
        .map_err(|e: Error| StateError::Vault(e))?;
    write_private(file, &sealed).map_err(StateError::Io)
}

/// Every site-data file of `keyring` in `root` as (container, file, sealed bytes), for a
/// rekey (see `container_state::sealed_states`).
///
/// # Errors
/// The directory or a file cannot be read.
pub fn sealed_files(
    root: &Path,
    keyring: KeyringId,
) -> std::io::Result<Vec<(ContainerId, PathBuf, Vec<u8>)>> {
    container_state::sealed_files(root, keyring, SUFFIX, read)
}

#[cfg(test)]
mod tests;
