//! Manifests and packages for the tests of consent and installation.

use crate::capabilities::Capability;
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
        Capability::from_name(name).is_some_and(Capability::reveals_browsing_data)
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

/// `value` with `capabilities` set to these lists, and what some of them need to be
/// listed: the scopes of `automation`, `page.rules` and `page.redirect`, a filter list
/// for `shield.lists`, a rule file for `page.rules`, a content script's style sheet
/// for `page.styles`, a content script's script for `page.scripts`, one for the page's
/// own world and `page.scripts` (in the same list) for `page.scripts.main`, the keyword
/// `tr` and `omnibox.keyword` (in the same list) for `omnibox.suggest`, the keyword `tr`
/// for `omnibox.keyword`, and
/// `page.rules` (in the same list) for `page.redirect`.
pub fn with_capabilities(mut value: Value, required: &[&str], optional: &[&str]) -> Value {
    let listed = |name: &str| required.contains(&name) || optional.contains(&name);
    let mut required = required.to_vec();
    let mut optional = optional.to_vec();
    for (needing, needed) in [
        ("page.redirect", "page.rules"),
        ("page.scripts.main", "page.scripts"),
        ("omnibox.suggest", "omnibox.keyword"),
    ] {
        if listed(needing) && !listed(needed) {
            if required.contains(&needing) {
                required.push(needed);
            } else {
                optional.push(needed);
            }
        }
    }
    value["capabilities"] = json!({ "required": required, "optional": optional });
    let mut scopes = serde_json::Map::new();
    if listed("automation") {
        scopes.insert(
            "automation".to_string(),
            json!({ "sites": ["shop.example", "*.shop.example"] }),
        );
    }
    if listed("page.rules") || listed("page.redirect") {
        scopes.insert("page.rules".to_string(), json!({ "sites": ["*"] }));
        value["contributes"]["rule_resources"] =
            json!([{ "id": "rules", "title": "Rules", "file": "rules.json", "enabled": true }]);
    }
    if listed("page.redirect") {
        scopes.insert(
            "page.redirect".to_string(),
            json!({ "sites": ["video.example"] }),
        );
    }
    if listed("shield.lists") {
        value["contributes"]["filter_lists"] =
            json!([{ "id": "ads", "title": "Ads and trackers", "file": "ads.txt" }]);
    }
    let mut content_scripts = Vec::new();
    if listed("page.styles") {
        content_scripts.push(json!(
            { "matches": ["https://*.news.example/*", "https://mail.example/*"], "css": ["dark.css"] }
        ));
    }
    if listed("page.scripts") || listed("page.scripts.main") {
        content_scripts.push(json!(
            { "matches": ["https://mail.example/*"], "js": ["translate.js"] }
        ));
    }
    if listed("page.scripts.main") {
        content_scripts.push(json!(
            { "matches": ["https://mail.example/*"], "js": ["hook.js"], "world": "MAIN" }
        ));
    }
    if listed("omnibox.keyword") || listed("omnibox.suggest") {
        value["contributes"]["omnibox"] = json!({ "keyword": "tr" });
    }
    if !content_scripts.is_empty() {
        value["contributes"]["content_scripts"] = Value::Array(content_scripts);
    }
    if !scopes.is_empty() {
        value["scopes"] = Value::Object(scopes);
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
