//! The real `plugin-host-js` running JavaScript modules: the ABI of
//! `docs/plugins/host-api.md` (section 1.1), what the engine refuses (code from
//! anywhere but the module's source), and how limits end an invocation. The modules are
//! written in each test; the SDK's widget runtime has its own fixture (`widget_*`).
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

mod common;

use common::Host;
use ipc::codec::Attachment;
use ipc::delivery::DeliveryKind;
use ipc::messages::{BrowserMessage, HostLimits, HostMessage, LoadFailure, LogLevel, TrapKind};
use ipc::request::PluginRequest;
use serde_json::{Value, json};

/// Fuel that `init`'s hint (3 million per millisecond) turns into a 50 ms deadline.
const FUEL: u64 = 150_000_000;
/// Fuel for half a second.
const PATIENT_FUEL: u64 = 1_500_000_000;

const START: &str = r#"{"api":1,"granted":[],"config":{},"widgets":[],"theme":"light","reduced_motion":false,"locale":"en","reason":"event"}"#;

const TIMER: &str = r#"{"d":"timer","timer":"tick"}"#;

fn load(memory_mib: u32, fuel: u64, module: &[u8]) -> BrowserMessage {
    BrowserMessage::Load {
        instance: 1,
        memory_mib,
        fuel,
        start: serde_json::from_str(START).unwrap(),
        attachment: Attachment::of(module).unwrap(),
    }
}

fn deliver(delivery: &str) -> BrowserMessage {
    serde_json::from_str(&format!(
        r#"{{"t":"deliver","instance":1,"delivery":{delivery}}}"#
    ))
    .unwrap()
}

/// A JavaScript host after `init` with the only limits it accepts.
fn host(name: &str) -> Host {
    let mut host = Host::start_js(name);
    let ready = host.init(1, 4, Some(1));
    let HostMessage::Ready { runtime, .. } = ready else {
        panic!("expected ready, got {ready:?}");
    };
    assert_eq!(runtime.name.as_str(), "quickjs-ng");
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

/// A host with `source` loaded as instance 1.
fn loaded(name: &str, source: &str) -> Host {
    loaded_with(name, source, FUEL)
}

fn loaded_with(name: &str, source: &str, fuel: u64) -> Host {
    let mut host = host(name);
    host.send(&load(4, fuel, source.as_bytes()), Some(source.as_bytes()));
    assert_eq!(next(&mut host), HostMessage::Loaded { instance: 1 });
    host
}

fn load_failed(module: &[u8], memory_mib: u32) -> LoadFailure {
    let mut host = host("load-failed");
    host.send(&load(memory_mib, FUEL, module), Some(module));
    let message = next(&mut host);
    let HostMessage::LoadFailed {
        instance: 1,
        reason,
    } = message
    else {
        panic!("expected load_failed, got {message:?}");
    };
    reason
}

/// The text of the next log line.
fn log(host: &mut Host) -> String {
    match next(host) {
        HostMessage::Log { text, .. } => text.as_str().to_string(),
        other => panic!("expected a log line, got {other:?}"),
    }
}

/// A module whose `handle` runs `body` on every delivery.
fn on_delivery(body: &str) -> String {
    format!("export function start() {{}}\nexport function handle(json, data) {{\n{body}\n}}\n")
}

/// Delivers a timer and expects the host to report a trap of `kind` during it.
fn traps(name: &str, body: &str, kind: TrapKind) {
    // Every other limit gets a deadline it cannot reach first, even on a loaded machine.
    let fuel = if kind == TrapKind::Fuel {
        FUEL
    } else {
        10 * PATIENT_FUEL
    };
    let mut host = loaded_with(name, &on_delivery(body), fuel);
    host.send(&deliver(TIMER), None);
    assert_eq!(
        next(&mut host),
        HostMessage::Trap {
            instance: 1,
            kind,
            during: DeliveryKind::Timer,
        }
    );
    // The host keeps serving after a trap.
    host.send(&BrowserMessage::Ping { seq: 7 }, None);
    assert!(matches!(next(&mut host), HostMessage::Pong { seq: 7, .. }));
}

#[test]
fn start_and_handle_get_the_json_and_requests_reach_the_browser() {
    let source = r#"
        let started;
        export function start(json) { started = JSON.parse(json); }
        export function handle(json, data) {
            const delivery = JSON.parse(json);
            const sent = nl.send(JSON.stringify({ call: 4, request: { req: "config_get" } }));
            nl.log(1, `${started.locale} ${delivery.d} ${delivery.timer} ${data === undefined} ${sent}`);
        }
    "#;
    let mut host = loaded("abi", source);
    host.send(&deliver(TIMER), None);
    let HostMessage::Request { call, request, .. } = next(&mut host) else {
        panic!("expected the request first");
    };
    assert_eq!(call, 4);
    assert!(matches!(request, PluginRequest::ConfigGet {}));
    assert_eq!(log(&mut host), "en timer tick true 0");
}

#[test]
fn a_refused_request_returns_its_code_and_never_reaches_the_browser() {
    let source = on_delivery(
        r#"nl.log(1, `${nl.send("{not json")} ${nl.send(JSON.stringify({ call: 1, request: { req: "config_get" } }), new Uint8Array(4))}`);"#,
    );
    let mut host = loaded("refused", &source);
    host.send(&deliver(TIMER), None);
    assert_eq!(log(&mut host), "400 400");
}

#[test]
fn a_response_body_arrives_as_bytes() {
    let source = r#"
        export function start() {
            nl.send(JSON.stringify({ call: 10, request: { req: "net_fetch", url: "https://api.example.org/v1", method: "GET", headers: [], stream: false } }));
        }
        export function handle(json, data) {
            nl.log(1, `${JSON.parse(json).d} ${data instanceof Uint8Array} ${Array.from(data).join(",")}`);
        }
    "#;
    let mut host = host("body");
    host.send(&load(4, FUEL, source.as_bytes()), Some(source.as_bytes()));
    assert_eq!(next(&mut host), HostMessage::Loaded { instance: 1 });
    let HostMessage::Request { call: 10, .. } = next(&mut host) else {
        panic!("expected the fetch");
    };
    let body = [7u8, 0, 255];
    let reply = BrowserMessage::Deliver {
        instance: 1,
        delivery: serde_json::from_str(
            r#"{"d":"reply","call":10,"result":{"ok":{"res":"net_response","status":200,"headers":[]}}}"#,
        )
        .unwrap(),
        attachment: Attachment::of(&body),
    };
    host.send(&reply, Some(&body));
    assert_eq!(log(&mut host), "reply true 7,0,255");
}

#[test]
fn clocks_and_randomness_follow_the_host_api() {
    let source = on_delivery(
        r#"
        const wall = nl.wallMs();
        const r = nl.random(16);
        let big = "ok";
        try { nl.random(257); big = "allowed"; } catch (e) { big = e.name; }
        // Local time is read from the zone loaded before the sandbox: no file access.
        const local = typeof new Date().getTimezoneOffset() === "number" && new Date(0).toString().length > 6;
        nl.log(1, `${wall % 1000} ${wall > 1.7e12} ${nl.monotonicMs() >= 0} ${r.length} ${big} ${local}`);
        "#,
    );
    let mut host = loaded("clocks", &source);
    host.send(&deliver(TIMER), None);
    assert_eq!(log(&mut host), "0 true true 16 RangeError true");
}

#[test]
fn nothing_of_the_web_or_node_is_there_and_atomics_wait_throws() {
    let source = on_delivery(
        r#"
        const missing = [typeof setTimeout, typeof console, typeof WeakRef, typeof performance, typeof fetch];
        let wait = "waited";
        try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1); } catch (e) { wait = e.name; }
        nl.log(1, `${missing.join(" ")} ${wait}`);
        "#,
    );
    let mut host = loaded("globals", &source);
    host.send(&deliver(TIMER), None);
    let line = log(&mut host);
    assert!(
        line.starts_with("undefined undefined undefined undefined undefined "),
        "{line}"
    );
    assert!(!line.ends_with("waited"), "{line}");
}

#[test]
fn promise_jobs_run_before_the_invocation_ends() {
    let source = on_delivery(r#"Promise.resolve().then(() => nl.log(1, "job"));"#);
    let mut host = loaded("jobs", &source);
    host.send(&deliver(TIMER), None);
    assert_eq!(log(&mut host), "job");
}

#[test]
fn eval_and_every_function_constructor_throw() {
    let source = on_delivery(
        r#"
        const tries = {
            eval: () => eval("1"),
            indirect: () => (0, eval)("1"),
            Function: () => new Function("return 1"),
            call: () => Function("return 1"),
            async: () => (async function () {}).constructor("return 1"),
            generator: () => (function* () {}).constructor("yield 1"),
            asyncGenerator: () => (async function* () {}).constructor("yield 1"),
        };
        const out = [];
        for (const [name, run] of Object.entries(tries)) {
            try { run(); out.push(`${name}:ran`); } catch (e) { out.push(`${name}:${e.name}`); }
        }
        nl.log(1, out.join(" "));
        "#,
    );
    let mut host = loaded("eval", &source);
    host.send(&deliver(TIMER), None);
    let line = log(&mut host);
    assert!(!line.contains(":ran"), "{line}");
    assert_eq!(
        line,
        "eval:TypeError indirect:TypeError Function:TypeError call:TypeError \
         async:TypeError generator:TypeError asyncGenerator:TypeError"
    );
}

#[test]
fn dynamic_import_rejects_even_the_modules_own_name() {
    let source = on_delivery(
        r#"
        Promise.allSettled([import("plugin"), import("./x.js"), import("data:text/javascript,1")])
            .then((r) => nl.log(1, r.map((x) => x.status).join(" ")));
        "#,
    );
    let mut host = loaded("import", &source);
    host.send(&deliver(TIMER), None);
    assert_eq!(log(&mut host), "rejected rejected rejected");
}

#[test]
fn a_static_import_fails_the_load_with_its_name() {
    let source =
        "import { x } from \"helper\";\nexport function start() {}\nexport function handle() {}\n";
    assert_eq!(
        load_failed(source.as_bytes(), 4),
        LoadFailure::MissingImport {
            name: ipc::text::Text::truncated("helper")
        }
    );
}

#[test]
fn bytecode_is_refused_as_an_invalid_module() {
    // Real QuickJS-ng bytecode of a valid module, as a package could carry it.
    let runtime = rquickjs::Runtime::new().unwrap();
    let context = rquickjs::Context::full(&runtime).unwrap();
    let bytecode = context.with(|ctx| {
        rquickjs::Module::declare(
            ctx,
            "plugin",
            "export function start() {}\nexport function handle() {}\n",
        )
        .unwrap()
        .write(rquickjs::WriteOptions::default())
        .unwrap()
    });
    assert_eq!(load_failed(&bytecode, 4), LoadFailure::InvalidModule {});
}

#[test]
fn hostile_sources_fail_the_load_and_leave_the_host_running() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("not utf-8", b"export function start() {}\xff".to_vec()),
        ("nul", b"export function start() {}\0".to_vec()),
        ("syntax", b"export function start( {".to_vec()),
        ("script, not module", b"return 1".to_vec()),
        ("no exports", b"const a = 1;".to_vec()),
        (
            "exports that are not functions",
            b"export const start = 1; export const handle = 2;".to_vec(),
        ),
        ("missing handle", b"export function start() {}".to_vec()),
        ("deep nesting", "[".repeat(100_000).into_bytes()),
        (
            "long string",
            format!("\"{}", "a".repeat(1 << 20)).into_bytes(),
        ),
    ];
    for (name, source) in cases {
        let mut host = host(name);
        host.send(&load(4, FUEL, &source), Some(&source));
        let message = next(&mut host);
        assert!(
            matches!(
                message,
                HostMessage::LoadFailed {
                    instance: 1,
                    reason: LoadFailure::InvalidModule {} | LoadFailure::Memory {}
                }
            ),
            "{name}: {message:?}"
        );
        host.send(&BrowserMessage::Ping { seq: 1 }, None);
        assert!(
            matches!(next(&mut host), HostMessage::Pong { seq: 1, .. }),
            "{name}"
        );
    }
}

#[test]
fn a_byte_order_mark_and_crlf_lines_are_source() {
    let source = "\u{feff}export function start() {}\r\nexport function handle() {}\r\n";
    let mut host = host("bom");
    host.send(&load(4, FUEL, source.as_bytes()), Some(source.as_bytes()));
    assert_eq!(next(&mut host), HostMessage::Loaded { instance: 1 });
}

#[test]
fn the_deadline_ends_a_loop_the_plugin_tries_to_catch() {
    traps(
        "deadline",
        "for (;;) { try { for (;;) {} } catch (e) {} }",
        TrapKind::Fuel,
    );
}

#[test]
fn the_deadline_covers_promise_jobs() {
    traps(
        "deadline-jobs",
        "const spin = () => { Promise.resolve().then(spin); }; spin();",
        TrapKind::Fuel,
    );
}

#[test]
fn the_memory_limit_ends_a_runaway_allocation() {
    traps(
        "memory",
        "const a = []; for (;;) a.push(new Array(4096).fill(a.length));",
        TrapKind::Memory,
    );
}

#[test]
fn the_memory_limit_covers_promise_jobs() {
    traps(
        "memory-jobs",
        "const a = []; const grow = () => { a.push(new Array(4096).fill(a.length)); Promise.resolve().then(grow); }; grow();",
        TrapKind::Memory,
    );
}

#[test]
fn a_promise_chain_that_only_grows_is_a_memory_trap() {
    // Each job's promise waits for the next one's. QuickJS reports the refused
    // allocation to no one here: the chain just stops.
    traps(
        "chain-jobs",
        "const spin = () => Promise.resolve().then(spin); spin();",
        TrapKind::Memory,
    );
}

#[test]
fn a_stack_overflow_in_a_promise_job_is_a_stack_trap() {
    traps(
        "stack-jobs",
        "Promise.resolve().then(() => { const f = (n) => f(n + 1) + 1; f(0); });",
        TrapKind::Stack,
    );
}

#[test]
fn a_memory_error_the_plugin_catches_is_still_a_memory_trap() {
    traps(
        "memory-caught",
        "try { const a = []; for (;;) a.push(new Array(4096).fill(0)); } catch (e) {} nl.log(1, 'recovered');",
        TrapKind::Memory,
    );
}

#[test]
fn an_unhandled_rejection_of_the_plugins_own_is_not_a_trap() {
    let source = on_delivery(r#"Promise.reject(new Error("mine")); nl.log(1, "done");"#);
    let mut host = loaded("rejection", &source);
    host.send(&deliver(TIMER), None);
    assert_eq!(log(&mut host), "done");
    host.send(&BrowserMessage::Ping { seq: 2 }, None);
    assert!(matches!(next(&mut host), HostMessage::Pong { seq: 2, .. }));
}

#[test]
fn unbounded_recursion_is_a_stack_trap() {
    traps(
        "stack",
        "const f = (n) => f(n + 1) + 1; f(0);",
        TrapKind::Stack,
    );
}

#[test]
fn an_uncaught_exception_is_logged_and_reported() {
    let mut host = loaded(
        "throw",
        &on_delivery(r#"throw new TypeError("bad input");"#),
    );
    host.send(&deliver(TIMER), None);
    let HostMessage::Log { level, text, .. } = next(&mut host) else {
        panic!("expected the error line first");
    };
    assert_eq!(level, LogLevel::Error);
    assert_eq!(text.as_str(), "uncaught TypeError: bad input");
    assert_eq!(
        next(&mut host),
        HostMessage::Trap {
            instance: 1,
            kind: TrapKind::Other,
            during: DeliveryKind::Timer,
        }
    );
}

#[test]
fn a_start_that_runs_past_the_deadline_fails_the_load() {
    let source = "export function start() { for (;;) {} }\nexport function handle() {}\n";
    assert_eq!(load_failed(source.as_bytes(), 4), LoadFailure::Fuel {});
}

#[test]
fn top_level_code_past_the_memory_limit_fails_the_load() {
    let source = "const a = []; for (;;) a.push(new Array(4096).fill(0));\nexport function start() {}\nexport function handle() {}\n";
    assert_eq!(load_failed(source.as_bytes(), 4), LoadFailure::Memory {});
}

/// A handle that builds and drops a few MiB, so that collection and frees happen under
/// the sandbox's filter.
const CHURN: &str = r#"
    let kept = [];
    for (let i = 0; i < 64; i++) kept.push(new Array(2048).fill({ i }));
    kept = null;
    const big = new Uint8Array(1 << 20);
    nl.log(1, `churned ${big.length}`);
"#;

#[test]
fn an_unloaded_instance_frees_its_engine_and_the_host_keeps_serving() {
    // A deadline the churn cannot reach on a loaded machine: past it, the invocation is
    // a fuel trap, reported after the log line and before the pong this test waits for.
    let mut host = loaded_with("unload", &on_delivery(CHURN), 10 * PATIENT_FUEL);
    host.send(&deliver(TIMER), None);
    assert_eq!(log(&mut host), "churned 1048576");
    host.send(
        &serde_json::from_str(r#"{"t":"unload","instance":1,"reason":"idle"}"#).unwrap(),
        None,
    );
    host.send(&BrowserMessage::Ping { seq: 3 }, None);
    assert!(matches!(next(&mut host), HostMessage::Pong { seq: 3, .. }));
    let (_, status, stderr) = host.finish();
    assert!(status.success(), "{status:?} {stderr}");
    assert_eq!(stderr, "");
}

#[test]
fn the_host_exits_cleanly_with_a_live_instance_when_the_browser_closes() {
    let mut host = loaded("close", &on_delivery(CHURN));
    host.send(&deliver(TIMER), None);
    assert_eq!(log(&mut host), "churned 1048576");
    let (_, status, stderr) = host.finish();
    assert!(status.success(), "{status:?} {stderr}");
    assert_eq!(stderr, "");
}

#[test]
fn a_caught_dynamic_import_at_the_top_level_does_not_fail_the_load() {
    let source = "await import(\"x\").catch(() => {});\nexport function start() {}\nexport function handle() {}\n";
    let mut host = host("caught-import");
    host.send(&load(4, FUEL, source.as_bytes()), Some(source.as_bytes()));
    assert_eq!(next(&mut host), HostMessage::Loaded { instance: 1 });
}

#[test]
fn the_javascript_host_runs_one_instance_on_one_worker() {
    // The protocol allows `max_instances` only as 1 with one worker, or absent.
    for workers in [1, 2] {
        let limits = HostLimits {
            inbox: 4,
            workers,
            max_instances: None,
        };
        let mut host = Host::start_js("limits");
        host.send(
            &BrowserMessage::Init {
                protocol: ipc::limits::PROTOCOL,
                limits,
                fuel_per_ms_hint: 3_000_000,
            },
            None,
        );
        let (_, status, stderr) = host.finish();
        assert!(!status.success(), "{limits:?}");
        assert!(stderr.contains("one instance on one worker"), "{stderr}");
    }
}

// The SDK's logic runtime in the real engine: uqlock/devkit's
// `sdk/js/test/plugin/counter.tsx`, bundled by the SDK. A copy of the SDK's
// `sdk/js/test/plugin/counter.js`, whose `npm test` checks that bundle is current;
// copy it here again when it changes.
const COUNTER: &str = include_str!("fixtures/counter.js");

const GESTURE: &str = "AAAAAAAAAAAAAAAAAAAAAA";

/// A host running the counter plugin with one copy, `K1`, placed at size `s`.
fn counter(name: &str) -> Host {
    let mut host = host(name);
    let mut start: Value = serde_json::from_str(START).unwrap();
    start["widgets"] = json!([{"widget": "counter", "instance_key": "K1", "placement": "sidebar.top", "size": "s"}]);
    let module = COUNTER.as_bytes();
    let load = BrowserMessage::Load {
        instance: 1,
        memory_mib: 4,
        fuel: PATIENT_FUEL,
        start: serde_json::from_value(start).unwrap(),
        attachment: Attachment::of(module).unwrap(),
    };
    host.send(&load, Some(module));
    assert_eq!(next(&mut host), HostMessage::Loaded { instance: 1 });
    host
}

/// The next request the plugin sent, with its call id.
fn request(host: &mut Host) -> (u32, PluginRequest) {
    match next(host) {
        HostMessage::Request { call, request, .. } => (call, request),
        other => panic!("expected a request, got {other:?}"),
    }
}

/// Answers `call` with `result` (`{"ok": ...}` or `{"err": ...}`).
fn reply(host: &mut Host, call: u32, result: &str) {
    host.send(
        &deliver(&format!(
            r#"{{"d":"reply","call":{call},"result":{result}}}"#
        )),
        None,
    );
}

fn done(host: &mut Host, call: u32) {
    reply(host, call, r#"{"ok":{"res":"done"}}"#);
}

fn press(host: &mut Host, key: &str) {
    host.send(
        &deliver(&format!(
            r#"{{"d":"component_action","widget":"counter","instance_key":"K1","key":"{key}","value":"press","gesture":"{GESTURE}"}}"#
        )),
        None,
    );
}

/// The patch of the next request, answered.
fn patch(host: &mut Host) -> Value {
    let (call, request) = request(host);
    let PluginRequest::WidgetPatch {
        widget,
        instance_key,
        patch,
    } = request
    else {
        panic!("expected a patch, got {request:?}");
    };
    assert_eq!(widget.as_str(), "counter");
    assert_eq!(instance_key.unwrap().as_str(), "K1");
    done(host, call);
    patch.into_value()
}

/// The counter's tree as `counter.tsx` describes it, with the SDK's documented
/// defaults (widgets.md, section 1.2): columns with the small gap, neutral body text.
fn counter_tree(count: u32, ticks: u32, refused: Option<u32>) -> Value {
    let text = |text: String, tone: &str, size: &str| json!({"kind": "text", "text": text, "tone": tone, "size": size});
    let rows: Vec<Value> = (1..=count)
        .rev()
        .map(|n| json!({"kind": "list_item", "key": format!("row-{n}"), "children": [text(format!("Row {n}"), "neutral", "body")]}))
        .collect();
    let mut children = vec![
        text(
            format!("Pressed {count} times in s"),
            if count > 0 { "accent" } else { "neutral" },
            "body",
        ),
        json!({"kind": "button", "key": "add", "label": "Add", "tone": "neutral"}),
        json!({"kind": "button", "key": "tell", "label": "Tell", "tone": "neutral"}),
        json!({"kind": "list", "items": rows}),
        text(format!("{ticks} minutes"), "neutral", "small"),
    ];
    if let Some(code) = refused {
        children
            .push(json!({"kind": "badge", "text": format!("Refused: {code}"), "tone": "danger"}));
    }
    json!({"kind": "stack", "direction": "column", "gap": "small", "children": children})
}

/// Checks `tree` with the browser's own validator of widget layouts.
fn valid(tree: &Value) {
    let node: plugins::layout::WidgetNode = serde_json::from_value(tree.clone()).unwrap();
    plugins::layout::validate(&node).unwrap();
}

/// Applies a patch's operations in order, as RFC 6902 defines `add`, `remove`,
/// `replace` and `move` (the ones the SDK sends).
fn apply(tree: &mut Value, patch: &Value) {
    fn split(path: &str) -> (&str, String) {
        let at = path.rfind('/').unwrap();
        let token = path[at + 1..].replace("~1", "/").replace("~0", "~");
        (&path[..at], token)
    }
    fn take(tree: &mut Value, path: &str) -> Value {
        let (parent, last) = split(path);
        match tree.pointer_mut(parent).unwrap() {
            Value::Array(items) => items.remove(last.parse().unwrap()),
            Value::Object(fields) => fields.remove(&last).unwrap(),
            other => panic!("{path} is inside {other}"),
        }
    }
    fn put(tree: &mut Value, path: &str, value: Value, insert: bool) {
        if path.is_empty() {
            *tree = value;
            return;
        }
        let (parent, last) = split(path);
        match tree.pointer_mut(parent).unwrap() {
            Value::Array(items) => {
                let at: usize = last.parse().unwrap();
                if insert {
                    assert!(at <= items.len(), "{path} is past the end");
                    items.insert(at, value);
                } else {
                    items[at] = value;
                }
            }
            Value::Object(fields) => {
                assert!(
                    insert || fields.contains_key(&last),
                    "{path} replaces nothing"
                );
                fields.insert(last, value);
            }
            other => panic!("{path} is inside {other}"),
        }
    }
    for op in patch.as_array().unwrap() {
        let path = op["path"].as_str().unwrap();
        match op["op"].as_str().unwrap() {
            "add" => put(tree, path, op["value"].clone(), true),
            "replace" => put(tree, path, op["value"].clone(), false),
            "remove" => drop(take(tree, path)),
            "move" => {
                let value = take(tree, op["from"].as_str().unwrap());
                put(tree, path, value, true);
            }
            other => panic!("unknown operation {other}"),
        }
    }
}

#[test]
fn widget_renders_its_tree_then_patches_it_after_each_click() {
    let mut host = counter("widget-click");
    let (call, render) = request(&mut host);
    let PluginRequest::WidgetRender {
        widget,
        instance_key,
        tree,
    } = render
    else {
        panic!("expected the first tree, got {render:?}");
    };
    assert_eq!(widget.as_str(), "counter");
    assert_eq!(instance_key.unwrap().as_str(), "K1");
    let mut tree = tree.into_value();
    assert_eq!(tree, counter_tree(0, 0, None));
    valid(&tree);
    done(&mut host, call);
    // The interval asks for a browser timer once the copy is rendered.
    let (call, timer) = request(&mut host);
    let PluginRequest::TimerSet {
        timer,
        after_ms: 60_000,
        every_ms: Some(60_000),
    } = timer
    else {
        panic!("expected a timer of one minute, got {timer:?}");
    };
    assert_eq!(timer.as_str(), "t1");
    done(&mut host, call);

    press(&mut host, "add");
    apply(&mut tree, &patch(&mut host));
    assert_eq!(tree, counter_tree(1, 0, None));
    valid(&tree);

    // The new row goes before the one that stays: one keyed insertion.
    press(&mut host, "add");
    let second = patch(&mut host);
    assert_eq!(
        second,
        json!([
            {"op": "replace", "path": "/children/0/text", "value": "Pressed 2 times in s"},
            {"op": "add", "path": "/children/3/items/0", "value": counter_tree(2, 0, None)["children"][3]["items"][0]},
        ])
    );
    apply(&mut tree, &second);
    assert_eq!(tree, counter_tree(2, 0, None));
    valid(&tree);

    host.send(&deliver(r#"{"d":"timer","timer":"t1"}"#), None);
    apply(&mut tree, &patch(&mut host));
    assert_eq!(tree, counter_tree(2, 1, None));
}

#[test]
fn widget_sees_a_refusal_with_its_code() {
    let mut host = counter("widget-refused");
    for _ in 0..2 {
        let (call, _) = request(&mut host);
        done(&mut host, call);
    }
    press(&mut host, "tell");
    let (call, notify) = request(&mut host);
    assert!(
        matches!(&notify, PluginRequest::Notify { text, .. } if text.as_str() == "Pressed 0 times"),
        "{notify:?}"
    );
    reply(
        &mut host,
        call,
        r#"{"err":{"code":403,"detail":"notify is not granted"}}"#,
    );
    let mut tree = counter_tree(0, 0, None);
    apply(&mut tree, &patch(&mut host));
    assert_eq!(tree, counter_tree(0, 0, Some(403)));
    valid(&tree);
}
