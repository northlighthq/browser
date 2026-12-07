//! The plugins with logic widgets in the repository load as unpacked plugins: the
//! end-to-end test's widget fixture (`tools/e2e/fixtures/widget-plugin/`) and the demo
//! (`tools/e2e/fixtures/demo-plugin/`: the built files of uqlock/devkit's
//! `examples/plugins/demo-counter`, built by the JavaScript SDK, whose own tests check
//! that build is current; copied from uqlock/browser commit 0b24f05d).
#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

mod common;

use ipc::events::EventKind;
use std::path::Path;

fn read(relative: &str) -> plugins::unpacked::Unpacked {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    plugins::unpacked::read(&dir, &common::Catalog)
        .unwrap_or_else(|e| panic!("{relative} does not load: {e}"))
}

#[test]
fn the_widget_fixture_loads_with_one_logic_widget_and_no_wake_up() {
    let unpacked = read("tools/e2e/fixtures/widget-plugin");
    let spec = unpacked.spec.unwrap();
    assert!(spec.wake.is_empty());
    assert_eq!(spec.logic_widgets, ["probe".to_string()].into());
    let ids: Vec<&str> = unpacked.widgets.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, ["probe"]);
    // Not placed by default: the end-to-end checks place it, so it never moves the
    // sidebar under the other checks.
    assert_eq!(unpacked.widgets[0].default_placement, None);
}

#[test]
fn the_new_tab_fixture_replaces_the_new_tab_page_with_a_logic_page_and_offers_a_tile() {
    let unpacked = read("tools/e2e/fixtures/newtab-plugin");
    assert_eq!(unpacked.manifest.replaces, ["new_tab_page"]);
    let spec = unpacked.spec.unwrap();
    assert_eq!(spec.logic_widgets, ["page".to_string()].into());
    let page = unpacked.widgets.iter().find(|w| w.id == "page").unwrap();
    assert_eq!(
        page.sizes_in("newtab.page"),
        [ipc::delivery::SizeClass::Page]
    );
    let tile = unpacked.widgets.iter().find(|w| w.id == "tile").unwrap();
    assert!(!tile.logic && tile.default_placement.is_none());
    // Its layouts are what the new tab page draws: no controls, so both render.
    for (_, layout) in &tile.layouts {
        let resolved = plugins::resolve::resolve(
            layout,
            &plugins::resolve::Context {
                data: None,
                config: &serde_json::json!({}),
                now_ms: 0.0,
                utc_offset_minutes: 0,
            },
        );
        plugins::newtab::render(&resolved).unwrap();
    }
}

#[test]
fn the_new_tab_fixture_spreads_its_settings_over_categories_and_pages() {
    let unpacked = read("tools/e2e/fixtures/newtab-plugin");
    let schema = unpacked.settings.unwrap();
    let categories: Vec<(&str, Vec<&str>)> = schema
        .categories
        .iter()
        .map(|c| {
            (
                c.title.as_str(),
                c.pages.iter().map(|p| p.id.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        categories,
        [
            ("The page", vec!["greeting", "tiles"]),
            ("Opening", vec!["focus"])
        ]
    );
    let pages: Vec<(&str, Option<&str>)> = schema
        .settings
        .iter()
        .map(|s| (s.key.as_str(), s.page.as_deref()))
        .collect();
    assert_eq!(
        pages,
        [
            ("greeting", Some("greeting")),
            ("tiles", Some("tiles")),
            ("focus_search", Some("focus"))
        ]
    );
}

#[test]
fn the_demo_loads_with_its_counter_placed_at_the_top_of_the_sidebar() {
    let unpacked = read("tools/e2e/fixtures/demo-plugin");
    let spec = unpacked.spec.unwrap();
    assert_eq!(spec.logic_widgets, ["counter".to_string()].into());
    assert!(!spec.wake.contains(&EventKind::TabCreated));
    let counter = &unpacked.widgets[0];
    assert!(counter.logic);
    assert_eq!(
        counter
            .default_placement
            .as_ref()
            .map(|(p, s)| (p.as_str(), plugins::widgets::size_name(*s))),
        Some(("sidebar.top", "s"))
    );
}
