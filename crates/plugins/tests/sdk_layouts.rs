//! The browser's validator on the JavaScript SDK's output: every layout of the widget
//! files the SDK's golden tests expect must be accepted as it is. The SDK lives in
//! uqlock/devkit; `fixtures/sdk/` holds copies of its `sdk/js/test/fixtures/*.json`
//! (from uqlock/browser commit 0b24f05d, before the SDK moved). The SDK's tests compare
//! its output with those files, so when they change there, copy them here: a layout the
//! SDK produces and the browser refuses then fails this test.

use plugins::layout::{WidgetNode, validate};
use std::path::Path;

#[test]
fn every_layout_the_sdk_is_expected_to_produce_is_valid() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk");
    let entries = std::fs::read_dir(&fixtures)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", fixtures.display()));
    let mut layouts = 0;
    for entry in entries {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let file: serde_json::Value = serde_json::from_str(&text).unwrap();
        let sizes = file["layouts"]
            .as_object()
            .unwrap_or_else(|| panic!("{}: no layouts", path.display()));
        assert!(!sizes.is_empty(), "{}: no layouts", path.display());
        for (size, layout) in sizes {
            let node: WidgetNode = serde_json::from_value(layout.clone())
                .unwrap_or_else(|e| panic!("{} ({size}): {e}", path.display()));
            if let Err(e) = validate(&node) {
                panic!("{} ({size}): {e}", path.display());
            }
            layouts += 1;
        }
    }
    // The whole widget files, against the manifest a plugin would pair each with: its
    // data source declared, no logic.
    for entry in std::fs::read_dir(&fixtures).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let id = value["id"].as_str().unwrap().to_string();
        let sources: Vec<String> = value["data"]
            .as_str()
            .map(str::to_string)
            .into_iter()
            .collect();
        let declared = plugins::widgets::Declared {
            id: &id,
            has_logic: false,
            data_sources: &sources,
        };
        if let Err(e) = plugins::widgets::parse(&bytes, &declared) {
            panic!("{}: {e}", path.display());
        }
    }
    // The fixtures hold at least the weather widget's two sizes and two more widgets.
    assert!(
        layouts >= 4,
        "only {layouts} layouts found in {}",
        fixtures.display()
    );
}
