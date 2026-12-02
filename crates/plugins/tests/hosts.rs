//! The `plugin-io` thread running real `plugin-host` processes with the fixture plugin
//! (`tools/e2e/fixtures/plugin/`), which logs "started" when loaded and acknowledges
//! every batch of events: placement in processes, heartbeats, protocol violations and
//! the limits of a dedicated host.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

mod common;

use common::{PATIENCE, Run, TempDir, alive, appearance, created, host_dir, plugin};
use ipc::codec::{Decoder, encode};
use ipc::limits::PROTOCOL;
use ipc::messages::{BrowserMessage, HostMessage};
use plugins::broker::Grants;
use plugins::hosts::Output;
use plugins::hosts::launch::{Placement, launch};
use plugins::supervisor::{Action, HostId, Supervisor, Timings};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

const A: &str = "org.example.a";
const B: &str = "org.example.b";
const AGENT: &str = "org.example.agent";
const LOGINS: &str = "org.example.logins";

/// The host a report "loaded in ... (plugin host N)" names.
fn loaded_in(run: &mut Run, plugin: &str) -> String {
    let text = run.report(Some(plugin), "loaded in");
    let start = text.find('(').unwrap();
    text[start + 1..text.len() - 1].to_string()
}

/// A JavaScript plugin like the fixture: logs "started" and acknowledges every batch.
const JS_LOGIC: &str = r#"
export function start() { nl.log(1, "started"); }
export function handle(json) {
    const d = JSON.parse(json);
    if (d.d === "events") {
        nl.send(JSON.stringify({ call: d.batch, request: { req: "ack", batch: d.batch } }));
    }
}
"#;

#[test]
fn a_javascript_plugin_runs_in_a_javascript_host_of_its_own() {
    assert!(
        host_dir().join("plugin-host-js").is_file(),
        "no plugin-host-js next to plugin-host: build it first (cargo build -p host)"
    );
    let mut run = Run::start(host_dir(), Timings::default());
    run.add(plugin(A, &["tabs.read"]));
    // Ordinary capabilities only: the program alone keeps it out of the shared host.
    let js = plugins::supervisor::PluginSpec {
        id: "org.example.js".to_string(),
        program: plugins::supervisor::Program::Js,
        module: std::sync::Arc::from(JS_LOGIC.as_bytes()),
        ..plugin("org.example.js", &["tabs.read"])
    };
    run.add(js);
    run.wake(A, 1);
    run.wake("org.example.js", 1);
    let shared = loaded_in(&mut run, A);
    let own = run.report(Some("org.example.js"), "loaded in");
    assert!(own.starts_with("loaded in its own plugin host"), "{own}");
    assert!(!own.contains(&shared), "{own}");
    run.wait("the JavaScript plugin's start", |o| {
        matches!(o, Output::Log { plugin, text, .. } if plugin == "org.example.js" && text == "started")
    });
    run.released(A, 1);
    run.released("org.example.js", 1);
    let pids = [run.started().1, run.started().1];
    // The hosts are not dumpable, so `/proc/<pid>/exe` is closed to us; the command name
    // (the executable's, at most 15 bytes) is not.
    let exes: Vec<String> = pids
        .iter()
        .map(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/comm"))
                .unwrap()
                .trim()
                .to_string()
        })
        .collect();
    let mut sorted = exes.clone();
    sorted.sort();
    assert_eq!(sorted, ["plugin-host", "plugin-host-js"], "{exes:?}");
}

#[test]
fn ordinary_plugins_share_one_process_and_each_sensitive_one_gets_its_own() {
    let mut run = Run::start(host_dir(), Timings::default());
    run.add(plugin(A, &["tabs.read"]));
    run.add(plugin(B, &["tabs.origins"]));
    run.add(plugin(AGENT, &["tabs.read", "automation"]));
    for (i, id) in [A, AGENT, B].into_iter().enumerate() {
        run.wake(id, i as u64 + 1);
    }
    let mut hosts = BTreeMap::new();
    for id in [A, B, AGENT] {
        hosts.insert(id, loaded_in(&mut run, id));
        // The guest's `start` ran: the module was loaded and instantiated.
        run.wait(
            &format!("{id} started"),
            |o| matches!(o, Output::Log { plugin, text, .. } if plugin == id && text == "started"),
        );
    }
    run.released(A, 1);
    run.released(AGENT, 2);
    run.released(B, 3);
    assert_eq!(hosts[A], hosts[B], "the ordinary plugins share a host");
    assert_ne!(hosts[A], hosts[AGENT], "automation runs apart");
    let first = run.started();
    let second = run.started();
    assert_ne!(first.1, second.1);
    assert!(alive(first.1) && alive(second.1));
    assert!(
        run.all(|o| matches!(o, Output::Started { .. })).len() == 2,
        "two processes for three plugins"
    );
    // Without a scope, hosts run in the browser's cgroup, and the browser says so.
    run.report(None, "own cgroup");

    // A second sensitive plugin is not put with the first one either.
    run.add(plugin(LOGINS, &["credentials.fill"]));
    run.wake(LOGINS, 4);
    let logins = loaded_in(&mut run, LOGINS);
    run.released(LOGINS, 4);
    let third = run.started();
    assert!(
        logins != hosts[A] && logins != hosts[AGENT],
        "{logins} is a third host"
    );
    assert!(third.1 != first.1 && third.1 != second.1);
}

#[test]
fn a_host_that_stops_answering_is_killed_and_its_plugin_comes_back_in_a_new_one() {
    let timings = Timings {
        ping_every: Duration::from_millis(200),
        pong_within: Duration::from_millis(1500),
        ..Timings::default()
    };
    let mut run = Run::start(host_dir(), timings);
    run.add(plugin(A, &[]));
    run.wake(A, 1);
    run.released(A, 1);
    let (host, pid) = run.started();
    // A stopped process reads nothing and answers nothing. Our own child, by its PID,
    // which `plugin-io` has not reaped: it has not exited.
    // SAFETY: stopping a process this test started.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    let killing = run.report(None, &format!("killing {host}"));
    assert!(killing.contains("stopped answering"), "{killing}");
    run.report(None, &format!("{host} was stopped"));
    // The next wake-up starts a new host and loads the plugin there.
    run.wake(A, 2);
    let (again, new_pid) = run.started();
    assert_ne!(again, host);
    assert_ne!(new_pid, pid);
    run.released(A, 2);
}

/// A `plugin-host` stand-in: the real host, except for the first start after the file
/// `bad` appears next to it, which writes a malformed frame and waits.
fn wrapper(dir: &TempDir) {
    let real = host_dir().join("plugin-host");
    let bad = dir.0.join("bad");
    let script = format!(
        "#!/bin/sh\n\
         if [ -e '{bad}' ]; then\n\
           /usr/bin/rm '{bad}'\n\
           printf '\\377\\377\\377\\377\\001\\000\\000\\000' >&3\n\
           exec /usr/bin/sleep 60\n\
         fi\n\
         exec '{real}' \"$@\"\n",
        bad = bad.display(),
        real = real.display(),
    );
    let path = dir.0.join("plugin-host");
    std::fs::write(&path, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_protocol_violation_kills_only_that_host_and_marks_its_plugin() {
    let dir = TempDir::new("violation");
    wrapper(&dir);
    let mut run = Run::start(dir.0.clone(), Timings::default());
    run.add(plugin(A, &[]));
    run.add(plugin(LOGINS, &["credentials.fill"]));
    run.wake(A, 1);
    run.released(A, 1);
    let (shared, shared_pid) = run.started();

    std::fs::write(dir.0.join("bad"), b"").unwrap();
    run.wake(LOGINS, 1);
    let (bad, _) = run.started();
    assert_ne!(bad, shared);
    let killing = run.report(None, &format!("killing {bad}"));
    assert!(killing.contains("broke the protocol"), "{killing}");
    run.report(Some(LOGINS), "plugin host misbehaved");
    // The batch that woke it is released, so the bus is not stuck on it.
    run.released(LOGINS, 1);

    // The shared host was not touched: it still runs the other plugin's events.
    assert!(alive(shared_pid));
    run.wake(A, 2);
    run.released(A, 2);
    assert!(
        run.all(|o| matches!(o, Output::Report { text, .. } if text.contains(&format!("killing {shared}"))))
            .is_empty()
    );
}

/// Sends `message` to a host started with `launch`, blocking.
fn send(
    socket: &mut std::os::unix::net::UnixStream,
    message: &BrowserMessage,
    attachment: Option<&[u8]>,
) {
    socket
        .write_all(&encode(message, attachment).unwrap())
        .unwrap();
}

/// The next message from a host started with `launch`, blocking.
fn receive(
    socket: &mut std::os::unix::net::UnixStream,
    decoder: &mut Decoder<HostMessage>,
) -> HostMessage {
    // One byte at a time, so that nothing of the next message is read with this one.
    let mut byte = [0u8; 1];
    loop {
        let n = socket.read(&mut byte).unwrap();
        assert!(n > 0, "the host closed its socket");
        if let (_, Some(decoded)) = decoder.feed(&byte).unwrap() {
            return decoded.message;
        }
    }
}

/// Waits for our child `pid` to exit: its exit code, or the signal as a negative number.
fn exit_of(pid: libc::pid_t) -> i32 {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let mut status = 0;
        // SAFETY: waiting for our own child without blocking.
        let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        assert!(rc >= 0, "waitpid: {}", std::io::Error::last_os_error());
        if rc == pid {
            return if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status)
            } else {
                -libc::WTERMSIG(status)
            };
        }
        assert!(Instant::now() < deadline, "the host did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_dedicated_host_exits_with_an_error_on_a_second_load() {
    // The supervisor's own messages for a dedicated plugin, carried by hand.
    let now = Instant::now();
    let mut supervisor = Supervisor::new(Timings::default(), appearance());
    supervisor
        .add_plugin(plugin(LOGINS, &["credentials.fill"]), Grants::default())
        .unwrap();
    let actions = supervisor.events(LOGINS, 1, vec![created(1)], now);
    let Some(Action::Spawn(spec)) = actions.first() else {
        panic!("no spawn: {actions:?}");
    };
    assert_eq!(spec.limits().max_instances, Some(1));
    let host: HostId = spec.id;
    let child = launch(
        &host_dir().join(spec.program.executable()),
        &["--ipc-fd=3".to_string(), format!("--protocol={PROTOCOL}")],
        None,
    )
    .unwrap();
    assert_eq!(child.placement, Placement::None);
    let mut socket = child.socket.try_clone().unwrap();
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(PATIENCE)).unwrap();
    let mut decoder = Decoder::new();

    let mut pending = supervisor.spawned(host, Ok(()), now);
    let mut load = None;
    let mut loaded = false;
    while !loaded {
        for action in std::mem::take(&mut pending) {
            if let Action::Send {
                message,
                attachment,
                ..
            } = action
            {
                if matches!(message, BrowserMessage::Load { .. }) {
                    load = Some((message.clone(), attachment.clone()));
                }
                send(&mut socket, &message, attachment.as_deref());
            }
        }
        let message = receive(&mut socket, &mut decoder);
        loaded = matches!(message, HostMessage::Loaded { .. });
        pending = supervisor.message(host, message, now);
    }

    // The same module again, as a second instance: the host refuses to run it.
    let Some((
        BrowserMessage::Load {
            instance,
            memory_mib,
            fuel,
            start,
            attachment,
        },
        bytes,
    )) = load
    else {
        panic!("no load was sent");
    };
    let second = BrowserMessage::Load {
        instance: instance + 1,
        memory_mib,
        fuel,
        start,
        attachment,
    };
    send(&mut socket, &second, bytes.as_deref());
    let code = exit_of(child.pid);
    assert!(code > 0, "the host ended with {code}");
}
