//! Hostile packages at install and at load. The container's own refusals (truncation,
//! trailing bytes, paths with `..`, duplicate or unsorted entries, more than one
//! module, any byte of the header changed) are tested where the reader is, in
//! `package::container`; these tests check that installing goes through them and adds
//! its own checks.

use super::*;
use crate::consent::testing::{Catalog, base, key, package, with_capabilities};
use crate::install::records::{Record, Source, validate};
use package::container::{MAX_FILE, MAX_PACKAGE, write};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const ID: &str = "org.example.counter";

fn signed() -> Vec<u8> {
    package(
        &with_capabilities(base(ID, "1.0.0"), &["tabs.read"], &[]),
        &key(1),
        &[],
    )
}

fn installed_for(bytes: &[u8], pinned: u8, version: &str) -> Installed {
    validate(Record {
        id: ID.to_string(),
        version: version.to_string(),
        key: key(pinned).public_key().to_hex(),
        package_sha256: records::hex(&sha256(bytes)),
        source: Source::FILE,
        installed: 1,
        updated: 1,
        enabled: true,
        auto_update: false,
        grants: BTreeSet::new(),
        event_switches: BTreeMap::new(),
        previous: None,
        containers: Default::default(),
    })
    .unwrap()
}

#[test]
fn a_signed_package_passes() {
    let bytes = signed();
    let checked = check(&bytes, &Catalog).unwrap();
    assert_eq!(checked.manifest.id, ID);
    assert!(verify_installed(&bytes, &installed_for(&bytes, 1, "1.0.0"), &Catalog).is_ok());
}

#[test]
fn an_unsigned_package_is_refused() {
    let manifest = serde_json::to_vec(&base(ID, "1.0.0")).unwrap();
    let bytes = write(&[
        ("plugin.json", &manifest),
        ("icon.png", b"PNG"),
        ("logic.wasm", b"\0asm"),
    ])
    .unwrap();
    assert!(check(&bytes, &Catalog).unwrap_err().contains("not signed"));
}

#[test]
fn every_changed_byte_is_refused() {
    let bytes = signed();
    let installed = installed_for(&bytes, 1, "1.0.0");
    for i in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[i] ^= 0x01;
        assert!(check(&changed, &Catalog).is_err(), "byte {i}");
        assert!(
            verify_installed(&changed, &installed, &Catalog).is_err(),
            "byte {i}"
        );
    }
}

#[test]
fn a_bad_signature_is_refused() {
    let mut bytes = signed();
    // The signature is the 64 bytes before the contents; flip its last byte.
    let manifest_len =
        serde_json::to_vec(&with_capabilities(base(ID, "1.0.0"), &["tabs.read"], &[]))
            .unwrap()
            .len();
    let contents = manifest_len + 3 + 4;
    let at = bytes.len() - contents - 1;
    bytes[at] ^= 0x80;
    let error = check(&bytes, &Catalog).unwrap_err();
    assert!(error.contains("signature"), "{error}");
}

#[test]
fn a_package_signed_by_another_key_is_not_the_installed_plugin() {
    let theirs = package(
        &with_capabilities(base(ID, "1.0.0"), &["tabs.read"], &[]),
        &key(2),
        &[],
    );
    // Even with the digest recorded for it (a consistent rewrite of the records), the
    // pinned key refuses it.
    let installed = installed_for(&theirs, 1, "1.0.0");
    let error = verify_installed(&theirs, &installed, &Catalog)
        .err()
        .unwrap();
    assert!(error.contains("pinned"), "{error}");
}

#[test]
fn another_version_than_recorded_is_refused() {
    let bytes = signed();
    let installed = installed_for(&bytes, 1, "2.0.0");
    assert!(verify_installed(&bytes, &installed, &Catalog).is_err());
}

#[test]
fn a_manifest_the_browser_refuses_is_refused() {
    // Signed and well formed, but listing a capability the catalog does not have.
    let bytes = package(
        &with_capabilities(base(ID, "1.0.0"), &[], &[]),
        &key(1),
        &[],
    );
    assert!(check(&bytes, &Catalog).is_ok());
    let mut value = base(ID, "1.0.0");
    value["capabilities"] = json!({ "required": ["teleport"] });
    let bad = package(&value, &key(1), &[]);
    assert!(check(&bad, &Catalog).unwrap_err().contains("manifest"));
}

#[test]
fn a_file_the_manifest_names_must_be_there() {
    let mut value = base(ID, "1.0.0");
    value["contributes"] = json!({ "themes": [{ "id": "dusk", "file": "dusk.json" }] });
    let missing = package(&value, &key(1), &[]);
    assert!(check(&missing, &Catalog).unwrap_err().contains("dusk.json"));
    let present = package(&value, &key(1), &[("dusk.json", b"{}")]);
    assert!(check(&present, &Catalog).is_ok());
}

#[test]
fn hostile_layouts_are_refused_through_the_reader() {
    let manifest = serde_json::to_vec(&base(ID, "1.0.0")).unwrap();
    // Path traversal, symbolic-link-like names and duplicates cannot even be written;
    // the writer runs the reader's checks.
    for files in [
        vec![("plugin.json", &manifest[..]), ("../icon.png", b"PNG")],
        vec![("plugin.json", &manifest[..]), ("/etc/passwd.txt", b"x")],
        vec![
            ("plugin.json", &manifest[..]),
            ("icon.png", b"PNG"),
            ("icon.png", b"PNG"),
        ],
        vec![("plugin.json", &manifest[..]), ("ICON.png", b"PNG")],
        vec![("plugin.json", &manifest[..]), ("link", b"icon.png")],
    ] {
        assert!(write(&files).is_err(), "{files:?}");
    }
    // An oversized file or package is refused before its contents are looked at.
    let big = vec![0u8; MAX_FILE + 1];
    assert!(write(&[("plugin.json", &manifest[..]), ("big.txt", &big)]).is_err());
    let mut huge = signed();
    huge.resize(MAX_PACKAGE + 1, 0);
    assert!(check(&huge, &Catalog).is_err());
    // Trailing bytes after a valid package.
    let mut trailing = signed();
    trailing.push(0);
    assert!(check(&trailing, &Catalog).is_err());
}

#[test]
fn only_a_plugin_with_address_bar_rows_takes_its_row_icons() {
    let row = [0x89u8, b'P', b'N', b'G'];
    let extra: [(&str, &[u8]); 2] = [("icons/row.png", &row), ("notes/readme.txt", b"text")];
    let mut manifest = with_capabilities(base(ID, "1.0.0"), &["omnibox.keyword"], &[]);
    manifest["contributes"] = json!({ "omnibox": { "keyword": "fx" } });
    let bytes = package(&manifest, &key(1), &extra);
    let checked = check(&bytes, &Catalog).unwrap();
    let (icons, left) = row_icons(&checked);
    let paths: Vec<&str> = icons.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["icon.png", "icons/row.png"]);
    assert_eq!(icons[1].1, row);
    assert!(left.is_empty(), "{left:?}");

    let bytes = package(
        &with_capabilities(base(ID, "1.0.0"), &["tabs.read"], &[]),
        &key(1),
        &extra,
    );
    let checked = check(&bytes, &Catalog).unwrap();
    assert_eq!(row_icons(&checked), (Vec::new(), Vec::new()));
}
