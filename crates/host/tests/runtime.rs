//! The real `plugin-host` running test modules: the ABI of `docs/plugins/host-api.md`
//! (section 1), its limits, and the scheduler's answers (`docs/plugins/ipc.md`,
//! section 4). The modules are written in the text format in each test.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

mod common;

use common::{Host, PATIENCE};
use ipc::codec::Attachment;
use ipc::delivery::DeliveryKind;
use ipc::messages::{BrowserMessage, HostMessage, LoadFailure, LogLevel, TrapKind};
use ipc::request::PluginRequest;
use std::time::Instant;

/// A request the guest may always make; 41 bytes.
const CONFIG_GET: &str = r#"{"call":10,"request":{"req":"config_get"}}"#;

/// A module with the host's ABI: every import, a bump allocator from 32 KiB, `nl_start`
/// and `nl_handle` running the given bodies, and `extra` fields (its memory among them).
fn module(start: &str, handle: &str, extra: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
            (import "nl" "nl_send" (func $send (param i32 i32 i32 i32) (result i32)))
            (import "nl" "nl_log" (func $log (param i32 i32 i32)))
            (import "nl" "nl_monotonic_ms" (func $monotonic (result i64)))
            (import "nl" "nl_wall_ms" (func $wall (result i64)))
            (import "nl" "nl_random" (func $random (param i32 i32)))
            (global $bump (mut i32) (i32.const 32768))
            (func (export "nl_alloc") (param $len i32) (result i32)
                (local $p i32)
                (local.set $p (global.get $bump))
                (global.set $bump (i32.add (global.get $bump) (local.get $len)))
                (local.get $p))
            (func (export "nl_start") (param $ptr i32) (param $len i32) (result i32)
                {start})
            (func (export "nl_handle")
                (param $ptr i32) (param $len i32) (param $data i32) (param $data_len i32)
                (result i32)
                {handle})
            {extra})"#
    ))
    .unwrap()
}

const MEMORY: &str = r#"(memory (export "memory") 1)"#;
const OK: &str = "(i32.const 0)";
const SPIN: &str = "(loop $spin (br $spin)) (i32.const 0)";

fn load(instance: u32, memory_mib: u32, fuel: u64, module: &[u8]) -> BrowserMessage {
    BrowserMessage::Load {
        instance,
        memory_mib,
        fuel,
        start: serde_json::from_str(
            r#"{"api":1,"granted":[],"config":{},"widgets":[],"theme":"light","reduced_motion":false,"locale":"en","reason":"event"}"#,
        )
        .unwrap(),
        attachment: Attachment::of(module).unwrap(),
    }
}

fn deliver(instance: u32, delivery: &str) -> BrowserMessage {
    serde_json::from_str(&format!(
        r#"{{"t":"deliver","instance":{instance},"delivery":{delivery}}}"#
    ))
    .unwrap()
}

const TIMER: &str = r#"{"d":"timer","timer":"tick"}"#;

/// Fuel no test invocation needs, except the ones that spin until it is gone.
const FUEL: u64 = 10_000_000;

/// Starts a host with two workers and the given number of instances it may load.
fn host(name: &str, workers: u32, inbox: u32, max_instances: Option<u32>) -> Host {
    let mut host = Host::start(name);
    let ready = host.init(workers, inbox, max_instances);
    let HostMessage::Ready { runtime, .. } = ready else {
        panic!("expected ready, got {ready:?}");
    };
    assert_eq!(runtime.name.as_str(), "wasmi");
    host
}

/// The next message that is not `usage`, which the host sends on its own schedule.
fn next(host: &mut Host) -> HostMessage {
    loop {
        match host.recv_message() {
            HostMessage::Usage { .. } => {}
            message => return message,
        }
    }
}

/// Loads `module` as `instance` and expects `loaded`.
fn loaded(host: &mut Host, instance: u32, fuel: u64, module: &[u8]) {
    host.send(&load(instance, 1, fuel, module), Some(module));
    assert_eq!(next(host), HostMessage::Loaded { instance });
}

fn load_failed(module: &[u8], memory_mib: u32, fuel: u64) -> LoadFailure {
    let mut host = host("load-failed", 1, 4, None);
    host.send(&load(1, memory_mib, fuel, module), Some(module));
    let message = next(&mut host);
    let HostMessage::LoadFailed {
        instance: 1,
        reason,
    } = message
    else {
        panic!("expected load_failed, got {message:?}");
    };
    // A failed load leaves the host running.
    host.send(&BrowserMessage::Ping { seq: 1 }, None);
    assert!(matches!(next(&mut host), HostMessage::Pong { seq: 1, .. }));
    reason
}

fn trap(instance: u32, kind: TrapKind) -> HostMessage {
    HostMessage::Trap {
        instance,
        kind,
        during: DeliveryKind::Timer,
    }
}

#[test]
fn loads_a_module_and_forwards_its_requests_after_loaded() {
    let data = format!(
        r#"(data (i32.const 0) "{}")"#,
        CONFIG_GET.replace('"', "\\\"")
    );
    let start = format!(
        "(drop (call $send (i32.const 0) (i32.const {}) (i32.const 0) (i32.const 0))) (i32.const 0)",
        CONFIG_GET.len()
    );
    // `nl_handle` logs the delivery it received.
    let handle = "(call $log (i32.const 1) (local.get $ptr) (local.get $len)) (i32.const 0)";
    let module = module(&start, handle, &format!("{MEMORY} {data}"));
    let mut host = host("forwards", 2, 4, None);
    loaded(&mut host, 1, FUEL, &module);
    assert_eq!(
        next(&mut host),
        HostMessage::Request {
            instance: 1,
            call: 10,
            request: PluginRequest::ConfigGet {},
            attachment: None,
        }
    );
    host.send(
        &deliver(
            1,
            r#"{"d":"reply","call":10,"result":{"ok":{"res":"done"}}}"#,
        ),
        None,
    );
    let HostMessage::Log {
        instance: 1,
        level: LogLevel::Info,
        text,
    } = next(&mut host)
    else {
        panic!("expected the guest's log");
    };
    let logged: serde_json::Value = serde_json::from_str(text.as_str()).unwrap();
    assert_eq!(
        logged,
        serde_json::json!({"d":"reply","call":10,"result":{"ok":{"res":"done"}}})
    );
    // The call was answered: a second reply to it breaks the protocol.
    host.send(
        &deliver(
            1,
            r#"{"d":"reply","call":10,"result":{"ok":{"res":"done"}}}"#,
        ),
        None,
    );
    // A worker finds the violation, so wait for the host to end before closing the
    // socket, which would let it end cleanly first.
    assert!(host.recv().is_none());
    let (_, status, stderr) = host.finish();
    assert!(!status.success());
    assert!(stderr.contains("protocol violation"), "{stderr}");
}

#[test]
fn reports_memory_and_fuel_in_usage() {
    let module = module(OK, OK, MEMORY);
    let mut host = host("usage", 1, 4, None);
    host.send(&load(1, 1, FUEL, &module), Some(&module));
    assert_eq!(host.recv_message(), HostMessage::Loaded { instance: 1 });
    let usage = host.recv_message();
    let HostMessage::Usage {
        instance: 1,
        memory_bytes,
        fuel_used,
    } = usage
    else {
        panic!("expected usage, got {usage:?}");
    };
    assert_eq!(memory_bytes, 65_536);
    assert!(fuel_used > 0 && fuel_used < FUEL, "{fuel_used}");
}

#[test]
fn pointers_outside_the_memory_trap_the_invocation_and_nothing_is_sent() {
    let past_end = "(i32.const 65530) (i32.const 7)";
    // -1 is 0xffff_ffff as a wasm32 address: the end wraps past 4 GiB.
    let wrapping = "(i32.const -1) (i32.const 2)";
    let data = format!(
        r#"(data (i32.const 0) "{}")"#,
        CONFIG_GET.replace('"', "\\\"")
    );
    let json = format!("(i32.const 0) (i32.const {})", CONFIG_GET.len());
    let handles = [
        format!("(call $log (i32.const 1) {past_end}) (i32.const 0)"),
        format!("(call $log (i32.const 1) {wrapping}) (i32.const 0)"),
        format!("(drop (call $send {past_end} (i32.const 0) (i32.const 0))) (i32.const 0)"),
        format!("(drop (call $send {wrapping} (i32.const 0) (i32.const 0))) (i32.const 0)"),
        // A valid message whose body lies outside the memory.
        format!("(drop (call $send {json} {past_end})) (i32.const 0)"),
    ];
    let mut host = host("bounds", 2, 4, None);
    for (instance, handle) in (1..).zip(&handles) {
        let module = module(OK, handle, &format!("{MEMORY} {data}"));
        loaded(&mut host, instance, FUEL, &module);
        host.send(&deliver(instance, TIMER), None);
        assert_eq!(
            next(&mut host),
            trap(instance, TrapKind::Memory),
            "{handle}"
        );
        // The instance is kept, and traps again.
        host.send(&deliver(instance, TIMER), None);
        assert_eq!(
            next(&mut host),
            trap(instance, TrapKind::Memory),
            "{handle}"
        );
    }
    host.send(&BrowserMessage::Ping { seq: 1 }, None);
    assert!(matches!(next(&mut host), HostMessage::Pong { seq: 1, .. }));
}

#[test]
fn a_module_importing_anything_else_fails_to_load_with_the_import_name() {
    let cases = [
        (r#"(import "nl" "nl_open" (func))"#, "nl.nl_open"),
        (
            r#"(import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32)))"#,
            "wasi_snapshot_preview1.fd_write",
        ),
        (
            r#"(import "env" "__rquickjs_host_now_us" (func (result i64)))"#,
            "env.__rquickjs_host_now_us",
        ),
        // A function the host offers, with another type.
        (
            r#"(import "nl" "nl_log" (func (param i32 i32)))"#,
            "nl.nl_log",
        ),
        (
            r#"(import "nl" "nl_random" (func (param i32 i32) (result i32)))"#,
            "nl.nl_random",
        ),
        // Memory, tables and globals are never imported.
        (r#"(import "nl" "memory" (memory 1))"#, "nl.memory"),
        (r#"(import "nl" "table" (table 1 funcref))"#, "nl.table"),
        (
            r#"(import "nl" "nl_wall_ms" (global i64))"#,
            "nl.nl_wall_ms",
        ),
    ];
    for (import, name) in cases {
        let wasm = wat::parse_str(format!(
            r#"(module (import "nl" "nl_monotonic_ms" (func (result i64))) {import})"#
        ))
        .unwrap();
        let reason = load_failed(&wasm, 1, FUEL);
        let LoadFailure::MissingImport { name: reported } = reason else {
            panic!("{import}: expected missing_import, got {reason:?}");
        };
        assert_eq!(reported.as_str(), name);
    }
}

#[test]
fn modules_without_the_abi_fail_to_load() {
    let no_handle = wat::parse_str(format!(
        r#"(module {MEMORY}
            (func (export "nl_alloc") (param i32) (result i32) (i32.const 0))
            (func (export "nl_start") (param i32 i32) (result i32) (i32.const 0)))"#
    ))
    .unwrap();
    let wrong_type = wat::parse_str(format!(
        r#"(module {MEMORY}
            (func (export "nl_alloc") (param i32) (result i32) (i32.const 0))
            (func (export "nl_start") (param i32 i32) (result i32) (i32.const 0))
            (func (export "nl_handle") (param i32 i32) (result i32) (i32.const 0)))"#
    ))
    .unwrap();
    let no_memory = module(OK, OK, "");
    let cases: [&[u8]; 5] = [
        b"\0asm\x01\0\0\0\x05",
        b"not wasm",
        &no_handle,
        &wrong_type,
        &no_memory,
    ];
    for wasm in cases {
        assert_eq!(load_failed(wasm, 1, FUEL), LoadFailure::InvalidModule {});
    }
}

#[test]
fn a_start_that_fails_or_traps_ends_the_load() {
    // `nl_start` returning non-zero, trapping, and running out of fuel.
    assert_eq!(
        load_failed(&module("(i32.const 1)", OK, MEMORY), 1, FUEL),
        LoadFailure::Trap {}
    );
    assert_eq!(
        load_failed(&module("unreachable", OK, MEMORY), 1, FUEL),
        LoadFailure::Trap {}
    );
    assert_eq!(
        load_failed(&module(SPIN, OK, MEMORY), 1, 100_000),
        LoadFailure::Fuel {}
    );
    // A memory larger than the limit from the start.
    let large = module(OK, OK, r#"(memory (export "memory") 17)"#);
    assert_eq!(load_failed(&large, 1, FUEL), LoadFailure::Memory {});
}

#[test]
fn running_out_of_fuel_traps_and_is_reported_with_the_delivery_kind() {
    // `nl_start` makes a call, so that a reply can trap too.
    let start = format!(
        "(drop (call $send (i32.const 0) (i32.const {}) (i32.const 0) (i32.const 0))) (i32.const 0)",
        CONFIG_GET.len()
    );
    let data = format!(
        r#"(data (i32.const 0) "{}")"#,
        CONFIG_GET.replace('"', "\\\"")
    );
    let module = module(&start, SPIN, &format!("{MEMORY} {data}"));
    let mut host = host("fuel", 1, 4, None);
    loaded(&mut host, 1, 100_000, &module);
    let HostMessage::Request { call: 10, .. } = next(&mut host) else {
        panic!("expected the guest's call");
    };
    host.send(&deliver(1, TIMER), None);
    assert_eq!(next(&mut host), trap(1, TrapKind::Fuel));
    // Each invocation gets its fuel anew, and the trap names its delivery's kind.
    host.send(
        &deliver(
            1,
            r#"{"d":"reply","call":10,"result":{"ok":{"res":"done"}}}"#,
        ),
        None,
    );
    assert_eq!(
        next(&mut host),
        HostMessage::Trap {
            instance: 1,
            kind: TrapKind::Fuel,
            during: DeliveryKind::Reply,
        }
    );
}

#[test]
fn growing_memory_past_the_limit_traps_as_memory() {
    // One MiB is 16 pages; the module has one and asks for 16 more.
    let handle = "(drop (memory.grow (i32.const 16))) (i32.const 0)";
    let module = module(OK, handle, MEMORY);
    let mut host = host("memory", 1, 4, None);
    loaded(&mut host, 1, FUEL, &module);
    host.send(&deliver(1, TIMER), None);
    assert_eq!(next(&mut host), trap(1, TrapKind::Memory));
    // Growing within the limit works.
    let within = module_growing(15);
    loaded(&mut host, 2, FUEL, &within);
    host.send(&deliver(2, TIMER), None);
    let HostMessage::Log {
        instance: 2, text, ..
    } = next(&mut host)
    else {
        panic!("expected the guest's log");
    };
    assert_eq!(text.as_str(), "grown");
}

/// A module whose `nl_handle` grows its memory by `pages` and logs "grown" if it could.
fn module_growing(pages: u32) -> Vec<u8> {
    let handle = format!(
        r#"(if (i32.ne (memory.grow (i32.const {pages})) (i32.const -1))
               (then (call $log (i32.const 1) (i32.const 0) (i32.const 5))))
           (i32.const 0)"#
    );
    module(
        OK,
        &handle,
        &format!(r#"{MEMORY} (data (i32.const 0) "grown")"#),
    )
}

#[test]
fn the_33rd_outstanding_call_is_refused_with_429() {
    // Sends calls 10 to 42, writing each id's two digits into the message, and returns
    // the first result that is not 0.
    let handle = format!(
        r#"(local $id i32) (local $result i32)
           (local.set $id (i32.const 10))
           (block $done
             (loop $next
               (i32.store8 (i32.const 8) (i32.add (i32.const 48) (i32.div_u (local.get $id) (i32.const 10))))
               (i32.store8 (i32.const 9) (i32.add (i32.const 48) (i32.rem_u (local.get $id) (i32.const 10))))
               (local.set $result
                 (call $send (i32.const 0) (i32.const {}) (i32.const 0) (i32.const 0)))
               (br_if $done (local.get $result))
               (local.set $id (i32.add (local.get $id) (i32.const 1)))
               (br_if $next (i32.le_u (local.get $id) (i32.const 42)))))
           (local.get $result)"#,
        CONFIG_GET.len()
    );
    let data = format!(
        r#"(data (i32.const 0) "{}")"#,
        CONFIG_GET.replace('"', "\\\"")
    );
    let module = module(OK, &handle, &format!("{MEMORY} {data}"));
    let mut host = host("outstanding", 1, 4, None);
    loaded(&mut host, 1, FUEL, &module);
    host.send(&deliver(1, TIMER), None);
    for call in 10..42 {
        assert_eq!(
            next(&mut host),
            HostMessage::Request {
                instance: 1,
                call,
                request: PluginRequest::ConfigGet {},
                attachment: None,
            }
        );
    }
    let HostMessage::Log {
        instance: 1,
        level: LogLevel::Error,
        text,
    } = next(&mut host)
    else {
        panic!("expected the host's log of the guest's error");
    };
    assert_eq!(text.as_str(), "nl_handle returned 429 for a timer delivery");
}

/// Pings until `f` accepts the running list, or fails after [`PATIENCE`].
fn ping_until(host: &mut Host, f: impl Fn(&[Option<ipc::messages::Running>]) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    for seq in 1.. {
        host.send(&BrowserMessage::Ping { seq }, None);
        let message = next(host);
        let HostMessage::Pong { running, .. } = &message else {
            panic!("expected pong, got {message:?}");
        };
        if f(running) {
            return;
        }
        assert!(Instant::now() < deadline, "last pong: {message:?}");
    }
}

/// Fuel that keeps a spinning invocation busy for a while in a debug build.
const LONG: u64 = 2_000_000_000;

#[test]
fn two_workers_run_two_instances_at_once_and_pong_lists_them() {
    let module = module(OK, SPIN, MEMORY);
    let mut host = host("workers", 2, 4, None);
    loaded(&mut host, 1, LONG, &module);
    loaded(&mut host, 2, LONG, &module);
    host.send(&deliver(1, TIMER), None);
    host.send(&deliver(2, TIMER), None);
    ping_until(&mut host, |running| {
        let mut ids: Vec<_> = running.iter().flatten().map(|r| r.instance).collect();
        ids.sort_unstable();
        running.len() == 2 && ids == [1, 2]
    });
    // Shutdown does not wait for the invocations.
    host.send(&BrowserMessage::Shutdown {}, None);
    let (_, status, stderr) = host.finish();
    assert!(status.success(), "{stderr}");
}

#[test]
fn a_full_inbox_answers_busy_with_the_delivery_kind() {
    let module = module(OK, SPIN, MEMORY);
    let mut host = host("busy", 1, 1, None);
    loaded(&mut host, 1, LONG, &module);
    host.send(&deliver(1, TIMER), None);
    ping_until(&mut host, |running| {
        running.len() == 1 && running[0].is_some()
    });
    // The worker runs the first delivery; the inbox holds one more.
    host.send(&deliver(1, TIMER), None);
    host.send(&deliver(1, TIMER), None);
    assert_eq!(
        next(&mut host),
        HostMessage::Busy {
            instance: 1,
            delivery_kind: DeliveryKind::Timer,
        }
    );
}

#[test]
fn a_dedicated_host_refuses_a_second_load() {
    let module = module(OK, OK, MEMORY);
    let mut host = host("dedicated", 1, 4, Some(1));
    loaded(&mut host, 1, FUEL, &module);
    host.send(&load(2, 1, FUEL, &module), Some(&module));
    let (_, status, stderr) = host.finish();
    assert!(!status.success());
    assert!(stderr.contains("protocol violation"), "{stderr}");
}

/// The guest's next `count` log lines.
fn logs(host: &mut Host, instance: u32, count: usize) -> Vec<String> {
    (0..count)
        .map(|_| match next(host) {
            HostMessage::Log {
                instance: i, text, ..
            } if i == instance => text.into_string(),
            other => panic!("expected a log line, got {other:?}"),
        })
        .collect()
}

#[test]
fn clocks_and_randomness_reach_the_guest() {
    // Logs "random" when 256 random bytes are not all zero, "wall" when the wall clock
    // is a whole second after 2026-01-01, and "monotonic" when the instance's clock
    // reads less than ten minutes.
    let handle = r#"
        (local $i i32) (local $any i32) (local $wall i64)
        (call $random (i32.const 1024) (i32.const 256))
        (loop $byte
          (local.set $any (i32.or (local.get $any)
            (i32.load8_u (i32.add (i32.const 1024) (local.get $i)))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br_if $byte (i32.lt_u (local.get $i) (i32.const 256))))
        (if (local.get $any)
          (then (call $log (i32.const 1) (i32.const 0) (i32.const 6))))
        (local.set $wall (call $wall))
        (if (i32.and
              (i64.eqz (i64.rem_u (local.get $wall) (i64.const 1000)))
              (i64.gt_u (local.get $wall) (i64.const 1767225600000)))
          (then (call $log (i32.const 1) (i32.const 7) (i32.const 4))))
        (if (i64.lt_u (call $monotonic) (i64.const 600000))
          (then (call $log (i32.const 1) (i32.const 12) (i32.const 9))))
        (i32.const 0)"#;
    let module = module(
        OK,
        handle,
        &format!(r#"{MEMORY} (data (i32.const 0) "random wall monotonic")"#),
    );
    let mut host = host("clocks", 1, 4, None);
    loaded(&mut host, 1, FUEL, &module);
    host.send(&deliver(1, TIMER), None);
    assert_eq!(logs(&mut host, 1, 3), ["random", "wall", "monotonic"]);
}

#[test]
fn asking_for_more_than_256_random_bytes_traps() {
    let handle = "(call $random (i32.const 1024) (i32.const 257)) (i32.const 0)";
    let module = module(OK, handle, MEMORY);
    let mut host = host("random", 1, 4, None);
    loaded(&mut host, 1, FUEL, &module);
    host.send(&deliver(1, TIMER), None);
    assert_eq!(next(&mut host), trap(1, TrapKind::Other));
}

#[test]
fn a_large_module_and_the_largest_response_body_reach_the_guest() {
    const FETCH: &str = r#"{"call":10,"request":{"req":"net_fetch","url":"https://api.example.org/v1","method":"GET","headers":[],"stream":false}}"#;
    let body = vec![7u8; ipc::limits::MAX_RESPONSE_BODY_BYTES as usize];
    // `nl_start` fetches; `nl_handle` logs "body" when the body has the full length
    // and its last byte is 7. The memory is 80 pages (5 MiB), with a 256 KiB data
    // segment above where the bump allocator puts the body.
    let start = format!(
        "(drop (call $send (i32.const 0) (i32.const {}) (i32.const 0) (i32.const 0))) (i32.const 0)",
        FETCH.len()
    );
    let handle = format!(
        r#"(if (i32.and
                 (i32.eq (local.get $data_len) (i32.const {}))
                 (i32.eq (i32.load8_u (i32.sub (i32.add (local.get $data) (local.get $data_len)) (i32.const 1)))
                         (i32.const 7)))
             (then (call $log (i32.const 1) (i32.const 512) (i32.const 4))))
           (i32.const 0)"#,
        body.len()
    );
    let segment = "x".repeat(256 * 1024);
    let module = module(
        &start,
        &handle,
        &format!(
            r#"(memory (export "memory") 80)
               (data (i32.const 0) "{}")
               (data (i32.const 512) "body")
               (data (i32.const 4718592) "{segment}")"#,
            FETCH.replace('"', "\\\"")
        ),
    );
    assert!(module.len() > 256 * 1024);
    let mut host = host("large", 1, 4, None);
    host.send(&load(1, 8, FUEL, &module), Some(&module));
    assert_eq!(next(&mut host), HostMessage::Loaded { instance: 1 });
    let HostMessage::Request { call: 10, .. } = next(&mut host) else {
        panic!("expected the guest's fetch");
    };
    let reply = BrowserMessage::Deliver {
        instance: 1,
        delivery: serde_json::from_str(
            r#"{"d":"reply","call":10,"result":{"ok":{"res":"net_response","status":200,"headers":[]}}}"#,
        )
        .unwrap(),
        attachment: Attachment::of(&body),
    };
    host.send(&reply, Some(&body));
    assert_eq!(logs(&mut host, 1, 1), ["body"]);
}

#[test]
fn an_unloaded_instance_is_gone_and_its_id_is_never_reused() {
    let module = module(OK, OK, MEMORY);
    let mut host = host("unload", 1, 4, None);
    loaded(&mut host, 1, FUEL, &module);
    host.send(
        &serde_json::from_str(r#"{"t":"unload","instance":1,"reason":"idle"}"#).unwrap(),
        None,
    );
    host.send(&load(1, 1, FUEL, &module), Some(&module));
    let (_, status, stderr) = host.finish();
    assert!(!status.success());
    assert!(stderr.contains("protocol violation"), "{stderr}");
}
