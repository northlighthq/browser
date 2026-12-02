//! Requests of a real plugin in a real `plugin-host` process: the request fixture
//! (`tools/e2e/fixtures/plugin-requests/`) sends `storage_get`, `config_get`, `notify`
//! and `storage_set` after every delivery and logs the replies it gets. Its store is
//! local: opened with what the browser read from its file, and handed back to be kept.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

mod common;

use common::{Run, host_dir};
use ipc::request::{CallResult, PluginRequest, Response};
use package::manifest::StorageMode;
use plugins::broker::Grants;
use plugins::capabilities::Capability;
use plugins::hosts::{Command, Output};
use plugins::supervisor::Timings;
use std::time::Duration;

const ID: &str = "org.example.e2e.requests";

/// The fixture's first call id, its `timer_set` when loaded; each delivery other than
/// a reply then sends four requests.
const FIRST: u32 = 1_000_000;

fn spec() -> plugins::supervisor::PluginSpec {
    plugins::unpacked::read(&common::requests_fixture_dir(), &common::Catalog)
        .unwrap()
        .spec
        .unwrap()
}

/// Waits for the reply to `call` that the plugin logged, and returns its JSON.
fn reply(run: &mut Run, call: u32) -> serde_json::Value {
    let needle = format!("\"d\":\"reply\",\"call\":{call},");
    let logged = run.wait(
        &format!("the reply to call {call}"),
        |o| matches!(o, Output::Log { plugin, text, .. } if plugin == ID && text.contains(&needle)),
    );
    let Output::Log { text, .. } = logged else {
        unreachable!()
    };
    serde_json::from_str(&text).unwrap()
}

#[test]
fn requests_are_answered_by_grant_and_the_store_outlives_the_host() {
    let timings = Timings {
        idle_unload: Duration::from_millis(1500),
        host_linger: Duration::from_millis(500),
        ..Timings::default()
    };
    let mut run = Run::start(host_dir(), timings);
    run.add(spec());
    // Nothing kept yet; until this, its store answers 423 (the supervisor's unit tests).
    run.send(Command::OpenStore(ID.to_string(), None));
    run.wake(ID, 1);
    run.released(ID, 1);
    let (first_host, _) = run.started();
    // Nothing kept yet, the settings' defaults, and no notices without `notify`.
    assert_eq!(
        reply(&mut run, FIRST)["result"]["ok"]["res"],
        "done",
        "timer_set"
    );
    assert_eq!(reply(&mut run, FIRST + 1)["result"]["err"]["code"], 404);
    assert_eq!(
        reply(&mut run, FIRST + 2)["result"]["ok"],
        serde_json::json!({ "res": "config", "config": { "greeting": "Hello", "loud": false } })
    );
    assert_eq!(reply(&mut run, FIRST + 3)["result"]["err"]["code"], 403);
    assert_eq!(
        reply(&mut run, FIRST + 4)["result"]["ok"]["res"],
        "done",
        "storage_set"
    );

    // Granted, the notice is handed to the browser, and its answer reaches the plugin.
    let grants = Grants {
        capabilities: [Capability::Notify].into(),
        net_hosts: Default::default(),
    };
    run.send(Command::SetGrants(ID.to_string(), grants));
    run.wake(ID, 2);
    run.released(ID, 2);
    let carried = run.wait("the notice handed to the browser", |o| {
        matches!(
            o,
            Output::Carry {
                request: PluginRequest::Notify { .. },
                ..
            }
        )
    });
    let Output::Carry { instance, call, .. } = carried else {
        unreachable!()
    };
    run.send(Command::Reply {
        instance,
        call,
        result: CallResult::Ok(Response::Done {}),
    });
    assert_eq!(reply(&mut run, call)["result"]["ok"]["res"], "done");

    // Idle: the instance is unloaded and the shared host exits; the next one reads what
    // the first stored.
    run.report(Some(ID), "unloaded (idle)");
    // The empty host exits after 0.5 s; a wake-up then needs a new one.
    std::thread::sleep(Duration::from_millis(1500));
    run.wake(ID, 3);
    run.released(ID, 3);
    let (second_host, _) = run.started();
    assert_ne!(first_host, second_host);
    let after = run.wait("the first storage_get after the restart", |o| {
        matches!(o, Output::Log { plugin, text, .. } if plugin == ID
            && text.contains(&format!("\"call\":{},", FIRST + 1)) && text.contains("\"value\""))
    });
    let Output::Log { text, .. } = after else {
        unreachable!()
    };
    let after: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        after["result"]["ok"],
        serde_json::json!({ "res": "value", "value": true })
    );

    // The changed store was handed back to the browser to be kept (2 s after the change).
    let persisted = run.wait(
        "the store handed back to be kept",
        |o| matches!(o, Output::Persist { plugin, mode: StorageMode::Local, .. } if plugin == ID),
    );
    let Output::Persist { bytes, .. } = persisted else {
        unreachable!()
    };
    assert!(String::from_utf8(bytes).unwrap().contains("\"seen\""));
}
