//! Requests carried out by the supervisor or handed on: each granted, not granted,
//! over its rate and over its quota, with an injected clock.

use super::*;
use crate::capabilities::Capability;
use crate::gesture::token_from;
use ipc::delivery::OmniboxMode;
use ipc::names::{Key, StorageKey, Token};
use ipc::request::{Method, NotifyAction};
use package::manifest::StorageMode;
use serde_json::json;

fn key(s: &str) -> Key {
    Key::new(s).unwrap()
}

fn skey(s: &str) -> StorageKey {
    StorageKey::new(s).unwrap()
}

fn value(v: serde_json::Value) -> Json {
    Json::new(v).unwrap()
}

fn grant(w: &mut World, plugin: &str, capabilities: &[Capability], hosts: &[&str]) {
    let grants = Grants {
        capabilities: capabilities.iter().copied().collect(),
        net_hosts: hosts.iter().map(|h| h.to_string()).collect(),
    };
    let out = w.sup.set_grants(plugin, grants, w.now);
    w.run(out);
}

/// A loaded A and its host.
fn loaded() -> (World, HostId, InstanceId) {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    // Acknowledge the waking batch so the instance can go idle later.
    let out = w.sup.message(
        host,
        HostMessage::Ack {
            instance,
            batch: w.batch,
        },
        w.now,
    );
    w.run(out);
    (w, host, instance)
}

/// Sends `request` as call `call` and returns what followed.
fn ask(
    w: &mut World,
    host: HostId,
    instance: InstanceId,
    call: u32,
    request: PluginRequest,
) -> Vec<Action> {
    w.msg(
        host,
        HostMessage::Request {
            instance,
            call,
            request,
            attachment: None,
        },
    )
}

fn code(out: &[Action]) -> Option<ErrorCode> {
    match reply(out) {
        Some(CallResult::Err(e)) => Some(e.code),
        _ => None,
    }
}

fn carried(out: &[Action]) -> Option<(Carrier, PluginRequest)> {
    out.iter().find_map(|a| match a {
        Action::Carry {
            carrier, request, ..
        } => Some((*carrier, request.clone())),
        _ => None,
    })
}

/// Answers every carried request with `done`, so calls do not pile up.
fn answer_carried(w: &mut World, instance: InstanceId, out: &[Action]) {
    for a in out {
        if let Action::Carry { call, .. } = a {
            let next = w.sup.reply(
                instance,
                *call,
                CallResult::Ok(Response::Done {}),
                None,
                w.now,
            );
            w.run(next);
        }
    }
}

fn deliveries(out: &[Action]) -> Vec<Delivery> {
    out.iter()
        .filter_map(|a| match a {
            Action::Send {
                message: BrowserMessage::Deliver { delivery, .. },
                ..
            } => Some(delivery.clone()),
            _ => None,
        })
        .collect()
}

fn set(k: &str, v: serde_json::Value) -> PluginRequest {
    PluginRequest::StorageSet {
        key: skey(k),
        value: value(v),
    }
}

fn get(k: &str) -> PluginRequest {
    PluginRequest::StorageGet { key: skey(k) }
}

#[test]
fn storage_needs_no_grant_and_answers_with_values() {
    let (mut w, host, instance) = loaded();
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, get("a"))),
        Some(ErrorCode::NotFound)
    );
    let out = ask(&mut w, host, instance, 2, set("a", json!({"n": [1, 2]})));
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    let out = ask(&mut w, host, instance, 3, get("a"));
    assert_eq!(
        reply(&out),
        Some(CallResult::Ok(Response::Value {
            value: value(json!({"n": [1, 2]}))
        }))
    );
    let out = ask(
        &mut w,
        host,
        instance,
        4,
        PluginRequest::StorageList {
            prefix: None,
            after: None,
            limit: 10,
        },
    );
    assert!(
        matches!(reply(&out), Some(CallResult::Ok(Response::Keys { ref keys, more: false })) if keys.len() == 1)
    );
    let out = ask(
        &mut w,
        host,
        instance,
        5,
        PluginRequest::StorageDelete { key: skey("a") },
    );
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    assert_eq!(
        code(&ask(&mut w, host, instance, 6, get("a"))),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn the_store_outlives_the_instance_and_its_host() {
    let (mut w, host, instance) = loaded();
    ask(&mut w, host, instance, 1, set("count", json!(3)));
    // Idle: unloaded, and the shared host exits once empty.
    w.advance(Duration::from_secs(31));
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    w.advance(Duration::from_secs(11));
    assert!(w.sup.host_of(A).is_none());
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    let out = ask(&mut w, host, instance, 1, get("count"));
    assert_eq!(
        reply(&out),
        Some(CallResult::Ok(Response::Value {
            value: value(json!(3))
        }))
    );
}

#[test]
fn storage_over_the_quota_gets_507_and_over_its_rate_429() {
    let (mut w, host, instance) = loaded();
    // The test plugin's quota is 1 MiB: sixteen values of 62 KiB fit, a seventeenth does not.
    let big = "x".repeat(62 * 1024);
    let mut codes = Vec::new();
    for i in 0..17 {
        let out = ask(&mut w, host, instance, i, set(&format!("k{i}"), json!(big)));
        codes.push(code(&out));
    }
    assert!(codes[..16].iter().all(Option::is_none), "{codes:?}");
    assert_eq!(codes[16], Some(ErrorCode::Quota));
    // 200 storage requests at once pass (their own bucket), the 201st is limited.
    let (mut w, host, instance) = loaded();
    for i in 0..STORAGE_PER_SECOND {
        let out = ask(&mut w, host, instance, i, get("k"));
        assert_eq!(code(&out), Some(ErrorCode::NotFound), "request {i}");
    }
    let out = ask(&mut w, host, instance, 999, get("k"));
    assert_eq!(code(&out), Some(ErrorCode::RateLimited));
    w.now += Duration::from_millis(5);
    let out = ask(&mut w, host, instance, 1000, get("k"));
    assert_eq!(
        code(&out),
        Some(ErrorCode::NotFound),
        "a token came back after 5 ms"
    );
}

#[test]
fn every_other_request_draws_from_the_general_bucket() {
    let (mut w, host, instance) = loaded();
    for i in 0..REQUEST_BURST {
        let out = ask(&mut w, host, instance, i, PluginRequest::ConfigGet {});
        assert!(
            matches!(reply(&out), Some(CallResult::Ok(Response::Config { .. }))),
            "{i}"
        );
    }
    let out = ask(&mut w, host, instance, 9999, PluginRequest::ConfigGet {});
    assert_eq!(code(&out), Some(ErrorCode::RateLimited));
    // Storage has its own bucket, untouched by the burst.
    let out = ask(&mut w, host, instance, 10_000, get("k"));
    assert_eq!(code(&out), Some(ErrorCode::NotFound));
}

#[test]
fn a_sealed_store_is_locked_until_opened() {
    let mut w = World::new();
    let spec = PluginSpec {
        storage: package::manifest::Storage {
            mode: StorageMode::Sealed,
            quota_mib: 1,
        },
        ..spec("org.example.sealed", HostKind::Shared)
    };
    w.sup.add_plugin(spec, Grants::default()).unwrap();
    w.wake("org.example.sealed");
    let host = w.sup.host_of("org.example.sealed").unwrap();
    let instance = w.instance_of("org.example.sealed");
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, get("a"))),
        Some(ErrorCode::Locked)
    );
    assert_eq!(
        code(&ask(&mut w, host, instance, 2, set("a", json!(1)))),
        Some(ErrorCode::Locked)
    );
    let mut kept = crate::store::Store::new(1);
    kept.set(&skey("a"), value(json!("kept"))).unwrap();
    let bytes = kept.encode().unwrap();
    w.sup.open_store("org.example.sealed", Some(&bytes));
    let out = ask(&mut w, host, instance, 3, get("a"));
    assert_eq!(
        reply(&out),
        Some(CallResult::Ok(Response::Value {
            value: value(json!("kept"))
        }))
    );
}

#[test]
fn stopping_a_plugin_writes_its_store_at_once_unless_it_was_uninstalled() {
    use ipc::messages::UnloadReason;
    let id = "org.example.local";
    for reason in [
        UnloadReason::Idle,
        UnloadReason::Governor,
        UnloadReason::Disabled,
        UnloadReason::Revoked,
        UnloadReason::Uninstalled,
        UnloadReason::Failed,
    ] {
        let mut w = World::new();
        let spec = PluginSpec {
            storage: package::manifest::Storage {
                mode: StorageMode::Local,
                quota_mib: 1,
            },
            ..spec(id, HostKind::Shared)
        };
        w.sup.add_plugin(spec, Grants::default()).unwrap();
        w.sup.open_store(id, None);
        w.wake(id);
        let host = w.sup.host_of(id).unwrap();
        let instance = w.instance_of(id);
        ask(&mut w, host, instance, 1, set("a", json!(1)));
        let persisted = |out: &[Action]| {
            out.iter()
                .any(|a| matches!(a, Action::Persist { plugin, .. } if plugin == id))
        };
        let out = w.sup.stop_plugin(id, reason, w.now);
        assert_eq!(
            persisted(&out),
            reason != UnloadReason::Uninstalled,
            "{reason:?}: the change is written before the plugin can be added again"
        );
        w.run(out);
        assert!(
            !persisted(&w.advance(Duration::from_secs(10))),
            "{reason:?}: written at most once"
        );
        assert!(
            !persisted(&w.sup.flush_stores()),
            "{reason:?}: nothing is left to write at exit"
        );
    }
}

#[test]
fn kept_stores_are_written_two_seconds_after_the_last_change_and_session_ones_never() {
    let mut w = World::new();
    for (id, mode) in [
        ("org.example.local", StorageMode::Local),
        ("org.example.session", StorageMode::Session),
    ] {
        let spec = PluginSpec {
            storage: package::manifest::Storage { mode, quota_mib: 1 },
            ..spec(id, HostKind::Shared)
        };
        w.sup.add_plugin(spec, Grants::default()).unwrap();
        w.sup.open_store(id, None);
        w.wake(id);
        let host = w.sup.host_of(id).unwrap();
        let instance = w.instance_of(id);
        ask(&mut w, host, instance, 1, set("a", json!(1)));
        ask(&mut w, host, instance, 2, set("b", json!(2)));
    }
    let persisted = |out: &[Action]| -> Vec<(String, StorageMode)> {
        out.iter()
            .filter_map(|a| match a {
                Action::Persist { plugin, mode, .. } => Some((plugin.clone(), *mode)),
                _ => None,
            })
            .collect()
    };
    assert!(persisted(&w.advance(Duration::from_millis(1999))).is_empty());
    let out = w.advance(Duration::from_millis(1));
    assert_eq!(
        persisted(&out),
        [("org.example.local".to_string(), StorageMode::Local)]
    );
    let Some(Action::Persist { bytes, .. }) =
        out.iter().find(|a| matches!(a, Action::Persist { .. }))
    else {
        unreachable!()
    };
    let back = crate::store::Store::decode(bytes, 1024 * 1024).unwrap();
    assert_eq!(
        back.get(&skey("a")),
        Ok(Response::Value {
            value: value(json!(1))
        })
    );
    assert_eq!(
        back.get(&skey("b")),
        Ok(Response::Value {
            value: value(json!(2))
        })
    );
    assert!(
        persisted(&w.advance(Duration::from_secs(10))).is_empty(),
        "written once"
    );
}

#[test]
fn config_get_answers_the_current_values_and_changes_reach_a_loaded_instance() {
    let (mut w, host, instance) = loaded();
    let out = ask(&mut w, host, instance, 1, PluginRequest::ConfigGet {});
    assert_eq!(
        reply(&out),
        Some(CallResult::Ok(Response::Config {
            config: value(json!({}))
        }))
    );
    let out = w.sup.set_config(A, value(json!({"city": "Oslo"})), w.now);
    assert_eq!(
        deliveries(&out),
        [Delivery::ConfigChanged {
            config: value(json!({"city": "Oslo"}))
        }]
    );
    let out = ask(&mut w, host, instance, 2, PluginRequest::ConfigGet {});
    assert_eq!(
        reply(&out),
        Some(CallResult::Ok(Response::Config {
            config: value(json!({"city": "Oslo"}))
        }))
    );
    // The same values again change nothing.
    assert!(
        w.sup
            .set_config(A, value(json!({"city": "Oslo"})), w.now)
            .is_empty()
    );
}

fn timer_set(name: &str, after_ms: u64, every_ms: Option<u64>) -> PluginRequest {
    PluginRequest::TimerSet {
        timer: key(name),
        after_ms,
        every_ms,
    }
}

#[test]
fn a_timer_fires_and_wakes_an_unloaded_plugin() {
    let (mut w, host, instance) = loaded();
    let out = ask(
        &mut w,
        host,
        instance,
        1,
        timer_set("tick", 60_000, Some(60_000)),
    );
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    // Idle for 30 s: unloaded; the timer is the browser's and keeps running.
    w.advance(Duration::from_secs(31));
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    let out = w.advance(Duration::from_secs(29));
    assert_eq!(w.sup.state(A), Some(State::Loaded), "the timer woke it");
    assert!(deliveries(&out).contains(&Delivery::Timer { timer: key("tick") }));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Send {
            message: BrowserMessage::Load { start, .. },
            ..
        } if start.reason == WakeReason::Timer
    )));
    // And again a minute later.
    let out = w.advance(Duration::from_secs(60));
    assert!(deliveries(&out).contains(&Delivery::Timer { timer: key("tick") }));
}

#[test]
fn timers_are_a_minute_at_least_unless_a_widget_is_visible() {
    let (mut w, host, instance) = loaded();
    let out = ask(
        &mut w,
        host,
        instance,
        1,
        timer_set("fast", 1_000, Some(1_000)),
    );
    assert_eq!(code(&out), Some(ErrorCode::Invalid));
    w.sup.set_visible(A, true);
    let out = ask(
        &mut w,
        host,
        instance,
        2,
        timer_set("fast", 1_000, Some(1_000)),
    );
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    let out = w.advance(Duration::from_secs(1));
    assert!(deliveries(&out).contains(&Delivery::Timer { timer: key("fast") }));
    // Hidden: the next one comes a minute later, not a second.
    w.sup.set_visible(A, false);
    let out = w.advance(Duration::from_secs(1));
    assert!(deliveries(&out).contains(&Delivery::Timer { timer: key("fast") }));
    for _ in 0..59 {
        let out = w.advance(Duration::from_secs(1));
        assert!(!deliveries(&out).contains(&Delivery::Timer { timer: key("fast") }));
    }
}

#[test]
fn a_plugin_has_at_most_sixteen_timers_and_clearing_one_stops_it() {
    let (mut w, host, instance) = loaded();
    for i in 0..16 {
        let out = ask(
            &mut w,
            host,
            instance,
            i,
            timer_set(&format!("t{i}"), 60_000, None),
        );
        assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})), "{i}");
    }
    let out = ask(&mut w, host, instance, 16, timer_set("t16", 60_000, None));
    assert_eq!(code(&out), Some(ErrorCode::Quota));
    for i in 0..16 {
        ask(
            &mut w,
            host,
            instance,
            100 + i,
            PluginRequest::TimerClear {
                timer: key(&format!("t{i}")),
            },
        );
    }
    let out = w.advance(Duration::from_secs(61));
    assert!(
        !deliveries(&out)
            .iter()
            .any(|d| matches!(d, Delivery::Timer { .. }))
    );
}

fn notify(text: &str, command: Option<&str>) -> PluginRequest {
    PluginRequest::Notify {
        text: Text::new(text).unwrap(),
        actions: command.map(|c| {
            List::new(vec![NotifyAction {
                command: key(c),
                title: Text::new("Open").unwrap(),
            }])
            .unwrap()
        }),
    }
}

#[test]
fn notices_need_notify_one_per_ten_seconds_and_declared_commands() {
    let (mut w, host, instance) = loaded();
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, notify("hi", None))),
        Some(ErrorCode::Denied)
    );
    grant(&mut w, A, &[Capability::Notify], &[]);
    let out = ask(&mut w, host, instance, 2, notify("hi", Some("open")));
    assert!(matches!(
        carried(&out),
        Some((Carrier::Browser, PluginRequest::Notify { .. }))
    ));
    answer_carried(&mut w, instance, &out);
    let out = ask(&mut w, host, instance, 3, notify("again", None));
    assert_eq!(code(&out), Some(ErrorCode::RateLimited));
    w.now += Duration::from_secs(10);
    let out = ask(
        &mut w,
        host,
        instance,
        4,
        notify("undeclared", Some("delete-all")),
    );
    assert_eq!(code(&out), Some(ErrorCode::Invalid));
    let out = ask(&mut w, host, instance, 5, notify("later", None));
    assert!(carried(&out).is_some());
}

#[test]
fn tab_and_workspace_requests_need_their_grades_and_keep_their_rates() {
    let (mut w, host, instance) = loaded();
    let open = || PluginRequest::TabOpen {
        url: Text::new("https://example.org/").unwrap(),
        workspace: None,
        background: true,
    };
    let reads = [
        PluginRequest::TabsList {
            workspace: None,
            after: None,
        },
        PluginRequest::TabGet { tab: 1 },
    ];
    for request in reads
        .iter()
        .cloned()
        .chain([open(), PluginRequest::TabClose { tab: 1 }])
    {
        assert_eq!(
            code(&ask(&mut w, host, instance, 1, request)),
            Some(ErrorCode::Denied)
        );
    }
    assert_eq!(
        code(&ask(
            &mut w,
            host,
            instance,
            1,
            PluginRequest::WorkspacesList {}
        )),
        Some(ErrorCode::Denied)
    );
    grant(
        &mut w,
        A,
        &[
            Capability::TabsRead,
            Capability::TabsWrite,
            Capability::WorkspacesRead,
            Capability::WorkspacesWrite,
        ],
        &[],
    );
    for request in reads {
        let out = ask(&mut w, host, instance, 2, request);
        assert!(matches!(carried(&out), Some((Carrier::Browser, _))));
        answer_carried(&mut w, instance, &out);
    }
    // Ten tabs opened per minute.
    for i in 0..10 {
        let out = ask(&mut w, host, instance, 10 + i, open());
        assert!(carried(&out).is_some(), "{i}");
        answer_carried(&mut w, instance, &out);
    }
    assert_eq!(
        code(&ask(&mut w, host, instance, 30, open())),
        Some(ErrorCode::RateLimited)
    );
    // Sixty tab changes per minute.
    for i in 0..60 {
        let out = ask(
            &mut w,
            host,
            instance,
            100 + i,
            PluginRequest::TabPin {
                tab: 1,
                pinned: true,
            },
        );
        assert!(carried(&out).is_some(), "{i}");
        answer_carried(&mut w, instance, &out);
    }
    let out = ask(
        &mut w,
        host,
        instance,
        200,
        PluginRequest::TabMute {
            tab: 1,
            muted: true,
        },
    );
    assert_eq!(code(&out), Some(ErrorCode::RateLimited));
    // Thirty workspace changes per minute.
    for i in 0..30 {
        let out = ask(
            &mut w,
            host,
            instance,
            300 + i,
            PluginRequest::GroupCreate { tab: 1 },
        );
        assert!(carried(&out).is_some(), "{i}");
        answer_carried(&mut w, instance, &out);
    }
    let out = ask(
        &mut w,
        host,
        instance,
        400,
        PluginRequest::WorkspaceCreate {
            name: Text::new("W").unwrap(),
        },
    );
    assert_eq!(code(&out), Some(ErrorCode::RateLimited));
    // A minute later each window has room again.
    w.now += Duration::from_secs(60);
    let out = ask(&mut w, host, instance, 500, open());
    assert!(carried(&out).is_some());
}

#[test]
fn theme_changes_need_the_grant_and_keep_their_rate() {
    let (mut w, host, instance) = loaded();
    let apply = || PluginRequest::ThemeApply {
        theme: Text::new("org.example.a.night").unwrap(),
    };
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, apply())),
        Some(ErrorCode::Denied)
    );
    grant(&mut w, A, &[Capability::ThemeApply], &[]);
    // Ten per minute, carried by the browser, which checks the theme is the plugin's.
    for i in 0..10 {
        let out = ask(&mut w, host, instance, 10 + i, apply());
        assert!(matches!(carried(&out), Some((Carrier::Browser, _))), "{i}");
        answer_carried(&mut w, instance, &out);
    }
    assert_eq!(
        code(&ask(&mut w, host, instance, 30, apply())),
        Some(ErrorCode::RateLimited)
    );
    w.now += Duration::from_secs(60);
    let out = ask(&mut w, host, instance, 40, apply());
    assert!(carried(&out).is_some());
    answer_carried(&mut w, instance, &out);
    // Revoked: refused again.
    grant(&mut w, A, &[], &[]);
    assert_eq!(
        code(&ask(&mut w, host, instance, 50, apply())),
        Some(ErrorCode::Denied)
    );
}

#[test]
fn page_messages_and_posts_need_page_scripts_and_posts_keep_their_rate() {
    let (mut w, host, instance) = loaded();
    let message = || PageMessage {
        tab: 4,
        frame: Text::new("8E3C1F0A9B2D4E5F6A7B8C9D0E1F2A3B").unwrap(),
        origin: Text::new("https://mail.example").unwrap(),
        data: Text::new("{\"n\":1}").unwrap(),
    };
    let post = || PluginRequest::PagePost {
        tab: 4,
        frame: None,
        data: Text::new("hello").unwrap(),
    };
    // Without the grant a message is dropped and reported, and a post refused.
    let out = w.sup.page_message(A, message(), w.now);
    let out = w.run(out);
    assert!(deliveries(&out).is_empty());
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, post())),
        Some(ErrorCode::Denied)
    );
    grant(&mut w, A, &[Capability::PageScripts], &[]);
    let out = w.sup.page_message(A, message(), w.now);
    let out = w.run(out);
    assert!(deliveries(&out).iter().any(|d| matches!(
        d,
        Delivery::PageMessage { tab: 4, origin, data, .. }
            if origin.as_str() == "https://mail.example" && data.as_str() == "{\"n\":1}"
    )));
    // A message for a plugin the supervisor does not know is ignored.
    assert!(
        w.sup
            .page_message("org.example.unknown", message(), w.now)
            .is_empty()
    );
    // Fifty posts a second, carried by the browser, which checks the tab and frame.
    for i in 0..50 {
        let out = ask(&mut w, host, instance, 10 + i, post());
        assert!(matches!(carried(&out), Some((Carrier::Browser, _))), "{i}");
        answer_carried(&mut w, instance, &out);
    }
    assert_eq!(
        code(&ask(&mut w, host, instance, 70, post())),
        Some(ErrorCode::RateLimited)
    );
    w.now += Duration::from_secs(1);
    let out = ask(&mut w, host, instance, 80, post());
    assert!(carried(&out).is_some());
    answer_carried(&mut w, instance, &out);
    // Revoked: messages stop and posts are refused.
    grant(&mut w, A, &[], &[]);
    let out = w.sup.page_message(A, message(), w.now);
    let out = w.run(out);
    assert!(deliveries(&out).is_empty());
    assert_eq!(
        code(&ask(&mut w, host, instance, 90, post())),
        Some(ErrorCode::Denied)
    );
}

fn gesture(n: u8) -> Token {
    token_from([n; 18]).unwrap()
}

#[test]
fn clipboard_writes_need_the_grant_and_a_fresh_gesture_of_the_plugins_own() {
    let (mut w, host, instance) = loaded();
    let write = |token: Token| PluginRequest::ClipboardWrite {
        text: Text::new("copied").unwrap(),
        gesture: token,
    };
    let out = w
        .sup
        .command(A, key("open"), Default::default(), gesture(1), w.now);
    let out = w.run(out);
    assert!(
        deliveries(&out)
            .iter()
            .any(|d| matches!(d, Delivery::Command { gesture: g, .. } if *g == gesture(1)))
    );
    // Not granted: 403 before the gesture is looked at, and the token is not used up.
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, write(gesture(1)))),
        Some(ErrorCode::Denied)
    );
    grant(&mut w, A, &[Capability::ClipboardWrite], &[]);
    let out = ask(&mut w, host, instance, 2, write(gesture(1)));
    assert!(matches!(
        carried(&out),
        Some((Carrier::Browser, PluginRequest::ClipboardWrite { .. }))
    ));
    answer_carried(&mut w, instance, &out);
    // Used once.
    assert_eq!(
        code(&ask(&mut w, host, instance, 3, write(gesture(1)))),
        Some(ErrorCode::Denied)
    );
    // Another plugin's token, or one never minted.
    let out = w
        .sup
        .command(B, key("open"), Default::default(), gesture(2), w.now);
    w.run(out);
    assert_eq!(
        code(&ask(&mut w, host, instance, 4, write(gesture(2)))),
        Some(ErrorCode::Denied)
    );
    // Too old.
    let out = w
        .sup
        .command(A, key("open"), Default::default(), gesture(3), w.now);
    w.run(out);
    w.now += Duration::from_secs(2);
    assert_eq!(
        code(&ask(&mut w, host, instance, 5, write(gesture(3)))),
        Some(ErrorCode::Denied)
    );
    // settings_open follows the same rule without a grant.
    let out = w
        .sup
        .command(A, key("open"), Default::default(), gesture(4), w.now);
    w.run(out);
    let out = ask(
        &mut w,
        host,
        instance,
        6,
        PluginRequest::SettingsOpen {
            gesture: gesture(4),
        },
    );
    assert!(matches!(
        carried(&out),
        Some((Carrier::Browser, PluginRequest::SettingsOpen { .. }))
    ));
    answer_carried(&mut w, instance, &out);
    let out = ask(
        &mut w,
        host,
        instance,
        7,
        PluginRequest::SettingsOpen {
            gesture: gesture(4),
        },
    );
    assert_eq!(code(&out), Some(ErrorCode::Denied));
}

#[test]
fn a_command_the_plugin_does_not_declare_is_never_delivered() {
    let (mut w, _, _) = loaded();
    let out = w
        .sup
        .command(A, key("delete-all"), Default::default(), gesture(1), w.now);
    assert!(deliveries(&out).is_empty());
}

#[test]
fn a_command_wakes_an_unloaded_plugin() {
    let mut w = World::new();
    let out = w
        .sup
        .command(A, key("open"), Default::default(), gesture(1), w.now);
    let out = w.run(out);
    assert_eq!(w.sup.state(A), Some(State::Loaded));
    assert!(
        deliveries(&out)
            .iter()
            .any(|d| matches!(d, Delivery::Command { .. }))
    );
}

fn fetch(url: &str) -> PluginRequest {
    PluginRequest::NetFetch {
        url: Text::new(url).unwrap(),
        method: Method::Get,
        headers: List::default(),
        stream: false,
    }
}

#[test]
fn fetches_need_the_host_six_at_once_and_sixty_a_minute() {
    let (mut w, host, instance) = loaded();
    let url = "https://api.example.org/v1";
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, fetch(url))),
        Some(ErrorCode::Denied)
    );
    grant(&mut w, A, &[], &["api.example.org"]);
    assert_eq!(
        code(&ask(
            &mut w,
            host,
            instance,
            1,
            fetch("https://other.example.org/")
        )),
        Some(ErrorCode::Denied)
    );
    for call in 10..16 {
        let out = ask(&mut w, host, instance, call, fetch(url));
        assert!(
            matches!(carried(&out), Some((Carrier::Network, _))),
            "{call}"
        );
    }
    assert_eq!(
        code(&ask(&mut w, host, instance, 16, fetch(url))),
        Some(ErrorCode::RateLimited)
    );
    // One finishes: a seventh may start.
    let out = w.sup.reply(
        instance,
        10,
        CallResult::Ok(Response::NetResponse {
            status: 200,
            headers: List::default(),
        }),
        Some(Arc::from(&b"{}"[..])),
        w.now,
    );
    assert!(matches!(
        out.as_slice(),
        [Action::Send {
            message: BrowserMessage::Deliver {
                attachment: Some(_),
                ..
            },
            attachment: Some(_),
            ..
        }]
    ));
    assert!(carried(&ask(&mut w, host, instance, 17, fetch(url))).is_some());
    // Sixty per minute in all.
    for call in 11..18 {
        w.sup.reply(
            instance,
            call,
            CallResult::Ok(Response::Done {}),
            None,
            w.now,
        );
    }
    let mut started = 7;
    let mut call = 100;
    while started < FETCHES_PER_MINUTE {
        let out = ask(&mut w, host, instance, call, fetch(url));
        assert!(carried(&out).is_some(), "fetch {started}");
        w.sup.reply(
            instance,
            call,
            CallResult::Ok(Response::Done {}),
            None,
            w.now,
        );
        started += 1;
        call += 1;
    }
    assert_eq!(
        code(&ask(&mut w, host, instance, call, fetch(url))),
        Some(ErrorCode::RateLimited)
    );
}

#[test]
fn streamed_fetches_are_not_available_and_canceling_answers_499() {
    let (mut w, host, instance) = loaded();
    grant(&mut w, A, &[], &["api.example.org"]);
    let streamed = PluginRequest::NetFetch {
        url: Text::new("https://api.example.org/").unwrap(),
        method: Method::Get,
        headers: List::default(),
        stream: true,
    };
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, streamed)),
        Some(ErrorCode::Unavailable)
    );
    ask(&mut w, host, instance, 2, fetch("https://api.example.org/"));
    let out = ask(
        &mut w,
        host,
        instance,
        3,
        PluginRequest::NetCancel { call: 2 },
    );
    assert!(
        out.iter()
            .any(|a| matches!(a, Action::CancelFetch { call: 2, .. }))
    );
    let replies: Vec<(u32, CallResult)> = deliveries(&out)
        .into_iter()
        .filter_map(|d| match d {
            Delivery::Reply { call, result } => Some((call, result)),
            _ => None,
        })
        .collect();
    assert!(
        matches!(&replies[..], [(2, CallResult::Err(e)), (3, CallResult::Ok(Response::Done {}))] if e.code == ErrorCode::Canceled)
    );
    // The canceled fetch's late result is dropped.
    let late = w
        .sup
        .reply(instance, 2, CallResult::Ok(Response::Done {}), None, w.now);
    assert!(late.is_empty());
}

#[test]
fn unloading_cancels_running_fetches_and_drops_late_results() {
    let (mut w, host, instance) = loaded();
    grant(&mut w, A, &[], &["api.example.org"]);
    ask(&mut w, host, instance, 7, fetch("https://api.example.org/"));
    let out = w
        .sup
        .unload_plugin(A, ipc::messages::UnloadReason::Disabled, w.now);
    assert!(
        out.iter()
            .any(|a| matches!(a, Action::CancelFetch { call: 7, instance: i } if *i == instance))
    );
    let late = w
        .sup
        .reply(instance, 7, CallResult::Ok(Response::Done {}), None, w.now);
    assert!(late.is_empty());
}

#[test]
fn a_plugin_with_outstanding_calls_is_not_unloaded_as_idle() {
    let (mut w, host, instance) = loaded();
    grant(&mut w, A, &[Capability::TabsRead], &[]);
    ask(&mut w, host, instance, 1, PluginRequest::TabGet { tab: 1 });
    w.advance(Duration::from_secs(60));
    assert_eq!(w.sup.state(A), Some(State::Loaded));
    let out = w
        .sup
        .reply(instance, 1, CallResult::Ok(Response::Done {}), None, w.now);
    w.run(out);
    w.advance(Duration::from_secs(31));
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
}

#[test]
fn requests_not_carried_out_yet_are_answered_503() {
    let (mut w, host, instance) = loaded();
    grant(
        &mut w,
        A,
        &Capability::ALL
            .iter()
            .copied()
            .filter(|c| c.grade() < crate::capabilities::Grade::Sensitive)
            .collect::<Vec<_>>(),
        &[],
    );
    for request in [
        PluginRequest::HistoryQuery {
            text: None,
            limit: 5,
        },
        PluginRequest::EventsSet {
            kinds: List::default(),
        },
    ] {
        assert_eq!(
            code(&ask(&mut w, host, instance, 1, request)),
            Some(ErrorCode::Unavailable)
        );
    }
}

#[test]
fn the_download_list_needs_downloads_read_and_is_carried_to_the_browser() {
    let (mut w, host, instance) = loaded();
    let list = || PluginRequest::DownloadsList {};
    grant(
        &mut w,
        A,
        &[Capability::TabsRead, Capability::TabsUrls],
        &[],
    );
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, list())),
        Some(ErrorCode::Denied)
    );
    grant(&mut w, A, &[Capability::DownloadsRead], &[]);
    let out = ask(&mut w, host, instance, 2, list());
    assert_eq!(carried(&out), Some((Carrier::Browser, list())));
}

#[test]
fn a_call_id_given_twice_or_a_33rd_outstanding_call_kills_the_host() {
    let (mut w, host, instance) = loaded();
    grant(&mut w, A, &[Capability::TabsRead], &[]);
    ask(&mut w, host, instance, 1, PluginRequest::TabGet { tab: 1 });
    let out = ask(&mut w, host, instance, 1, PluginRequest::TabGet { tab: 1 });
    assert_eq!(killed(&out), [host]);

    let (mut w, host, instance) = loaded();
    grant(&mut w, A, &[Capability::TabsRead], &[]);
    for call in 0..32 {
        let out = ask(
            &mut w,
            host,
            instance,
            call,
            PluginRequest::TabGet { tab: 1 },
        );
        assert!(killed(&out).is_empty());
    }
    let out = ask(&mut w, host, instance, 32, PluginRequest::TabGet { tab: 1 });
    assert_eq!(killed(&out), [host]);
}

#[test]
fn more_than_a_hundred_refused_requests_in_a_minute_fail_the_plugin() {
    let (mut w, host, instance) = loaded();
    for call in 0..MAX_REFUSED_PER_MINUTE as u32 {
        let out = ask(&mut w, host, instance, call, notify("denied", None));
        assert_eq!(code(&out), Some(ErrorCode::Denied));
        assert_eq!(w.sup.state(A), Some(State::Loaded), "{call}");
    }
    ask(&mut w, host, instance, 999, notify("denied", None));
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    assert!(w.log.iter().any(
        |a| matches!(a, Action::Report { text, .. } if text.contains("refused within a minute"))
    ));
}

#[test]
fn log_lines_are_limited_in_the_browser_and_the_drop_is_reported() {
    let (mut w, host, instance) = loaded();
    let line = |text: &str| HostMessage::Log {
        instance,
        level: LogLevel::Info,
        text: Text::new(text).unwrap(),
    };
    let mut logged = 0;
    for i in 0..60 {
        let out = w.msg(host, line(&format!("line {i}")));
        logged += out
            .iter()
            .filter(|a| matches!(a, Action::Log { .. }))
            .count();
    }
    assert_eq!(logged, LOG_LINES_PER_SECOND as usize);
    w.now += Duration::from_secs(1);
    let out = w.msg(host, line("after"));
    assert!(out.iter().any(
        |a| matches!(a, Action::Report { text, .. } if text.starts_with("10 log lines dropped"))
    ));
    assert!(
        out.iter()
            .any(|a| matches!(a, Action::Log { text, .. } if text == "after"))
    );
}

#[test]
fn a_reply_too_late_for_its_instance_is_dropped() {
    let (mut w, host, instance) = loaded();
    grant(&mut w, A, &[Capability::TabsRead], &[]);
    ask(&mut w, host, instance, 1, PluginRequest::TabGet { tab: 1 });
    let out = w
        .sup
        .unload_plugin(A, ipc::messages::UnloadReason::Disabled, w.now);
    w.run(out);
    assert!(
        w.sup
            .reply(instance, 1, CallResult::Ok(Response::Done {}), None, w.now)
            .is_empty()
    );
    // An instance that never existed.
    assert!(
        w.sup
            .reply(12345, 1, CallResult::Ok(Response::Done {}), None, w.now)
            .is_empty()
    );
}

#[test]
fn a_local_store_is_locked_until_the_browser_read_its_file() {
    let mut w = World::new();
    let spec = PluginSpec {
        storage: package::manifest::Storage {
            mode: StorageMode::Local,
            quota_mib: 1,
        },
        ..spec("org.example.local", HostKind::Shared)
    };
    w.sup.add_plugin(spec, Grants::default()).unwrap();
    w.wake("org.example.local");
    let host = w.sup.host_of("org.example.local").unwrap();
    let instance = w.instance_of("org.example.local");
    // Written now, it would replace the file with an empty store.
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, set("a", json!(1)))),
        Some(ErrorCode::Locked)
    );
    // A file that is not a store keeps it locked, and says so.
    let out = w
        .sup
        .open_store("org.example.local", Some(b"{\"version\":9,\"entries\":[]}"));
    assert!(
        out.iter()
            .any(|a| matches!(a, Action::Report { text, .. } if text.contains("stays locked")))
    );
    assert_eq!(
        code(&ask(&mut w, host, instance, 2, get("a"))),
        Some(ErrorCode::Locked)
    );
    w.sup.open_store("org.example.local", None);
    assert_eq!(
        code(&ask(&mut w, host, instance, 3, get("a"))),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn a_command_delivers_the_context_the_browser_built_unchanged() {
    let (mut w, _host, _instance) = loaded();
    let context = ipc::delivery::CommandContext {
        link_url: Some(Text::new("https://example.org/a").unwrap()),
        tab_id: Some(4),
        ..Default::default()
    };
    let out = w
        .sup
        .command(A, key("open"), context.clone(), gesture(1), w.now);
    let out = w.run(out);
    assert!(
        deliveries(&out)
            .iter()
            .any(|d| matches!(d, Delivery::Command { context: c, .. } if *c == context))
    );
}

/// Wakes `plugin` and acknowledges its waking batch; returns its host and instance.
fn wake_loaded(w: &mut World, plugin: &str) -> (HostId, InstanceId) {
    w.wake(plugin);
    let host = w.sup.host_of(plugin).unwrap();
    let instance = w.instance_of(plugin);
    let out = w.sup.message(
        host,
        HostMessage::Ack {
            instance,
            batch: w.batch,
        },
        w.now,
    );
    w.run(out);
    (host, instance)
}

/// The plugin a carried request was handed on for.
fn carried_for(out: &[Action]) -> Option<String> {
    out.iter().find_map(|a| match a {
        Action::Carry { plugin, .. } => Some(plugin.clone()),
        _ => None,
    })
}

#[test]
fn one_plugins_grant_never_answers_another_in_the_same_host() {
    let mut w = World::new();
    let (host_a, a) = wake_loaded(&mut w, A);
    let (host_b, b) = wake_loaded(&mut w, B);
    assert_eq!(host_a, host_b, "both run in the shared host");
    grant(&mut w, A, &[Capability::Notify], &[]);
    // The same call id from both instances: each is judged by its own plugin's grants.
    let out = ask(&mut w, host_b, b, 1000003, notify("from b", None));
    assert_eq!(code(&out), Some(ErrorCode::Denied));
    assert_eq!(carried_for(&out), None);
    let out = ask(&mut w, host_a, a, 1000003, notify("from a", None));
    assert_eq!(carried_for(&out).as_deref(), Some(A));
    answer_carried(&mut w, a, &out);
    // A's notice window is A's own: B is still refused for the grant, not the rate.
    let out = ask(&mut w, host_b, b, 1000004, notify("from b", None));
    assert_eq!(code(&out), Some(ErrorCode::Denied));
}

#[test]
fn a_new_instance_is_judged_by_the_plugins_grants_of_the_moment() {
    let mut w = World::new();
    let (host, first) = wake_loaded(&mut w, A);
    grant(&mut w, A, &[Capability::Notify], &[]);
    let out = ask(&mut w, host, first, 1000003, notify("granted", None));
    assert!(carried(&out).is_some());
    answer_carried(&mut w, first, &out);
    grant(&mut w, A, &[], &[]);
    let out = w.sup.unload_plugin(A, UnloadReason::Idle, w.now);
    w.run(out);
    // Woken again: a new instance, counting its calls from the start again, holds what
    // the plugin holds now, not what the old instance had.
    w.now += Duration::from_secs(11);
    let (host, second) = wake_loaded(&mut w, A);
    assert_ne!(first, second);
    let out = ask(&mut w, host, second, 1000003, notify("revoked", None));
    assert_eq!(code(&out), Some(ErrorCode::Denied));
    // Granted while unloaded, the next instance holds it from its first request.
    let out = w.sup.unload_plugin(A, UnloadReason::Idle, w.now);
    w.run(out);
    grant(&mut w, A, &[Capability::Notify], &[]);
    let (host, third) = wake_loaded(&mut w, A);
    let out = ask(&mut w, host, third, 1000003, notify("granted again", None));
    assert_eq!(carried_for(&out).as_deref(), Some(A));
}

#[test]
fn a_request_of_a_retired_instance_is_neither_answered_nor_carried() {
    let mut w = World::new();
    let (host, old) = wake_loaded(&mut w, A);
    let out = w.sup.unload_plugin(A, UnloadReason::Idle, w.now);
    w.run(out);
    let (_, new) = wake_loaded(&mut w, A);
    assert_ne!(old, new);
    grant(&mut w, A, &[Capability::Notify], &[]);
    let out = ask(&mut w, host, old, 1000003, notify("late", None));
    assert_eq!(reply(&out), None);
    assert_eq!(carried(&out), None);
}

#[test]
fn grants_for_a_plugin_that_was_never_added_change_nothing() {
    let mut w = World::new();
    let (host, a) = wake_loaded(&mut w, A);
    for other in ["org.example.a.other", "org.example", "ORG.EXAMPLE.A", ""] {
        grant(&mut w, other, &[Capability::Notify], &[]);
    }
    let out = ask(&mut w, host, a, 1, notify("hi", None));
    assert_eq!(code(&out), Some(ErrorCode::Denied));
}

#[test]
fn a_stopped_plugin_added_again_holds_only_the_grants_it_is_added_with() {
    let mut w = World::new();
    grant(&mut w, A, &[Capability::Notify], &[]);
    let out = w.sup.stop_plugin(A, UnloadReason::Disabled, w.now);
    w.run(out);
    w.sup
        .add_plugin(spec(A, HostKind::Shared), Grants::default())
        .unwrap();
    let (host, a) = wake_loaded(&mut w, A);
    let out = ask(&mut w, host, a, 1000003, notify("hi", None));
    assert_eq!(code(&out), Some(ErrorCode::Denied));
}

#[test]
fn prefix_input_needs_omnibox_keyword_and_live_input_needs_omnibox_suggest() {
    let (mut w, _host, _instance) = loaded();
    let typed = || Text::new("2+2").unwrap();
    let delivered = |w: &mut World, input: u32, mode: OmniboxMode| {
        let out = w.sup.omnibox_input(A, input, typed(), mode, w.now);
        let out = w.run(out);
        deliveries(&out).iter().any(|d| {
            matches!(d, Delivery::OmniboxInput { input: i, mode: m, .. } if *i == input && *m == mode)
        })
    };
    // Each mode needs its own capability, and holding one never carries the other.
    let modes = [OmniboxMode::Keyword, OmniboxMode::Prefix, OmniboxMode::Live];
    let cases: [(&[Capability], [bool; 3]); 4] = [
        (&[], [false, false, false]),
        (&[Capability::OmniboxKeyword], [true, true, false]),
        (&[Capability::OmniboxSuggest], [false, false, true]),
        (
            &[Capability::OmniboxKeyword, Capability::OmniboxSuggest],
            [true, true, true],
        ),
    ];
    let mut input = 0;
    for (granted, expected) in cases {
        grant(&mut w, A, granted, &[]);
        for (mode, expected) in modes.into_iter().zip(expected) {
            input += 1;
            assert_eq!(
                delivered(&mut w, input, mode),
                expected,
                "{granted:?} {mode:?}"
            );
        }
    }
}

#[test]
fn keyword_input_and_suggestions_need_omnibox_keyword_and_answers_keep_their_rate() {
    let (mut w, host, instance) = loaded();
    let typed = || Text::new("rust lang").unwrap();
    let answer = |input: u32| PluginRequest::OmniboxSuggestions {
        input,
        rows: List::new(vec![ipc::request::SuggestionRow {
            title: Text::new("Rust").unwrap(),
            detail: None,
            icon: None,
            score: None,
            key: Some(key("rust")),
            url: None,
        }])
        .unwrap(),
    };
    // Without the grant input is dropped and reported, and an answer refused.
    let out = w
        .sup
        .omnibox_input(A, 1, typed(), OmniboxMode::Keyword, w.now);
    let out = w.run(out);
    assert!(deliveries(&out).is_empty());
    assert_eq!(
        code(&ask(&mut w, host, instance, 1, answer(1))),
        Some(ErrorCode::Denied)
    );
    grant(&mut w, A, &[Capability::OmniboxKeyword], &[]);
    let out = w
        .sup
        .omnibox_input(A, 2, typed(), OmniboxMode::Keyword, w.now);
    let out = w.run(out);
    assert!(deliveries(&out).iter().any(|d| matches!(
        d,
        Delivery::OmniboxInput { input: 2, text, mode: OmniboxMode::Keyword }
            if text.as_str() == "rust lang"
    )));
    assert!(
        w.sup
            .omnibox_input(
                "org.example.unknown",
                3,
                typed(),
                OmniboxMode::Keyword,
                w.now
            )
            .is_empty()
    );
    // Twenty answers a second, carried by the browser, which drops stale ones.
    for i in 0..20 {
        let out = ask(&mut w, host, instance, 10 + i, answer(2));
        assert!(matches!(carried(&out), Some((Carrier::Browser, _))), "{i}");
        answer_carried(&mut w, instance, &out);
    }
    assert_eq!(
        code(&ask(&mut w, host, instance, 40, answer(2))),
        Some(ErrorCode::RateLimited)
    );
    w.now += Duration::from_secs(1);
    let out = ask(&mut w, host, instance, 50, answer(2));
    assert!(carried(&out).is_some());
    answer_carried(&mut w, instance, &out);
    // Revoked: input stops and answers are refused.
    grant(&mut w, A, &[], &[]);
    let out = w
        .sup
        .omnibox_input(A, 4, typed(), OmniboxMode::Keyword, w.now);
    let out = w.run(out);
    assert!(deliveries(&out).is_empty());
    assert_eq!(
        code(&ask(&mut w, host, instance, 60, answer(4))),
        Some(ErrorCode::Denied)
    );
}
