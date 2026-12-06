use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

const BINDING: &str = "__nl_r4nd0m";

fn set(matches: &[&str], exclude: &[&str], all_frames: bool, sources: &[&str]) -> ScriptSet {
    let parse = |list: &[&str]| -> Vec<MatchPattern> {
        list.iter()
            .map(|p| MatchPattern::parse(p).unwrap_or_else(|e| panic!("{p}: {e}")))
            .collect()
    };
    ScriptSet {
        matches: parse(matches),
        exclude_matches: parse(exclude),
        all_frames,
        run_at: RunAt::DocumentStart,
        world: World::Isolated,
        sources: sources.iter().map(|s| Arc::from(*s)).collect(),
    }
}

/// What a run of a world's source in a fresh Node `vm` context did.
#[derive(Debug, PartialEq)]
struct Outcome {
    /// How many times the plugin's code ran (it counts `globalThis.ran`).
    ran: u64,
    /// What it sent through the binding.
    posted: Vec<String>,
    /// What its `nl.onMessage` listener received after one dispatch of "back".
    received: Vec<String>,
    /// Whether the binding was still a global when the plugin's code ran.
    binding_visible: bool,
    /// Whether hostile source code ran outside the prologue's check.
    escaped: bool,
}

/// The Node program that runs each case's source in a `vm` context of its own.
const DRIVER: &str = r#"
const vm = require("node:vm");
const cases = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
const out = cases.map(([source, href, top, binding, ancestors]) => {
  const posted = [];
  const location = { href };
  if (ancestors !== null) location.ancestorOrigins = ancestors;
  const ctx = vm.createContext({
    location, URL, console: { error() {} },
    setTimeout: (f) => f(), addEventListener() {},
    document: { readyState: "complete", addEventListener() {} },
  });
  vm.runInContext("globalThis.window = globalThis;", ctx);
  ctx.top = top ? ctx : {};
  ctx[binding] = (m) => posted.push(m);
  vm.runInContext(source, ctx);
  if (typeof ctx.__nlDispatch === "function") vm.runInContext('__nlDispatch("back")', ctx);
  return { ran: ctx.ran ?? 0, posted, received: ctx.received ?? [], binding_visible: ctx.sawBinding === true, escaped: ctx.escaped === 1 };
});
process.stdout.write(JSON.stringify(out));
"#;

/// Runs each `(source, href, top)` in a context of its own, with the binding, a
/// location and a document already complete, and reports what happened.
fn run(cases: &[(String, &str, bool)]) -> Vec<Outcome> {
    let input: Vec<Value> = cases
        .iter()
        .map(|(source, href, top)| json!([source, href, top, BINDING, null]))
        .collect();
    run_input(input)
}

/// Runs each `(source, href, ancestors)` as a frame whose `location.ancestorOrigins`
/// is `ancestors` (absent when `None`), as [`run`] does.
fn run_frames(cases: &[(String, &str, Option<Vec<&str>>)]) -> Vec<Outcome> {
    let input: Vec<Value> = cases
        .iter()
        .map(|(source, href, ancestors)| json!([source, href, false, BINDING, ancestors]))
        .collect();
    run_input(input)
}

fn run_input(input: Vec<Value>) -> Vec<Outcome> {
    let mut child = Command::new("node")
        .args(["-e", DRIVER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("these tests run the prologue in Node, which `cargo test` needs installed");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(Value::from(input).to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "node failed");
    let values: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    values
        .into_iter()
        .map(|v| Outcome {
            ran: v["ran"].as_u64().unwrap(),
            posted: serde_json::from_value(v["posted"].clone()).unwrap(),
            received: serde_json::from_value(v["received"].clone()).unwrap(),
            binding_visible: v["binding_visible"].as_bool().unwrap(),
            escaped: v["escaped"].as_bool().unwrap(),
        })
        .collect()
}

/// Plugin code that counts its runs, notes whether the binding is visible, posts and
/// listens.
const COUNTER: &str = r#"globalThis.ran = (globalThis.ran || 0) + 1;
globalThis.sawBinding = typeof globalThis.__nl_r4nd0m === "function";
globalThis.received = [];
nl.onMessage((m) => globalThis.received.push(m));
nl.post("hello " + location.href);"#;

#[test]
fn the_prologue_matches_addresses_exactly_as_match_patterns_do() {
    let patterns = [
        "<all_urls>",
        "*://*/*",
        "https://*/*",
        "http://*/*",
        "https://example.org/*",
        "https://example.org/",
        "*://*.example.org/*",
        "https://*.example.org/mail/*",
        "https://example.org/a?b=*",
        "https://example.org/*/end",
        "https://xn--bcher-kva.example/*",
        "*://mail.example.org/*a*b*",
    ];
    let urls = [
        "https://example.org/",
        "https://example.org/x",
        "http://example.org/x",
        "https://EXAMPLE.org./x",
        "https://user:pw@example.org:8443/x",
        "https://a.example.org/mail/inbox",
        "https://a.b.example.org/mail/",
        "https://badexample.org/",
        "https://example.org.evil/",
        "https://example.org/a?b=1",
        "https://example.org/a?c=1",
        "https://example.org/x/y/end",
        "https://example.org/end",
        "https://xn--bcher-kva.example/",
        "https://mail.example.org/zazb",
        "https://mail.example.org/zbza",
        "https://example.org/%2e%2e/x",
        "https://example.org/x#frag",
        "https://[::1]/x",
        "http://127.0.0.1:8080/a",
        "about:blank",
        "data:text/html,hi",
        "file:///etc/passwd",
        "blob:https://example.org/uuid",
        "chrome://settings/",
    ];
    let mut cases = Vec::new();
    let mut expected = Vec::new();
    for pattern in patterns {
        let s = set(&[pattern], &[], true, &[COUNTER]);
        let main = in_main(set(&[pattern], &[], true, &[MAIN_COUNTER]));
        // The page's own world shares the matcher.
        for source in [
            world_source(&[&s], BINDING, &[]),
            main_world_source(&[&main], &[]),
        ] {
            for url in urls {
                cases.push((source.clone(), url, true));
                expected.push((pattern, url, s.matches[0].matches(url)));
            }
        }
    }
    let outcomes = run(&cases);
    for ((pattern, url, matches), outcome) in expected.iter().zip(&outcomes) {
        assert_eq!(outcome.ran == 1, *matches, "{pattern} {url}");
    }
    // Both sides found some matches and some misses.
    assert!(expected.iter().any(|e| e.2) && expected.iter().any(|e| !e.2));
}

#[test]
fn exclusions_and_frames_decide_as_the_entry_says() {
    let both = set(
        &["https://*.example.org/*"],
        &["https://admin.example.org/*"],
        false,
        &[COUNTER],
    );
    let source = world_source(&[&both], BINDING, &[]);
    let outcomes = run(&[
        (source.clone(), "https://www.example.org/", true),
        (source.clone(), "https://admin.example.org/", true),
        // A frame, for an entry without all_frames.
        (source.clone(), "https://www.example.org/", false),
    ]);
    let ran: Vec<u64> = outcomes.iter().map(|o| o.ran).collect();
    assert_eq!(ran, [1, 0, 0]);
    let frames = set(&["https://*.example.org/*"], &[], true, &[COUNTER]);
    let outcomes = run(&[(
        world_source(&[&frames], BINDING, &[]),
        "https://www.example.org/",
        false,
    )]);
    assert_eq!(outcomes[0].ran, 1);
}

#[test]
fn nothing_runs_in_a_page_whose_host_the_plugin_is_paused_on() {
    let paused = vec!["mail.example.org".to_string()];
    let s = set(&["https://*.example.org/*"], &[], true, &[COUNTER]);
    let main = in_main(set(
        &["https://*.example.org/*"],
        &[],
        true,
        &[MAIN_COUNTER],
    ));
    for source in [
        world_source(&[&s], BINDING, &paused),
        main_world_source(&[&main], &paused),
    ] {
        let tops = run(&[
            (source.clone(), "https://mail.example.org/inbox", true),
            (source.clone(), "https://MAIL.example.org./inbox", true),
            // Another host of the same site is not paused.
            (source.clone(), "https://www.example.org/", true),
        ]);
        let ran: Vec<u64> = tops.iter().map(|o| o.ran).collect();
        assert_eq!(ran, [0, 0, 1]);
        let frames = run_frames(&[
            // A frame in a paused page, whatever its own host.
            (
                source.clone(),
                "https://www.example.org/frame",
                Some(vec!["https://www.example.org", "https://mail.example.org"]),
            ),
            // A frame of the paused host in a page of another.
            (
                source.clone(),
                "https://mail.example.org/frame",
                Some(vec!["https://www.example.org"]),
            ),
            // A page that cannot be told: nothing runs.
            (
                source.clone(),
                "https://www.example.org/frame",
                Some(vec!["null"]),
            ),
            (
                source.clone(),
                "https://www.example.org/frame",
                Some(vec![]),
            ),
            (source.clone(), "https://www.example.org/frame", None),
        ]);
        let ran: Vec<u64> = frames.iter().map(|o| o.ran).collect();
        assert_eq!(ran, [0, 1, 0, 0, 0]);
    }
    // Not paused anywhere: a frame runs without asking where its page is.
    let outcomes = run_frames(&[(
        world_source(&[&s], BINDING, &[]),
        "https://www.example.org/frame",
        None,
    )]);
    assert_eq!(outcomes[0].ran, 1);
}

#[test]
fn a_paused_host_is_data_and_cannot_escape_the_check() {
    for code in HOSTILE {
        let s = set(&["https://example.org/*"], &[], true, &[COUNTER]);
        let outcomes = run(&[(
            world_source(&[&s], BINDING, &[code.to_string()]),
            "https://example.org/",
            true,
        )]);
        assert!(!outcomes[0].escaped, "{code:?}");
        assert_eq!(outcomes[0].ran, 1, "{code:?}");
    }
}

/// Code written to close the prologue's function or comment, or the function a
/// main-world file is compiled into, and run outside the check.
const HOSTILE: [&str; 9] = [
    r#"})(); globalThis.escaped = 1; (() => {"#,
    r#"})(); globalThis.escaped = 1; (function () {"#,
    "\n}); globalThis.escaped = 1; (function () {",
    r#"`; globalThis.escaped = 1; `"#,
    "*/ globalThis.escaped = 1; /*",
    "\"]}; globalThis.escaped = 1; ({\"",
    "</script><script>globalThis.escaped = 1</script>",
    "\u{2028}globalThis.escaped = 1;\u{2029}",
    "\\\"; globalThis.escaped = 1; //",
];

#[test]
fn plugin_code_cannot_escape_the_check() {
    let hostile = HOSTILE;
    for code in hostile {
        let s = set(&["https://example.org/*"], &[], true, &[code]);
        let outcomes = run(&[(
            world_source(&[&s], BINDING, &[]),
            "https://elsewhere.example/",
            true,
        )]);
        assert!(!outcomes[0].escaped, "{code:?}");
        assert_eq!(outcomes[0].ran, 0, "{code:?}");
    }
    // On a matching page the same strings are code like any other: a syntax error
    // stops only that file.
    let s = set(
        &["https://example.org/*"],
        &[],
        true,
        &[hostile[0], COUNTER],
    );
    let outcomes = run(&[(
        world_source(&[&s], BINDING, &[]),
        "https://example.org/",
        true,
    )]);
    assert_eq!(outcomes[0].ran, 1);
}

/// Plugin code for the page's own world, which has no `nl`.
const MAIN_COUNTER: &str = "globalThis.ran = (globalThis.ran || 0) + 1;";

fn in_main(mut s: ScriptSet) -> ScriptSet {
    s.world = World::Main;
    s
}

#[test]
fn main_world_code_cannot_escape_the_check_and_gets_no_way_to_the_plugin() {
    for code in HOSTILE {
        let s = in_main(set(&["https://example.org/*"], &[], true, &[code]));
        let outcomes = run(&[(
            main_world_source(&[&s], &[]),
            "https://elsewhere.example/",
            true,
        )]);
        assert!(!outcomes[0].escaped, "{code:?}");
        assert_eq!(outcomes[0].ran, 0, "{code:?}");
    }
    // Where it runs, it sees no `nl` and no dispatch function (the probe adds 100
    // only then); a broken file stops only itself, the files run once each, and a
    // last line comment does not hide the end of its function.
    let probe = r#"if (typeof nl === "undefined" && typeof __nlDispatch === "undefined") {
  globalThis.ran = (globalThis.ran || 0) + 100;
}"#;
    let s = in_main(set(
        &["https://example.org/*"],
        &[],
        true,
        &[
            "}{",
            probe,
            MAIN_COUNTER,
            "globalThis.ran += 1; // a last comment",
        ],
    ));
    let outcomes = run(&[(main_world_source(&[&s], &[]), "https://example.org/", true)]);
    assert_eq!(outcomes[0].ran, 102);
    assert!(outcomes[0].posted.is_empty() && outcomes[0].received.is_empty());
}

#[test]
fn the_binding_is_handed_on_as_nl_post_and_messages_come_back_through_dispatch() {
    let s = set(&["https://example.org/*"], &[], true, &[COUNTER]);
    let outcomes = run(&[(
        world_source(&[&s], BINDING, &[]),
        "https://example.org/a",
        true,
    )]);
    assert_eq!(
        outcomes[0],
        Outcome {
            ran: 1,
            posted: vec!["hello https://example.org/a".to_string()],
            received: vec!["back".to_string()],
            binding_visible: false,
            escaped: false,
        }
    );
    // Several files run in order in the same world.
    let s = set(&["https://example.org/*"], &[], true, &[COUNTER, COUNTER]);
    let outcomes = run(&[(
        world_source(&[&s], BINDING, &[]),
        "https://example.org/",
        true,
    )]);
    assert_eq!(outcomes[0].ran, 2);
}

#[test]
fn scripts_are_utf8_and_at_most_a_mib() {
    assert_eq!(check_script(b"let a = 1;").unwrap(), "let a = 1;");
    assert!(check_script(&[0xff, 0xfe]).is_err());
    assert!(check_script(&vec![b' '; MAX_SCRIPT_BYTES]).is_ok());
    assert!(check_script(&vec![b' '; MAX_SCRIPT_BYTES + 1]).is_err());
}

#[test]
fn world_names_keep_letters_and_digits_of_the_id_and_the_random_part() {
    let (world, binding) = world_names("org.example.x-y", "a1B2");
    assert_eq!(world, "nl_org_example_x_y_a1B2");
    assert_eq!(binding, "__nl_a1B2");
}

#[test]
fn origins_are_reached_by_scheme_and_host() {
    let s = set(&["https://*.example.org/mail/*"], &[], false, &[]);
    assert!(s.reaches_origin("https://a.example.org"));
    assert!(!s.reaches_origin("http://a.example.org"));
    assert!(!s.reaches_origin("https://example.com"));
    assert!(!s.reaches_origin("null"));
}

fn tracker() -> Tracker {
    let world = |plugin: &str, n: &str, pattern: &str| WorldSpec {
        plugin: plugin.to_string(),
        world: format!("nl_{n}_w"),
        binding: format!("__nl_{n}"),
        sets: vec![set(&[pattern], &[], true, &["1"])],
        paused: Vec::new(),
    };
    let mut t = Tracker::new(vec![
        world("org.example.a", "a", "https://*.example.org/*"),
        world("org.example.b", "b", "https://mail.example/*"),
    ]);
    t.attached("ROOT");
    t
}

fn created(t: &mut Tracker, session: &str, id: i64, name: &str, frame: &str, origin: &str) {
    let params = json!({ "context": { "id": id, "name": name, "origin": origin,
        "auxData": { "frameId": frame, "isDefault": name.is_empty(), "type": "isolated" } } });
    assert_eq!(
        t.event(
            session,
            "Runtime.executionContextCreated",
            &params,
            Instant::now()
        ),
        None
    );
}

fn call(t: &mut Tracker, session: &str, id: i64, name: &str, payload: &str) -> Step {
    let params = json!({ "name": name, "payload": payload, "executionContextId": id });
    t.event(session, "Runtime.bindingCalled", &params, Instant::now())
        .unwrap()
}

#[test]
fn messages_carry_the_frame_and_origin_devtools_gave_their_context() {
    let mut t = tracker();
    created(&mut t, "ROOT", 3, "", "TOP", "https://www.example.org");
    created(
        &mut t,
        "ROOT",
        4,
        "nl_a_w",
        "TOP",
        "https://www.example.org",
    );
    assert_eq!(
        call(&mut t, "ROOT", 4, "__nl_a", "hi"),
        Step::Message {
            plugin: "org.example.a".into(),
            frame: "TOP".into(),
            origin: "https://www.example.org".into(),
            data: "hi".into(),
        }
    );
    // The page's own context, another plugin's binding name, an unknown context, a
    // context of another session with the same id, and a session not the tab's.
    assert!(matches!(
        call(&mut t, "ROOT", 3, "__nl_a", "x"),
        Step::Dropped(_)
    ));
    assert!(matches!(
        call(&mut t, "ROOT", 4, "__nl_b", "x"),
        Step::Dropped(_)
    ));
    assert!(matches!(
        call(&mut t, "ROOT", 9, "__nl_a", "x"),
        Step::Dropped(_)
    ));
    let params = json!({ "name": "__nl_a", "payload": "x", "executionContextId": 4 });
    assert_eq!(
        t.event("OTHER", "Runtime.bindingCalled", &params, Instant::now()),
        None
    );
    // Plugin b's world in a document its patterns do not reach.
    created(
        &mut t,
        "ROOT",
        5,
        "nl_b_w",
        "TOP",
        "https://www.example.org",
    );
    assert!(matches!(
        call(&mut t, "ROOT", 5, "__nl_b", "x"),
        Step::Dropped(_)
    ));
    // Too long.
    let long = "é".repeat(ipc::limits::MAX_PAGE_MESSAGE + 1);
    assert!(matches!(
        call(&mut t, "ROOT", 4, "__nl_a", &long),
        Step::Dropped(_)
    ));
    let at = "é".repeat(ipc::limits::MAX_PAGE_MESSAGE);
    assert!(matches!(
        call(&mut t, "ROOT", 4, "__nl_a", &at),
        Step::Message { .. }
    ));
}

#[test]
fn frames_are_set_up_and_other_targets_released() {
    let mut t = tracker();
    let attached = |kind: &str, session: &str| {
        json!({ "sessionId": session, "targetInfo": { "type": kind, "targetId": "T" },
            "waitingForDebugger": true })
    };
    let now = Instant::now();
    assert_eq!(
        t.event(
            "ROOT",
            "Target.attachedToTarget",
            &attached("iframe", "F1"),
            now
        ),
        Some(Step::Setup("F1".into()))
    );
    for kind in ["worker", "service_worker", "shared_worker", "page", "other"] {
        assert_eq!(
            t.event("ROOT", "Target.attachedToTarget", &attached(kind, "W"), now),
            Some(Step::Release("W".into())),
            "{kind}"
        );
    }
    // A frame's own frames, through its session.
    assert_eq!(
        t.event(
            "F1",
            "Target.attachedToTarget",
            &attached("iframe", "F2"),
            now
        ),
        Some(Step::Setup("F2".into()))
    );
    // Attachments reported in a session that is not the tab's are not ours.
    assert_eq!(
        t.event(
            "ELSE",
            "Target.attachedToTarget",
            &attached("iframe", "F3"),
            now
        ),
        None
    );
    created(&mut t, "F2", 1, "nl_b_w", "FRAME", "https://mail.example");
    assert_eq!(t.context_of("org.example.b", "FRAME"), Some(("F2", 1)));
    assert!(matches!(
        call(&mut t, "F2", 1, "__nl_b", "x"),
        Step::Message { .. }
    ));
    // Detached: its contexts go with it.
    let params = json!({ "sessionId": "F2" });
    t.event("ROOT", "Target.detachedFromTarget", &params, now);
    assert_eq!(t.context_of("org.example.b", "FRAME"), None);
    let params = json!({ "name": "__nl_b", "payload": "x", "executionContextId": 1 });
    assert_eq!(t.event("F2", "Runtime.bindingCalled", &params, now), None);
}

#[test]
fn navigation_ends_contexts_and_posts_go_to_the_newest_document() {
    let mut t = tracker();
    created(
        &mut t,
        "ROOT",
        4,
        "nl_a_w",
        "TOP",
        "https://www.example.org",
    );
    created(
        &mut t,
        "ROOT",
        7,
        "nl_a_w",
        "TOP",
        "https://www.example.org",
    );
    assert_eq!(t.context_of("org.example.a", "TOP"), Some(("ROOT", 7)));
    assert_eq!(t.context_of("org.example.b", "TOP"), None);
    let now = Instant::now();
    t.event(
        "ROOT",
        "Runtime.executionContextDestroyed",
        &json!({ "executionContextId": 7 }),
        now,
    );
    assert_eq!(t.context_of("org.example.a", "TOP"), Some(("ROOT", 4)));
    assert_eq!(
        t.plugins_at("https://www.example.org")
            .into_iter()
            .collect::<Vec<_>>(),
        ["org.example.a"]
    );
    t.event("ROOT", "Runtime.executionContextsCleared", &json!({}), now);
    assert_eq!(t.context_of("org.example.a", "TOP"), None);
    assert!(t.plugins_at("https://www.example.org").is_empty());
    // The tab's own session detached: nothing is left.
    created(
        &mut t,
        "ROOT",
        8,
        "nl_a_w",
        "TOP",
        "https://www.example.org",
    );
    t.event(
        "ROOT",
        "Target.detachedFromTarget",
        &json!({ "sessionId": "ROOT" }),
        now,
    );
    assert_eq!(t.root(), None);
    assert_eq!(t.context_of("org.example.a", "TOP"), None);
}

#[test]
fn a_tab_sends_at_most_fifty_messages_a_second() {
    let mut t = tracker();
    created(
        &mut t,
        "ROOT",
        4,
        "nl_a_w",
        "TOP",
        "https://www.example.org",
    );
    let now = Instant::now();
    let params = json!({ "name": "__nl_a", "payload": "x", "executionContextId": 4 });
    for i in 0..MESSAGES_PER_SECOND {
        let step = t.event("ROOT", "Runtime.bindingCalled", &params, now);
        assert!(matches!(step, Some(Step::Message { .. })), "{i}");
    }
    let step = t.event("ROOT", "Runtime.bindingCalled", &params, now);
    assert!(matches!(step, Some(Step::Dropped(_))));
    let later = now + Duration::from_secs(1);
    let step = t.event("ROOT", "Runtime.bindingCalled", &params, later);
    assert!(matches!(step, Some(Step::Message { .. })));
}

#[test]
fn sessions_send_only_allowed_methods_in_order() {
    let t = tracker();
    for frame in [false, true] {
        let messages = setup_messages(t.worlds(), frame);
        assert!(messages.iter().all(|(m, _)| allowed(m)), "{messages:?}");
        let methods: Vec<&str> = messages.iter().map(|(m, _)| *m).collect();
        let mut expected = vec!["Page.enable", "Runtime.enable"];
        for _ in t.worlds() {
            expected.extend([
                "Runtime.addBinding",
                "Page.addScriptToEvaluateOnNewDocument",
            ]);
        }
        expected.push("Target.setAutoAttach");
        if frame {
            expected.push("Runtime.runIfWaitingForDebugger");
        }
        assert_eq!(methods, expected);
        // Each binding is scoped to its world, and auto-attach takes frames only.
        let binding = &messages[2].1;
        assert_eq!(binding["executionContextName"], "nl_a_w");
        assert_eq!(binding["name"], "__nl_a");
        assert_eq!(messages[3].1["worldName"], "nl_a_w");
        assert_eq!(messages[3].1["runImmediately"], true);
        let attach = &messages[6].1;
        assert_eq!(attach["waitForDebuggerOnStart"], true);
        assert_eq!(attach["filter"][0]["type"], "iframe");
        assert_eq!(attach["filter"][1]["exclude"], true);
    }
    let (method, params) = post_message(4, "</script>\"x");
    assert!(allowed(method));
    assert_eq!(params["functionDeclaration"], DISPATCH);
    assert_eq!(params["arguments"][0]["value"], "</script>\"x");
    for method in [
        "Runtime.evaluate",
        "Page.navigate",
        "Network.enable",
        "Input.dispatchKeyEvent",
        "",
    ] {
        assert!(!allowed(method), "{method}");
    }
}

#[test]
fn main_world_entries_get_a_script_of_their_own_and_count_where_their_patterns_reach() {
    let spec = |plugin: &str, n: &str, sets: Vec<ScriptSet>| WorldSpec {
        plugin: plugin.to_string(),
        world: format!("nl_{n}_w"),
        binding: format!("__nl_{n}"),
        sets,
        paused: Vec::new(),
    };
    let worlds = vec![
        spec(
            "org.example.a",
            "a",
            vec![
                set(&["https://mail.example/*"], &[], true, &["1"]),
                in_main(set(&["https://bank.example/*"], &[], true, &["2"])),
            ],
        ),
        spec(
            "org.example.m",
            "m",
            vec![in_main(set(
                &["https://*.bank.example/*"],
                &[],
                true,
                &["3"],
            ))],
        ),
    ];
    let messages = setup_messages(&worlds, false);
    assert!(messages.iter().all(|(m, _)| allowed(m)), "{messages:?}");
    let methods: Vec<&str> = messages.iter().map(|(m, _)| *m).collect();
    assert_eq!(
        methods,
        [
            "Page.enable",
            "Runtime.enable",
            "Runtime.addBinding",
            "Page.addScriptToEvaluateOnNewDocument",
            "Page.addScriptToEvaluateOnNewDocument",
            "Page.addScriptToEvaluateOnNewDocument",
            "Target.setAutoAttach",
        ]
    );
    // The isolated world's source holds only its own entry; the page's world gets the
    // others, without a world name, and never in documents that exist already. A
    // plugin with scripts for the page's world only gets no binding.
    let source = |i: usize| messages[i].1["source"].as_str().unwrap().to_string();
    assert_eq!(messages[3].1["worldName"], "nl_a_w");
    assert!(source(3).contains(r#""c":["1"]"#) && !source(3).contains(r#""c":["2"]"#));
    for (i, code) in [(4, "2"), (5, "3")] {
        assert!(messages[i].1.get("worldName").is_none(), "{i}");
        assert!(messages[i].1.get("runImmediately").is_none(), "{i}");
        assert!(source(i).contains(&format!(r#""c":["{code}"]"#)), "{i}");
        assert!(!source(i).contains("nl.post") && source(i).contains("(function () {"));
    }
    let mut t = Tracker::new(worlds);
    t.attached("ROOT");
    // Each counts where its page-world patterns reach, whatever the path (`*.` takes
    // the domain itself too).
    assert_eq!(
        t.plugins_at("https://bank.example"),
        BTreeSet::from(["org.example.a", "org.example.m"])
    );
    assert_eq!(
        t.plugins_at("https://www.bank.example"),
        BTreeSet::from(["org.example.m"])
    );
    assert!(t.plugins_at("https://mail.example").is_empty());
    // A message from plugin a's world in a document only its page-world entry
    // reaches is dropped: messages come from where its isolated scripts run.
    created(&mut t, "ROOT", 4, "nl_a_w", "TOP", "https://bank.example");
    assert!(matches!(
        call(&mut t, "ROOT", 4, "__nl_a", "x"),
        Step::Dropped(_)
    ));
}
