//! The profile's formats as the tests can see them, recorded with their generation in
//! `formats.golden`: a change to any of them without a new [`GENERATION`] fails here.
//!
//! What is fingerprinted:
//! - Chromium's major version: Chromium migrates its databases in the profile forward,
//!   and an older Chromium may refuse or reset what a newer one wrote.
//! - Every constant whose name has a `VERSION`, `FORMAT` or `MAGIC` part in the crates
//!   that write the profile. Each is classified below as a profile format or not, so a
//!   new one cannot be missed.
//! - The TypeScript declarations of `settings.json`'s types (ts-rs, doc comments
//!   removed). `Settings` refuses unknown fields, so every field added to it is a format
//!   change.
//!
//! Formats with neither (`run-state.json`, the fields of `installed.json` and of the
//! other JSON files, Chromium's own files within a major version) are not seen, nor is
//! a new file that older builds would ignore to the user's loss (such as a tombstone of
//! revoked grants): the rule in the parent module applies to them all the same.
//!
//! When the test fails: decide whether the previous build can read what this one
//! writes without losing data. If it cannot, or if in doubt, raise [`GENERATION`] by
//! one. Then record the formats with `UPDATE_PROFILE_FORMATS=1 cargo test -p app
//! generation::`.

use super::GENERATION;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/system/generation/formats.golden"
);
const UPDATE: &str = "UPDATE_PROFILE_FORMATS";

/// The crates whose sources are searched for format constants: the ones whose files
/// the browser keeps in the profile. All are in this workspace's `crates/` but
/// `package`, which is uqlock/commons' (see [`source_root`]).
const CRATES: &[&str] = &["app", "plugins", "vault", "package", "sync"];

/// Format constants of files in the profile (`<crate>/<path>::<NAME>`).
const PROFILE: &[&str] = &[
    "app/src/backup/format.rs::ARCHIVE_MAGIC",
    "app/src/backup/format.rs::MAGIC",
    "app/src/backup/format.rs::VERSION",
    "app/src/landing/mod.rs::LANDING_FORMAT_VERSION",
    "app/src/landing/notes.rs::NOTES_FORMAT_VERSION",
    "app/src/passwords/logins/hints.rs::HINT_MAGIC",
    "app/src/passwords/logins/hints.rs::SALT_MAGIC",
    "app/src/passwords/logins/hints.rs::VERSION",
    "app/src/passwords/logins/options.rs::MAGIC",
    "app/src/passwords/logins/options.rs::VERSION",
    "app/src/passwords/logins/queue.rs::ITEM_MAGIC",
    "app/src/passwords/logins/queue.rs::KEY_MAGIC",
    "app/src/passwords/logins/queue.rs::VERSION",
    "app/src/passwords/logins/record.rs::MAGIC",
    "app/src/passwords/logins/record.rs::VERSION",
    "app/src/passwords/logins/review.rs::MAGIC",
    "app/src/passwords/logins/review.rs::VERSION",
    "app/src/passwords/logins/tags.rs::MAGIC",
    "app/src/passwords/logins/tags.rs::VERSION",
    "app/src/security/permissions.rs::VERSION",
    "app/src/workspace/container_site_data/mod.rs::MAGIC",
    "app/src/workspace/container_site_data/mod.rs::VERSION",
    "app/src/workspace/container_state.rs::MAGIC",
    "app/src/workspace/container_state.rs::VERSION",
    "app/src/workspace/saved_session/files.rs::FILE_MAGIC",
    "app/src/workspace/saved_session/files.rs::KEY_MAGIC",
    "app/src/workspace/saved_session/files.rs::VERSION",
    "app/src/workspace/saved_session/mod.rs::MAGIC",
    "app/src/workspace/saved_session/mod.rs::VERSION",
    "app/src/workspace/saved_session/mod.rs::VERSION_ONE_WINDOW",
    // Kept packages of installed plugins.
    "package/src/container.rs::FORMAT_VERSION",
    "package/src/container.rs::MAGIC",
    "package/src/manifest.rs::API_VERSIONS",
    "package/src/manifest.rs::MANIFEST_VERSION",
    "package/src/resources.rs::FORMAT",
    "plugins/src/install/marketplaces.rs::FORMAT",
    "plugins/src/install/records.rs::FORMAT",
    "plugins/src/install/seal.rs::FORMAT",
    "plugins/src/store.rs::FORMAT",
    "sync/src/secrets.rs::MAGIC",
    "sync/src/state.rs::VERSION",
    "vault/src/keyring/format.rs::MAGIC",
    "vault/src/keyring/format.rs::SEAL_MAGIC",
    "vault/src/keyring/format.rs::VERSION",
    // Kept in the keyrings' slots.
    "vault/src/methods/fido2/mod.rs::PARAMS_VERSION",
    "vault/src/methods/tpm/mod.rs::PARAMS_VERSION",
];

/// Constants with a format-like name that describe nothing an older build reads from
/// the profile, and why.
const NOT_PROFILE: &[(&str, &str)] = &[
    (
        "app/src/navigation/downloads.rs::FORMAT_CHARACTERS",
        "Unicode's format characters, replaced in download names; no file format",
    ),
    (
        "app/src/security/shield/scriptlets/index.rs::MAGIC",
        "the scriptlet index handed to renderers, never stored",
    ),
    (
        "app/src/security/shield/scriptlets/mod.rs::PINNED_VERSION",
        "a release of downloaded resources, checked by hash and downloaded again",
    ),
    (
        "app/src/system/portal/helper.rs::DIRECTORY_VERSION",
        "a version of the desktop portal's interface",
    ),
    (
        "app/src/system/portal/wire.rs::VERSION",
        "the file chooser helper's pipe protocol, between processes of one build",
    ),
    (
        "app/src/updates/mod.rs::VERSION",
        "the build's version, not a format",
    ),
    (
        "package/src/index.rs::FORMAT",
        "a marketplace's index, fetched and not kept",
    ),
    (
        "package/src/index.rs::FORMAT_TREE_ONLY",
        "a marketplace's index, fetched and not kept",
    ),
    (
        "package/src/keyfile.rs::FORMAT_VERSION",
        "publisher key files, kept by plugin authors outside any profile",
    ),
    (
        "package/src/keyfile.rs::MAGIC",
        "publisher key files, kept by plugin authors outside any profile",
    ),
    (
        "package/src/releases.rs::EMBEDDED_MAGIC",
        "release metadata inside the browser's own executable",
    ),
    (
        "package/src/releases.rs::FORMAT",
        "release manifests, fetched to check for updates",
    ),
    ("package/src/resources.rs::MAX_VERSION", "a length limit"),
    ("package/src/version.rs::MAX_VERSION_LEN", "a length limit"),
    (
        "sync/src/file.rs::MAGIC",
        "change files in the sync folder, outside the profile, read by every device",
    ),
    (
        "vault/src/methods/tpm/wire.rs::VERSION",
        "the TPM helper's pipe protocol, between processes of one build",
    ),
];

/// The workspace's `crates/` directory.
fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Whether constant `name` looks like a format's: one of its words is a version, a
/// format or a magic number.
fn format_like(name: &str) -> bool {
    name.split('_')
        .any(|w| matches!(w, "VERSION" | "VERSIONS" | "FORMAT" | "MAGIC"))
}

/// The directory holding crate `name`'s directory: this workspace's `crates/`, or for
/// `package` the `crates/` of the uqlock/commons checkout Cargo builds it from (its Git
/// checkout, or the path a `[patch]` names), as `cargo metadata` reports it offline.
fn source_root(name: &str) -> PathBuf {
    if name != "package" {
        return crates_dir();
    }
    let workspace = crates_dir().parent().unwrap().join("Cargo.toml");
    let output = std::process::Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--offline", "--locked"])
        .arg("--manifest-path")
        .arg(&workspace)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cargo metadata: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let manifests: Vec<&str> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == name)
        .map(|p| p["manifest_path"].as_str().unwrap())
        .collect();
    let [manifest] = manifests[..] else {
        panic!("expected one crate {name} in the dependency graph, found {manifests:?}");
    };
    // <root>/<name>/Cargo.toml
    Path::new(manifest)
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .to_path_buf()
}

/// The format-like constants declared outside tests in `.rs` files below `dir`, by
/// `<path relative to root>::<NAME>`, with their declared type and value.
fn constants_in(dir: &Path, root: &Path, found: &mut BTreeMap<String, String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_str().unwrap();
        if path.is_dir() {
            if name != "tests" {
                constants_in(&path, root, found);
            }
            continue;
        }
        if !name.ends_with(".rs") || name == "tests.rs" {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let key_prefix = path.strip_prefix(root).unwrap().display().to_string();
        let mut lines = source.lines();
        while let Some(line) = lines.next() {
            let line = line.trim();
            // Test modules come last in a file.
            if line == "mod tests {" {
                break;
            }
            let Some(declaration) = line
                .strip_prefix("const ")
                .or_else(|| line.strip_prefix("pub const "))
                .or_else(|| {
                    line.strip_prefix("pub(")
                        .and_then(|rest| rest.split_once(") const "))
                        .map(|(_, rest)| rest)
                })
            else {
                continue;
            };
            let Some((name, _)) = declaration.split_once(':') else {
                continue;
            };
            if !format_like(name) {
                continue;
            }
            let mut text = declaration.to_string();
            while !text.ends_with(';') {
                text.push(' ');
                text.push_str(lines.next().unwrap().trim());
            }
            found.insert(format!("{key_prefix}::{name}"), text);
        }
    }
}

fn constants() -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for name in CRATES {
        let root = source_root(name);
        constants_in(&root.join(name).join("src"), &root, &mut found);
    }
    found
}

/// Removes the doc comments from a TypeScript declaration.
fn without_docs(mut decl: String) -> String {
    while let Some(start) = decl.find("/**") {
        let end = start + decl[start..].find("*/").unwrap() + 2;
        decl.replace_range(start..end, "");
    }
    decl.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The declarations of a type and every declared type it refers to, by name.
struct Declarations(BTreeMap<String, String>);

impl ts_rs::TypeVisitor for Declarations {
    fn visit<T: ts_rs::TS + 'static + ?Sized>(&mut self) {
        let cfg = ts_rs::Config::default();
        if T::output_path().is_none() {
            return;
        }
        let name = T::ident(&cfg);
        if self.0.contains_key(&name) {
            return;
        }
        self.0.insert(name, without_docs(T::decl(&cfg)));
        T::visit_dependencies(self);
    }
}

/// The fingerprint: one line per format, sorted.
fn fingerprint() -> String {
    let mut lines = vec![format!("chromium {}", cef::sys::CHROME_VERSION_MAJOR)];
    let found = constants();
    for key in PROFILE {
        let value = found
            .get(*key)
            .unwrap_or_else(|| panic!("{key} is listed but not found"));
        lines.push(format!("constant {key} {value}"));
    }
    let mut settings = Declarations(BTreeMap::new());
    ts_rs::TypeVisitor::visit::<crate::settings::Settings>(&mut settings);
    for decl in settings.0.values() {
        lines.push(format!("settings {decl}"));
    }
    lines.join("\n") + "\n"
}

/// The golden file: its generation and fingerprint.
fn golden() -> (u64, String) {
    let text = std::fs::read_to_string(GOLDEN).unwrap();
    let (first, rest) = text.split_once('\n').unwrap();
    let generation = first
        .strip_prefix("generation ")
        .and_then(|g| g.parse().ok())
        .unwrap_or_else(|| panic!("{GOLDEN} does not start with \"generation <n>\""));
    (generation, rest.to_string())
}

#[test]
fn every_format_like_constant_is_classified() {
    let found = constants();
    let unclassified: Vec<_> = found
        .keys()
        .filter(|k| !PROFILE.contains(&k.as_str()) && !NOT_PROFILE.iter().any(|(n, _)| n == k))
        .collect();
    assert!(
        unclassified.is_empty(),
        "classify these constants in system/generation/formats.rs as formats of the \
         profile (PROFILE) or not (NOT_PROFILE, with the reason): {unclassified:?}"
    );
    let stale: Vec<_> = PROFILE
        .iter()
        .copied()
        .chain(NOT_PROFILE.iter().map(|(n, _)| *n))
        .filter(|k| !found.contains_key(*k))
        .collect();
    assert!(stale.is_empty(), "listed but not found: {stale:?}");
}

#[test]
fn the_profile_formats_have_not_changed_within_a_generation() {
    let (recorded, recorded_formats) = golden();
    let formats = fingerprint();
    assert!(
        GENERATION >= recorded,
        "GENERATION went down from {recorded} to {GENERATION}; it is only ever raised"
    );
    if GENERATION == recorded {
        assert!(
            formats == recorded_formats,
            "the profile's formats changed, but GENERATION is still {GENERATION}. If the \
             previous build cannot read what this one writes without losing data, or if \
             in doubt, raise GENERATION in system/generation/mod.rs; then run \
             {UPDATE}=1 cargo test -p app generation:: to record the formats \
             (system/generation/formats.rs). The formats now:\n{formats}"
        );
        return;
    }
    if std::env::var_os(UPDATE).is_some() {
        std::fs::write(GOLDEN, format!("generation {GENERATION}\n{formats}")).unwrap();
        return;
    }
    panic!(
        "GENERATION is {GENERATION}, but the formats were recorded for {recorded}: run \
         {UPDATE}=1 cargo test -p app generation:: to record them"
    );
}
