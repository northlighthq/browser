//! The user's marketplaces (ADR 0039, `docs/plugins/marketplaces.md`): the official
//! one compiled in, the ones the user added with their pinned keys, and the last index
//! accepted from each, which the next one is compared with (rollback); and the checks a
//! package downloaded from a marketplace passes before it reaches the install card.
//!
//! The list is kept in `<profile>/plugins/marketplaces.json`, which any program of the
//! user can write, so it is read strictly; it decides only where indexes are fetched
//! from and which key must sign them. Nothing it says makes a package trusted: every
//! package is still verified from its bytes, and installed through the install card.
//!
//! Format 1:
//!
//! ```json
//! { "format": 1,
//!   "marketplaces": [{
//!     "url": "https://raw.githubusercontent.com/example/plugins/HEAD/",
//!     "key": "<64 lowercase hex: the marketplace's pinned key>",
//!     "name": "Example plugins",
//!     "serial": 3, "index_sha256": "<64 lowercase hex>" }],
//!   "official": { "serial": 12, "index_sha256": "<64 lowercase hex>" } }
//! ```

use super::records::{digest, hex};
use package::index::{self, Accepted, Entry, Index, MAX_BASE_URL, MAX_SERIAL};
use package::key::PublicKey;
use package::version::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The official marketplace: the GitHub repository `uqlock/registry`, read at its
/// default branch; its packages are assets of its releases (ADR 0076).
pub const OFFICIAL_URL: &str = "https://raw.githubusercontent.com/uqlock/registry/HEAD/";

/// The official marketplace's key (64 lowercase hex digits), compiled in so that its
/// index needs no fingerprint from the user (short fingerprint
/// `ZTBU-TPCC-L37L-BJUP-SSIR`). `None` would list the official entry as not available
/// and never fetch it.
pub const OFFICIAL_KEY: Option<&str> =
    Some("84a58a1de9ec656d67b3060f669a8ead4007b3576d6decad2aa0578a1db11a5f");

/// The format this browser writes and reads.
pub const FORMAT: u32 = 1;
/// The largest `marketplaces.json` read, in bytes.
pub const MAX_FILE: usize = 64 * 1024;
/// Most marketplaces the user can add.
pub const MAX_MARKETPLACES: usize = 32;

/// A marketplace the user added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marketplace {
    /// The base URL, as `package::index::base_url` returned it.
    pub url: String,
    /// The pinned key: its index must be signed by it.
    pub key: PublicKey,
    /// The name its last accepted index states.
    pub name: String,
    /// The last index accepted from it.
    pub last: Accepted,
}

/// The user's marketplaces and what was last accepted from the official one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct List {
    pub added: Vec<Marketplace>,
    pub official: Option<Accepted>,
    /// What reading the file changed, for the user to be told; never written.
    pub notes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: u32,
    marketplaces: Vec<RawMarketplace>,
    official: Option<RawAccepted>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMarketplace {
    url: String,
    key: String,
    name: String,
    serial: u64,
    index_sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAccepted {
    serial: u64,
    index_sha256: String,
}

fn accepted(raw: &RawAccepted) -> Result<Accepted, String> {
    if raw.serial == 0 || raw.serial > MAX_SERIAL {
        return Err(format!("a serial is not 1 to {MAX_SERIAL}"));
    }
    Ok(Accepted {
        serial: raw.serial,
        sha256: digest(&raw.index_sha256).map_err(|e| format!("an index_sha256 {e}"))?,
    })
}

fn raw_accepted(last: &Accepted) -> RawAccepted {
    RawAccepted {
        serial: last.serial,
        index_sha256: hex(&last.sha256),
    }
}

/// Parses `marketplaces.json`. Any problem refuses the whole file: a list that is not
/// exactly what the browser wrote decides nothing.
pub fn parse(bytes: &[u8]) -> Result<List, String> {
    if bytes.len() > MAX_FILE {
        return Err(format!("is larger than {} KiB", MAX_FILE / 1024));
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("is not valid: {e}"))?;
    // serde reads a struct from an array of its values too; only objects are accepted.
    let objects = value.is_object()
        && value
            .get("marketplaces")
            .and_then(Value::as_array)
            .is_none_or(|list| list.iter().all(Value::is_object))
        && value
            .get("official")
            .is_none_or(|o| o.is_object() || o.is_null());
    if !objects {
        return Err("is not valid: an object is not written as an object".to_string());
    }
    let file: File = serde_json::from_value(value).map_err(|e| format!("is not valid: {e}"))?;
    if file.format != FORMAT {
        return Err(format!(
            "has format {}, and this browser reads format {FORMAT}",
            file.format
        ));
    }
    if file.marketplaces.len() > MAX_MARKETPLACES {
        return Err(format!("lists more than {MAX_MARKETPLACES} marketplaces"));
    }
    let mut list = List {
        added: Vec::new(),
        official: file.official.as_ref().map(accepted).transpose()?,
        notes: Vec::new(),
    };
    for raw in &file.marketplaces {
        let url = index::base_url(&raw.url).map_err(|e| e.to_string())?;
        if url != raw.url {
            return Err(format!("lists {:?}, which is not a base URL", raw.url));
        }
        let key = PublicKey::from_hex(&raw.key).map_err(|e| format!("a key: {e}"))?;
        let name = raw.name.clone();
        index::check_name(&name).map_err(|e| e.to_string())?;
        let last = accepted(&RawAccepted {
            serial: raw.serial,
            index_sha256: raw.index_sha256.clone(),
        })?;
        if url == OFFICIAL_URL {
            // Added by hand before it became the official marketplace: the official
            // entry, always listed, takes its place.
            if official_key() == Some(key) {
                // With what was last accepted from it, so that an older index is still
                // refused.
                if list.official.is_none_or(|o| o.serial < last.serial) {
                    list.official = Some(last);
                }
            } else {
                list.notes.push(format!(
                    "The marketplace you added at {url} is now the official marketplace, \
                     whose key is not the one you added it with ({}); it is listed once, \
                     as the official marketplace with its own key.",
                    key.fingerprint()
                ));
            }
            continue;
        }
        list.add(Marketplace {
            url,
            key,
            name,
            last,
        })?;
    }
    Ok(list)
}

/// Writes the list as format [`FORMAT`].
pub fn serialize(list: &List) -> Result<Vec<u8>, String> {
    let file = File {
        format: FORMAT,
        marketplaces: list
            .added
            .iter()
            .map(|m| RawMarketplace {
                url: m.url.clone(),
                key: m.key.to_hex(),
                name: m.name.clone(),
                serial: m.last.serial,
                index_sha256: hex(&m.last.sha256),
            })
            .collect(),
        official: list.official.as_ref().map(raw_accepted),
    };
    let mut out = serde_json::to_vec_pretty(&file)
        .map_err(|e| format!("cannot serialize the marketplaces: {e}"))?;
    out.push(b'\n');
    Ok(out)
}

/// The official marketplace's key, when this build has one.
pub fn official_key() -> Option<PublicKey> {
    OFFICIAL_KEY.and_then(|hex| PublicKey::from_hex(hex).ok())
}

impl List {
    /// Adds `marketplace`. Refused: the official marketplace's URL (it is always listed,
    /// with its own key), a URL already listed, and more than [`MAX_MARKETPLACES`].
    pub fn add(&mut self, marketplace: Marketplace) -> Result<(), String> {
        if marketplace.url == OFFICIAL_URL {
            return Err("the official marketplace is always listed".to_string());
        }
        if self.added.iter().any(|m| m.url == marketplace.url) {
            return Err(format!("{} is listed already", marketplace.url));
        }
        if self.added.len() >= MAX_MARKETPLACES {
            return Err(format!(
                "at most {MAX_MARKETPLACES} marketplaces can be added"
            ));
        }
        if marketplace.url.len() > MAX_BASE_URL {
            return Err("the marketplace's URL is too long".to_string());
        }
        self.added.push(marketplace);
        Ok(())
    }

    /// Removes the marketplace at `url`; whether it was listed.
    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.added.len();
        self.added.retain(|m| m.url != url);
        self.added.len() != before
    }

    /// The marketplace the user added at `url`.
    pub fn get(&self, url: &str) -> Option<&Marketplace> {
        self.added.iter().find(|m| m.url == url)
    }

    /// The key an index from `url` must be signed by: the compiled-in key for the
    /// official marketplace, the pinned one for an added marketplace.
    pub fn pinned(&self, url: &str) -> Option<PublicKey> {
        if url == OFFICIAL_URL {
            return official_key();
        }
        self.get(url).map(|m| m.key)
    }

    /// The last index accepted from `url`.
    pub fn last(&self, url: &str) -> Option<Accepted> {
        if url == OFFICIAL_URL {
            return self.official;
        }
        self.get(url).map(|m| m.last)
    }

    /// Records the index accepted from `url` and the name it states. Does nothing for a
    /// marketplace that is not listed (removed while its index was fetched).
    pub fn accepted(&mut self, url: &str, name: &str, last: Accepted) {
        if url == OFFICIAL_URL {
            self.official = Some(last);
        } else if let Some(m) = self.added.iter_mut().find(|m| m.url == url) {
            m.last = last;
            m.name = name.to_string();
        }
    }
}

/// Checks that `index`, fetched from the marketplace at `base`, gives an address for
/// each package it lists (`package::index::package_url`): an index that keeps its
/// packages in GitHub releases is refused unless `base` is a GitHub repository's
/// raw-file URL, so that such a marketplace is refused when it is added or opened, not
/// at each install. An index that lists nothing has no address to check.
pub fn check_locations(index: &Index, base: &str) -> Result<(), String> {
    for entry in &index.plugins {
        index.package_url(base, entry).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Where a package download from `from` goes after it answered with a redirect to
/// `location`, when `hops` redirects were followed before it: the checks of
/// `package::index::redirect_target` (ADR 0076), never allowing `http://`. Errors name
/// only the scheme, host and port of an address, never its path or query.
pub fn package_redirect(from: &str, location: Option<&str>, hops: usize) -> Result<String, String> {
    index::redirect_target(from, location, hops, false).map_err(|e| e.to_string())
}

/// Checks a package downloaded for `entry` before anything reads it: exactly the size
/// and SHA-256 the signed index gives.
pub fn check_download(entry: &Entry, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 != entry.size {
        return Err(format!(
            "the package is {} bytes, and the marketplace lists {}",
            bytes.len(),
            entry.size
        ));
    }
    if super::seal::sha256(bytes) != entry.sha256 {
        return Err("the package is not the one the marketplace lists (SHA-256)".to_string());
    }
    Ok(())
}

/// Checks that a verified package is the one `entry` lists: the same plugin id and
/// version, signed by the publisher key the index names.
pub fn check_package(
    entry: &Entry,
    id: &str,
    version: &Version,
    key: &PublicKey,
) -> Result<(), String> {
    if id != entry.id || *version != entry.version {
        return Err(format!(
            "the package is {id} {version}, and the marketplace lists {} {}",
            entry.id, entry.version
        ));
    }
    if *key != entry.key {
        return Err(format!(
            "the package is signed by {}, and the marketplace names {}",
            key.fingerprint(),
            entry.key.fingerprint()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
