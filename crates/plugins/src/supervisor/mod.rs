//! The browser's side of the plugin hosts: which host runs which instance, when hosts
//! start and stop, and what happens when one hangs, crashes or breaks the protocol
//! (`docs/plugins/process-model.md`, sections 1.1, 2 and 5; `docs/plugins/ipc.md`,
//! sections 6 and 7).
//!
//! The supervisor is pure: it does no I/O and reads no clock. The caller (the
//! `plugin-io` thread, `hosts::io`) passes in what happened (a message from a host, a
//! host's exit, a batch of events, the time) and carries out the [`Action`]s it returns
//! (start a host, send a message, kill a host, tell the bus a batch is done). Every rule
//! is therefore a unit test with an injected clock.
//!
//! Rules it keeps, each for one host on its own (nothing that happens to one host stops
//! another):
//!
//! - Placement: a plugin runs where [`crate::placement::host_for`] put it. The shared
//!   host only ever receives `load` for shared plugins; a dedicated host receives one
//!   `load`, for the plugin it was started for, and is never reused: it is shut down
//!   when that instance unloads.
//! - Messages: a host may only name instances it runs. Naming another host's instance,
//!   or one it never ran, is a protocol violation: that host is killed, every plugin it
//!   ran is marked "plugin host misbehaved" and its slot is not started again for 60 s.
//! - Liveness: `init` must be answered within 5 s; `ping` every 5 s must be answered
//!   within 5 s; a worker busy in one invocation for over 2 s gets its host killed and
//!   the instance it ran blamed.
//! - Crashes: in the shared host the blamed instance's plugin gets a failure and the
//!   others are reloaded on their next wake-up; three ends of the shared host within
//!   10 minutes disable its plugins for the session. A dedicated host's end is a failure
//!   of its plugin only. Three failures of a plugin within 10 minutes disable it.
//! - Lifecycle: a plugin is loaded by a wake-up (an event with `wake: true`; at most six
//!   per minute), unloaded after 30 s without activity, and its events with
//!   `wake: false` are dropped while it is unloaded. A shared host exits 10 s after its
//!   last instance unloaded.
//! - Requests: every request goes through [`crate::broker`], then its rate limits, and
//!   is carried out here (store, timers, configuration, batches, the interface) or
//!   handed to the browser or the network worker ([`Action::Carry`]); see `requests.rs`.
//! - Widgets: the browser holds the last tree of every placed copy of a logic widget and
//!   accepts a new one, whole or patched, only when it passes `layout::validate`; a
//!   refused update keeps the last tree and is answered 400. A placed copy without a
//!   tree loads its plugin, which renders it. Controls reach the plugin as
//!   `component_action` deliveries with a gesture token, which `modal_open` and
//!   `menu_open` need within 2 s, once (`widgets.rs`).

use crate::broker::{self, Grants};
use crate::layout::WidgetNode;
use crate::placement::HostKind;
use ipc::InstanceId;
use ipc::codec::Attachment;
use ipc::delivery::{
    CommandContext, Delivery, DeliveryKind, PlacedWidget, Start, Theme, WakeReason,
};
use ipc::events::{Event, EventKind};
use ipc::json::Json;
use ipc::limits::PROTOCOL;
use ipc::messages::{
    BrowserMessage, HostLimits, HostMessage, LoadFailure, LogLevel, Running, TrapKind, UnloadReason,
};
use ipc::names::{CapabilityName, Locale};
use ipc::request::{CallResult, ErrorCode, MenuItem, PluginRequest, Response};
use ipc::text::List;
use package::manifest::Storage;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod requests;
#[cfg(test)]
mod tests;
mod widgets;

use widgets::Drawn;
pub use widgets::{ActionPlace, MAX_UPDATES_PER_SECOND, ModalAction};

pub use requests::{
    Carrier, FETCHES_AT_ONCE, FETCHES_PER_MINUTE, LOG_LINES_PER_SECOND, MAX_REFUSED_PER_MINUTE,
    PageMessage, REQUEST_BURST, REQUESTS_PER_SECOND, STORAGE_PER_SECOND, STORE_DEBOUNCE,
};

/// Fuel per invocation: about 50 ms of a Rust module on the reference machine
/// (process-model, section 6).
pub const FUEL_PER_INVOCATION: u64 = 150_000_000;
/// Fuel a Rust module burns per millisecond on the reference machine, measured at 3.0 to
/// 3.7 million (`results/plugin-runtime-s1-2026-12-02/`).
pub const FUEL_PER_MS_HINT: u64 = 3_000_000;
/// Deliveries each instance's inbox holds in the host (process-model, section 4).
pub const INBOX: u32 = ipc::limits::MAX_INBOX;
/// Worker threads of the shared host; a dedicated host has one.
pub const SHARED_WORKERS: u32 = 2;
/// Failures of one plugin, and ends of the shared host, within [`Timings::strike_window`]
/// that disable it.
pub const STRIKES: usize = 3;
/// Wake-ups per plugin within [`Timings::wake_window`]; beyond, events are dropped.
pub const WAKES_PER_WINDOW: usize = 6;

/// How long things may take. [`Timings::default`] holds the documented values; tests
/// pass shorter ones so that they need not wait for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    /// From `init` to `ready`.
    pub ready_within: Duration,
    /// Between two pings to a host.
    pub ping_every: Duration,
    /// From a ping to its pong.
    pub pong_within: Duration,
    /// Longest one invocation may keep a worker busy.
    pub busy_limit: Duration,
    /// Without activity, an instance is unloaded after this.
    pub idle_unload: Duration,
    /// An empty shared host exits after this.
    pub host_linger: Duration,
    /// From `shutdown` to the host's exit.
    pub exit_within: Duration,
    /// The window in which [`STRIKES`] failures disable.
    pub strike_window: Duration,
    /// After a protocol violation, the host's slot is not started again for this long.
    pub misbehaved_pause: Duration,
    /// The window of [`WAKES_PER_WINDOW`].
    pub wake_window: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            ready_within: Duration::from_secs(5),
            ping_every: Duration::from_secs(5),
            pong_within: Duration::from_secs(5),
            busy_limit: Duration::from_secs(2),
            idle_unload: Duration::from_secs(30),
            host_linger: Duration::from_secs(10),
            exit_within: Duration::from_secs(5),
            strike_window: Duration::from_secs(600),
            misbehaved_pause: Duration::from_secs(60),
            wake_window: Duration::from_secs(60),
        }
    }
}

/// A host, numbered by the supervisor in start order. The number names its cgroup
/// (`dedicated-<n>`), never the plugin, whose id comes from a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostId(pub u32);

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "plugin host {}", self.0)
    }
}

/// The program a host runs plugin logic with: one executable each, found next to the
/// browser's. The JavaScript engine runs one plugin per process (ADR 0018): its
/// [`Program::shares`] is `false`, so its plugins get dedicated hosts whatever their
/// capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Program {
    /// `plugin-host`: WebAssembly modules run by wasmi.
    Wasm,
    /// `plugin-host-js`: JavaScript modules run by QuickJS-ng.
    Js,
}

impl Program {
    /// The program for a logic module, by its file name's extension (`.wasm`, `.js`);
    /// `None` for any other.
    pub fn for_module(path: &str) -> Option<Program> {
        match path.rsplit_once('.').map(|(_, extension)| extension) {
            Some("wasm") => Some(Program::Wasm),
            Some("js") => Some(Program::Js),
            _ => None,
        }
    }

    /// The executable's file name.
    pub fn executable(self) -> &'static str {
        match self {
            Program::Wasm => "plugin-host",
            Program::Js => "plugin-host-js",
        }
    }

    /// Whether several plugins may share one host of this program.
    pub fn shares(self) -> bool {
        match self {
            Program::Wasm => true,
            Program::Js => false,
        }
    }
}

/// What the caller starts for [`Action::Spawn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSpec {
    pub id: HostId,
    pub kind: HostKind,
    pub program: Program,
}

impl HostSpec {
    /// The host's cgroup below `<scope>/plugins` (process-model, section 7).
    pub fn cgroup_leaf(&self) -> String {
        match self.kind {
            HostKind::Shared => "shared".to_string(),
            HostKind::Dedicated => format!("dedicated-{}", self.id.0),
        }
    }

    /// What `init` tells the host: one worker and at most one instance in a dedicated
    /// host, which then refuses a second `load`.
    pub fn limits(&self) -> HostLimits {
        match self.kind {
            HostKind::Shared => HostLimits {
                inbox: INBOX,
                workers: SHARED_WORKERS,
                max_instances: None,
            },
            HostKind::Dedicated => HostLimits {
                inbox: INBOX,
                workers: 1,
                max_instances: Some(1),
            },
        }
    }
}

/// A plugin with logic, as the supervisor needs it.
#[derive(Debug, Clone)]
pub struct PluginSpec {
    /// The manifest's id.
    pub id: String,
    /// `placement::host_for` of the manifest.
    pub kind: HostKind,
    pub program: Program,
    /// The module's bytes, read from the package and checked by the caller.
    pub module: Arc<[u8]>,
    pub memory_mib: u32,
    /// The plugin API version of the manifest.
    pub api: u32,
    /// The event kinds subscribed with `wake: true`.
    pub wake: BTreeSet<EventKind>,
    /// Its configuration values.
    pub config: Json,
    /// The ids of its widgets that its logic renders (`logic: true` in their files).
    pub logic_widgets: BTreeSet<String>,
    /// Where its store is kept and its quota.
    pub storage: Storage,
    /// The ids of the commands its manifest declares (what a notice button may run).
    pub commands: BTreeSet<String>,
}

/// The browser's appearance, which `start` tells every instance.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    pub theme: Theme,
    pub reduced_motion: bool,
    pub locale: Locale,
}

/// A host's end, as the caller observed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Exit::Code(code) => write!(f, "exit code {code}"),
            Exit::Signal(signal) => write!(f, "signal {signal}"),
        }
    }
}

/// How much a report matters; the caller prints it with the matching prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// What the caller does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Start a host and report the outcome with [`Supervisor::spawned`].
    Spawn(HostSpec),
    /// Queue a message for a running host.
    Send {
        host: HostId,
        message: BrowserMessage,
        attachment: Option<Arc<[u8]>>,
    },
    /// Kill the host; its exit is reported with [`Supervisor::exited`] as usual.
    Kill(HostId),
    /// The plugin's batch of events is done (acknowledged or dropped): the bus may send
    /// the next one.
    Release { plugin: String, batch: u64 },
    /// A line the plugin's instance logged.
    Log {
        plugin: String,
        level: LogLevel,
        text: String,
    },
    /// Something the user or developer should know.
    Report {
        plugin: Option<String>,
        severity: Severity,
        text: String,
    },
    /// A placed copy of a logic widget has a new tree, validated.
    Tree {
        plugin: String,
        widget: String,
        instance_key: String,
        tree: Arc<WidgetNode>,
    },
    /// Show, change or take down the plugin's modal.
    Modal(ModalAction),
    /// Show a menu anchored to control `anchor` of a placed copy of a widget.
    Menu {
        plugin: String,
        widget: String,
        instance_key: String,
        anchor: String,
        items: Vec<MenuItem>,
    },
    /// Carry out a granted request; its result comes back through
    /// [`Supervisor::reply`]. `grants` are the plugin's when it asked (what the answer
    /// may reveal), `body` a fetch's request body.
    Carry {
        plugin: String,
        instance: InstanceId,
        call: ipc::CallId,
        grants: Grants,
        carrier: Carrier,
        request: PluginRequest,
        body: Option<Arc<[u8]>>,
    },
    /// Abort a fetch; its result, if one still comes, is dropped.
    CancelFetch {
        instance: InstanceId,
        call: ipc::CallId,
    },
    /// Keep the plugin's store: write `bytes` (the kept format) as its mode says.
    Persist {
        plugin: String,
        mode: package::manifest::StorageMode,
        bytes: Vec<u8>,
    },
}

/// A plugin's state, as the browser shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Unloaded,
    Loading,
    Loaded,
    /// Until the user enables it again (or, for the shared host's plugins, for the
    /// session); the reason.
    Disabled(String),
}

enum Run {
    Unloaded,
    Loading {
        instance: InstanceId,
        host: HostId,
        reason: WakeReason,
    },
    Loaded {
        instance: InstanceId,
        host: HostId,
        last_active: Instant,
    },
}

struct Plugin {
    spec: PluginSpec,
    grants: Grants,
    run: Run,
    disabled: Option<String>,
    /// The browser stopped it (`stop_plugin`): turned off, uninstalled or being
    /// replaced. A later `add_plugin` of the same id replaces it.
    stopped: bool,
    /// Events that woke the plugin, delivered once it is loaded.
    held: Option<(u64, Vec<Event>)>,
    /// The batch delivered and not acknowledged.
    in_flight: Option<u64>,
    failures: VecDeque<Instant>,
    wakes: VecDeque<Instant>,
    /// Whether the wake limit was reported in this window.
    wake_limit_reported: bool,
    fuel_traps: u32,
    /// After its dedicated host misbehaved, not started before this.
    paused_until: Option<Instant>,
    /// Its placed copies of logic widgets.
    placed: Vec<PlacedWidget>,
    /// Per placed copy (widget, instance key), the last tree the browser accepted.
    trees: BTreeMap<(String, String), Drawn>,
    /// When its recent widget and modal updates came, for the rate limit.
    updates: VecDeque<Instant>,
    /// Its store, timers, gestures, rate limits and outstanding calls.
    requests: requests::Requests,
}

impl Plugin {
    /// Nothing keeps a loaded instance busy: no batch or held events, no outstanding
    /// call and no delivery waiting.
    fn idle(&self) -> bool {
        self.in_flight.is_none()
            && self.held.is_none()
            && self.requests.calls.is_empty()
            && self.requests.pending.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostState {
    /// Asked the caller to start it.
    Spawning,
    /// `init` sent at `since`, waiting for `ready`.
    Starting {
        since: Instant,
    },
    Ready,
    /// `shutdown` sent at `since`.
    Stopping {
        since: Instant,
    },
}

/// Why the supervisor killed a host.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Doom {
    NoReady,
    NoPong { blame: Option<InstanceId> },
    Busy { blame: InstanceId },
    Violation(String),
    NoExit,
    Traced(String),
}

impl fmt::Display for Doom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Doom::NoReady => f.write_str("it did not answer init in time"),
            Doom::NoPong { .. } => f.write_str("it stopped answering"),
            Doom::Busy { .. } => f.write_str("an invocation ran too long"),
            Doom::Violation(reason) => write!(f, "it broke the protocol: {reason}"),
            Doom::NoExit => f.write_str("it did not exit after shutdown"),
            Doom::Traced(reason) => write!(f, "{reason}, so it may not act for its plugins"),
        }
    }
}

struct Host {
    spec: HostSpec,
    state: HostState,
    /// Instances loading or loaded in it.
    instances: BTreeSet<InstanceId>,
    /// Instances it ran that the browser unloaded: messages about them may still be
    /// on their way and are dropped, not treated as violations.
    retired: BTreeSet<InstanceId>,
    /// Loads to send once `ready` arrives.
    waiting: Vec<InstanceId>,
    /// `load` messages sent, ever.
    loads_sent: u32,
    ping: Option<(u64, Instant)>,
    next_ping: Option<Instant>,
    empty_since: Option<Instant>,
    /// Per worker, the invocation it ran at the last pong.
    last_running: Vec<Option<Running>>,
    doom: Option<Doom>,
}

/// The supervisor of every plugin host. See the module documentation.
pub struct Supervisor {
    timings: Timings,
    appearance: Appearance,
    plugins: BTreeMap<String, Plugin>,
    hosts: BTreeMap<HostId, Host>,
    /// Live instances: plugin and host.
    instances: BTreeMap<InstanceId, (String, HostId)>,
    next_host: u32,
    next_instance: InstanceId,
    next_seq: u64,
    shared_ends: VecDeque<Instant>,
    shared_disabled: bool,
    shared_paused_until: Option<Instant>,
    /// The plugin modal on screen: plugin and modal key. One at a time.
    modal: Option<(String, String)>,
    /// The keys of the controls the modal on screen shows.
    modal_controls: HashSet<String>,
    /// The plugin menu open last: plugin, widget, instance key and its items' keys.
    menu: Option<(String, String, String, HashSet<String>)>,
}

impl Supervisor {
    pub fn new(timings: Timings, appearance: Appearance) -> Self {
        Self {
            timings,
            appearance,
            plugins: BTreeMap::new(),
            hosts: BTreeMap::new(),
            instances: BTreeMap::new(),
            next_host: 1,
            next_instance: 1,
            next_seq: 1,
            shared_ends: VecDeque::new(),
            shared_disabled: false,
            shared_paused_until: None,
            modal: None,
            modal_controls: HashSet::new(),
            menu: None,
        }
    }

    /// Adds a plugin, unloaded. Refused when the id is taken or the module cannot be sent
    /// as one attachment (empty, or over 8 MiB).
    pub fn add_plugin(&mut self, mut spec: PluginSpec, grants: Grants) -> Result<(), String> {
        if let Some(p) = self.plugins.get(&spec.id) {
            // A stopped plugin is replaced: its new version or its reinstallation. An
            // instance still unloading runs the old module until it ends; the next load
            // uses the new one.
            if !p.stopped {
                return Err(format!("plugin {} is already added", spec.id));
            }
        }
        if Attachment::of(&spec.module).is_none() {
            return Err(format!(
                "the module of plugin {} is empty or larger than 8 MiB",
                spec.id
            ));
        }
        if !spec.program.shares() {
            spec.kind = HostKind::Dedicated;
        }
        let run = self
            .plugins
            .remove(&spec.id)
            .map_or(Run::Unloaded, |old| old.run);
        let requests = requests::Requests::new(&spec);
        self.plugins.insert(
            spec.id.clone(),
            Plugin {
                requests,
                spec,
                grants,
                run,
                disabled: None,
                stopped: false,
                held: None,
                in_flight: None,
                failures: VecDeque::new(),
                wakes: VecDeque::new(),
                wake_limit_reported: false,
                fuel_traps: 0,
                paused_until: None,
                placed: Vec::new(),
                trees: BTreeMap::new(),
                updates: VecDeque::new(),
            },
        );
        Ok(())
    }

    /// The appearance later `start` messages carry.
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
    }

    /// Replaces a plugin's grants. A loaded instance is told (`grants_changed`); the
    /// broker uses the new grants from the next request on.
    pub fn set_grants(&mut self, plugin: &str, grants: Grants, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(p) = self.plugins.get_mut(plugin) else {
            return out;
        };
        p.grants = grants;
        if let Run::Loaded {
            instance,
            host,
            last_active,
        } = &mut p.run
        {
            *last_active = now;
            out.push(Action::Send {
                host: *host,
                message: BrowserMessage::Deliver {
                    instance: *instance,
                    delivery: Delivery::GrantsChanged {
                        granted: granted_list(&p.grants),
                    },
                    attachment: None,
                },
                attachment: None,
            });
        } else if matches!(p.run, Run::Unloaded) && !p.placed.is_empty() {
            // Its widgets may show what the grants allow: it renders them again with the
            // grants `start` gives it.
            self.wake(plugin, WakeReason::Widget, now, &mut out);
        }
        out
    }

    /// The ids of the plugins added.
    pub fn plugin_ids(&self) -> Vec<String> {
        self.plugins.keys().cloned().collect()
    }

    /// The plugin's state, `None` for an unknown plugin.
    pub fn state(&self, plugin: &str) -> Option<State> {
        let p = self.plugins.get(plugin)?;
        Some(match (&p.disabled, &p.run) {
            (Some(reason), _) => State::Disabled(reason.clone()),
            (None, Run::Unloaded) => State::Unloaded,
            (None, Run::Loading { .. }) => State::Loading,
            (None, Run::Loaded { .. }) => State::Loaded,
        })
    }

    /// The host the plugin's instance is loading or loaded in.
    pub fn host_of(&self, plugin: &str) -> Option<HostId> {
        match self.plugins.get(plugin)?.run {
            Run::Unloaded => None,
            Run::Loading { host, .. } | Run::Loaded { host, .. } => Some(host),
        }
    }

    /// What a host was started as, while it exists.
    pub fn host_spec(&self, host: HostId) -> Option<&HostSpec> {
        self.hosts.get(&host).map(|h| &h.spec)
    }

    /// The hosts that exist (asked for, starting, running or stopping).
    pub fn hosts(&self) -> Vec<HostId> {
        self.hosts.keys().copied().collect()
    }

    /// The plugin a live instance belongs to.
    pub fn instance_plugin(&self, instance: InstanceId) -> Option<&str> {
        self.instances.get(&instance).map(|(p, _)| p.as_str())
    }

    /// The next time [`Supervisor::tick`] has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        let t = &self.timings;
        let hosts = self
            .hosts
            .values()
            .filter(|h| h.doom.is_none())
            .flat_map(|h| {
                let mut at = Vec::new();
                match h.state {
                    HostState::Spawning => {}
                    HostState::Starting { since } => at.push(since + t.ready_within),
                    HostState::Ready => {
                        match h.ping {
                            Some((_, sent)) => at.push(sent + t.pong_within),
                            None => at.extend(h.next_ping),
                        }
                        if h.instances.is_empty() {
                            at.extend(h.empty_since.map(|e| e + t.host_linger));
                        }
                    }
                    HostState::Stopping { since } => at.push(since + t.exit_within),
                }
                at
            });
        let plugins = self.plugins.values().filter_map(|p| match p.run {
            Run::Loaded { last_active, .. }
                if p.idle() && self.modal.as_ref().is_none_or(|(m, _)| *m != p.spec.id) =>
            {
                Some(last_active + t.idle_unload)
            }
            _ => None,
        });
        hosts.chain(plugins).chain(self.requests_deadline()).min()
    }

    /// A batch of events from the bus for `plugin`, already redacted for its grants.
    /// Delivered when the plugin is loaded; held while it loads; while it is unloaded,
    /// its `wake: false` events are dropped and any `wake: true` event loads it.
    pub fn events(
        &mut self,
        plugin: &str,
        batch: u64,
        events: Vec<Event>,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let release = Action::Release {
            plugin: plugin.to_string(),
            batch,
        };
        let Some(p) = self.plugins.get_mut(plugin) else {
            out.push(release);
            return out;
        };
        if p.disabled.is_some() {
            out.push(release);
            return out;
        }
        match p.run {
            Run::Loaded { .. } => self.deliver_events(plugin, batch, events, now, &mut out),
            Run::Loading { .. } => {
                if let Some((old, _)) = p.held.replace((batch, events)) {
                    out.push(Action::Release {
                        plugin: plugin.to_string(),
                        batch: old,
                    });
                }
            }
            Run::Unloaded => {
                let wake = &p.spec.wake;
                let wakes = events.iter().any(|e| wake.contains(&e.kind()));
                if !wakes {
                    out.push(release);
                    return out;
                }
                // `plugin.events_dropped` is kept: it describes the bus's own queue.
                let kept: Vec<Event> = events
                    .into_iter()
                    .filter(|e| wake.contains(&e.kind()) || e.kind() == EventKind::EventsDropped)
                    .collect();
                if self.wake(plugin, WakeReason::Event, now, &mut out) {
                    if let Some(p) = self.plugins.get_mut(plugin) {
                        p.held = Some((batch, kept));
                    }
                } else {
                    out.push(release);
                }
            }
        }
        out
    }

    /// The outcome of an [`Action::Spawn`].
    pub fn spawned(
        &mut self,
        host: HostId,
        result: Result<(), String>,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(h) = self.hosts.get_mut(&host) else {
            return out;
        };
        match result {
            // Stopped before it started (the browser is exiting): it has nothing to
            // unload, and anything but `init` would be a violation for it.
            Ok(()) if matches!(h.state, HostState::Stopping { .. }) => {
                out.push(Action::Kill(host));
            }
            Ok(()) => {
                h.state = HostState::Starting { since: now };
                out.push(Action::Send {
                    host,
                    message: BrowserMessage::Init {
                        protocol: PROTOCOL,
                        limits: h.spec.limits(),
                        fuel_per_ms_hint: FUEL_PER_MS_HINT,
                    },
                    attachment: None,
                });
            }
            Err(e) => {
                out.push(report(
                    None,
                    Severity::Error,
                    format!("cannot start {host}: {e}"),
                ));
                if let Some(h) = self.hosts.remove(&host) {
                    for instance in h.instances {
                        if let Some((plugin, _)) = self.instances.remove(&instance) {
                            self.set_unloaded(&plugin, &mut out);
                        }
                    }
                }
            }
        }
        out
    }

    /// A message from `host`.
    pub fn message(&mut self, host: HostId, message: HostMessage, now: Instant) -> Vec<Action> {
        self.message_with(host, message, None, now)
    }

    /// A message from `host` with its attachment (a fetch's request body).
    pub fn message_with(
        &mut self,
        host: HostId,
        message: HostMessage,
        attachment: Option<Vec<u8>>,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(h) = self.hosts.get_mut(&host) else {
            return out;
        };
        if h.doom.is_some() {
            return out;
        }
        if let Some(instance) = message.instance() {
            if h.retired.contains(&instance) {
                return out;
            }
            match self.instances.get(&instance) {
                Some((_, owner)) if *owner == host => {}
                _ => {
                    self.kill(
                        host,
                        Doom::Violation(format!(
                            "it named instance {instance}, which it does not run"
                        )),
                        &mut out,
                    );
                    return out;
                }
            }
        }
        match message {
            HostMessage::Ready { sandbox, .. } => {
                if !matches!(h.state, HostState::Starting { .. }) {
                    self.kill(host, Doom::Violation("ready out of turn".into()), &mut out);
                    return out;
                }
                h.state = HostState::Ready;
                h.next_ping = Some(now + self.timings.ping_every);
                if !sandbox.namespaces || !sandbox.landlock {
                    let mut missing = Vec::new();
                    if !sandbox.namespaces {
                        missing.push("namespaces");
                    }
                    if !sandbox.landlock {
                        missing.push("Landlock");
                    }
                    out.push(report(
                        None,
                        Severity::Warning,
                        format!(
                            "plugin isolation is reduced in {host}: no {}",
                            missing.join(" and ")
                        ),
                    ));
                }
                let waiting = std::mem::take(&mut h.waiting);
                for instance in waiting {
                    self.send_load(host, instance, &mut out);
                }
            }
            HostMessage::Pong { seq, running } => {
                if h.ping.map(|(s, _)| s) != Some(seq) {
                    self.kill(host, Doom::Violation("a pong for no ping".into()), &mut out);
                    return out;
                }
                h.ping = None;
                let running: Vec<Option<Running>> = running.iter().copied().collect();
                if let Some(r) = running
                    .iter()
                    .flatten()
                    .find(|r| !h.instances.contains(&r.instance))
                {
                    let instance = r.instance;
                    if !h.retired.contains(&instance) {
                        self.kill(
                            host,
                            Doom::Violation(format!(
                                "its pong named instance {instance}, which it does not run"
                            )),
                            &mut out,
                        );
                        return out;
                    }
                }
                let limit = u64::try_from(self.timings.busy_limit.as_millis()).unwrap_or(u64::MAX);
                let busy = running
                    .iter()
                    .flatten()
                    .find(|r| r.ms > limit)
                    .map(|r| r.instance);
                h.last_running = running;
                if let Some(blame) = busy {
                    self.kill(host, Doom::Busy { blame }, &mut out);
                }
            }
            HostMessage::Loaded { instance } => {
                let plugin = self.plugin_of(instance);
                let Some(p) = self.plugins.get_mut(&plugin) else {
                    return out;
                };
                match p.run {
                    Run::Loading { instance: i, .. } if i == instance => {}
                    _ => {
                        self.kill(host, Doom::Violation("loaded out of turn".into()), &mut out);
                        return out;
                    }
                }
                p.run = Run::Loaded {
                    instance,
                    host,
                    last_active: now,
                };
                p.fuel_traps = 0;
                let kind = self.hosts.get(&host).map(|h| h.spec.kind);
                let place = match kind {
                    Some(HostKind::Dedicated) => "its own plugin host",
                    _ => "the shared plugin host",
                };
                out.push(report(
                    Some(plugin.as_str()),
                    Severity::Info,
                    format!("loaded in {place} ({host})"),
                ));
                if let Some((batch, events)) = p.held.take() {
                    self.deliver_events(&plugin, batch, events, now, &mut out);
                }
                self.deliver_pending(&plugin, now, &mut out);
            }
            HostMessage::LoadFailed { instance, reason } => {
                let plugin = self.plugin_of(instance);
                if !matches!(
                    self.plugins.get(&plugin).map(|p| &p.run),
                    Some(Run::Loading { .. })
                ) {
                    self.kill(
                        host,
                        Doom::Violation("load_failed out of turn".into()),
                        &mut out,
                    );
                    return out;
                }
                self.fail(&plugin, &load_failure(&reason), true, now, &mut out);
            }
            HostMessage::Request {
                instance,
                call,
                request,
                ..
            } => {
                let plugin = self.plugin_of(instance);
                let Some(p) = self.plugins.get_mut(&plugin) else {
                    return out;
                };
                let Run::Loaded { last_active, .. } = &mut p.run else {
                    // The host sends `loaded` before anything the guest asked in `start`.
                    self.kill(
                        host,
                        Doom::Violation("a request before loaded".into()),
                        &mut out,
                    );
                    return out;
                };
                *last_active = now;
                // Every request came through the host's own checks; the decisions are
                // the browser's all the same.
                p.fuel_traps = 0;
                self.request(
                    &plugin, host, instance, call, request, attachment, now, &mut out,
                );
            }
            HostMessage::Ack { instance, batch } => {
                let plugin = self.plugin_of(instance);
                if let Some(p) = self.plugins.get_mut(&plugin)
                    && let Run::Loaded { last_active, .. } = &mut p.run
                {
                    *last_active = now;
                    if p.in_flight == Some(batch) {
                        p.in_flight = None;
                        out.push(Action::Release { plugin, batch });
                    }
                }
            }
            HostMessage::Log {
                instance,
                level,
                text,
            } => {
                let plugin = self.plugin_of(instance);
                self.touch(&plugin, now);
                self.log_line(&plugin, level, text.as_str().to_string(), now, &mut out);
            }
            HostMessage::Trap {
                instance,
                kind,
                during,
            } => {
                let plugin = self.plugin_of(instance);
                self.touch(&plugin, now);
                if during == DeliveryKind::Events {
                    self.release_in_flight(&plugin, &mut out);
                }
                let fail = match kind {
                    TrapKind::Fuel => {
                        let Some(p) = self.plugins.get_mut(&plugin) else {
                            return out;
                        };
                        p.fuel_traps += 1;
                        (p.fuel_traps as usize >= STRIKES)
                            .then(|| format!("ran out of fuel {STRIKES} times in a row"))
                    }
                    TrapKind::Memory => Some("reached its memory limit".to_string()),
                    TrapKind::Unreachable | TrapKind::Stack | TrapKind::Other => Some(format!(
                        "trapped ({}) during {}",
                        trap_name(kind),
                        during.name()
                    )),
                };
                if let Some(reason) = fail {
                    self.fail(&plugin, &reason, true, now, &mut out);
                }
            }
            HostMessage::Usage { instance, .. } => {
                let plugin = self.plugin_of(instance);
                self.touch(&plugin, now);
            }
            HostMessage::Busy {
                instance,
                delivery_kind,
            } => {
                let plugin = self.plugin_of(instance);
                if delivery_kind == DeliveryKind::Events {
                    self.release_in_flight(&plugin, &mut out);
                }
                out.push(report(
                    Some(plugin.as_str()),
                    Severity::Warning,
                    format!(
                        "dropped a {} delivery: its inbox is full",
                        delivery_kind.name()
                    ),
                ));
            }
        }
        out
    }

    /// `host` broke the protocol in a way only the caller sees (a bad frame, a socket
    /// error): it is killed.
    pub fn violation(&mut self, host: HostId, reason: &str) -> Vec<Action> {
        let mut out = Vec::new();
        if self.hosts.get(&host).is_some_and(|h| h.doom.is_none()) {
            self.kill(host, Doom::Violation(reason.to_string()), &mut out);
        }
        out
    }

    /// `host` said `ready` while another process traced it, or whether one did cannot be
    /// told (`reason`, which the caller found in `/proc/<pid>/status`): it is killed
    /// before any plugin is loaded into it. Call it in place of handing the host's
    /// `ready` over.
    pub fn traced(&mut self, host: HostId, reason: &str) -> Vec<Action> {
        let mut out = Vec::new();
        if self.hosts.get(&host).is_some_and(|h| h.doom.is_none()) {
            self.kill(host, Doom::Traced(reason.to_string()), &mut out);
        }
        out
    }

    /// `host` is not reading: its outgoing queue is full. It is treated as hung.
    pub fn stalled(&mut self, host: HostId) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(h) = self.hosts.get(&host)
            && h.doom.is_none()
        {
            let blame = h.last_running.iter().flatten().map(|r| r.instance).next();
            self.kill(host, Doom::NoPong { blame }, &mut out);
        }
        out
    }

    /// `host` exited and was reaped.
    pub fn exited(&mut self, host: HostId, exit: Exit, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(h) = self.hosts.remove(&host) else {
            return out;
        };
        let orderly = matches!(h.state, HostState::Stopping { .. })
            && h.doom.is_none()
            && h.instances.is_empty();
        if orderly {
            if exit != Exit::Code(0) {
                out.push(report(
                    None,
                    Severity::Warning,
                    format!("{host} ended with {exit} after shutdown"),
                ));
            }
            return out;
        }
        let why = match &h.doom {
            Some(doom) => format!("{host} was stopped: {doom}"),
            None => format!("{host} ended unexpectedly with {exit}"),
        };
        out.push(report(None, Severity::Error, why.clone()));
        let violation = matches!(h.doom, Some(Doom::Violation(_)));
        let blamed = match &h.doom {
            Some(Doom::Busy { blame }) => Some(*blame),
            Some(Doom::NoPong { blame }) => *blame,
            _ => h.last_running.iter().flatten().map(|r| r.instance).next(),
        };
        for instance in &h.instances {
            let Some((plugin, _)) = self.instances.remove(instance) else {
                continue;
            };
            let failure = if violation {
                Some("plugin host misbehaved".to_string())
            } else if h.spec.kind == HostKind::Dedicated || blamed == Some(*instance) {
                Some(why.clone())
            } else {
                None
            };
            match failure {
                Some(reason) => self.fail(&plugin, &reason, false, now, &mut out),
                None => self.set_unloaded(&plugin, &mut out),
            }
            if violation
                && h.spec.kind == HostKind::Dedicated
                && let Some(p) = self.plugins.get_mut(&plugin)
            {
                p.paused_until = Some(now + self.timings.misbehaved_pause);
            }
        }
        if h.spec.kind == HostKind::Shared {
            if violation {
                self.shared_paused_until = Some(now + self.timings.misbehaved_pause);
            }
            self.shared_ends.push_back(now);
            let window = self.timings.strike_window;
            self.shared_ends.retain(|t| now.duration_since(*t) < window);
            if self.shared_ends.len() >= STRIKES && !self.shared_disabled {
                self.shared_disabled = true;
                let reason = format!(
                    "the shared plugin host ended {STRIKES} times within {} minutes",
                    window.as_secs() / 60
                );
                out.push(report(
                    None,
                    Severity::Error,
                    format!("{reason}; its plugins are disabled for this session"),
                ));
                let shared: Vec<String> = self
                    .plugins
                    .iter()
                    .filter(|(_, p)| p.spec.kind == HostKind::Shared)
                    .map(|(id, _)| id.clone())
                    .collect();
                for plugin in shared {
                    self.disable(&plugin, &reason, &mut out);
                }
            }
        }
        out
    }

    /// Time passed: liveness checks, idle unloading and idle hosts.
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        self.tick_requests(now, &mut out);
        let t = self.timings;
        let idle: Vec<(String, InstanceId, HostId)> = self
            .plugins
            .iter()
            .filter_map(|(id, p)| match p.run {
                Run::Loaded {
                    instance,
                    host,
                    last_active,
                } if p.idle()
                    && self.modal.as_ref().is_none_or(|(m, _)| m != id)
                    && now >= last_active + t.idle_unload =>
                {
                    Some((id.clone(), instance, host))
                }
                _ => None,
            })
            .collect();
        for (plugin, instance, host) in idle {
            self.unload(&plugin, instance, host, UnloadReason::Idle, now, &mut out);
            out.push(report(
                Some(plugin.as_str()),
                Severity::Info,
                "unloaded (idle)".into(),
            ));
        }
        let ids: Vec<HostId> = self.hosts.keys().copied().collect();
        for host in ids {
            let Some(h) = self.hosts.get_mut(&host) else {
                continue;
            };
            if h.doom.is_some() {
                continue;
            }
            match h.state {
                HostState::Spawning => {}
                HostState::Starting { since } => {
                    if now >= since + t.ready_within {
                        self.kill(host, Doom::NoReady, &mut out);
                    }
                }
                HostState::Stopping { since } => {
                    if now >= since + t.exit_within {
                        self.kill(host, Doom::NoExit, &mut out);
                    }
                }
                HostState::Ready => {
                    if let Some((_, sent)) = h.ping {
                        if now >= sent + t.pong_within {
                            let blame = h.last_running.iter().flatten().map(|r| r.instance).next();
                            self.kill(host, Doom::NoPong { blame }, &mut out);
                            continue;
                        }
                    } else if h.next_ping.is_some_and(|at| now >= at) {
                        let seq = self.next_seq;
                        self.next_seq += 1;
                        h.ping = Some((seq, now));
                        h.next_ping = Some(now + t.ping_every);
                        out.push(Action::Send {
                            host,
                            message: BrowserMessage::Ping { seq },
                            attachment: None,
                        });
                    }
                    if h.instances.is_empty()
                        && h.empty_since.is_some_and(|e| now >= e + t.host_linger)
                    {
                        self.stop(host, now, &mut out);
                    }
                }
            }
        }
        out
    }

    /// Unloads the plugin's instance, if it has one (the user disabled the plugin, the
    /// governor needs the memory).
    pub fn unload_plugin(
        &mut self,
        plugin: &str,
        reason: UnloadReason,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let live = self.plugins.get(plugin).and_then(|p| match p.run {
            Run::Loading { instance, host, .. } | Run::Loaded { instance, host, .. } => {
                Some((instance, host))
            }
            Run::Unloaded => None,
        });
        if let Some((instance, host)) = live {
            self.unload(plugin, instance, host, reason, now, &mut out);
        }
        out
    }

    /// Stops the plugin for this session: unloads its instance and loads it no more
    /// (the user turned it off or uninstalled it, or it was changed outside the
    /// browser). Adding it again replaces it. Its store's pending write is made now, so
    /// adding it again reads what it last had; an uninstalled plugin's is dropped, since
    /// its data is deleted.
    pub fn stop_plugin(&mut self, plugin: &str, reason: UnloadReason, now: Instant) -> Vec<Action> {
        let mut out = self.unload_plugin(plugin, reason, now);
        if let Some(p) = self.plugins.get_mut(plugin) {
            if p.requests.persist_due.take().is_some()
                && reason != UnloadReason::Uninstalled
                && let Some(bytes) = p.requests.store.encode()
            {
                out.push(Action::Persist {
                    plugin: plugin.to_string(),
                    mode: p.spec.storage.mode,
                    bytes,
                });
            }
            p.stopped = true;
            p.held = None;
            if p.disabled.is_none() {
                p.disabled = Some("stopped by the browser".to_string());
            }
        }
        out
    }

    /// Asks every host to shut down (the browser is exiting).
    pub fn shutdown(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        let plugins: Vec<(String, InstanceId, HostId)> = self
            .plugins
            .iter()
            .filter_map(|(id, p)| match p.run {
                Run::Loaded { instance, host, .. } | Run::Loading { instance, host, .. } => {
                    Some((id.clone(), instance, host))
                }
                Run::Unloaded => None,
            })
            .collect();
        for (plugin, instance, host) in plugins {
            self.unload(
                &plugin,
                instance,
                host,
                UnloadReason::Disabled,
                now,
                &mut out,
            );
        }
        let hosts: Vec<HostId> = self.hosts.keys().copied().collect();
        for host in hosts {
            self.stop(host, now, &mut out);
        }
        out
    }

    // ---------------------------------------------------------------- internals

    fn plugin_of(&self, instance: InstanceId) -> String {
        self.instances
            .get(&instance)
            .map(|(p, _)| p.clone())
            .unwrap_or_default()
    }

    fn touch(&mut self, plugin: &str, now: Instant) {
        if let Some(p) = self.plugins.get_mut(plugin)
            && let Run::Loaded { last_active, .. } = &mut p.run
        {
            *last_active = now;
        }
    }

    fn release_in_flight(&mut self, plugin: &str, out: &mut Vec<Action>) {
        if let Some(p) = self.plugins.get_mut(plugin)
            && let Some(batch) = p.in_flight.take()
        {
            out.push(Action::Release {
                plugin: plugin.to_string(),
                batch,
            });
        }
    }

    /// Loads the plugin. Returns whether a load is under way.
    fn wake(
        &mut self,
        plugin: &str,
        reason: WakeReason,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> bool {
        let t = self.timings;
        let Some(p) = self.plugins.get_mut(plugin) else {
            return false;
        };
        if p.disabled.is_some() || !matches!(p.run, Run::Unloaded) {
            return false;
        }
        p.wakes.retain(|w| now.duration_since(*w) < t.wake_window);
        if p.wakes.len() >= WAKES_PER_WINDOW {
            if !p.wake_limit_reported {
                p.wake_limit_reported = true;
                out.push(report(
                    Some(plugin),
                    Severity::Warning,
                    format!("woke {WAKES_PER_WINDOW} times within a minute; its events are dropped for now"),
                ));
            }
            return false;
        }
        let kind = p.spec.kind;
        let program = p.spec.program;
        if kind == HostKind::Dedicated && p.paused_until.is_some_and(|until| now < until) {
            return false;
        }
        if kind == HostKind::Shared
            && (self.shared_disabled || self.shared_paused_until.is_some_and(|until| now < until))
        {
            return false;
        }
        p.wakes.push_back(now);
        p.wake_limit_reported = false;
        let existing = match kind {
            HostKind::Shared => self
                .hosts
                .iter()
                .find(|(_, h)| {
                    h.spec.kind == HostKind::Shared
                        && h.spec.program == program
                        && h.doom.is_none()
                        && !matches!(h.state, HostState::Stopping { .. })
                })
                .map(|(id, _)| *id),
            // Never reused: a new host for every load.
            HostKind::Dedicated => None,
        };
        let host = existing.unwrap_or_else(|| self.spawn(kind, program, out));
        let instance = self.next_instance;
        self.next_instance += 1;
        self.instances.insert(instance, (plugin.to_string(), host));
        if let Some(p) = self.plugins.get_mut(plugin) {
            p.run = Run::Loading {
                instance,
                host,
                reason,
            };
        }
        let Some(h) = self.hosts.get_mut(&host) else {
            return false;
        };
        h.instances.insert(instance);
        h.empty_since = None;
        if h.state == HostState::Ready {
            self.send_load(host, instance, out);
        } else {
            h.waiting.push(instance);
        }
        true
    }

    fn spawn(&mut self, kind: HostKind, program: Program, out: &mut Vec<Action>) -> HostId {
        let id = HostId(self.next_host);
        self.next_host += 1;
        let spec = HostSpec { id, kind, program };
        self.hosts.insert(
            id,
            Host {
                spec: spec.clone(),
                state: HostState::Spawning,
                instances: BTreeSet::new(),
                retired: BTreeSet::new(),
                waiting: Vec::new(),
                loads_sent: 0,
                ping: None,
                next_ping: None,
                empty_since: None,
                last_running: Vec::new(),
                doom: None,
            },
        );
        out.push(Action::Spawn(spec));
        id
    }

    fn send_load(&mut self, host: HostId, instance: InstanceId, out: &mut Vec<Action>) {
        let plugin = self.plugin_of(instance);
        let Some(p) = self.plugins.get(&plugin) else {
            return;
        };
        let Run::Loading { reason, .. } = p.run else {
            return;
        };
        let Some(h) = self.hosts.get_mut(&host) else {
            return;
        };
        // A dedicated host runs one instance, ever (process-model, section 2).
        if h.spec.kind == HostKind::Dedicated && h.loads_sent > 0 {
            debug_assert!(false, "a second load for dedicated {host}");
            return;
        }
        let Some(attachment) = Attachment::of(&p.spec.module) else {
            // Checked by `add_plugin`.
            return;
        };
        h.loads_sent += 1;
        let start = Start {
            api: p.spec.api,
            granted: granted_list(&p.grants),
            config: p.spec.config.clone(),
            widgets: List::new(
                p.placed
                    .iter()
                    .take(ipc::limits::MAX_PLACED_WIDGETS)
                    .cloned()
                    .collect(),
            )
            .unwrap_or_default(),
            theme: self.appearance.theme,
            reduced_motion: self.appearance.reduced_motion,
            locale: self.appearance.locale.clone(),
            reason,
        };
        out.push(Action::Send {
            host,
            message: BrowserMessage::Load {
                instance,
                memory_mib: p.spec.memory_mib,
                fuel: FUEL_PER_INVOCATION,
                start,
                attachment,
            },
            attachment: Some(p.spec.module.clone()),
        });
    }

    fn deliver_events(
        &mut self,
        plugin: &str,
        batch: u64,
        events: Vec<Event>,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        let Run::Loaded {
            instance,
            host,
            last_active,
        } = &mut p.run
        else {
            return;
        };
        let release = Action::Release {
            plugin: plugin.to_string(),
            batch,
        };
        if events.is_empty() {
            out.push(release);
            return;
        }
        let Ok(events) = List::new(events) else {
            // The bus never makes batches larger than one delivery takes.
            out.push(report(
                Some(plugin),
                Severity::Error,
                "a batch of events was too large to deliver".into(),
            ));
            out.push(release);
            return;
        };
        *last_active = now;
        p.in_flight = Some(batch);
        out.push(Action::Send {
            host: *host,
            message: BrowserMessage::Deliver {
                instance: *instance,
                delivery: Delivery::Events { batch, events },
                attachment: None,
            },
            attachment: None,
        });
    }

    /// Unloads a live instance: `unload` to its host, which stops when it has none left.
    fn unload(
        &mut self,
        plugin: &str,
        instance: InstanceId,
        host: HostId,
        reason: UnloadReason,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        if self.hosts.get(&host).is_some_and(|h| h.doom.is_none()) {
            out.push(Action::Send {
                host,
                message: BrowserMessage::Unload { instance, reason },
                attachment: None,
            });
        }
        self.retire(host, instance, now, out);
        self.set_unloaded(plugin, out);
    }

    /// Takes an instance out of its host; an empty dedicated host is shut down at once
    /// (it is never reused), an empty shared host after lingering.
    fn retire(&mut self, host: HostId, instance: InstanceId, now: Instant, out: &mut Vec<Action>) {
        self.instances.remove(&instance);
        let Some(h) = self.hosts.get_mut(&host) else {
            return;
        };
        h.instances.remove(&instance);
        h.waiting.retain(|i| *i != instance);
        h.retired.insert(instance);
        if h.instances.is_empty() {
            match h.spec.kind {
                HostKind::Dedicated => self.stop(host, now, out),
                HostKind::Shared => h.empty_since = Some(now),
            }
        }
    }

    fn stop(&mut self, host: HostId, now: Instant, out: &mut Vec<Action>) {
        let Some(h) = self.hosts.get_mut(&host) else {
            return;
        };
        if h.doom.is_some() || matches!(h.state, HostState::Stopping { .. }) {
            return;
        }
        if h.state == HostState::Spawning {
            // Not started yet: nothing to tell it; kill it as soon as it exists.
            h.state = HostState::Stopping { since: now };
            return;
        }
        h.state = HostState::Stopping { since: now };
        out.push(Action::Send {
            host,
            message: BrowserMessage::Shutdown {},
            attachment: None,
        });
    }

    fn set_unloaded(&mut self, plugin: &str, out: &mut Vec<Action>) {
        let live = self.plugins.get(plugin).and_then(|p| match p.run {
            Run::Loading { instance, .. } | Run::Loaded { instance, .. } => Some(instance),
            Run::Unloaded => None,
        });
        if let Some(instance) = live {
            self.forget_instance(plugin, instance, out);
        }
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        p.run = Run::Unloaded;
        p.fuel_traps = 0;
        if let Some(batch) = p.in_flight.take() {
            out.push(Action::Release {
                plugin: plugin.to_string(),
                batch,
            });
        }
        if let Some((batch, _)) = p.held.take() {
            out.push(Action::Release {
                plugin: plugin.to_string(),
                batch,
            });
        }
        if let Some((_, modal)) = self.modal.take_if(|(m, _)| m == plugin) {
            out.push(Action::Modal(ModalAction::Close {
                plugin: plugin.to_string(),
                modal,
            }));
        }
    }

    /// Records a failure of the plugin: its instance is dropped (with `unload` when the
    /// host still runs it), and three failures within the window disable it.
    fn fail(
        &mut self,
        plugin: &str,
        reason: &str,
        unload: bool,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let live = self.plugins.get(plugin).and_then(|p| match p.run {
            Run::Loading { instance, host, .. } | Run::Loaded { instance, host, .. } => {
                Some((instance, host))
            }
            Run::Unloaded => None,
        });
        if let Some((instance, host)) = live {
            if unload {
                self.unload(plugin, instance, host, UnloadReason::Failed, now, out);
            } else {
                self.retire(host, instance, now, out);
                self.set_unloaded(plugin, out);
            }
        }
        out.push(report(
            Some(plugin),
            Severity::Warning,
            format!("failed: {reason}"),
        ));
        let window = self.timings.strike_window;
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        p.failures.push_back(now);
        p.failures.retain(|t| now.duration_since(*t) < window);
        if p.failures.len() >= STRIKES {
            let reason = format!(
                "it failed {STRIKES} times within {} minutes",
                window.as_secs() / 60
            );
            self.disable(plugin, &reason, out);
        }
    }

    fn disable(&mut self, plugin: &str, reason: &str, out: &mut Vec<Action>) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        if p.disabled.is_some() {
            return;
        }
        p.disabled = Some(reason.to_string());
        out.push(report(
            Some(plugin),
            Severity::Error,
            format!("disabled: {reason}"),
        ));
    }

    fn kill(&mut self, host: HostId, doom: Doom, out: &mut Vec<Action>) {
        let Some(h) = self.hosts.get_mut(&host) else {
            return;
        };
        if h.doom.is_some() {
            return;
        }
        out.push(report(
            None,
            Severity::Error,
            format!("killing {host}: {doom}"),
        ));
        h.doom = Some(doom);
        out.push(Action::Kill(host));
    }
}

fn report(plugin: Option<&str>, severity: Severity, text: String) -> Action {
    Action::Report {
        plugin: plugin.map(str::to_string),
        severity,
        text,
    }
}

fn granted_list<const N: usize>(grants: &Grants) -> List<CapabilityName, N> {
    let names: Vec<CapabilityName> = grants
        .names()
        .into_iter()
        .filter_map(|n| CapabilityName::new(n).ok())
        .take(N)
        .collect();
    // At most N items, so `new` cannot refuse them.
    List::new(names).unwrap_or_default()
}

fn load_failure(reason: &LoadFailure) -> String {
    match reason {
        LoadFailure::InvalidModule {} => "its module is not valid WebAssembly".to_string(),
        LoadFailure::MissingImport { name } => {
            format!(
                "its module imports {}, which plugin hosts do not offer",
                name.as_str()
            )
        }
        LoadFailure::Memory {} => "it reached its memory limit while starting".to_string(),
        LoadFailure::Trap {} => "it trapped while starting".to_string(),
        LoadFailure::Fuel {} => "it ran out of fuel while starting".to_string(),
    }
}

fn trap_name(kind: TrapKind) -> &'static str {
    match kind {
        TrapKind::Fuel => "fuel",
        TrapKind::Memory => "memory",
        TrapKind::Unreachable => "unreachable",
        TrapKind::Stack => "stack",
        TrapKind::Other => "other",
    }
}
