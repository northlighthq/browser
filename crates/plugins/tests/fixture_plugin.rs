//! The end-to-end test's fixture plugin (`tools/e2e/fixtures/plugin/`): its committed
//! module is its text-format source compiled, and its directory loads as an unpacked
//! plugin. `UPDATE_FIXTURES=1` rewrites `logic.wasm` from `logic.wat`.
#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

mod common;

use ipc::events::EventKind;
use plugins::placement::HostKind;

#[test]
fn the_committed_module_is_the_compiled_source() {
    let dir = common::fixture_dir();
    let compiled = wat::parse_file(dir.join("logic.wat")).unwrap();
    let wasm = dir.join("logic.wasm");
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&wasm, &compiled).unwrap();
    }
    let committed = std::fs::read(&wasm).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e} (UPDATE_FIXTURES=1 writes it)",
            wasm.display()
        )
    });
    assert!(
        committed == compiled,
        "{} is not logic.wat compiled; run with UPDATE_FIXTURES=1",
        wasm.display()
    );
}

#[test]
fn the_fixture_loads_as_an_ordinary_plugin_woken_by_new_tabs_only() {
    let unpacked = plugins::unpacked::read(&common::fixture_dir(), &common::Catalog).unwrap();
    let spec = unpacked.spec.unwrap();
    assert_eq!(spec.kind, HostKind::Shared);
    assert_eq!(spec.wake, [EventKind::TabCreated].into());
    let subscribed: Vec<&str> = unpacked
        .manifest
        .events
        .iter()
        .map(|e| e.kind.as_str())
        .collect();
    assert_eq!(subscribed, ["tab.created", "tab.closed"]);
}
