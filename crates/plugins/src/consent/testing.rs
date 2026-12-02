//! Manifests and packages for the tests of consent and installation.

use crate::capabilities::{Capability, Grade};
use crate::events::{EventKind, KindRules, Requirement};
use crate::pieces::Piece;
use package::container::{sign, write};
use package::key::SigningKey;
use package::manifest::{Manifest, Vocabulary, parse};
use serde_json::{Value, json};

/// The catalogs of this crate; menus and hotkeys, which are the browser's, take anything.
pub struct Catalog;

impl Vocabulary for Catalog {
    fn is_capability(&self, name: &str) -> bool {
        Capability::from_name(name).is_some()
    }
    fn reveals_browsing_data(&self, name: &str) -> bool {
        Capability::from_name(name).is_some_and(|c| c.grade() >= Grade::High)
    }
    fn is_event_kind(&self, kind: &str) -> bool {
        EventKind::ALL
            .iter()
            .any(|k| k.name() == kind && matches!(k.requirement(), Requirement::Capability(_)))
    }
    fn is_menu_context(&self, _: &str) -> bool {
        true
    }
    fn check_when(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn check_hotkey(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn is_piece(&self, name: &str) -> bool {
        Piece::from_name(name).is_some()
    }
}

/// A plugin manifest with logic and nothing else, as JSON.
pub fn base(id: &str, version: &str) -> Value {
    json!({
        "manifest_version": 1,
        "id": id,
        "name": "Tab counter",
        "version": version,
        "api": 1,
        "description": "Counts tabs.",
        "publisher": { "name": "Example Org" },
        "icon": "icon.png",
        "logic": { "module": "logic.wasm" }
    })
}

/// `value` with `capabilities` set to these lists.
pub fn with_capabilities(mut value: Value, required: &[&str], optional: &[&str]) -> Value {
    value["capabilities"] = json!({ "required": required, "optional": optional });
    if required.contains(&"automation") || optional.contains(&"automation") {
        value["scopes"] = json!({ "automation": { "sites": ["shop.example", "*.shop.example"] } });
    }
    value
}

pub fn manifest(value: &Value) -> Manifest {
    parse(&serde_json::to_vec(value).unwrap(), &Catalog).unwrap()
}

/// A signing key from a fixed seed.
pub fn key(n: u8) -> SigningKey {
    SigningKey::from_seed(&[n; 32])
}

/// A package of `manifest` with its icon and module, signed with `key`, plus `extra`
/// files.
pub fn package(value: &Value, key: &SigningKey, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let manifest = serde_json::to_vec(value).unwrap();
    let mut files: Vec<(&str, &[u8])> = vec![
        ("plugin.json", &manifest),
        ("icon.png", b"PNG"),
        ("logic.wasm", b"\0asm"),
    ];
    files.extend_from_slice(extra);
    sign(&write(&files).unwrap(), key).unwrap()
}
