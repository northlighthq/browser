//! The protocol loop: sandbox first, then `init`, then messages until `shutdown` or the
//! end of the stream (`docs/plugins/ipc.md`, section 4).
//!
//! One thread reads the socket. Every frame goes through `ipc`'s decoder, which checks
//! frame limits, JSON and the message rules; anything it refuses, and any message the
//! host's state forbids (anything before `init`, a second `init`), ends the host with a
//! non-zero status and no answer. The browser treats the exit like any host crash.

use crate::args::Args;
use crate::sandbox::{self, Layers};
use ipc::codec::{self, Decoder, ReadError};
use ipc::limits::PROTOCOL;
use ipc::messages::{BrowserMessage, HostMessage, Runtime, Sandbox};
use ipc::text::{List, Text};
use std::fs::File;
use std::io::Write;
use std::os::fd::{FromRawFd, RawFd};
use std::sync::Mutex;

/// Runs the host on the socket `args.ipc_fd` until the browser shuts it down or closes
/// the socket. `Err` says why the host must exit with a failure status: a sandbox layer
/// that is required could not be set up, the socket broke, or the browser broke the
/// protocol.
pub fn run(args: Args) -> Result<(), String> {
    if args.protocol != PROTOCOL {
        return Err(format!(
            "the browser speaks protocol {}, this host speaks {PROTOCOL}",
            args.protocol
        ));
    }
    check_socket(args.ipc_fd)?;
    let (layers, ()) = sandbox::enter(args.ipc_fd, || Ok(()))?;
    warn_reduced(&layers);
    // SAFETY: `check_socket` showed the descriptor is open, and nothing else in this
    // process owns it: the sandbox closed every other inherited descriptor and the host
    // opens none.
    let socket = unsafe { File::from_raw_fd(args.ipc_fd) };
    // Never closed: the filter refuses `close` (and the `fcntl` with which debug builds
    // check a descriptor before closing it), and the kernel closes it when the host
    // exits.
    let socket = std::mem::ManuallyDrop::new(socket);
    serve(&socket, &layers)
}

/// The browser hands the host one end of a Unix stream socket pair; anything else as
/// that descriptor means the host was started by something else.
fn check_socket(fd: RawFd) -> Result<(), String> {
    let option = |name: libc::c_int| -> Result<libc::c_int, String> {
        let mut value: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: `value` and `len` are valid for writing an int, as SO_DOMAIN and
        // SO_TYPE return; the descriptor is only queried.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                name,
                (&mut value as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        if rc != 0 {
            return Err(format!(
                "descriptor {fd} is not the browser's socket: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(value)
    };
    if option(libc::SO_DOMAIN)? != libc::AF_UNIX || option(libc::SO_TYPE)? != libc::SOCK_STREAM {
        return Err(format!(
            "descriptor {fd} is not a Unix stream socket from the browser"
        ));
    }
    Ok(())
}

/// Says on stderr, which the browser reads, which defence-in-depth layer is missing and
/// why; `ready` reports the same as booleans.
fn warn_reduced(layers: &Layers) {
    if let Err(reason) = &layers.namespaces {
        eprintln!("warning: plugin isolation is reduced: {reason}");
    }
    if let Err(reason) = &layers.landlock {
        eprintln!("warning: plugin isolation is reduced: {reason}");
    }
}

/// Writes frames to the browser. One lock, so that the frames of one message (and its
/// attachment) are never interleaved with another's.
struct Outbox<'a> {
    socket: Mutex<&'a File>,
}

impl Outbox<'_> {
    fn send(&self, message: &HostMessage) -> Result<(), String> {
        let frames = codec::encode(message, None)
            .map_err(|e| format!("cannot send {}: {e}", message.kind().name()))?;
        let mut socket = self
            .socket
            .lock()
            .map_err(|_| "a thread failed while writing to the browser".to_string())?;
        socket
            .write_all(&frames)
            .map_err(|e| format!("cannot write to the browser: {e}"))
    }
}

fn serve(socket: &File, layers: &Layers) -> Result<(), String> {
    let outbox = Outbox {
        socket: Mutex::new(socket),
    };
    let mut decoder = Decoder::<BrowserMessage>::new();
    let mut initialized = false;
    loop {
        let decoded = match decoder.read(&mut &*socket) {
            Ok(Some(decoded)) => decoded,
            // The browser closed the socket between messages: it is gone or done.
            Ok(None) => return Ok(()),
            Err(ReadError::Io(e)) => return Err(format!("cannot read from the browser: {e}")),
            Err(ReadError::Violation(v)) => return Err(format!("protocol violation: {v}")),
        };
        let message = decoded.message;
        match (&message, initialized) {
            (BrowserMessage::Init { .. }, false) => {
                initialized = true;
                outbox.send(&ready(layers)?)?;
            }
            (_, false) => {
                return Err(format!(
                    "protocol violation: {} before init",
                    message.kind().name()
                ));
            }
            (BrowserMessage::Init { .. }, true) => {
                return Err("protocol violation: a second init".into());
            }
            (BrowserMessage::Ping { seq }, true) => {
                outbox.send(&HostMessage::Pong {
                    seq: *seq,
                    running: List::default(),
                })?;
            }
            (BrowserMessage::Shutdown {}, true) => return Ok(()),
            (BrowserMessage::Load { .. }, true) => {
                return Err("this plugin host cannot load plugins: no runtime is linked".into());
            }
            (
                BrowserMessage::Deliver { instance, .. } | BrowserMessage::Unload { instance, .. },
                true,
            ) => {
                return Err(format!(
                    "protocol violation: {} names instance {instance}, which is not loaded",
                    message.kind().name()
                ));
            }
        }
    }
}

fn ready(layers: &Layers) -> Result<HostMessage, String> {
    let text = |s: &str| Text::new(s).map_err(|_| format!("runtime text {s} is too long"));
    Ok(HostMessage::Ready {
        protocol: PROTOCOL,
        // No plugin runtime is linked yet; `load` is refused.
        runtime: Runtime {
            name: text("none")?,
            version: text("0")?,
        },
        sandbox: Sandbox {
            // `enter` fails without the filter, so a host that answers has it.
            seccomp: true,
            namespaces: layers.namespaces.is_ok(),
            landlock: layers.landlock.is_ok(),
        },
    })
}
