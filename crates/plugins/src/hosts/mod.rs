//! The plugin hosts' processes and sockets (Linux): the `plugin-io` thread that runs
//! the [`Supervisor`] and carries out its actions (`docs/plugins/ipc.md`, section 1).
//!
//! One thread owns the browser's end of every host's socket, the hosts' stderr pipes
//! and their process descriptors, and waits on all of them with `poll`. It decodes and
//! checks every frame (`ipc`'s decoder), hands messages to the supervisor, and writes
//! queued frames without ever blocking: a host whose queue reaches 1,024 frames or
//! 32 MiB is not reading and is killed as hung. Hosts are started by short-lived
//! launcher threads ([`launch`]), so a start (which waits for `execve`) never holds up
//! the other hosts' traffic, and never runs on a CEF thread.
//!
//! The thread never calls CEF: what concerns the browser (a batch the bus may follow
//! with the next one, a request only the browser can carry out, a store to keep) goes
//! to the caller's sink, which posts it to the UI thread. Fetches run on threads of
//! their own (`plugin-net`), one per fetch, with the [`crate::net`] client.

pub mod launch;

use crate::broker::{self, Grants};
use crate::layout::WidgetNode;
use crate::net;
use crate::supervisor::{
    Action, ActionPlace, Appearance, Carrier, Exit, HostId, HostSpec, ModalAction, PageMessage,
    PluginSpec, Severity, State, Supervisor, Timings,
};
use ipc::codec::{Decoder, encode};
use ipc::delivery::{CommandContext, ComponentValue, Delivery, PlacedWidget};
use ipc::events::Event;
use ipc::json::Json;
use ipc::limits::PROTOCOL;
use ipc::messages::BrowserMessage;
use ipc::messages::{HostMessage, LogLevel};
use ipc::names::Key;
use ipc::request::{CallResult, ErrorCode, MenuItem, PluginRequest};
use ipc::{CallId, InstanceId};
use launch::{Child, Placement};
use package::manifest::StorageMode;
use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Instant;

/// Frames queued for one host before it counts as not reading.
pub const QUEUE_FRAMES: usize = 1024;
/// Bytes queued for one host before it counts as not reading.
pub const QUEUE_BYTES: usize = 32 * 1024 * 1024;
/// Longest stderr line of a host passed on, in bytes; the rest is cut.
const MAX_STDERR_LINE: usize = 500;
/// Stderr lines passed on per host; then the host's further output is dropped.
const MAX_STDERR_LINES: u32 = 200;

/// What the browser tells the `plugin-io` thread.
#[derive(Debug)]
pub enum Command {
    /// A plugin with logic, unloaded, and its grants.
    AddPlugin(PluginSpec, Grants),
    SetGrants(String, Grants),
    /// Stop a plugin for this session (`Supervisor::stop_plugin`).
    StopPlugin(String, ipc::messages::UnloadReason),
    /// A batch of events from the bus, redacted for the plugin's grants.
    Events {
        plugin: String,
        batch: u64,
        events: Vec<Event>,
    },
    Appearance(Appearance),
    /// The placed copies of the plugin's logic widgets now.
    SetPlacements {
        plugin: String,
        placed: Vec<PlacedWidget>,
    },
    /// The user used a control in the plugin's interface.
    Action {
        plugin: String,
        place: ActionPlace,
        key: Key,
        value: ComponentValue,
    },
    /// The user, or the browser, closed the plugin's modal.
    ModalClosed {
        plugin: String,
        modal: String,
    },
    /// The result of a request the browser carried out ([`Output::Carry`]).
    Reply {
        instance: InstanceId,
        call: CallId,
        result: CallResult,
    },
    /// The user used one of the plugin's commands (a notice button or a menu entry),
    /// with the gesture-scoped fields its entry receives.
    RunCommand {
        plugin: String,
        command: Key,
        context: CommandContext,
    },
    /// A message from one of the plugin's content scripts, mapped by the browser.
    PageMessage(String, PageMessage),
    /// What the user typed in the address bar for the plugin, numbered by the browser,
    /// and how it reached the plugin.
    OmniboxInput {
        plugin: String,
        input: u32,
        text: ipc::text::Text<{ ipc::limits::MAX_OMNIBOX_TEXT }>,
        mode: ipc::delivery::OmniboxMode,
    },
    /// Whether one of the plugin's widgets is visible.
    SetVisible(String, bool),
    /// The plugin's configuration values changed (validated by the caller).
    SetConfig(String, Json),
    /// The plugin's kept store, opened with what was kept (`None`: nothing yet): a local
    /// store once its file was read, a sealed one once it was unsealed.
    OpenStore(String, Option<Vec<u8>>),
    /// "Clear data" on the plugin's page.
    ClearStore(String),
    /// Shut every host down and end the thread.
    Shutdown,
}

/// What the `plugin-io` thread tells the browser.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// The plugin's batch is done (acknowledged or dropped): the bus may send the next.
    Release { plugin: String, batch: u64 },
    /// A host process started.
    Started {
        host: HostId,
        pid: libc::pid_t,
        placement: Placement,
    },
    /// Something to tell the user about a plugin (`Some`) or the hosts (`None`).
    Report {
        plugin: Option<String>,
        severity: Severity,
        text: String,
    },
    /// A line the plugin logged; untrusted text.
    Log {
        plugin: String,
        level: LogLevel,
        text: String,
    },
    /// A placed copy's new tree, validated.
    Tree {
        plugin: String,
        widget: String,
        instance_key: String,
        tree: Arc<WidgetNode>,
    },
    /// The plugin's modal opens, changes or closes.
    Modal(ModalAction),
    /// The plugin opens a menu at control `anchor` of a placed copy.
    Menu {
        plugin: String,
        widget: String,
        instance_key: String,
        anchor: String,
        items: Vec<MenuItem>,
    },
    /// A granted request only the browser can carry out (notices, tabs, workspaces, the
    /// clipboard, the settings); answer with [`Command::Reply`]. `grants` are the
    /// plugin's when it asked.
    Carry {
        plugin: String,
        instance: InstanceId,
        call: CallId,
        grants: Grants,
        request: PluginRequest,
    },
    /// Keep the plugin's store as its mode says (the kept format of `store`).
    Persist {
        plugin: String,
        mode: StorageMode,
        bytes: Vec<u8>,
    },
    /// The plugin's state changed (loaded, unloaded, disabled).
    State { plugin: String, state: State },
}

impl Output {
    /// The line the browser prints for this output, if any: reports with the `error:`
    /// and `warning:` prefixes of the browser's log, and plugin log lines only when
    /// `logs` is set (unpacked plugins under development). Text from a plugin or a host
    /// has its control characters replaced, so it cannot forge other lines of the log.
    pub fn line(&self, logs: bool) -> Option<String> {
        match self {
            Output::Release { .. }
            | Output::Started { .. }
            | Output::Tree { .. }
            | Output::Modal(_)
            | Output::Menu { .. }
            | Output::Carry { .. }
            | Output::Persist { .. }
            | Output::State { .. } => None,
            Output::Report {
                plugin,
                severity,
                text,
            } => {
                let prefix = match severity {
                    Severity::Info => "",
                    Severity::Warning => "warning: ",
                    Severity::Error => "error: ",
                };
                let text = printable(text);
                Some(match plugin {
                    Some(plugin) => format!("{prefix}plugin {plugin}: {text}"),
                    None => format!("{prefix}plugins: {text}"),
                })
            }
            Output::Log {
                plugin,
                level,
                text,
            } => logs.then(|| {
                let level = match level {
                    LogLevel::Debug => "debug",
                    LogLevel::Info => "info",
                    LogLevel::Warn => "warn",
                    LogLevel::Error => "error",
                };
                format!("plugin {plugin} log {level}: {}", printable(text))
            }),
        }
    }
}

/// Where hosts get their cgroups, asked on the `plugin-io` thread before each start:
/// `<scope>/plugins`, where each host gets a cgroup of its own, or why there is none (no
/// scope of the browser's own, or it was lost); hosts then run where the browser runs.
pub type Cgroups = Arc<dyn Fn() -> Result<PathBuf, String> + Send + Sync>;

/// How hosts are started.
#[derive(Clone)]
pub struct Config {
    /// The directory holding the host executables: the browser's own.
    pub directory: PathBuf,
    pub cgroups: Cgroups,
    pub timings: Timings,
    pub appearance: Appearance,
    /// The client fetches are made with.
    pub net: net::Client,
}

enum Input {
    Command(Command),
    Spawned(HostId, Result<Child, String>),
    Fetched {
        instance: InstanceId,
        call: CallId,
        fetched: net::Fetched,
    },
}

/// The browser's handle on the `plugin-io` thread.
pub struct Handle {
    sender: Sender<Input>,
    wake: Arc<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    /// Hands `command` to the thread. Fails when the thread has ended.
    pub fn send(&self, command: Command) -> Result<(), String> {
        self.sender
            .send(Input::Command(command))
            .map_err(|_| "the plugin-io thread has stopped".to_string())?;
        poke(&self.wake);
        Ok(())
    }

    /// Shuts every host down and waits for the thread to end.
    pub fn shutdown(mut self) {
        let _ = self.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn poke(wake: &OwnedFd) {
    let one: u64 = 1;
    // SAFETY: writing eight bytes from a valid u64 to an eventfd this process owns. A
    // full counter (never reached) would only make the write fail, and a poke then is
    // redundant anyway.
    unsafe { libc::write(wake.as_raw_fd(), (&one as *const u64).cast(), 8) };
}

/// Starts the `plugin-io` thread. `sink` receives what concerns the browser, on that
/// thread; it must not block.
pub fn start(config: Config, sink: impl Fn(Output) + Send + 'static) -> Result<Handle, String> {
    // SAFETY: creating an eventfd; the result is checked.
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 {
        return Err(format!(
            "cannot create the plugin-io wake-up: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: a fresh descriptor owned by nothing else.
    let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
    let (sender, receiver) = mpsc::channel();
    let supervisor = Supervisor::new(config.timings, config.appearance.clone());
    let io = Io {
        supervisor,
        config,
        hosts: BTreeMap::new(),
        pending_kills: Vec::new(),
        sender: sender.clone(),
        wake: wake.clone(),
        cgroups_warned: false,
        ptrace_scope_checked: false,
        planned: BTreeMap::new(),
        stopping: false,
        started: Vec::new(),
        fetches: BTreeMap::new(),
        states: BTreeMap::new(),
    };
    let thread = std::thread::Builder::new()
        .name("plugin-io".to_string())
        .spawn(move || io.run(&receiver, &sink))
        .map_err(|e| format!("cannot start the plugin-io thread: {e}"))?;
    Ok(Handle {
        sender,
        wake,
        thread: Some(thread),
    })
}

/// A running host's descriptors and buffers.
struct Process {
    child: Child,
    decoder: Decoder<HostMessage>,
    out: VecDeque<Vec<u8>>,
    /// Bytes of the front frame already written.
    written: usize,
    queued: usize,
    socket_open: bool,
    stderr_open: bool,
    stderr_line: Vec<u8>,
    stderr_lines: u32,
    leaf: Option<PathBuf>,
}

struct Io {
    supervisor: Supervisor,
    config: Config,
    hosts: BTreeMap<HostId, Process>,
    /// Hosts to kill as soon as their start is reported.
    pending_kills: Vec<HostId>,
    sender: Sender<Input>,
    wake: Arc<OwnedFd>,
    cgroups_warned: bool,
    /// Whether Yama's ptrace setting was looked at (once, at the first start of a host).
    ptrace_scope_checked: bool,
    /// Per host being started, the cgroup it is started in.
    planned: BTreeMap<HostId, Option<PathBuf>>,
    stopping: bool,
    /// Hosts started since the sink last heard of them.
    started: Vec<Output>,
    /// Running fetches and the flag that cancels each.
    fetches: BTreeMap<(InstanceId, CallId), Arc<AtomicBool>>,
    /// The plugins' states as the sink last heard them.
    states: BTreeMap<String, State>,
}

impl Io {
    fn run(mut self, receiver: &Receiver<Input>, sink: &dyn Fn(Output)) {
        loop {
            let now = Instant::now();
            loop {
                match receiver.try_recv() {
                    Ok(input) => {
                        let actions = self.input(input, now);
                        for output in self.started.drain(..) {
                            sink(output);
                        }
                        self.apply(actions, sink);
                        self.report_states(sink);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    // Every handle is gone: the browser is exiting.
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            if self.stopping && self.hosts.is_empty() {
                return;
            }
            self.flush_all(sink);
            let actions = self.supervisor.tick(Instant::now());
            self.apply(actions, sink);
            self.report_states(sink);
            self.wait(sink);
        }
    }

    fn input(&mut self, input: Input, now: Instant) -> Vec<Action> {
        match input {
            Input::Command(Command::AddPlugin(spec, grants)) => {
                let id = spec.id.clone();
                match self.supervisor.add_plugin(spec, grants) {
                    Ok(()) => Vec::new(),
                    Err(e) => vec![Action::Report {
                        plugin: Some(id),
                        severity: Severity::Error,
                        text: e,
                    }],
                }
            }
            Input::Command(Command::SetGrants(plugin, grants)) => {
                self.supervisor.set_grants(&plugin, grants, now)
            }
            Input::Command(Command::StopPlugin(plugin, reason)) => {
                self.supervisor.stop_plugin(&plugin, reason, now)
            }
            Input::Command(Command::Events {
                plugin,
                batch,
                events,
            }) => self.supervisor.events(&plugin, batch, events, now),
            Input::Command(Command::Appearance(appearance)) => {
                self.supervisor.set_appearance(appearance);
                Vec::new()
            }
            Input::Command(Command::SetPlacements { plugin, placed }) => {
                self.supervisor.set_placements(&plugin, placed, now)
            }
            Input::Command(Command::Action {
                plugin,
                place,
                key,
                value,
            }) => match gesture_token() {
                Some(token) => self
                    .supervisor
                    .action(&plugin, place, key, value, token, now),
                None => vec![Action::Report {
                    plugin: Some(plugin),
                    severity: Severity::Error,
                    text: "cannot make a gesture token: the system gave no random bytes"
                        .to_string(),
                }],
            },
            Input::Command(Command::ModalClosed { plugin, modal }) => {
                self.supervisor.modal_closed(&plugin, &modal, now)
            }
            Input::Command(Command::Reply {
                instance,
                call,
                result,
            }) => self.supervisor.reply(instance, call, result, None, now),
            Input::Command(Command::RunCommand {
                plugin,
                command,
                context,
            }) => match gesture_token() {
                Some(token) => self
                    .supervisor
                    .command(&plugin, command, context, token, now),
                None => vec![Action::Report {
                    plugin: Some(plugin),
                    severity: Severity::Error,
                    text: "cannot make a gesture token: the system gave no random bytes"
                        .to_string(),
                }],
            },
            Input::Command(Command::PageMessage(plugin, message)) => {
                self.supervisor.page_message(&plugin, message, now)
            }
            Input::Command(Command::OmniboxInput {
                plugin,
                input,
                text,
                mode,
            }) => self
                .supervisor
                .omnibox_input(&plugin, input, text, mode, now),
            Input::Command(Command::SetVisible(plugin, visible)) => {
                self.supervisor.set_visible(&plugin, visible);
                Vec::new()
            }
            Input::Command(Command::SetConfig(plugin, config)) => {
                self.supervisor.set_config(&plugin, config, now)
            }
            Input::Command(Command::OpenStore(plugin, kept)) => {
                self.supervisor.open_store(&plugin, kept.as_deref())
            }
            Input::Command(Command::ClearStore(plugin)) => {
                self.supervisor.clear_store(&plugin, now);
                Vec::new()
            }
            Input::Command(Command::Shutdown) => {
                self.stopping = true;
                let mut actions = self.supervisor.flush_stores();
                actions.extend(self.supervisor.shutdown(now));
                actions
            }
            Input::Fetched {
                instance,
                call,
                fetched,
            } => {
                self.fetches.remove(&(instance, call));
                self.supervisor
                    .reply(instance, call, fetched.result, fetched.body, now)
            }
            Input::Spawned(host, Ok(child)) => {
                self.started.push(Output::Started {
                    host,
                    pid: child.pid,
                    placement: child.placement,
                });
                let planned = self.planned.remove(&host).flatten();
                let leaf = planned.filter(|_| child.placement != Placement::None);
                self.hosts.insert(
                    host,
                    Process {
                        child,
                        decoder: Decoder::new(),
                        out: VecDeque::new(),
                        written: 0,
                        queued: 0,
                        socket_open: true,
                        stderr_open: true,
                        stderr_line: Vec::new(),
                        stderr_lines: 0,
                        leaf,
                    },
                );
                let mut actions = self.supervisor.spawned(host, Ok(()), now);
                if let Some(i) = self.pending_kills.iter().position(|h| *h == host) {
                    self.pending_kills.remove(i);
                    actions.push(Action::Kill(host));
                }
                actions
            }
            Input::Spawned(host, Err(e)) => {
                self.planned.remove(&host);
                self.pending_kills.retain(|h| *h != host);
                self.supervisor.spawned(host, Err(e), now)
            }
        }
    }

    fn apply(&mut self, actions: Vec<Action>, sink: &dyn Fn(Output)) {
        let mut queue: VecDeque<Action> = actions.into();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Spawn(spec) => queue.extend(self.spawn(spec)),
                Action::Send {
                    host,
                    message,
                    attachment,
                } => {
                    let Some(process) = self.hosts.get_mut(&host) else {
                        continue;
                    };
                    if !process.socket_open {
                        continue;
                    }
                    let encoded = encode(&message, attachment.as_deref()).or_else(|e| {
                        // A reply that does not fit is answered with 413 instead, so the
                        // plugin's call never waits forever.
                        let BrowserMessage::Deliver {
                            instance,
                            delivery: Delivery::Reply { call, .. },
                            ..
                        } = &message
                        else {
                            return Err(e);
                        };
                        let refusal = BrowserMessage::Deliver {
                            instance: *instance,
                            delivery: Delivery::Reply {
                                call: *call,
                                result: CallResult::Err(broker::error(
                                    ErrorCode::TooLarge,
                                    "the answer is too large for one message",
                                )),
                            },
                            attachment: None,
                        };
                        encode(&refusal, None)
                    });
                    match encoded {
                        Ok(frames) => {
                            process.queued += frames.len();
                            process.out.push_back(frames);
                            if process.out.len() > QUEUE_FRAMES || process.queued > QUEUE_BYTES {
                                queue.extend(self.supervisor.stalled(host));
                            }
                        }
                        Err(e) => eprintln!(
                            "error: cannot send {} to {host}: {e}",
                            message.kind().name()
                        ),
                    }
                }
                Action::Kill(host) => match self.hosts.get(&host) {
                    Some(process) => kill(&process.child),
                    None => self.pending_kills.push(host),
                },
                Action::Release { plugin, batch } => sink(Output::Release { plugin, batch }),
                Action::Log {
                    plugin,
                    level,
                    text,
                } => sink(Output::Log {
                    plugin,
                    level,
                    text,
                }),
                Action::Report {
                    plugin,
                    severity,
                    text,
                } => sink(Output::Report {
                    plugin,
                    severity,
                    text,
                }),
                Action::Tree {
                    plugin,
                    widget,
                    instance_key,
                    tree,
                } => sink(Output::Tree {
                    plugin,
                    widget,
                    instance_key,
                    tree,
                }),
                Action::Modal(modal) => sink(Output::Modal(modal)),
                Action::Menu {
                    plugin,
                    widget,
                    instance_key,
                    anchor,
                    items,
                } => sink(Output::Menu {
                    plugin,
                    widget,
                    instance_key,
                    anchor,
                    items,
                }),
                Action::Carry {
                    plugin,
                    instance,
                    call,
                    grants,
                    carrier: Carrier::Browser,
                    request,
                    ..
                } => sink(Output::Carry {
                    plugin,
                    instance,
                    call,
                    grants,
                    request,
                }),
                Action::Carry {
                    instance,
                    call,
                    grants,
                    carrier: Carrier::Network,
                    request,
                    body,
                    ..
                } => queue.extend(self.fetch(instance, call, grants, request, body)),
                Action::CancelFetch { instance, call } => {
                    if let Some(canceled) = self.fetches.remove(&(instance, call)) {
                        canceled.store(true, Ordering::Relaxed);
                    }
                }
                Action::Persist {
                    plugin,
                    mode,
                    bytes,
                } => sink(Output::Persist {
                    plugin,
                    mode,
                    bytes,
                }),
            }
        }
    }

    /// Tells the sink about plugins whose state changed.
    fn report_states(&mut self, sink: &dyn Fn(Output)) {
        for plugin in self.supervisor.plugin_ids() {
            let Some(state) = self.supervisor.state(&plugin) else {
                continue;
            };
            if self.states.get(&plugin) != Some(&state) {
                self.states.insert(plugin.clone(), state.clone());
                sink(Output::State { plugin, state });
            }
        }
    }

    /// Starts a fetch on a thread of its own, which reports back through the channel.
    fn fetch(
        &mut self,
        instance: InstanceId,
        call: CallId,
        grants: Grants,
        request: PluginRequest,
        body: Option<Arc<[u8]>>,
    ) -> Vec<Action> {
        let PluginRequest::NetFetch {
            url,
            method,
            headers,
            ..
        } = request
        else {
            return self.supervisor.reply(
                instance,
                call,
                CallResult::Err(broker::error(ErrorCode::Invalid, "not a fetch")),
                None,
                Instant::now(),
            );
        };
        let fetch = net::Fetch {
            url: url.as_str().to_string(),
            method,
            headers: headers.iter().cloned().collect(),
            body,
        };
        let canceled = Arc::new(AtomicBool::new(false));
        self.fetches.insert((instance, call), canceled.clone());
        let client = self.config.net.clone();
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let started = std::thread::Builder::new()
            .name("plugin-net".to_string())
            .spawn(move || {
                let fetched = client.fetch(&fetch, &grants, &canceled);
                let input = Input::Fetched {
                    instance,
                    call,
                    fetched,
                };
                if sender.send(input).is_ok() {
                    poke(&wake);
                }
            });
        match started {
            Ok(_) => Vec::new(),
            Err(e) => {
                self.fetches.remove(&(instance, call));
                self.supervisor.reply(
                    instance,
                    call,
                    CallResult::Err(broker::error(
                        ErrorCode::Unavailable,
                        &format!("cannot start a fetch: {e}"),
                    )),
                    None,
                    Instant::now(),
                )
            }
        }
    }

    /// Starts a host on a launcher thread, which reports back through the channel.
    fn spawn(&mut self, spec: HostSpec) -> Vec<Action> {
        let executable = self.config.directory.join(spec.program.executable());
        let mut actions = Vec::new();
        let base = (self.config.cgroups)();
        let cgroup = match &base {
            Ok(base) => Some(base.join(spec.cgroup_leaf())),
            Err(reason) => {
                if !self.cgroups_warned {
                    self.cgroups_warned = true;
                    actions.push(Action::Report {
                        plugin: None,
                        severity: Severity::Warning,
                        text: format!(
                            "hosts run in the browser's own cgroup, so their memory is not accounted separately: {reason}"
                        ),
                    });
                }
                None
            }
        };
        if !self.ptrace_scope_checked {
            self.ptrace_scope_checked = true;
            let value = std::fs::read_to_string(launch::PTRACE_SCOPE).ok();
            if let Some(text) = launch::ptrace_scope_warning(value.as_deref()) {
                actions.push(Action::Report {
                    plugin: None,
                    severity: Severity::Warning,
                    text,
                });
            }
        }
        let base = base.ok();
        self.planned.insert(spec.id, cgroup.clone());
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let host = spec.id;
        let started = std::thread::Builder::new()
            .name("plugin-launch".to_string())
            .spawn(move || {
                let result = prepare_cgroup(base.as_ref(), cgroup.as_ref()).and_then(|()| {
                    launch::launch(
                        &executable,
                        &["--ipc-fd=3".to_string(), format!("--protocol={PROTOCOL}")],
                        cgroup.as_deref(),
                    )
                });
                if sender.send(Input::Spawned(host, result)).is_ok() {
                    poke(&wake);
                }
            });
        if let Err(e) = started {
            actions.extend(self.supervisor.spawned(
                host,
                Err(format!("cannot start a launcher thread: {e}")),
                Instant::now(),
            ));
        }
        actions
    }

    /// Writes queued frames to every host that can take them.
    fn flush_all(&mut self, sink: &dyn Fn(Output)) {
        let hosts: Vec<HostId> = self.hosts.keys().copied().collect();
        for host in hosts {
            let actions = self.flush(host);
            self.apply(actions, sink);
        }
    }

    fn flush(&mut self, host: HostId) -> Vec<Action> {
        let Some(process) = self.hosts.get_mut(&host) else {
            return Vec::new();
        };
        while process.socket_open {
            let Some(front) = process.out.front() else {
                break;
            };
            match (&process.child.socket).write(&front[process.written..]) {
                Ok(n) => {
                    process.written += n;
                    if process.written == front.len() {
                        process.queued -= front.len();
                        process.out.pop_front();
                        process.written = 0;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // The host closed its end: it is exiting, and its exit is reported
                // through its process descriptor.
                Err(_) => {
                    process.socket_open = false;
                    process.out.clear();
                    process.queued = 0;
                }
            }
        }
        Vec::new()
    }

    /// Waits for any descriptor or the supervisor's next deadline, then handles what is
    /// ready.
    fn wait(&mut self, sink: &dyn Fn(Output)) {
        let mut fds = vec![libc::pollfd {
            fd: self.wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        // Per entry: host and which descriptor (0 socket, 1 stderr, 2 process).
        let mut owners = vec![(HostId(0), 3u8)];
        for (host, p) in &self.hosts {
            if p.socket_open {
                let mut events = libc::POLLIN;
                if !p.out.is_empty() {
                    events |= libc::POLLOUT;
                }
                fds.push(libc::pollfd {
                    fd: p.child.socket.as_raw_fd(),
                    events,
                    revents: 0,
                });
                owners.push((*host, 0));
            }
            if p.stderr_open {
                fds.push(libc::pollfd {
                    fd: p.child.stderr.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
                owners.push((*host, 1));
            }
            fds.push(libc::pollfd {
                fd: p.child.pidfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            owners.push((*host, 2));
        }
        let timeout = match self.supervisor.next_deadline() {
            Some(at) => {
                let ms = at.saturating_duration_since(Instant::now()).as_millis();
                // Rounded up, so a deadline is never polled for just before it is due.
                libc::c_int::try_from(ms + 1).unwrap_or(libc::c_int::MAX)
            }
            None => -1,
        };
        // SAFETY: `fds` is a valid array of `fds.len()` pollfd structures.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if n < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != ErrorKind::Interrupted {
                eprintln!("error: plugin-io cannot wait: {error}");
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            return;
        }
        for (fd, (host, which)) in fds.iter().zip(owners) {
            if fd.revents == 0 {
                continue;
            }
            let actions = match which {
                3 => {
                    let mut count = 0u64;
                    // SAFETY: reading the eventfd's eight-byte counter into a u64.
                    unsafe {
                        libc::read(self.wake.as_raw_fd(), (&mut count as *mut u64).cast(), 8)
                    };
                    Vec::new()
                }
                0 => {
                    let mut actions = self.read_socket(host);
                    actions.extend(self.flush(host));
                    actions
                }
                1 => {
                    self.read_stderr(host);
                    Vec::new()
                }
                _ => self.reap(host),
            };
            self.apply(actions, sink);
        }
    }

    fn read_socket(&mut self, host: HostId) -> Vec<Action> {
        let mut actions = Vec::new();
        let Some(process) = self.hosts.get_mut(&host) else {
            return actions;
        };
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let n = match (&process.child.socket).read(&mut buffer) {
                Ok(0) => {
                    // The host closed its end. Between messages it is exiting; inside a
                    // frame it broke the protocol.
                    process.socket_open = false;
                    if let Err(v) = process.decoder.finish() {
                        actions.extend(self.supervisor.violation(host, &v.to_string()));
                    }
                    return actions;
                }
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return actions,
                Err(_) => {
                    process.socket_open = false;
                    return actions;
                }
            };
            let mut input = &buffer[..n];
            while !input.is_empty() {
                match process.decoder.feed(input) {
                    Ok((used, decoded)) => {
                        input = &input[used..];
                        if let Some(decoded) = decoded {
                            // `ready` comes after the host sealed its sandbox; a tracer
                            // attached before is still attached, so the host is checked
                            // before the supervisor sends it any plugin.
                            if matches!(decoded.message, HostMessage::Ready { .. })
                                && let Some(reason) = launch::traced(process.child.pid, |p| {
                                    std::fs::read_to_string(p)
                                })
                            {
                                actions.extend(self.supervisor.traced(host, &reason));
                                continue;
                            }
                            actions.extend(self.supervisor.message_with(
                                host,
                                decoded.message,
                                decoded.attachment,
                                Instant::now(),
                            ));
                        }
                    }
                    Err(v) => {
                        process.socket_open = false;
                        actions.extend(self.supervisor.violation(host, &v.to_string()));
                        return actions;
                    }
                }
            }
        }
    }

    fn read_stderr(&mut self, host: HostId) {
        let Some(process) = self.hosts.get_mut(&host) else {
            return;
        };
        let mut buffer = [0u8; 4096];
        loop {
            match (&process.child.stderr).read(&mut buffer) {
                Ok(0) => {
                    process.stderr_open = false;
                    return;
                }
                Ok(n) => {
                    for &byte in &buffer[..n] {
                        if byte == b'\n' {
                            if process.stderr_lines < MAX_STDERR_LINES {
                                let line = String::from_utf8_lossy(&process.stderr_line);
                                eprintln!("{host}: {}", printable(&line));
                            } else if process.stderr_lines == MAX_STDERR_LINES {
                                eprintln!("{host}: further output dropped");
                            }
                            process.stderr_lines = process.stderr_lines.saturating_add(1);
                            process.stderr_line.clear();
                        } else if process.stderr_line.len() < MAX_STDERR_LINE {
                            process.stderr_line.push(byte);
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }

    /// The host's process descriptor is readable: it exited. Reaps it and removes its
    /// cgroup.
    fn reap(&mut self, host: HostId) -> Vec<Action> {
        let Some(process) = self.hosts.get(&host) else {
            return Vec::new();
        };
        let mut status = 0;
        // SAFETY: waiting for our own child, which has exited, without blocking.
        let pid = unsafe { libc::waitpid(process.child.pid, &mut status, libc::WNOHANG) };
        if pid == 0 {
            return Vec::new();
        }
        let exit = if pid < 0 {
            eprintln!(
                "error: cannot reap {host}: {}",
                std::io::Error::last_os_error()
            );
            Exit::Signal(0)
        } else if libc::WIFEXITED(status) {
            Exit::Code(libc::WEXITSTATUS(status))
        } else {
            Exit::Signal(libc::WTERMSIG(status))
        };
        let Some(mut process) = self.hosts.remove(&host) else {
            return Vec::new();
        };
        // Whatever it wrote before exiting is still in the socket and the pipe.
        if process.socket_open {
            self.hosts.insert(host, process);
            let mut actions = self.read_socket(host);
            self.read_stderr(host);
            let Some(p) = self.hosts.remove(&host) else {
                return actions;
            };
            process = p;
            actions.extend(self.finish_exit(host, process, exit));
            return actions;
        }
        self.finish_exit(host, process, exit)
    }

    fn finish_exit(&mut self, host: HostId, process: Process, exit: Exit) -> Vec<Action> {
        if let Some(leaf) = &process.leaf
            && let Err(e) = std::fs::remove_dir(leaf)
        {
            eprintln!("warning: cannot remove {}: {e}", leaf.display());
        }
        drop(process);
        self.supervisor.exited(host, exit, Instant::now())
    }
}

/// Creates `<scope>/plugins` (with the memory controller for its children) once, and
/// the host's own cgroup below it.
fn prepare_cgroup(base: Option<&PathBuf>, leaf: Option<&PathBuf>) -> Result<(), String> {
    let (Some(base), Some(leaf)) = (base, leaf) else {
        return Ok(());
    };
    match std::fs::create_dir(base) {
        Ok(()) => {
            let control = base.join("cgroup.subtree_control");
            std::fs::write(&control, "+memory")
                .map_err(|e| format!("cannot write +memory to {}: {e}", control.display()))?;
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("cannot create {}: {e}", base.display())),
    }
    match std::fs::create_dir(leaf) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(format!("cannot create {}: {e}", leaf.display())),
    }
}

/// A gesture token from the operating system's random bytes.
fn gesture_token() -> Option<ipc::names::Token> {
    let mut bytes = [0u8; 18];
    // SAFETY: filling a local buffer of `bytes.len()` bytes; the result is checked.
    let n = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if n != bytes.len() as isize {
        return None;
    }
    crate::gesture::token_from(bytes)
}

fn kill(child: &Child) {
    // SAFETY: signalling our own child through its process descriptor, which cannot
    // name another process even after the child exited.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            child.pidfd.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    };
    if rc != 0 {
        let error = std::io::Error::last_os_error();
        // Already exited: its exit is on its way.
        if error.raw_os_error() != Some(libc::ESRCH) {
            eprintln!("error: cannot kill a plugin host: {error}");
        }
    }
}

/// Text from a plugin or a host, with control characters replaced, so that it cannot
/// forge other lines of the browser's log.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

impl Drop for Io {
    fn drop(&mut self) {
        for process in self.hosts.values() {
            kill(&process.child);
        }
        for process in self.hosts.values() {
            let mut status = 0;
            // SAFETY: reaping our own killed children.
            unsafe { libc::waitpid(process.child.pid, &mut status, 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(plugin: Option<&str>, severity: Severity, text: &str) -> Output {
        Output::Report {
            plugin: plugin.map(str::to_string),
            severity,
            text: text.to_string(),
        }
    }

    #[test]
    fn reports_carry_the_logs_prefixes_and_name_the_plugin() {
        let cases = [
            (Severity::Error, "error: plugin org.example.a: failed: trap"),
            (
                Severity::Warning,
                "warning: plugin org.example.a: failed: trap",
            ),
            (Severity::Info, "plugin org.example.a: failed: trap"),
        ];
        for (severity, line) in cases {
            let output = report(Some("org.example.a"), severity, "failed: trap");
            assert_eq!(output.line(false).as_deref(), Some(line));
        }
        assert_eq!(
            report(None, Severity::Error, "plugin host 1 was stopped")
                .line(false)
                .as_deref(),
            Some("error: plugins: plugin host 1 was stopped")
        );
    }

    #[test]
    fn plugin_text_cannot_start_a_line_of_its_own() {
        let forged = "ok\nerror: guard: refusing to start\r\x1b[2K";
        let log = Output::Log {
            plugin: "org.example.a".to_string(),
            level: LogLevel::Info,
            text: forged.to_string(),
        };
        let line = log.line(true).unwrap();
        assert!(!line.chars().any(char::is_control), "{line:?}");
        let line = report(Some("org.example.a"), Severity::Info, forged)
            .line(false)
            .unwrap();
        assert!(!line.chars().any(char::is_control), "{line:?}");
    }

    #[test]
    fn gesture_tokens_are_valid_and_differ() {
        let a = gesture_token().unwrap();
        let b = gesture_token().unwrap();
        assert_eq!(a.as_str().len(), 24);
        assert_ne!(a, b);
    }

    #[test]
    fn plugin_logs_are_printed_only_when_asked_and_releases_never() {
        let log = Output::Log {
            plugin: "org.example.a".to_string(),
            level: LogLevel::Warn,
            text: "careful".to_string(),
        };
        assert_eq!(log.line(false), None);
        assert_eq!(
            log.line(true).as_deref(),
            Some("plugin org.example.a log warn: careful")
        );
        let release = Output::Release {
            plugin: "org.example.a".to_string(),
            batch: 1,
        };
        assert_eq!(release.line(true), None);
    }
}
