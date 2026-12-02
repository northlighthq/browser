//! The protocol loop: sandbox first, then `init`, then messages until `shutdown` or the
//! end of the stream (`docs/plugins/ipc.md`, section 4).
//!
//! One thread reads the socket. Every frame goes through `ipc`'s decoder, which checks
//! frame limits, JSON and the message rules; anything it refuses, and any message the
//! host's state forbids (anything before `init`, a second `init`, a delivery for an
//! instance that is not loaded), ends the host with a non-zero status and no answer.
//! The browser treats the exit like any host crash. Loads and deliveries go to the
//! [`Scheduler`]'s workers, which run them and write what the guests send.
//!
//! The loop does not know the runtime: it serves any [`Runtime`], described by an
//! [`Engine`], so that every host executable has the same sandbox, framing and protocol
//! state (`docs/plugins/process-model.md`, section 4).

use crate::args::Args;
use crate::sandbox::{self, Layers, Profile};
use crate::scheduler::{self, Load, Outbox, Queued, Runtime, Scheduler};
use ipc::codec::{Decoder, ReadError};
use ipc::limits::PROTOCOL;
use ipc::messages::{self, BrowserMessage, HostMessage, Sandbox};
use ipc::text::{List, Text};
use std::fs::File;
use std::io::Write;
use std::os::fd::{FromRawFd, RawFd};
use std::sync::Mutex;
use std::time::Instant;

const MIB: usize = 1024 * 1024;

/// A runtime as a host executable serves it.
pub struct Engine<R> {
    /// The runtime's name in `ready`.
    pub name: &'static str,
    /// The runtime's version in `ready`.
    pub version: &'static str,
    /// The system calls the filter allows: the ones this runtime was measured to make.
    pub profile: Profile,
    /// Creates the runtime. Called before the sandbox, so it may do what the filter
    /// would refuse; nothing it creates may need a call the filter refuses later.
    pub new: fn() -> Result<R, String>,
}

/// Runs the host on the socket `args.ipc_fd` until the browser shuts it down or closes
/// the socket. `Err` says why the host must exit with a failure status: a sandbox layer
/// that is required could not be set up, the socket broke, or the browser broke the
/// protocol.
pub fn run<R: Runtime>(args: Args, engine: Engine<R>) -> Result<(), String> {
    if args.protocol != PROTOCOL {
        return Err(format!(
            "the browser speaks protocol {}, this host speaks {PROTOCOL}",
            args.protocol
        ));
    }
    check_socket(args.ipc_fd)?;
    // Before the sandbox: nothing about creating the engine needs the filter's leave.
    let runtime = (engine.new)()?;
    // SAFETY: `check_socket` showed the descriptor is open, and nothing else in this
    // process owns it: the sandbox closes every other inherited descriptor and the host
    // opens none.
    let file = unsafe { File::from_raw_fd(args.ipc_fd) };
    // Leaked, so never closed: the filter refuses `close` (and the `fcntl` with which
    // debug builds check a descriptor before closing it), and the kernel closes it when
    // the host exits. The workers write to it for as long as the process lives.
    let socket: &'static Socket = Box::leak(Box::new(Socket {
        file,
        writing: Mutex::new(()),
    }));
    let (layers, scheduler) = sandbox::enter_for(args.ipc_fd, engine.profile, || {
        Scheduler::start(runtime, socket)
    })?;
    warn_reduced(&layers);
    serve(socket, &scheduler, &layers, &engine)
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
/// attachment) are never interleaved with another's, whichever thread sends them.
struct Socket {
    file: File,
    writing: Mutex<()>,
}

impl Outbox for &'static Socket {
    fn write(&self, frames: &[u8]) -> Result<(), String> {
        let _writing = self
            .writing
            .lock()
            .map_err(|_| "a thread failed while writing to the browser".to_string())?;
        (&self.file)
            .write_all(frames)
            .map_err(|e| format!("cannot write to the browser: {e}"))
    }
}

fn send(socket: &'static Socket, message: &HostMessage) -> Result<(), String> {
    socket.write(&scheduler::frames(message)?)
}

fn serve<R: Runtime>(
    socket: &'static Socket,
    scheduler: &Scheduler<R, &'static Socket>,
    layers: &Layers,
    engine: &Engine<R>,
) -> Result<(), String> {
    let mut decoder = Decoder::<BrowserMessage>::new();
    let mut initialized = false;
    loop {
        // Reading needs no lock: workers only write.
        let decoded = match decoder.read(&mut &socket.file) {
            Ok(Some(decoded)) => decoded,
            // The browser closed the socket between messages: it is gone or done.
            Ok(None) => return Ok(()),
            Err(ReadError::Io(e)) => return Err(format!("cannot read from the browser: {e}")),
            Err(ReadError::Violation(v)) => return Err(format!("protocol violation: {v}")),
        };
        let message = decoded.message;
        let kind = message.kind().name();
        match (message, initialized) {
            (
                BrowserMessage::Init {
                    limits,
                    fuel_per_ms_hint,
                    ..
                },
                false,
            ) => {
                initialized = true;
                scheduler
                    .runtime()
                    .init(&limits, fuel_per_ms_hint)
                    .map_err(|e| format!("protocol violation: {e}"))?;
                scheduler.configure(&limits)?;
                send(socket, &ready(layers, engine)?)?;
            }
            (_, false) => return Err(format!("protocol violation: {kind} before init")),
            (BrowserMessage::Init { .. }, true) => {
                return Err("protocol violation: a second init".into());
            }
            (BrowserMessage::Ping { seq }, true) => {
                let running = List::new(scheduler.running(Instant::now())?)
                    .map_err(|_| "more workers than a pong can list".to_string())?;
                send(socket, &HostMessage::Pong { seq, running })?;
            }
            (BrowserMessage::Shutdown {}, true) => return Ok(()),
            (
                BrowserMessage::Load {
                    instance,
                    memory_mib,
                    fuel,
                    start,
                    ..
                },
                true,
            ) => {
                // The decoder requires the module as the attachment of `load`.
                let module = decoded.attachment.ok_or_else(|| {
                    format!("protocol violation: load of {instance} without a module")
                })?;
                let load = Load {
                    module,
                    memory_bytes: memory_mib as usize * MIB,
                    fuel,
                    start,
                };
                scheduler
                    .load(instance, load)
                    .map_err(|e| format!("protocol violation: {e}"))?;
            }
            (
                BrowserMessage::Deliver {
                    instance, delivery, ..
                },
                true,
            ) => match scheduler
                .deliver(instance, delivery, decoded.attachment)
                .map_err(|e| format!("protocol violation: {e}"))?
            {
                Queued::Queued | Queued::Dropped => {}
                Queued::Busy(delivery_kind) => send(
                    socket,
                    &HostMessage::Busy {
                        instance,
                        delivery_kind,
                    },
                )?,
            },
            (BrowserMessage::Unload { instance, .. }, true) => scheduler
                .unload(instance)
                .map_err(|e| format!("protocol violation: {e}"))?,
        }
    }
}

fn ready<R>(layers: &Layers, engine: &Engine<R>) -> Result<HostMessage, String> {
    let text = |s: &str| Text::new(s).map_err(|_| format!("runtime text {s} is too long"));
    Ok(HostMessage::Ready {
        protocol: PROTOCOL,
        runtime: messages::Runtime {
            name: text(engine.name)?,
            version: text(engine.version)?,
        },
        sandbox: Sandbox {
            // `enter` fails without the filter, so a host that answers has it.
            seccomp: true,
            namespaces: layers.namespaces.is_ok(),
            landlock: layers.landlock.is_ok(),
        },
    })
}
