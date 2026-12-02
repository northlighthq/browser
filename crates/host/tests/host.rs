//! The real host executables, `plugin-host` and `plugin-host-js`: what they report, what
//! they refuse, and how they end (`docs/plugins/ipc.md`, sections 4 and 6;
//! `docs/plugins/process-model.md`, sections 3 and 4). Every check runs against both.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

mod common;

use common::{Host, JS, WASM, frame, message};
use ipc::limits::PROTOCOL;
use ipc::messages::{BrowserMessage, HostMessage, Sandbox};
use std::os::unix::fs::MetadataExt;

/// Both host executables.
const HOSTS: [&str; 2] = [WASM, JS];

fn start(exe: &str, name: &str) -> Host {
    Host::start_exe(exe, name, &[], &[], None)
}

/// `init` with limits `exe` accepts: the JavaScript host runs one instance on one
/// worker, the WebAssembly host gets `workers`.
fn init(host: &mut Host, exe: &str, workers: u32, inbox: u32) -> HostMessage {
    if exe == JS {
        host.init(1, inbox, Some(1))
    } else {
        host.init(workers, inbox, None)
    }
}

#[test]
fn answers_init_with_ready_and_every_sandbox_layer() {
    for exe in HOSTS {
        answers_init_with_ready_and_every_sandbox_layer_in(exe);
    }
}

fn answers_init_with_ready_and_every_sandbox_layer_in(exe: &str) {
    let mut host = start(exe, "ready");
    let ready = init(&mut host, exe, 2, 64);
    let HostMessage::Ready {
        protocol, sandbox, ..
    } = ready
    else {
        panic!("{exe}: expected ready, got {ready:?}");
    };
    assert_eq!(protocol, PROTOCOL);
    let (_, _, stderr) = host.finish();
    assert!(
        sandbox.namespaces,
        "user namespaces are unavailable on this machine, so the host runs with reduced \
         isolation here: {stderr}"
    );
    assert!(
        sandbox.landlock,
        "Landlock is unavailable on this machine, so the host runs with reduced isolation \
         here: {stderr}"
    );
    assert_eq!(
        sandbox,
        Sandbox {
            seccomp: true,
            namespaces: true,
            landlock: true
        },
        "{exe}"
    );
}

#[test]
fn is_non_dumpable_once_ready() {
    // SAFETY: getuid takes no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    assert_ne!(
        uid, 0,
        "run the tests as a regular user: root may read any process"
    );
    for exe in HOSTS {
        let mut host = start(exe, "dumpable");
        assert!(matches!(
            init(&mut host, exe, 1, 8),
            HostMessage::Ready { .. }
        ));
        // proc(5): the files of a process that is not dumpable belong to root, and
        // another process of the same user cannot read its memory or environment.
        let pid = host.child.id();
        let status = std::fs::metadata(format!("/proc/{pid}/status")).unwrap();
        assert_eq!(status.uid(), 0, "{exe}");
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_err();
        assert_eq!(
            environ.kind(),
            std::io::ErrorKind::PermissionDenied,
            "{exe}"
        );
        let mem = std::fs::File::open(format!("/proc/{pid}/mem")).unwrap_err();
        assert_eq!(mem.kind(), std::io::ErrorKind::PermissionDenied, "{exe}");
    }
}

fn init_json() -> String {
    format!(
        r#"{{"t":"init","protocol":{PROTOCOL},"limits":{{"inbox":8,"workers":1}},"fuel_per_ms_hint":1}}"#
    )
}

/// Inputs the browser never sends: each must end the host with a failure status before
/// it answers anything.
fn hostile_first_frames() -> Vec<(&'static str, Vec<u8>)> {
    let init = init_json();
    let mut cases = vec![
        ("length under the header", 3u32.to_le_bytes().to_vec()),
        ("length over the limit", {
            let mut f = (256 * 1024 + 1u32).to_le_bytes().to_vec();
            f.extend_from_slice(&[1, 0, 0, 0]);
            f
        }),
        ("unknown kind", frame(3, 0, [0, 0], init.as_bytes())),
        ("flags", frame(1, 1, [0, 0], init.as_bytes())),
        ("reserved bytes", frame(1, 0, [0, 1], init.as_bytes())),
        ("unannounced attachment", frame(2, 0, [0, 0], b"module")),
        ("not JSON", message("{\"t\":\"init\",")),
        ("not UTF-8", frame(1, 0, [0, 0], b"{\"t\":\"\xff\"}")),
        ("unknown message", message(r#"{"t":"launch"}"#)),
        (
            "tag in another case",
            message(&init.replace("\"init\"", "\"Init\"")),
        ),
        (
            "unknown field",
            message(&init.replace("\"t\":\"init\"", "\"t\":\"init\",\"x\":1")),
        ),
        (
            "duplicate field",
            message(&init.replace(
                "\"t\":\"init\"",
                &format!("\"t\":\"init\",\"protocol\":{PROTOCOL}"),
            )),
        ),
        (
            "another protocol",
            message(&init.replace(
                &format!("\"protocol\":{PROTOCOL}"),
                &format!("\"protocol\":{}", PROTOCOL + 1),
            )),
        ),
        (
            "three workers",
            message(&init.replace("\"workers\":1", "\"workers\":3")),
        ),
        (
            "a dedicated host with two workers",
            message(&init.replace("\"workers\":1", "\"workers\":2,\"max_instances\":1")),
        ),
        ("ping before init", message(r#"{"t":"ping","seq":1}"#)),
        ("shutdown before init", message(r#"{"t":"shutdown"}"#)),
        (
            "unload before init",
            message(r#"{"t":"unload","instance":1,"reason":"idle"}"#),
        ),
        ("a frame cut short", {
            let mut f = message(&init);
            f.truncate(f.len() - 1);
            f
        }),
        ("a header cut short", message(&init)[..6].to_vec()),
    ];
    // An attachment announced and never sent.
    let module = b"\0asm\x01\0\0\0";
    let digest = ipc::codec::Sha256::of(module);
    cases.push((
        "a load before init",
        message(&format!(
            r#"{{"t":"load","instance":1,"memory_mib":1,"fuel":1,"start":{{"api":1,"granted":[],"config":{{}},"widgets":[],"theme":"light","reduced_motion":false,"locale":"en","reason":"event"}},"attachment":{{"len":{},"sha256":"{digest}"}}}}"#,
            module.len()
        )),
    ));
    cases
}

#[test]
fn malformed_frames_end_the_host_without_an_answer() {
    for exe in HOSTS {
        for (case, bytes) in hostile_first_frames() {
            let mut host = start(exe, "hostile");
            // The host may already have exited and closed its end.
            let _ = host.send_raw(&bytes);
            let (answer, status, stderr) = host.finish();
            assert!(answer.is_empty(), "{exe} {case}: answered {answer:?}");
            assert!(!status.success(), "{exe} {case}: exited with {status}");
            assert!(stderr.contains("error:"), "{exe} {case}: stderr {stderr:?}");
        }
    }
}

#[test]
fn malformed_frames_after_init_end_the_host() {
    for exe in HOSTS {
        for (case, bytes) in [
            ("not JSON", message("[")),
            ("a second init", message(&init_json())),
            ("an unknown kind", frame(9, 0, [0, 0], b"{}")),
            (
                "a delivery for an instance that is not loaded",
                message(r#"{"t":"deliver","instance":7,"delivery":{"d":"timer","timer":"tick"}}"#),
            ),
            (
                "an unload of an instance that is not loaded",
                message(r#"{"t":"unload","instance":7,"reason":"idle"}"#),
            ),
        ] {
            let mut host = start(exe, "hostile-after-init");
            assert!(matches!(
                init(&mut host, exe, 1, 8),
                HostMessage::Ready { .. }
            ));
            let _ = host.send_raw(&bytes);
            let (answer, status, stderr) = host.finish();
            assert!(answer.is_empty(), "{exe} {case}: answered {answer:?}");
            assert!(!status.success(), "{exe} {case}: exited with {status}");
            assert!(
                stderr.contains("protocol violation"),
                "{exe} {case}: {stderr:?}"
            );
        }
    }
}

#[test]
fn answers_pings_and_exits_cleanly_on_shutdown() {
    for exe in HOSTS {
        let mut host = start(exe, "ping");
        assert!(matches!(
            init(&mut host, exe, 2, 8),
            HostMessage::Ready { .. }
        ));
        for seq in [1, 2, 9_007_199_254_740_991] {
            host.send(&BrowserMessage::Ping { seq }, None);
            let HostMessage::Pong { seq: answer, .. } = host.recv_message() else {
                panic!("{exe}: expected pong");
            };
            assert_eq!(answer, seq);
        }
        host.send(&BrowserMessage::Shutdown {}, None);
        let (answer, status, stderr) = host.finish();
        assert!(answer.is_empty(), "{exe}");
        assert!(status.success(), "{exe} {status}: {stderr}");
    }
}

#[test]
fn exits_when_the_browser_closes_the_socket() {
    for exe in HOSTS {
        let mut host = start(exe, "closed");
        assert!(matches!(
            init(&mut host, exe, 1, 8),
            HostMessage::Ready { .. }
        ));
        let (answer, status, stderr) = host.finish();
        assert!(answer.is_empty(), "{exe}");
        assert!(status.success(), "{exe} {status}: {stderr}");
    }
}

#[test]
fn refuses_to_run_when_seccomp_cannot_be_installed() {
    // As on a kernel without seccomp filters: seccomp(2) fails.
    let refusals = &[(libc::SYS_seccomp, libc::EINVAL)];
    for exe in HOSTS {
        let mut host = Host::start_exe(exe, "no-seccomp", &[], refusals, None);
        let _ = host.send_raw(&message(&init_json()));
        let (answer, status, stderr) = host.finish();
        assert!(answer.is_empty(), "{exe}: answered {answer:?}");
        assert!(!status.success(), "{exe}");
        assert!(
            stderr.contains("cannot install the seccomp filter"),
            "{exe}: {stderr}"
        );
    }
}

#[test]
fn reports_missing_namespaces_and_landlock_and_says_why() {
    // As on a kernel without unprivileged user namespaces or Landlock.
    let refusals = &[
        (libc::SYS_unshare, libc::EPERM),
        (libc::SYS_landlock_create_ruleset, libc::ENOSYS),
    ];
    for exe in HOSTS {
        let mut host = Host::start_exe(exe, "reduced", &[], refusals, None);
        let ready = init(&mut host, exe, 1, 8);
        let (_, status, stderr) = host.finish();
        let HostMessage::Ready { sandbox, .. } = ready else {
            panic!("{exe}: expected ready, got {ready:?}");
        };
        assert_eq!(
            sandbox,
            Sandbox {
                seccomp: true,
                namespaces: false,
                landlock: false
            },
            "{exe}"
        );
        assert!(status.success(), "{exe} {status}: {stderr}");
        assert!(
            stderr.contains("warning: plugin isolation is reduced: cannot create namespaces"),
            "{exe}: {stderr}"
        );
        assert!(
            stderr.contains("warning: plugin isolation is reduced: landlock"),
            "{exe}: {stderr}"
        );
    }
}

#[test]
fn refuses_a_command_line_the_browser_never_passes() {
    let other_protocol = format!("--protocol={}", PROTOCOL + 1);
    for args in [
        &["--ipc-fd=3"][..],
        &["--protocol=1"],
        &["--ipc-fd=3", other_protocol.as_str()],
        &["--ipc-fd=3", "--protocol=1", "--no-sandbox"],
        &["--ipc-fd=4", "--protocol=1"],
    ] {
        for exe in HOSTS {
            let host = Host::start_exe(exe, "args", args, &[], None);
            let (answer, status, stderr) = host.finish();
            assert!(answer.is_empty(), "{exe} {args:?}");
            assert!(!status.success(), "{exe} {args:?}");
            assert!(stderr.starts_with("error: "), "{exe} {args:?}: {stderr}");
        }
    }
}

#[test]
fn refuses_a_descriptor_that_is_not_a_unix_stream_socket() {
    let null = std::fs::File::open("/dev/null").unwrap();
    let datagram = std::os::unix::net::UnixDatagram::pair().unwrap();
    use std::os::fd::AsRawFd;
    for exe in HOSTS {
        for fd in [null.as_raw_fd(), datagram.0.as_raw_fd()] {
            let host = Host::start_exe(exe, "not-a-socket", &[], &[], Some(fd));
            let (_, status, stderr) = host.finish();
            assert!(!status.success(), "{exe}");
            assert!(stderr.contains("is not"), "{exe}: {stderr}");
        }
    }
}
