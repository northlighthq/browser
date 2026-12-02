//! Starts the real `plugin-host` (or `plugin-host-js`) executable the way the browser
//! does (one Unix stream socket as fd 3, an empty environment, stdin and stdout on the
//! null device) and speaks the protocol to it.
//!
//! With `HOST_STRACE_DIR` set, every host runs under `strace -f` and leaves its trace
//! there (`<dir>/<executable>/<name>-<n>.trace`): the measurement of the system calls
//! each filter allows.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "helpers shared by several test files stop at the failing line"
)]

use ipc::codec::{Decoded, Decoder, ReadError};
use ipc::limits::PROTOCOL;
use ipc::messages::{BrowserMessage, HostLimits, HostMessage};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How long any answer may take. Generous: the host answers in milliseconds, but tests
/// run in parallel on a loaded machine.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// The WebAssembly host.
pub const WASM: &str = env!("CARGO_BIN_EXE_plugin-host");
/// The JavaScript host.
pub const JS: &str = env!("CARGO_BIN_EXE_plugin-host-js");

/// A seccomp filter installed in the child before it executes the host, to make one
/// system call fail as it would on a kernel without the feature: `(call, errno)`.
pub type Refusals = &'static [(i64, i32)];

/// A number for each trace this test process writes, so that hosts started with the
/// same name never share a file.
fn next_trace() -> String {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}-{n}", std::process::id())
}

pub struct Host {
    pub child: Child,
    pub socket: UnixStream,
    decoder: Decoder<HostMessage>,
}

/// One instruction of a classic BPF program (`struct sock_filter`).
#[repr(C)]
#[derive(Clone, Copy)]
struct Instruction {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct Program {
    len: u16,
    filter: *const Instruction,
}

/// Allows everything except the calls in `refusals`, which fail with their errno.
fn refusing(refusals: Refusals) -> Vec<Instruction> {
    let mut p = vec![Instruction {
        code: 0x20, // ld [nr]
        jt: 0,
        jf: 0,
        k: 0,
    }];
    for (nr, errno) in refusals {
        p.push(Instruction {
            code: 0x15, // jeq nr
            jt: 0,
            jf: 1,
            k: *nr as u32,
        });
        p.push(Instruction {
            code: 0x06, // ret ERRNO
            jt: 0,
            jf: 0,
            k: 0x0005_0000 | *errno as u32,
        });
    }
    p.push(Instruction {
        code: 0x06, // ret ALLOW
        jt: 0,
        jf: 0,
        k: 0x7fff_0000,
    });
    p
}

impl Host {
    /// Starts the WebAssembly host with the arguments the browser passes.
    pub fn start(name: &str) -> Host {
        Self::start_with(name, &[], &[], None)
    }

    /// Starts the JavaScript host with the arguments the browser passes.
    pub fn start_js(name: &str) -> Host {
        Self::start_exe(JS, name, &[], &[], None)
    }

    /// Starts the WebAssembly host with other arguments, a filter of refusals, or
    /// another descriptor as fd 3 (instead of the socket).
    pub fn start_with(name: &str, args: &[&str], refusals: Refusals, fd3: Option<RawFd>) -> Host {
        Self::start_exe(WASM, name, args, refusals, fd3)
    }

    /// Starts `exe` as [`Host::start_with`] starts the WebAssembly host.
    pub fn start_exe(
        exe: &str,
        name: &str,
        args: &[&str],
        refusals: Refusals,
        fd3: Option<RawFd>,
    ) -> Host {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(PATIENCE)).unwrap();
        let default_args = ["--ipc-fd=3".to_string(), format!("--protocol={PROTOCOL}")];
        let args: Vec<String> = if args.is_empty() {
            default_args.to_vec()
        } else {
            args.iter().map(|a| a.to_string()).collect()
        };
        let mut command = match std::env::var_os("HOST_STRACE_DIR") {
            Some(dir) => {
                let executable = std::path::Path::new(exe).file_name().unwrap();
                let dir = std::path::Path::new(&dir).join(executable);
                std::fs::create_dir_all(&dir).unwrap();
                let mut c = Command::new("strace");
                c.arg("-f")
                    .arg("-qq")
                    .arg("-o")
                    .arg(dir.join(format!("{name}-{}.trace", next_trace())))
                    .arg(exe);
                c
            }
            None => Command::new(exe),
        };
        command
            .args(&args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let fd = fd3.unwrap_or(theirs.as_raw_fd());
        let program = refusing(refusals);
        let with_filter = !refusals.is_empty();
        // SAFETY: the closure runs in the forked child before exec and calls only
        // async-signal-safe functions (dup2, fcntl, prctl, syscall) on memory prepared
        // before the fork.
        unsafe {
            command.pre_exec(move || {
                if fd == 3 {
                    if libc::fcntl(3, libc::F_SETFD, 0) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(fd, 3) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if with_filter {
                    let fprog = Program {
                        len: program.len() as u16,
                        filter: program.as_ptr(),
                    };
                    if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                        || libc::syscall(libc::SYS_seccomp, 1, 0, &fprog as *const Program) != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let child = command.spawn().unwrap();
        drop(theirs);
        Host {
            child,
            socket: ours,
            decoder: Decoder::new(),
        }
    }

    pub fn send(&mut self, message: &BrowserMessage, attachment: Option<&[u8]>) {
        ipc::codec::write(&mut self.socket, message, attachment).unwrap();
    }

    /// Writes bytes as they are, without the encoder's checks.
    pub fn send_raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.socket.write_all(bytes)
    }

    /// The next message, or `None` when the host closed the socket.
    pub fn recv(&mut self) -> Option<Decoded<HostMessage>> {
        match self.decoder.read(&mut self.socket) {
            Ok(decoded) => decoded,
            Err(ReadError::Io(e)) => panic!("no message from the host: {e}"),
            Err(ReadError::Violation(v)) => panic!("the host broke the protocol: {v}"),
        }
    }

    pub fn recv_message(&mut self) -> HostMessage {
        self.recv()
            .expect("a message before the host exits")
            .message
    }

    /// Sends `init` and returns the answer.
    pub fn init(&mut self, workers: u32, inbox: u32, max_instances: Option<u32>) -> HostMessage {
        self.send(
            &BrowserMessage::Init {
                protocol: PROTOCOL,
                limits: HostLimits {
                    inbox,
                    workers,
                    max_instances,
                },
                fuel_per_ms_hint: 3_000_000,
            },
            None,
        );
        self.recv_message()
    }

    /// Closes our end for writing, reads whatever the host still sends, and waits for
    /// it to exit. Returns the bytes it sent, its status and its stderr.
    pub fn finish(mut self) -> (Vec<u8>, ExitStatus, String) {
        let _ = self.socket.shutdown(std::net::Shutdown::Write);
        let mut rest = Vec::new();
        let _ = self.socket.read_to_end(&mut rest);
        let status = wait(&mut self.child);
        let mut stderr = String::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        (rest, status, stderr)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Only this test's own child, by its handle.
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Waits for the child to exit, killing it after [`PATIENCE`].
pub fn wait(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the host did not exit within {PATIENCE:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A frame as the codec writes it, from its parts, without checks.
pub fn frame(kind: u8, flags: u8, reserved: [u8; 2], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 4).to_le_bytes().to_vec();
    out.extend_from_slice(&[kind, flags, reserved[0], reserved[1]]);
    out.extend_from_slice(body);
    out
}

/// A message frame holding `json`.
pub fn message(json: &str) -> Vec<u8> {
    frame(1, 0, [0, 0], json.as_bytes())
}
