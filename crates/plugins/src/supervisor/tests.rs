//! The supervisor's rules, driven with an injected clock and simulated hosts.

use super::*;
use ipc::delivery::Theme;
use ipc::events::Location;
use ipc::messages::{Runtime, Sandbox};
use ipc::request::Error;
use ipc::text::Text;

mod requests;

const A: &str = "org.example.a";
const B: &str = "org.example.b";
const S1: &str = "org.example.agent";
const S2: &str = "org.example.logins";

fn appearance() -> Appearance {
    Appearance {
        theme: Theme::Light,
        reduced_motion: false,
        locale: Locale::new("en").unwrap(),
    }
}

fn spec(id: &str, kind: HostKind) -> PluginSpec {
    PluginSpec {
        id: id.to_string(),
        kind,
        program: Program::Wasm,
        module: Arc::from(&b"\0asm\x01\0\0\0"[..]),
        memory_mib: 16,
        api: 1,
        wake: [EventKind::TabCreated].into(),
        config: Json::new(serde_json::json!({})).unwrap(),
        logic_widgets: ["counter".to_string()].into(),
        storage: package::manifest::Storage {
            mode: package::manifest::StorageMode::Session,
            quota_mib: 1,
        },
        commands: ["open".to_string()].into(),
    }
}

fn created(tab: u32) -> Event {
    Event::TabCreated {
        tab,
        workspace: 1,
        location: Location::default(),
        opener: None,
    }
}

fn ready() -> HostMessage {
    HostMessage::Ready {
        protocol: PROTOCOL,
        runtime: Runtime {
            name: Text::new("wasmi").unwrap(),
            version: Text::new("2").unwrap(),
        },
        sandbox: Sandbox {
            seccomp: true,
            namespaces: true,
            landlock: true,
        },
    }
}

/// A supervisor with simulated hosts that start, answer `init` and confirm loads at
/// once, unless a test drives them by hand.
struct World {
    sup: Supervisor,
    now: Instant,
    /// Every action so far.
    log: Vec<Action>,
    /// Per host, the plugins it was sent a `load` for.
    loads: BTreeMap<HostId, Vec<String>>,
    /// Whether hosts start and confirm loads by themselves.
    auto: bool,
    batch: u64,
}

impl World {
    fn new() -> Self {
        Self::with(Timings::default())
    }

    fn with(timings: Timings) -> Self {
        let mut sup = Supervisor::new(timings, appearance());
        for (id, kind) in [
            (A, HostKind::Shared),
            (B, HostKind::Shared),
            (S1, HostKind::Dedicated),
            (S2, HostKind::Dedicated),
        ] {
            sup.add_plugin(spec(id, kind), Grants::default()).unwrap();
        }
        Self {
            sup,
            now: Instant::now(),
            log: Vec::new(),
            loads: BTreeMap::new(),
            auto: true,
            batch: 0,
        }
    }

    fn advance(&mut self, by: Duration) -> Vec<Action> {
        self.now += by;
        let out = self.sup.tick(self.now);
        self.run(out)
    }

    /// Records actions and plays the simulated hosts' part.
    fn run(&mut self, actions: Vec<Action>) -> Vec<Action> {
        let mut all = Vec::new();
        let mut queue: VecDeque<Action> = actions.into();
        while let Some(action) = queue.pop_front() {
            let mut next = Vec::new();
            match &action {
                Action::Send {
                    host,
                    message: BrowserMessage::Load { instance, .. },
                    ..
                } => {
                    let plugin = self.sup.instance_plugin(*instance).unwrap().to_string();
                    self.loads.entry(*host).or_default().push(plugin);
                    if self.auto {
                        next = self.sup.message(
                            *host,
                            HostMessage::Loaded {
                                instance: *instance,
                            },
                            self.now,
                        );
                    }
                }
                Action::Spawn(spec) if self.auto => {
                    next = self.sup.spawned(spec.id, Ok(()), self.now);
                }
                Action::Send {
                    host,
                    message: BrowserMessage::Init { .. },
                    ..
                } if self.auto => {
                    next = self.sup.message(*host, ready(), self.now);
                }
                Action::Send {
                    host,
                    message: BrowserMessage::Ping { seq },
                    ..
                } if self.auto => {
                    let running = List::new(vec![None]).unwrap();
                    next =
                        self.sup
                            .message(*host, HostMessage::Pong { seq: *seq, running }, self.now);
                }
                Action::Send {
                    host,
                    message: BrowserMessage::Shutdown {},
                    ..
                } if self.auto => {
                    next = self.sup.exited(*host, Exit::Code(0), self.now);
                }
                _ => {}
            }
            all.push(action);
            queue.extend(next);
        }
        self.log.extend(all.iter().cloned());
        all
    }

    /// Sends the plugin a batch with one `tab.created`, which wakes it.
    fn wake(&mut self, plugin: &str) -> Vec<Action> {
        self.batch += 1;
        let out = self
            .sup
            .events(plugin, self.batch, vec![created(1)], self.now);
        self.run(out)
    }

    fn msg(&mut self, host: HostId, message: HostMessage) -> Vec<Action> {
        let out = self.sup.message(host, message, self.now);
        self.run(out)
    }

    fn exit(&mut self, host: HostId, exit: Exit) -> Vec<Action> {
        let out = self.sup.exited(host, exit, self.now);
        self.run(out)
    }

    fn instance(&self, host: HostId) -> InstanceId {
        self.sup
            .instances
            .iter()
            .find(|(_, (_, h))| *h == host)
            .map(|(i, _)| *i)
            .unwrap()
    }

    fn instance_of(&self, plugin: &str) -> InstanceId {
        self.sup
            .instances
            .iter()
            .find(|(_, (p, _))| p == plugin)
            .map(|(i, _)| *i)
            .unwrap()
    }
}

fn killed(actions: &[Action]) -> Vec<HostId> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Kill(host) => Some(*host),
            _ => None,
        })
        .collect()
}

fn released(actions: &[Action]) -> Vec<u64> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Release { batch, .. } => Some(*batch),
            _ => None,
        })
        .collect()
}

fn reply(actions: &[Action]) -> Option<CallResult> {
    actions.iter().find_map(|a| match a {
        Action::Send {
            message:
                BrowserMessage::Deliver {
                    delivery: Delivery::Reply { result, .. },
                    ..
                },
            ..
        } => Some(result.clone()),
        _ => None,
    })
}

fn delivered_batches(actions: &[Action]) -> Vec<(u64, Vec<Event>)> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Send {
                message:
                    BrowserMessage::Deliver {
                        delivery: Delivery::Events { batch, events },
                        ..
                    },
                ..
            } => Some((*batch, events.to_vec())),
            _ => None,
        })
        .collect()
}

fn spawns(actions: &[Action]) -> Vec<HostSpec> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Spawn(spec) => Some(spec.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn ordinary_plugins_share_one_host_and_each_sensitive_one_gets_its_own() {
    let mut w = World::new();
    for plugin in [A, B, S1, S2] {
        w.wake(plugin);
    }
    let started = spawns(&w.log);
    assert_eq!(started.len(), 3, "{started:?}");
    let shared = w.sup.host_of(A).unwrap();
    assert_eq!(w.sup.host_of(B), Some(shared));
    assert_eq!(w.sup.host_spec(shared).unwrap().kind, HostKind::Shared);
    let (s1, s2) = (w.sup.host_of(S1).unwrap(), w.sup.host_of(S2).unwrap());
    assert!(s1 != shared && s2 != shared && s1 != s2);
    for host in [s1, s2] {
        let spec = w.sup.host_spec(host).unwrap();
        assert_eq!(spec.kind, HostKind::Dedicated);
        assert_eq!(spec.limits().max_instances, Some(1));
        assert_eq!(spec.limits().workers, 1);
        assert_eq!(spec.cgroup_leaf(), format!("dedicated-{}", host.0));
    }
    assert_eq!(w.loads[&shared], [A, B]);
    assert_eq!(w.sup.host_spec(shared).unwrap().cgroup_leaf(), "shared");
    assert_eq!(
        w.sup.host_spec(shared).unwrap().limits().max_instances,
        None
    );
}

#[test]
fn each_javascript_plugin_runs_alone_in_the_javascript_host() {
    let mut w = World::new();
    for id in ["org.example.js1", "org.example.js2"] {
        // Ordinary capabilities only: the program alone sends it to a host of its own.
        let spec = PluginSpec {
            program: Program::Js,
            ..spec(id, HostKind::Shared)
        };
        w.sup.add_plugin(spec, Grants::default()).unwrap();
    }
    for plugin in [A, "org.example.js1", B, "org.example.js2"] {
        w.wake(plugin);
    }
    let shared = w.sup.host_of(A).unwrap();
    assert_eq!(w.loads[&shared], [A, B]);
    let js1 = w.sup.host_of("org.example.js1").unwrap();
    let js2 = w.sup.host_of("org.example.js2").unwrap();
    assert!(js1 != shared && js2 != shared && js1 != js2);
    for host in [js1, js2] {
        let spec = w.sup.host_spec(host).unwrap();
        assert_eq!(spec.program, Program::Js);
        assert_eq!(spec.program.executable(), "plugin-host-js");
        assert_eq!(spec.kind, HostKind::Dedicated);
        assert_eq!(spec.limits().max_instances, Some(1));
        assert_eq!(spec.limits().workers, 1);
        assert_eq!(w.loads[&host].len(), 1);
    }
    assert_eq!(w.sup.host_spec(shared).unwrap().program, Program::Wasm);
}

#[test]
fn the_program_follows_the_modules_extension() {
    assert_eq!(Program::for_module("logic.wasm"), Some(Program::Wasm));
    assert_eq!(Program::for_module("a/b/logic.js"), Some(Program::Js));
    for other in [
        "logic",
        "logic.mjs",
        "logic.WASM",
        "logic.js.txt",
        "wasm",
        "",
    ] {
        assert_eq!(Program::for_module(other), None, "{other}");
    }
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Wake(&'static str),
    Unload(&'static str),
}

fn permutations(ops: &[Op]) -> Vec<Vec<Op>> {
    if ops.len() <= 1 {
        return vec![ops.to_vec()];
    }
    let mut all = Vec::new();
    for i in 0..ops.len() {
        let mut rest = ops.to_vec();
        let first = rest.remove(i);
        for mut tail in permutations(&rest) {
            tail.insert(0, first);
            all.push(tail);
        }
    }
    all
}

#[test]
fn load_sequences_in_every_order_never_mix_a_sensitive_plugin_with_another() {
    // Two sensitive plugins, sensitive and ordinary, unload and reload, in every order.
    let ops = [
        Op::Wake(A),
        Op::Wake(B),
        Op::Wake(S1),
        Op::Wake(S2),
        Op::Unload(S1),
        Op::Wake(S1),
        Op::Unload(A),
    ];
    for sequence in permutations(&ops) {
        let mut w = World::new();
        for op in &sequence {
            match *op {
                Op::Wake(p) => {
                    w.wake(p);
                }
                Op::Unload(p) => {
                    let out = w.sup.unload_plugin(p, UnloadReason::Disabled, w.now);
                    w.run(out);
                }
            }
            w.now += Duration::from_millis(1);
        }
        let kinds: BTreeMap<HostId, HostKind> =
            spawns(&w.log).iter().map(|s| (s.id, s.kind)).collect();
        assert_eq!(
            kinds.len(),
            spawns(&w.log).len(),
            "a host id was reused: {sequence:?}"
        );
        for (host, plugins) in &w.loads {
            match kinds[host] {
                HostKind::Dedicated => {
                    assert_eq!(plugins.len(), 1, "{host} got {plugins:?} in {sequence:?}");
                    assert!(plugins[0] == S1 || plugins[0] == S2, "{sequence:?}");
                }
                HostKind::Shared => {
                    assert!(
                        plugins.iter().all(|p| p == A || p == B),
                        "{host} got {plugins:?} in {sequence:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_message_naming_another_hosts_instance_kills_only_the_sender() {
    let mut w = World::new();
    w.wake(A);
    w.wake(S1);
    let shared = w.sup.host_of(A).unwrap();
    let dedicated = w.sup.host_of(S1).unwrap();
    let theirs = w.instance_of(S1);
    let out = w.msg(
        shared,
        HostMessage::Log {
            instance: theirs,
            level: LogLevel::Info,
            text: Text::new("x").unwrap(),
        },
    );
    assert_eq!(killed(&out), [shared]);
    w.exit(shared, Exit::Signal(9));
    assert!(matches!(w.sup.state(A), Some(State::Unloaded)));
    assert_eq!(w.sup.state(S1), Some(State::Loaded));
    assert_eq!(w.sup.host_of(S1), Some(dedicated));
    // The other direction, and an instance nobody ever ran.
    let mine = w.instance_of(S1);
    let out = w.msg(
        dedicated,
        HostMessage::Ack {
            instance: mine + 1000,
            batch: 1,
        },
    );
    assert_eq!(killed(&out), [dedicated]);
}

#[test]
fn a_violation_marks_every_plugin_of_the_host_and_pauses_its_slot() {
    let mut w = World::new();
    w.wake(A);
    w.wake(B);
    let shared = w.sup.host_of(A).unwrap();
    let out = w.sup.violation(shared, "a bad frame");
    assert_eq!(killed(&out), [shared]);
    let out = w.exit(shared, Exit::Signal(9));
    let failed: Vec<&str> = out
        .iter()
        .filter_map(|a| match a {
            Action::Report {
                plugin: Some(p),
                text,
                ..
            } if text.contains("plugin host misbehaved") => Some(p.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(failed, [A, B]);
    // Not restarted for 60 s.
    let out = w.wake(A);
    assert!(spawns(&out).is_empty());
    w.now += Duration::from_secs(61);
    let out = w.wake(A);
    assert_eq!(spawns(&out).len(), 1);
}

#[test]
fn messages_about_an_instance_the_browser_unloaded_are_dropped_quietly() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    w.wake(B);
    let out = w.sup.unload_plugin(A, UnloadReason::Disabled, w.now);
    w.run(out);
    let out = w.msg(
        host,
        HostMessage::Log {
            instance,
            level: LogLevel::Info,
            text: Text::new("late").unwrap(),
        },
    );
    assert!(out.is_empty(), "{out:?}");
}

#[test]
fn a_host_that_stops_answering_is_killed() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    w.auto = false;
    let out = w.advance(Duration::from_secs(5));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Send {
            message: BrowserMessage::Ping { .. },
            ..
        }
    )));
    let out = w.advance(Duration::from_millis(4999));
    assert!(killed(&out).is_empty());
    let out = w.advance(Duration::from_millis(1));
    assert_eq!(killed(&out), [host]);
}

#[test]
fn a_host_answering_pings_stays() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    w.auto = false;
    // Keep A busy enough not to unload: a batch in flight.
    for _ in 0..10 {
        let out = w.advance(Duration::from_secs(5));
        let seq = out.iter().find_map(|a| match a {
            Action::Send {
                message: BrowserMessage::Ping { seq },
                ..
            } => Some(*seq),
            _ => None,
        });
        if let Some(seq) = seq {
            let out = w.msg(
                host,
                HostMessage::Pong {
                    seq,
                    running: List::new(vec![None, None]).unwrap(),
                },
            );
            assert!(killed(&out).is_empty());
        }
    }
    assert!(killed(&w.log).is_empty());
}

#[test]
fn a_pong_for_no_ping_is_a_violation() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let out = w.msg(
        host,
        HostMessage::Pong {
            seq: 77,
            running: List::default(),
        },
    );
    assert_eq!(killed(&out), [host]);
}

#[test]
fn a_worker_busy_too_long_kills_its_host_and_fails_only_that_plugin() {
    let mut w = World::new();
    w.wake(A);
    w.wake(B);
    let host = w.sup.host_of(A).unwrap();
    w.auto = false;
    let a = w.instance_of(A);
    let out = w.advance(Duration::from_secs(5));
    let seq = out
        .iter()
        .find_map(|x| match x {
            Action::Send {
                message: BrowserMessage::Ping { seq },
                ..
            } => Some(*seq),
            _ => None,
        })
        .unwrap();
    let busy = Running {
        instance: a,
        ms: 2001,
    };
    let out = w.msg(
        host,
        HostMessage::Pong {
            seq,
            running: List::new(vec![Some(busy), None]).unwrap(),
        },
    );
    assert_eq!(killed(&out), [host]);
    w.exit(host, Exit::Signal(9));
    let p = &w.sup.plugins;
    assert_eq!(p[A].failures.len(), 1);
    assert_eq!(p[B].failures.len(), 0);
    assert_eq!(w.sup.state(B), Some(State::Unloaded));
}

#[test]
fn a_host_that_does_not_answer_init_is_killed() {
    let mut w = World::new();
    w.auto = false;
    let out = w.wake(A);
    let host = spawns(&out)[0].id;
    let out = w.sup.spawned(host, Ok(()), w.now);
    w.run(out);
    let out = w.advance(Duration::from_secs(5));
    assert_eq!(killed(&out), [host]);
}

#[test]
fn three_ends_of_the_shared_host_within_ten_minutes_disable_its_plugins() {
    let mut w = World::new();
    w.wake(S1);
    for round in 0..3 {
        w.wake(A);
        w.wake(B);
        let host = w.sup.host_of(A).unwrap();
        w.exit(host, Exit::Signal(11));
        w.now += Duration::from_secs(60);
        if round < 2 {
            assert_eq!(w.sup.state(A), Some(State::Unloaded), "round {round}");
        }
    }
    assert!(matches!(w.sup.state(A), Some(State::Disabled(_))));
    assert!(matches!(w.sup.state(B), Some(State::Disabled(_))));
    // The crashes counted against the shared host, not its plugins.
    assert_eq!(w.sup.plugins[A].failures.len(), 0);
    assert_eq!(w.sup.state(S1), Some(State::Loaded));
}

#[test]
fn ends_of_the_shared_host_further_apart_do_not_disable() {
    let mut w = World::new();
    for _ in 0..4 {
        w.wake(A);
        let host = w.sup.host_of(A).unwrap();
        w.exit(host, Exit::Signal(11));
        w.now += Duration::from_secs(301);
    }
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
}

#[test]
fn a_dedicated_hosts_crash_counts_against_its_plugin_only() {
    let mut w = World::new();
    w.wake(A);
    w.wake(S2);
    for _ in 0..3 {
        w.wake(S1);
        let host = w.sup.host_of(S1).unwrap();
        w.exit(host, Exit::Signal(11));
        w.now += Duration::from_secs(1);
    }
    assert!(matches!(w.sup.state(S1), Some(State::Disabled(_))));
    assert_eq!(w.sup.state(A), Some(State::Loaded));
    assert_eq!(w.sup.state(S2), Some(State::Loaded));
    assert!(w.sup.shared_ends.is_empty());
    assert!(!w.sup.shared_disabled);
    // A disabled plugin is not woken.
    let out = w.wake(S1);
    assert!(spawns(&out).is_empty());
    assert_eq!(released(&out), [w.batch]);
}

#[test]
fn a_shared_host_crash_fails_the_plugin_it_was_running_and_reloads_the_others_later() {
    let mut w = World::new();
    w.wake(A);
    w.wake(B);
    let host = w.sup.host_of(A).unwrap();
    w.auto = false;
    let b = w.instance_of(B);
    let out = w.advance(Duration::from_secs(5));
    let seq = out
        .iter()
        .find_map(|x| match x {
            Action::Send {
                message: BrowserMessage::Ping { seq },
                ..
            } => Some(*seq),
            _ => None,
        })
        .unwrap();
    w.msg(
        host,
        HostMessage::Pong {
            seq,
            running: List::new(vec![
                None,
                Some(Running {
                    instance: b,
                    ms: 10,
                }),
            ])
            .unwrap(),
        },
    );
    w.exit(host, Exit::Signal(11));
    assert_eq!(w.sup.plugins[B].failures.len(), 1);
    assert_eq!(w.sup.plugins[A].failures.len(), 0);
    w.auto = true;
    let out = w.wake(A);
    assert_eq!(spawns(&out).len(), 1);
    assert_eq!(w.sup.state(A), Some(State::Loaded));
}

#[test]
fn wake_false_events_are_dropped_while_unloaded() {
    let mut w = World::new();
    let out = w.sup.events(A, 1, vec![Event::TabClosed { tab: 4 }], w.now);
    let out = w.run(out);
    assert!(spawns(&out).is_empty());
    assert_eq!(released(&out), [1]);
    // In a batch that wakes the plugin, only the `wake: true` events are delivered.
    let out = w.sup.events(
        A,
        2,
        vec![
            Event::EventsDropped { count: 3 },
            Event::TabClosed { tab: 4 },
            created(5),
        ],
        w.now,
    );
    let out = w.run(out);
    assert_eq!(
        delivered_batches(&out),
        [(2, vec![Event::EventsDropped { count: 3 }, created(5)])]
    );
    // Once loaded, every event is delivered.
    let out = w.msg(
        w.sup.host_of(A).unwrap(),
        HostMessage::Ack {
            instance: w.instance_of(A),
            batch: 2,
        },
    );
    assert_eq!(released(&out), [2]);
    let out = w.sup.events(A, 3, vec![Event::TabClosed { tab: 4 }], w.now);
    assert_eq!(
        delivered_batches(&out),
        [(3, vec![Event::TabClosed { tab: 4 }])]
    );
}

#[test]
fn the_waking_batch_waits_for_loaded() {
    let mut w = World::new();
    w.auto = false;
    let out = w.wake(A);
    let host = spawns(&out)[0].id;
    assert!(delivered_batches(&out).is_empty());
    let out = w.sup.spawned(host, Ok(()), w.now);
    w.run(out);
    let out = w.msg(host, ready());
    assert!(delivered_batches(&out).is_empty());
    let instance = w.instance_of(A);
    let out = w.msg(host, HostMessage::Loaded { instance });
    assert_eq!(delivered_batches(&out), [(1, vec![created(1)])]);
}

#[test]
fn an_idle_instance_is_unloaded_after_30_s_and_reloaded_on_a_wake_event() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    // The batch is in flight: never idle while it waits for the acknowledgement.
    let out = w.advance(Duration::from_secs(40));
    assert!(!out.iter().any(|a| matches!(
        a,
        Action::Send {
            message: BrowserMessage::Unload { .. },
            ..
        }
    )));
    w.msg(host, HostMessage::Ack { instance, batch: 1 });
    w.advance(Duration::from_secs(29));
    assert_eq!(w.sup.state(A), Some(State::Loaded));
    let out = w.advance(Duration::from_secs(1));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Send {
            message: BrowserMessage::Unload {
                reason: UnloadReason::Idle,
                ..
            },
            ..
        }
    )));
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    // The empty shared host lingers 10 s, then is asked to shut down.
    let out = w.advance(Duration::from_secs(9));
    assert!(!out.iter().any(|a| matches!(
        a,
        Action::Send {
            message: BrowserMessage::Shutdown {},
            ..
        }
    )));
    let out = w.advance(Duration::from_secs(1));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Send {
            message: BrowserMessage::Shutdown {},
            ..
        }
    )));
    assert!(w.sup.hosts().is_empty());
    // A wake event starts a new host and loads the plugin again.
    let out = w.wake(A);
    assert_eq!(spawns(&out).len(), 1);
    assert_eq!(w.sup.state(A), Some(State::Loaded));
}

#[test]
fn a_dedicated_host_is_shut_down_when_its_instance_unloads() {
    let mut w = World::new();
    w.wake(S1);
    let host = w.sup.host_of(S1).unwrap();
    let out = w.sup.unload_plugin(S1, UnloadReason::Disabled, w.now);
    let shutdown = out.iter().any(|a| {
        matches!(a, Action::Send { host: h, message: BrowserMessage::Shutdown {}, .. } if *h == host)
    });
    assert!(shutdown);
    w.run(out);
    w.wake(S1);
    assert_ne!(w.sup.host_of(S1), Some(host));
}

#[test]
fn a_host_that_does_not_exit_after_shutdown_is_killed() {
    let mut w = World::new();
    w.wake(S1);
    let host = w.sup.host_of(S1).unwrap();
    w.auto = false;
    let out = w.sup.unload_plugin(S1, UnloadReason::Disabled, w.now);
    w.run(out);
    let out = w.advance(Duration::from_secs(5));
    assert_eq!(killed(&out), [host]);
}

#[test]
fn acknowledging_the_batch_in_flight_releases_it_and_another_gets_400() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    let ack = |batch| HostMessage::Request {
        instance,
        call: 9,
        request: PluginRequest::Ack { batch },
        attachment: None,
    };
    let out = w.msg(host, ack(5));
    assert!(killed(&out).is_empty());
    assert!(released(&out).is_empty());
    assert!(matches!(
        reply(&out),
        Some(CallResult::Err(Error {
            code: ErrorCode::Invalid,
            ..
        }))
    ));
    let out = w.msg(host, ack(1));
    assert_eq!(released(&out), [1]);
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
}

#[test]
fn requests_without_the_grant_get_403_and_granted_ones_are_carried_out() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    let notify = || HostMessage::Request {
        instance,
        call: 1,
        request: PluginRequest::Notify {
            text: Text::new("hi").unwrap(),
            actions: None,
        },
        attachment: None,
    };
    let out = w.msg(host, notify());
    assert!(matches!(
        reply(&out),
        Some(CallResult::Err(Error {
            code: ErrorCode::Denied,
            ..
        }))
    ));
    let grants = Grants {
        capabilities: [crate::capabilities::Capability::Notify].into(),
        net_hosts: BTreeSet::new(),
    };
    let out = w.sup.set_grants(A, grants, w.now);
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Send {
            message: BrowserMessage::Deliver {
                delivery: Delivery::GrantsChanged { .. },
                ..
            },
            ..
        }
    )));
    // Granted, it is handed to the browser and answered when the browser is done.
    let out = w.msg(host, notify());
    assert_eq!(reply(&out), None);
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Carry {
            carrier: Carrier::Browser,
            request: PluginRequest::Notify { .. },
            ..
        }
    )));
    let out = w
        .sup
        .reply(instance, 1, CallResult::Ok(Response::Done {}), None, w.now);
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
}

#[test]
fn a_request_before_loaded_is_a_violation() {
    let mut w = World::new();
    w.auto = false;
    let out = w.wake(A);
    let host = spawns(&out)[0].id;
    let out = w.sup.spawned(host, Ok(()), w.now);
    w.run(out);
    w.msg(host, ready());
    let instance = w.instance_of(A);
    let out = w.msg(
        host,
        HostMessage::Request {
            instance,
            call: 1,
            request: PluginRequest::ConfigGet {},
            attachment: None,
        },
    );
    assert_eq!(killed(&out), [host]);
}

#[test]
fn three_failed_loads_within_ten_minutes_disable_the_plugin() {
    let mut w = World::new();
    w.auto = false;
    for i in 0..3 {
        let out = w.wake(S1);
        let host = spawns(&out)[0].id;
        let out = w.sup.spawned(host, Ok(()), w.now);
        w.run(out);
        w.msg(host, ready());
        let instance = w.instance(host);
        let out = w.msg(
            host,
            HostMessage::LoadFailed {
                instance,
                reason: LoadFailure::MissingImport {
                    name: Text::new("env.f").unwrap(),
                },
            },
        );
        // The browser unloads the instance and stops the host.
        assert!(out.iter().any(|a| matches!(
            a,
            Action::Send {
                message: BrowserMessage::Unload {
                    reason: UnloadReason::Failed,
                    ..
                },
                ..
            }
        )));
        assert!(out.iter().any(|a| matches!(
            a,
            Action::Send {
                message: BrowserMessage::Shutdown {},
                ..
            }
        )));
        let out = w.sup.exited(host, Exit::Code(0), w.now);
        w.run(out);
        if i < 2 {
            assert_eq!(w.sup.state(S1), Some(State::Unloaded));
        }
    }
    assert!(matches!(w.sup.state(S1), Some(State::Disabled(_))));
}

#[test]
fn fuel_traps_fail_the_plugin_on_the_third_in_a_row() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    let trap = || HostMessage::Trap {
        instance,
        kind: TrapKind::Fuel,
        during: DeliveryKind::Timer,
    };
    w.msg(host, trap());
    w.msg(host, trap());
    assert_eq!(w.sup.state(A), Some(State::Loaded));
    w.msg(host, trap());
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    assert_eq!(w.sup.plugins[A].failures.len(), 1);
}

#[test]
fn a_trap_during_events_releases_the_batch() {
    let mut w = World::new();
    w.wake(A);
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    let out = w.msg(
        host,
        HostMessage::Trap {
            instance,
            kind: TrapKind::Unreachable,
            during: DeliveryKind::Events,
        },
    );
    assert_eq!(released(&out), [1]);
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
}

#[test]
fn wake_ups_are_limited_to_six_a_minute() {
    let mut w = World::new();
    for i in 0..6 {
        w.wake(A);
        assert_eq!(w.sup.state(A), Some(State::Loaded), "wake {i}");
        let out = w.sup.unload_plugin(A, UnloadReason::Idle, w.now);
        w.run(out);
    }
    let out = w.wake(A);
    assert_eq!(released(&out), [w.batch]);
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    w.now += Duration::from_secs(60);
    w.wake(A);
    assert_eq!(w.sup.state(A), Some(State::Loaded));
}

#[test]
fn a_host_that_stops_reading_is_killed_once_as_hung_and_its_plugins_reload_later() {
    let mut w = World::new();
    w.wake(A);
    w.wake(B);
    let host = w.sup.host_of(A).unwrap();
    let out = w.sup.stalled(host);
    assert_eq!(killed(&out), [host]);
    w.run(out);
    // Its queue stays full until it is gone: one kill is enough.
    assert!(killed(&w.sup.stalled(host)).is_empty());
    w.exit(host, Exit::Signal(9));
    // Nothing was running: no plugin is blamed, both load again on their next wake.
    let p = &w.sup.plugins;
    assert_eq!((p[A].failures.len(), p[B].failures.len()), (0, 0));
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    w.wake(A);
    assert_eq!(w.sup.state(A), Some(State::Loaded));
    assert_ne!(w.sup.host_of(A), Some(host));
}

#[test]
fn a_host_that_starts_after_shutdown_is_killed_without_init() {
    let mut w = World::new();
    w.auto = false;
    let out = w.wake(A);
    let host = spawns(&out)[0].id;
    let out = w.sup.shutdown(w.now);
    w.run(out);
    let out = w.sup.spawned(host, Ok(()), w.now);
    assert_eq!(killed(&out), [host]);
    assert!(
        !out.iter().any(|a| matches!(a, Action::Send { .. })),
        "{out:?}"
    );
}

#[test]
fn a_failed_spawn_leaves_the_plugin_unloaded_and_drops_its_batch() {
    let mut w = World::new();
    w.auto = false;
    let out = w.wake(A);
    let host = spawns(&out)[0].id;
    let out = w.sup.spawned(host, Err("no such file".into()), w.now);
    assert_eq!(released(&out), [1]);
    assert_eq!(w.sup.state(A), Some(State::Unloaded));
    assert!(w.sup.hosts().is_empty());
}

#[test]
fn the_deadline_follows_the_earliest_timer() {
    let mut w = World::new();
    assert_eq!(w.sup.next_deadline(), None);
    w.wake(A);
    let ping = w.now + Duration::from_secs(5);
    assert_eq!(w.sup.next_deadline(), Some(ping));
}

#[test]
fn a_stopped_plugin_is_not_woken_again_until_it_is_added_anew() {
    let mut w = World::new();
    w.wake(A);
    assert_eq!(w.sup.state(A), Some(State::Loaded));
    let out = w.sup.stop_plugin(A, UnloadReason::Uninstalled, w.now);
    w.run(out);
    // Events no longer wake it: the batch is released at once.
    let out = w.wake(A);
    assert_eq!(released(&out), [w.batch]);
    assert!(matches!(w.sup.state(A), Some(State::Disabled(_))));
    // Adding a plugin that runs (B) again is refused...
    assert!(
        w.sup
            .add_plugin(spec(B, HostKind::Shared), Grants::default())
            .is_err()
    );
    // ...and a stopped one is replaced: reinstalled or updated, it runs again.
    w.sup
        .add_plugin(spec(A, HostKind::Shared), Grants::default())
        .unwrap();
    w.wake(A);
    assert_eq!(w.sup.state(A), Some(State::Loaded));
}
mod widgets;

#[test]
fn a_host_gets_nothing_but_init_until_it_says_ready() {
    let mut w = World::new();
    w.auto = false;
    let out = w.wake(A);
    let host = spawns(&out)[0].id;
    let out = w.sup.spawned(host, Ok(()), w.now);
    let mut sent = w.run(out);
    // More events while the host starts: they wait, as does the plugin's load.
    sent.extend(w.wake(A));
    sent.extend(w.advance(Duration::from_secs(1)));
    let to_host: Vec<&BrowserMessage> = sent
        .iter()
        .filter_map(|a| match a {
            Action::Send {
                host: h, message, ..
            } if *h == host => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(to_host.len(), 1, "{to_host:?}");
    assert!(
        matches!(to_host[0], BrowserMessage::Init { .. }),
        "{to_host:?}"
    );
    // After `ready`, the plugin is loaded.
    let out = w.msg(host, ready());
    assert_eq!(w.loads.get(&host).map(Vec::len), Some(1), "{out:?}");
}

#[test]
fn a_host_found_traced_at_ready_is_killed_before_any_load() {
    let mut w = World::new();
    w.auto = false;
    let out = w.wake(A);
    let host = spawns(&out)[0].id;
    let out = w.sup.spawned(host, Ok(()), w.now);
    w.run(out);
    let out = w.sup.traced(host, "process 31337 was tracing it");
    let out = w.run(out);
    assert_eq!(killed(&out), [host]);
    let reported = out.iter().any(|a| {
        matches!(a, Action::Report { severity: Severity::Error, text, .. }
            if text.contains("process 31337 was tracing it"))
    });
    assert!(reported, "{out:?}");
    // The host's `ready`, if it still arrives, is ignored: nothing is loaded into it.
    let out = w.msg(host, ready());
    assert!(!w.loads.contains_key(&host), "{out:?}");
    // Reported once, however often it is asked.
    assert!(w.sup.traced(host, "again").is_empty());
}
