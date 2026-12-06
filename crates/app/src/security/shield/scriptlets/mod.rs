//! Scriptlets (`##+js(...)` rules): small scripts that filter rules ask to run in a
//! page, mostly to keep a site's own code from showing ads (video ads among them).
//!
//! The scripts are uBlock Origin's resources (GPLv3, by uBlock Origin's authors), which the
//! browser never ships: a user who turns the feature on downloads them from uBlock
//! Origin's repository at a commit the project reviewed, and the browser accepts a file
//! only if its SHA-256 is the reviewed one (`docs/adr/0054-*`). Nothing is downloaded
//! before the user turns the feature on. A file with another hash refuses the whole set,
//! with the reason in the settings, and the feature then stays off.
//!
//! Which versions are reviewed: the one compiled in ([`PINNED_VERSION`]) and, once the
//! maintainers configure the project's key ([`MANIFEST_KEY`]), the ones a manifest signed
//! with it lists (`package::resources`). Without the key the manifest is never fetched,
//! and the settings say so.
//!
//! The stored files are re-checked against the reviewed hashes every time they are read:
//! the profile can be written by other programs.

pub mod index;
pub mod modules;

use adblock::resources::{InMemoryResourceStorage, Resource};
use package::index::Accepted;
use package::key::PublicKey;
use package::resources::{Manifest, Release};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The uBlock Origin release whose resource files were reviewed and are accepted
/// without a manifest: the latest stable release on 2026-12-05.
pub const PINNED_VERSION: &str = "1.77.4";
/// The commit of the `1.77.4` tag in `gorhill/uBlock`.
pub const PINNED_COMMIT: &str = "107ff911f2c091fb38ef9b3d3c7e84e2d0eb18fa";
/// Every file of [`PINNED_COMMIT`] the browser downloads, with its SHA-256: the modules
/// under `src/js/resources/` and the three modules of `src/js/` they import scriptlet
/// code from. Computed from the files downloaded at that commit, whose git blob hashes
/// matched GitHub's listing of the tree.
const PINNED_FILES: &[(&str, &str)] = &[
    (
        "src/js/resources/abort-current-script.js",
        "820b2234576b91a7d71b8ff380a03d604a561a83a0ad7334900d146b616e380d",
    ),
    (
        "src/js/resources/attribute.js",
        "c8cfbf5f44baa8d80f8150218540d50fce0a6d4f65823ec15648ae105603a90e",
    ),
    (
        "src/js/resources/base.js",
        "5eb0f5c20866149f99537e64959c51c466f9b43cd4fde1682ae0534a4096a4b8",
    ),
    (
        "src/js/resources/cookie.js",
        "31cf19e9dd0f6e5c957e9e952647e1bc7094ff603303924625c3c530a009a315",
    ),
    (
        "src/js/resources/create-html.js",
        "0d8025aa3748395c6d0c7bd1b7487a2d2d8b1632e109b509576341cb7254fedf",
    ),
    (
        "src/js/resources/href-sanitizer.js",
        "b17df68062d8d87240c970763c10e891224961759b6178cb7c58e1ade2ed7bfc",
    ),
    (
        "src/js/resources/json-edit.js",
        "56887ef336b10aec5319ac62deb9ce4800314d2893cddae512f531e2d18eb161",
    ),
    (
        "src/js/resources/json-prune.js",
        "e4f13cc99cb4ae8428de4889135ed5f62e30f02c397f3f5f4b2941189bd76ced",
    ),
    (
        "src/js/resources/localstorage.js",
        "ea2ebb44b8189fb4c98e08a86c2ac6afde781c6b3d6af03195b8fcaeaef89ced",
    ),
    (
        "src/js/resources/noeval.js",
        "0b42472114120bd586410d0bbfd912c198de1abb0b3b62d11183ff6b893e5731",
    ),
    (
        "src/js/resources/object-prune.js",
        "fc68ac88bcadc6774c0a1a3d87b142a9062d804dc5f0f87bb18a7d48c690d135",
    ),
    (
        "src/js/resources/parse-replace.js",
        "fca20f23d68dfc906a02838330e26d1123dce48fcdaa086b37dba5c0d5b38e57",
    ),
    (
        "src/js/resources/prevent-addeventlistener.js",
        "ce919028953e4cb4a49db61e0649d475ccab7b3cf150c77aeb001305a384b8c8",
    ),
    (
        "src/js/resources/prevent-bab.js",
        "ef5762c46a193211b335e0cb2ea439865cb98cb9cd4df8a90b159ddd35a66094",
    ),
    (
        "src/js/resources/prevent-clipboard-write.js",
        "d9e753154dd92972c87c3e93bff6547178947df4cac1736818fa50e0bc0d4a62",
    ),
    (
        "src/js/resources/prevent-dialog.js",
        "904fcae08eb72ea2e1624650c7e24741fc80f717f8c2438367807fbca195821d",
    ),
    (
        "src/js/resources/prevent-fetch.js",
        "46ab941003b999cb506201c786eaf428e78a4c3e519656f45361d7b0a1b6c887",
    ),
    (
        "src/js/resources/prevent-innerHTML.js",
        "18719306c7beb87b5f09d5b241cf2ec893638e3fb96a93d2218cbde217bbee2d",
    ),
    (
        "src/js/resources/prevent-navigation.js",
        "bd7031b200172aca316b489e4b4e95a52e891b1098b83c483a45f8cf7995ac49",
    ),
    (
        "src/js/resources/prevent-settimeout.js",
        "4a5152c4cc9715183bc9e49c4e4e27a87f02b978de89b71c6a1586cc9cc15f95",
    ),
    (
        "src/js/resources/prevent-xhr.js",
        "3619684e46f0cfc7a9f48553cc8e8f193c807b61a07e4b9e9a7ff043c242d9bf",
    ),
    (
        "src/js/resources/proxy-apply.js",
        "7fb12b6e29dcdae0dcaa5709e76271bf6152eb0dfc7e55894ffceb3eafd8a4ca",
    ),
    (
        "src/js/resources/replace-argument.js",
        "667a602eee73ced208f9f42a6eba85300a0fb81b6dedbd6abbbc1a974a6cde10",
    ),
    (
        "src/js/resources/run-at.js",
        "12daa1b79691095b8ba782b77122ef68923ff2dd1020f3b1b008fc33adf95a6c",
    ),
    (
        "src/js/resources/safe-self.js",
        "75739a88e26b0c389d800e1c145cb7ea9def918136a99cf0c0fe1455729d27d8",
    ),
    (
        "src/js/resources/scriptlets.js",
        "fadafd1f9b3b25ccfe29b98fb791014c169fd6337edd58d63fbe3633bfb50b91",
    ),
    (
        "src/js/resources/set-constant.js",
        "827d8ca244d2fbcdb967592c9247958e9e6eb7ebbe7186d0165015093ced0ab9",
    ),
    (
        "src/js/resources/shared.js",
        "26b04fa095d81230f46ac90addf6810a01bbf096f06afd14304dfbb9001995e2",
    ),
    (
        "src/js/resources/spoof-css.js",
        "dd30b098802b23ef0b46c62d9242c0af49997a6d66afac54493791d7fbcee225",
    ),
    (
        "src/js/resources/stack-trace.js",
        "7a912904f5816f09605cbafa6e40be595e520f96eeb8e267e4f628f29a9767db",
    ),
    (
        "src/js/resources/utils.js",
        "9d8781cc4ae1e16aa5330f18377addcbd2cd8f67d86edc20136f73df5ac2e40d",
    ),
    (
        "src/js/resources/vod.js",
        "8de2a299d79f51336ebaa5ac66c2c8f73e0ca34dfe562e1e18da557d0b594899",
    ),
    (
        "src/js/arglist-parser.js",
        "57dbdf89705f59d79bb20189c8b1c784ea4105323d0bcd07eec74e818cc8c106",
    ),
    (
        "src/js/jsonpath.js",
        "2accde5c2b714e96b22e9811cd7accb6a964b5144a26c9586073560e648ead44",
    ),
    (
        "src/js/urlskip.js",
        "1d71ddafee30b70137e603e32c79b5ae65af65e7b71f4b61ae65301d76216d6d",
    ),
];

/// Where resource files are downloaded from: `<SOURCE>/<commit>/<path>`, always by
/// commit, never by branch or tag.
const SOURCE: &str = "https://raw.githubusercontent.com/gorhill/uBlock";

/// The project's Ed25519 public key for the manifest of reviewed versions, as 64 hex
/// digits; `None` until the maintainers configure one, which keeps the manifest updater
/// off. See `docs/adr/0054-*` for how the key is made and the manifest signed.
pub const MANIFEST_KEY: Option<&str> = None;
/// Where the signed manifest is fetched from (its signature at the same URL with
/// `.sig` added); HTTPS. `None` until the maintainers host one.
pub const MANIFEST_URL: Option<&str> = None;

/// Shown when the manifest updater is off because nothing is configured.
pub fn updates_off(pinned: &Release) -> String {
    format!(
        "Automatic updates of the scriptlet code are off: no project signing key is \
         configured, so only the reviewed version built into the browser (uBlock Origin \
         {}) is accepted",
        pinned.version
    )
}

/// How often the manifest is fetched while the feature is on.
pub const MANIFEST_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Largest resource file accepted (the largest in 1.77.4 is about 72 KiB).
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// The directory of the stored files, inside the filter lists' directory.
const FILES_DIR: &str = "scriptlets";
/// Which release the stored files are, inside [`FILES_DIR`].
const RELEASE_FILE: &str = "release.json";
/// The last manifest accepted and its signature, inside the filter lists' directory.
const MANIFEST_FILE: &str = "scriptlets-manifest.json";
const SIGNATURE_FILE: &str = "scriptlets-manifest.json.sig";

/// Where resources come from and which are accepted.
#[derive(Debug, Clone)]
pub struct Source {
    /// Files are at `<base>/<commit>/<path>`.
    pub base: String,
    /// Refuse anything but HTTPS (always, except for the end-to-end test's source).
    pub https_only: bool,
    /// The release accepted without a manifest.
    pub pinned: Release,
    /// The manifest's key and URL, if configured.
    pub manifest: Option<(PublicKey, String)>,
}

/// Set by [`use_test_source`] before the worker starts.
static TEST_SOURCE: OnceLock<Source> = OnceLock::new();

impl Source {
    /// The source of a normal run: uBlock Origin's repository, the pinned release, and
    /// the manifest if configured. A configured key that does not parse is reported and
    /// leaves the updater off.
    pub fn standard() -> Result<Source, String> {
        let manifest = match (MANIFEST_KEY, MANIFEST_URL) {
            (Some(key), Some(url)) => Some((
                PublicKey::from_hex(key)
                    .map_err(|e| format!("the configured manifest key is refused: {e}"))?,
                url.to_string(),
            )),
            _ => None,
        };
        Ok(Source {
            base: SOURCE.to_string(),
            https_only: true,
            pinned: pinned_release()?,
            manifest,
        })
    }

    /// The source in use: the end-to-end test's, if set, otherwise [`Source::standard`].
    pub fn current() -> Result<Source, String> {
        match TEST_SOURCE.get() {
            Some(source) => Ok(source.clone()),
            None => Source::standard(),
        }
    }

    /// Parses the end-to-end test's source, `<base URL>|<path>=<sha256>[,<path>=<sha256>]`:
    /// the files at `<base URL>/<commit>/<path>` (the commit is forty zeros) with those
    /// hashes replace the pinned release, and the manifest is never fetched.
    pub fn test(value: &str) -> Result<Source, String> {
        let usage = "--test-scriptlet-resources needs <base URL>|<path>=<sha256>[,...]";
        let (base, files) = value.split_once('|').ok_or(usage)?;
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(usage.to_string());
        }
        let files = files
            .split(',')
            .map(|entry| {
                let (path, sha) = entry.split_once('=').ok_or(usage)?;
                package::resources::check_path(path)?;
                Ok((path.to_string(), sha256_from_hex(sha)?))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Source {
            base: base.trim_end_matches('/').to_string(),
            https_only: false,
            pinned: Release {
                version: "test".to_string(),
                commit: "0".repeat(40),
                files,
            },
            manifest: None,
        })
    }
}

/// Uses the end-to-end test's source (`--test-scriptlet-resources`, refused on the real
/// profile by `guard::check_switches`) instead of uBlock Origin's repository.
pub fn use_test_source(value: &str) -> Result<(), String> {
    let source = Source::test(value)?;
    TEST_SOURCE
        .set(source)
        .map_err(|_| "the scriptlet source is already set".to_string())
}

/// The pinned release, from [`PINNED_FILES`].
pub fn pinned_release() -> Result<Release, String> {
    let files = PINNED_FILES
        .iter()
        .map(|(path, sha)| Ok((path.to_string(), sha256_from_hex(sha)?)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Release {
        version: PINNED_VERSION.to_string(),
        commit: PINNED_COMMIT.to_string(),
        files,
    })
}

fn sha256_from_hex(text: &str) -> Result<[u8; 32], String> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return Err(format!("{text:?} is not a SHA-256 in hex"));
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (i, pair) in bytes.chunks(2).enumerate() {
        match (digit(pair[0]), digit(pair[1])) {
            (Some(h), Some(l)) => out[i] = h << 4 | l,
            _ => return Err(format!("{text:?} is not a SHA-256 in lowercase hex")),
        }
    }
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The script that runs `injected` (the engine's scriptlet code for a page: the
/// functions it needs, then each invocation in its own `try`), or nothing for nothing.
/// Everything is declared inside one function, so no name reaches the page's global
/// scope; `scriptletGlobals` is the object uBlock Origin's code expects, without the
/// logger's channel (`bcSecret`), so their code never opens one.
pub fn wrap(injected: &str) -> String {
    if injected.trim().is_empty() {
        return String::new();
    }
    format!("(function () {{\nconst scriptletGlobals = {{}};\n{injected}\n}})();\n")
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// Seconds since the epoch at `now`. A clock set before 1970 is an error, never time
/// 0: at 0 every manifest would look unexpired.
fn epoch_secs(now: SystemTime) -> Result<i64, String> {
    now.duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .map_err(|_| {
            "the system clock is set before 1970, so no scriptlet manifest can be checked \
             for expiry; set the clock"
                .to_string()
        })
}

/// The manifest that may still authorize releases at `now`: `Ok(None)` without one,
/// and an error saying why when it has expired or the clock cannot tell. An expired
/// manifest still guards against rollback (its serial and hash stay the last
/// accepted), but authorizes nothing beyond the pinned release.
pub fn current_manifest<'a>(
    manifest: Option<&'a (Manifest, Accepted)>,
    pinned: &Release,
    now: SystemTime,
) -> Result<Option<&'a Manifest>, String> {
    let Some((manifest, accepted)) = manifest else {
        return Ok(None);
    };
    let only_pinned = |why: String| {
        format!(
            "{why}; until a current scriptlet manifest is fetched, only the reviewed version \
             built into the browser (uBlock Origin {}) is accepted",
            pinned.version
        )
    };
    let secs = epoch_secs(now).map_err(only_pinned)?;
    package::resources::check_fresh(manifest, &accepted.sha256, None, secs)
        .map_err(|e| only_pinned(format!("the scriptlet manifest is out of date: {e}")))?;
    Ok(Some(manifest))
}

/// The releases whose files are accepted: the pinned one, then those of the manifest.
pub fn accepted_releases<'a>(
    source: &'a Source,
    manifest: Option<&'a Manifest>,
) -> Vec<&'a Release> {
    std::iter::once(&source.pinned)
        .chain(manifest.into_iter().flat_map(|m| m.releases.iter()))
        .collect()
}

/// The release to download: the newest of the manifest, or the pinned one.
pub fn wanted_release<'a>(source: &'a Source, manifest: Option<&'a Manifest>) -> &'a Release {
    manifest
        .and_then(|m| m.releases.first())
        .unwrap_or(&source.pinned)
}

/// Checks a file's bytes against the hash `release` lists for `path`. The error names
/// the file, both hashes and the reviewed version, for the settings.
pub fn check_file(release: &Release, path: &str, bytes: &[u8]) -> Result<(), String> {
    let expected = release
        .files
        .iter()
        .find(|(p, _)| p == path)
        .map(|(_, sha)| sha)
        .ok_or_else(|| format!("{path} is not a file of uBlock Origin {}", release.version))?;
    let actual = sha256(bytes);
    if actual == *expected {
        Ok(())
    } else {
        Err(format!(
            "{path} does not match the reviewed uBlock Origin {} (SHA-256 {}, expected {})",
            release.version,
            hex(&actual),
            hex(expected)
        ))
    }
}

/// Reads a release's files (already checked) into engine resources.
fn resources_of(release: &Release, texts: &[(String, String)]) -> Result<Loaded, String> {
    let files: Vec<(&str, &str)> = texts
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let read = modules::read(&files).map_err(|e| {
        format!(
            "cannot read uBlock Origin {}'s resources: {e}",
            release.version
        )
    })?;
    Ok(Loaded {
        version: release.version.clone(),
        commit: release.commit.clone(),
        resources: read.resources,
        isolated: read.isolated.len(),
    })
}

/// Resources ready for the engine, and where they came from.
#[derive(Clone)]
pub struct Loaded {
    pub version: String,
    pub commit: String,
    pub resources: Vec<Resource>,
    /// Scriptlets left out because they need an isolated world.
    pub isolated: usize,
}

impl Loaded {
    /// The resources as the engine's storage. Fails if the engine refuses one (a name
    /// given twice), rather than silently dropping it as `Engine::use_resources` does.
    pub fn storage(&self) -> Result<InMemoryResourceStorage, String> {
        let mut storage = InMemoryResourceStorage::default();
        for resource in &self.resources {
            storage
                .add_resource(resource.clone())
                .map_err(|e| format!("the engine refuses the resource {}: {e}", resource.name))?;
        }
        Ok(storage)
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct StoredRelease {
    version: String,
    commit: String,
}

/// Reads the stored files from `dir` (the filter lists' directory): `Ok(None)` when
/// there are none. The files must be exactly those of one of `accepted`, each with its
/// reviewed hash.
pub fn read_stored(dir: &Path, accepted: &[&Release]) -> Result<Option<Loaded>, String> {
    let files_dir = dir.join(FILES_DIR);
    let release_path = files_dir.join(RELEASE_FILE);
    let text = match std::fs::read_to_string(&release_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", release_path.display())),
    };
    let stored: StoredRelease = serde_json::from_str(&text)
        .map_err(|e| format!("ignoring {}: {e}", release_path.display()))?;
    let release = accepted
        .iter()
        .find(|r| r.commit == stored.commit)
        .ok_or_else(|| {
            format!(
                "the stored scriptlet code (uBlock Origin {}) is not a reviewed version",
                stored.version.chars().take(32).collect::<String>()
            )
        })?;
    let mut texts = Vec::with_capacity(release.files.len());
    for (path, _) in &release.files {
        let file = files_dir.join(path);
        let bytes =
            std::fs::read(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        check_file(release, path, &bytes).map_err(|e| format!("refusing the stored {e}"))?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8"))?;
        texts.push((path.clone(), text));
    }
    resources_of(release, &texts).map(Some)
}

/// Downloads `release`'s files from `source` through `fetch` (URL to bytes), checks each
/// against its reviewed hash and that the set can be read, and only then replaces the
/// stored files in `dir`. Any refusal keeps the previous files.
pub fn download(
    dir: &Path,
    source: &Source,
    release: &Release,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Loaded, String> {
    let mut texts = Vec::with_capacity(release.files.len());
    for (path, _) in &release.files {
        let url = format!("{}/{}/{}", source.base, release.commit, path);
        let bytes = fetch(&url)?;
        check_file(release, path, &bytes).map_err(|e| format!("refusing {e}"))?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8"))?;
        texts.push((path.clone(), text));
    }
    let loaded = resources_of(release, &texts)?;
    store(dir, release, &texts)?;
    Ok(loaded)
}

/// Writes the files into a new directory, then puts it in place of the old one.
fn store(dir: &Path, release: &Release, texts: &[(String, String)]) -> Result<(), String> {
    let fresh = dir.join(format!("{FILES_DIR}.new"));
    let target = dir.join(FILES_DIR);
    let io = |what: &str, path: &Path, e: std::io::Error| {
        format!("cannot {what} {}: {e}", path.display())
    };
    match std::fs::remove_dir_all(&fresh) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io("remove", &fresh, e)),
    }
    for (path, text) in texts {
        let file = fresh.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io("create", parent, e))?;
        }
        std::fs::write(&file, text).map_err(|e| io("write", &file, e))?;
    }
    let stored = StoredRelease {
        version: release.version.clone(),
        commit: release.commit.clone(),
    };
    let json =
        serde_json::to_vec(&stored).map_err(|e| format!("cannot encode the release: {e}"))?;
    let release_path = fresh.join(RELEASE_FILE);
    std::fs::write(&release_path, json).map_err(|e| io("write", &release_path, e))?;
    match std::fs::remove_dir_all(&target) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io("remove", &target, e)),
    }
    std::fs::rename(&fresh, &target).map_err(|e| io("rename", &fresh, e))
}

/// Removes the stored files (the user turned the feature off).
pub fn remove_stored(dir: &Path) -> Result<(), String> {
    for name in [FILES_DIR.to_string(), format!("{FILES_DIR}.new")] {
        let path = dir.join(name);
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot remove {}: {e}", path.display())),
        }
    }
    Ok(())
}

/// The stored manifest, if one is stored and still verifies with `key`, with what makes
/// it the last accepted one. A stored manifest that no longer verifies is ignored with
/// a warning (returned as the error).
pub fn read_manifest(dir: &Path, key: &PublicKey) -> Result<Option<(Manifest, Accepted)>, String> {
    let read = |name: &str| match std::fs::read(dir.join(name)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", dir.join(name).display())),
    };
    let (Some(bytes), Some(signature)) = (read(MANIFEST_FILE)?, read(SIGNATURE_FILE)?) else {
        return Ok(None);
    };
    let manifest = package::resources::open(&bytes, &signature, key)
        .map_err(|e| format!("ignoring the stored scriptlet manifest: {e}"))?;
    let accepted = Accepted {
        serial: manifest.serial,
        sha256: sha256(&bytes),
    };
    Ok(Some((manifest, accepted)))
}

/// Fetches the manifest and its signature through `fetch`, checks them with the key and
/// against the `last` one accepted at `now` (seconds since the epoch), and stores them.
pub fn update_manifest(
    dir: &Path,
    key: &PublicKey,
    url: &str,
    last: Option<&Accepted>,
    now: i64,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<(Manifest, Accepted), String> {
    let bytes = fetch(url)?;
    let signature = fetch(&format!("{url}.sig"))?;
    let refuse =
        |e: package::resources::ManifestError| format!("refusing the scriptlet manifest: {e}");
    let manifest = package::resources::open(&bytes, &signature, key).map_err(refuse)?;
    package::resources::check_fresh(&manifest, &sha256(&bytes), last, now).map_err(refuse)?;
    write_file(dir, SIGNATURE_FILE, &signature)?;
    write_file(dir, MANIFEST_FILE, &bytes)?;
    let accepted = Accepted {
        serial: manifest.serial,
        sha256: sha256(&bytes),
    };
    Ok((manifest, accepted))
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, dir.join(name))
        .map_err(|e| format!("cannot rename {}: {e}", tmp.display()))
}

/// The state of the feature, as the settings show it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct ScriptletStatus {
    /// The user turned scriptlets on.
    pub enabled: bool,
    /// The uBlock Origin version whose code is in use; `None`: none is loaded, so no
    /// scriptlet runs.
    pub version: Option<String>,
    /// Its commit in uBlock Origin's repository.
    pub commit: Option<String>,
    /// The code is being downloaded.
    pub downloading: bool,
    /// Why the code is not in use or was not updated, if that is the case.
    pub error: Option<String>,
    /// Why the code is not updated automatically, if it is not.
    pub updates_off: Option<String>,
}

/// The scriptlet feature's state on the filter lists' worker thread.
pub struct Scriptlets {
    dir: PathBuf,
    pub enabled: bool,
    source: Result<Source, String>,
    manifest: Option<(Manifest, Accepted)>,
    /// When the manifest was last fetched (successfully or not).
    manifest_checked: Option<SystemTime>,
    loaded: Option<Loaded>,
    error: Option<String>,
    manifest_error: Option<String>,
    /// Why the last accepted manifest authorizes nothing now (expired, or the clock
    /// before 1970), if that is the case.
    stale: Option<String>,
}

impl Scriptlets {
    /// The feature in the filter lists' directory `dir`; reads nothing yet.
    pub fn new(dir: PathBuf, enabled: bool) -> Self {
        Scriptlets {
            dir,
            enabled,
            source: Source::current(),
            manifest: None,
            manifest_checked: None,
            loaded: None,
            error: None,
            manifest_error: None,
            stale: None,
        }
    }

    #[cfg(test)]
    fn with_source(dir: PathBuf, enabled: bool, source: Source) -> Self {
        Scriptlets {
            source: Ok(source),
            ..Scriptlets::new(dir, enabled)
        }
    }

    /// The resources to give the engine: `None` when the feature is off or nothing
    /// verified is loaded.
    pub fn loaded(&self) -> Option<&Loaded> {
        self.loaded.as_ref().filter(|_| self.enabled)
    }

    /// Records a failure to hand the resources to the engine.
    pub fn engine_refused(&mut self, why: String) {
        eprintln!("warning: {why}; scriptlets are off");
        self.loaded = None;
        self.error = Some(why);
    }

    /// The manifest that authorizes releases at `now`, if any (see
    /// [`current_manifest`]); records why the last accepted one does not.
    fn authorizing(&mut self, pinned: &Release, now: SystemTime) -> Option<Manifest> {
        match current_manifest(self.manifest.as_ref(), pinned, now) {
            Ok(manifest) => {
                self.stale = None;
                manifest.cloned()
            }
            Err(why) => {
                if self.stale.as_ref() != Some(&why) {
                    eprintln!("warning: {why}");
                }
                self.stale = Some(why);
                None
            }
        }
    }

    /// Unloads the loaded release when no manifest current at `now` lists it any
    /// longer: a newer manifest dropped it, or the one that listed it expired. The
    /// pinned release is never unloaded this way. Returns whether it was unloaded.
    fn unload_unlisted(&mut self, source: &Source, now: SystemTime) -> bool {
        let manifest = self.authorizing(&source.pinned, now);
        let accepted = accepted_releases(source, manifest.as_ref());
        let unlisted = self
            .loaded
            .as_ref()
            .is_some_and(|l| !accepted.iter().any(|r| r.commit == l.commit));
        if unlisted && let Some(loaded) = self.loaded.take() {
            eprintln!(
                "warning: uBlock Origin {}'s scriptlet code is no longer accepted and is unloaded",
                loaded.version
            );
        }
        unlisted
    }

    /// Loads the stored manifest and files, without the network; a manifest that has
    /// expired at `now` authorizes nothing beyond the pinned release. Returns whether
    /// the loaded resources changed.
    pub fn load_stored(&mut self, now: SystemTime) -> bool {
        let before = self.loaded.as_ref().map(|l| l.commit.clone());
        if !self.enabled {
            self.loaded = None;
            return before.is_some();
        }
        let source = match &self.source {
            Ok(source) => source.clone(),
            Err(e) => {
                self.error = Some(e.clone());
                self.loaded = None;
                return before.is_some();
            }
        };
        if let Some((key, _)) = &source.manifest {
            match read_manifest(&self.dir, key) {
                Ok(manifest) => self.manifest = manifest,
                Err(e) => {
                    eprintln!("warning: {e}");
                    self.manifest_error = Some(e);
                }
            }
        }
        let manifest = self.authorizing(&source.pinned, now);
        match read_stored(&self.dir, &accepted_releases(&source, manifest.as_ref())) {
            Ok(loaded) => {
                self.loaded = loaded;
                self.error = None;
            }
            Err(e) => {
                eprintln!("warning: {e}");
                self.loaded = None;
                self.error = Some(e);
            }
        }
        before != self.loaded.as_ref().map(|l| l.commit.clone())
    }

    /// Whether [`Scriptlets::refresh`] would use the network.
    pub fn due(&self, now: SystemTime, force: bool) -> bool {
        let Ok(source) = &self.source else {
            return false;
        };
        if !self.enabled {
            return false;
        }
        let manifest_due = source.manifest.is_some()
            && (force
                || self.manifest_checked.is_none_or(|t| {
                    now.duration_since(t).unwrap_or(MANIFEST_MAX_AGE) >= MANIFEST_MAX_AGE
                }));
        let manifest = current_manifest(self.manifest.as_ref(), &source.pinned, now)
            .ok()
            .flatten();
        let wanted = wanted_release(source, manifest);
        let missing = self
            .loaded
            .as_ref()
            .is_none_or(|l| l.commit != wanted.commit);
        // A download that failed is tried again with the lists (hourly) or on demand.
        manifest_due || missing
    }

    /// Fetches the manifest when due, then downloads the wanted release if the loaded
    /// one is not it. A loaded release that no current manifest lists any longer is
    /// unloaded first, even if its replacement then fails to download. Only runs while
    /// the feature is on. Returns whether the loaded resources changed.
    pub fn refresh(
        &mut self,
        fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
        now: SystemTime,
        force: bool,
    ) -> bool {
        if !self.due(now, force) {
            return false;
        }
        let Ok(source) = self.source.clone() else {
            return false;
        };
        let mut changed = self.unload_unlisted(&source, now);
        if let Some((key, url)) = &source.manifest {
            let manifest_due = force
                || self.manifest_checked.is_none_or(|t| {
                    now.duration_since(t).unwrap_or(MANIFEST_MAX_AGE) >= MANIFEST_MAX_AGE
                });
            if manifest_due {
                self.manifest_checked = Some(now);
                let last = self.manifest.as_ref().map(|(_, a)| *a);
                let updated = epoch_secs(now).and_then(|secs| {
                    update_manifest(&self.dir, key, url, last.as_ref(), secs, fetch)
                });
                match updated {
                    Ok(accepted) => {
                        self.manifest = Some(accepted);
                        self.manifest_error = None;
                        changed |= self.unload_unlisted(&source, now);
                    }
                    Err(e) => {
                        eprintln!("warning: {e}");
                        self.manifest_error = Some(e);
                    }
                }
            }
        }
        let manifest = self.authorizing(&source.pinned, now);
        let wanted = wanted_release(&source, manifest.as_ref()).clone();
        if self
            .loaded
            .as_ref()
            .is_some_and(|l| l.commit == wanted.commit)
        {
            return changed;
        }
        match download(&self.dir, &source, &wanted, fetch) {
            Ok(loaded) => {
                if loaded.isolated > 0 {
                    eprintln!(
                        "warning: {} scriptlets of uBlock Origin {} need an isolated world and are left out",
                        loaded.isolated, loaded.version
                    );
                }
                self.loaded = Some(loaded);
                self.error = None;
                true
            }
            Err(e) => {
                eprintln!("warning: {e}");
                self.error = Some(e);
                changed
            }
        }
    }

    /// Turns the feature on or off at `now`. Off forgets the loaded code and removes
    /// the stored files. Returns whether the loaded resources changed.
    pub fn set_enabled(&mut self, enabled: bool, now: SystemTime) -> bool {
        self.enabled = enabled;
        if enabled {
            return self.load_stored(now);
        }
        self.error = None;
        self.manifest_error = None;
        self.stale = None;
        if let Err(e) = remove_stored(&self.dir) {
            eprintln!("warning: {e}");
        }
        self.loaded.take().is_some()
    }

    pub fn status(&self, downloading: bool) -> ScriptletStatus {
        let updates_off = match &self.source {
            Ok(source) if source.manifest.is_none() => Some(updates_off(&source.pinned)),
            Ok(_) => None,
            Err(e) => Some(e.clone()),
        };
        let loaded = self.loaded();
        ScriptletStatus {
            enabled: self.enabled,
            version: loaded.map(|l| l.version.clone()),
            commit: loaded.map(|l| l.commit.clone()),
            downloading: downloading && self.enabled,
            error: if self.enabled {
                self.stale
                    .clone()
                    .or_else(|| self.error.clone())
                    .or_else(|| self.manifest_error.clone())
            } else {
                None
            },
            updates_off: self.enabled.then_some(updates_off).flatten(),
        }
    }
}

#[cfg(test)]
mod tests;
