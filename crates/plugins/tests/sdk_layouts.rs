//! The browser's validator on the JavaScript SDK's output: every layout of the widget
//! files the SDK's golden tests expect (`sdk/js/test/fixtures/*.json`) must be accepted
//! as it is. The SDK's tests compare its output with the same files, so a layout the SDK
//! produces and the browser refuses fails one of the two.

use plugins::layout::{WidgetNode, validate};
use std::path::Path;

#[test]
fn every_layout_the_sdk_is_expected_to_produce_is_valid() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/js/test/fixtures");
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
    // The fixtures hold at least the weather widget's two sizes and two more widgets.
    assert!(
        layouts >= 4,
        "only {layouts} layouts found in {}",
        fixtures.display()
    );
}
