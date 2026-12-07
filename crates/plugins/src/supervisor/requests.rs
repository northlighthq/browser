//! Carrying out plugins' requests (`docs/plugins/ipc.md`, section 6;
//! `docs/plugins/host-api.md`, section 3).
//!
//! Every request first passes [`crate::broker::check`] (arguments, then the capability
//! it needs against the plugin's grants), then its rate limits, then is carried out:
//!
//! - here, on the `plugin-io` thread, for what the supervisor holds itself: the
//!   plugin's store, timers, configuration and batches, and the trees of its interface
//!   (`widgets.rs`);
//! - by the browser on its UI thread ([`Carrier::Browser`]): notices, tabs, workspaces,
//!   the clipboard and the settings, which need the shell's state;
//! - by the network worker ([`Carrier::Network`]): fetches.
//!
//! Requests carried out elsewhere stay outstanding until the caller hands their result
//! to [`Supervisor::reply`]; a result for an instance that is gone is dropped. Requests
//! that no part of the browser carries out yet are answered 503.
//!
//! Limits (each with a test): every request but `ack` and the storage requests draws
//! from a bucket of 50 per second with a burst of 200; storage requests draw from their
//! own bucket of 200 per second instead (storage-and-network, section 1.3), since the
//! general bucket would make that documented rate unreachable. The per-request limits
//! of host-api section 3 come on top. More than 100 refused requests (400, 403, 429)
//! within a minute fail the plugin. Log lines are limited to 50 per second per plugin,
//! a second time after the host's own limit; dropped lines are counted and reported.

use super::*;
use crate::capabilities::Capability;
use crate::gesture::Gestures;
use crate::rate::{Bucket, Window};
use crate::store::{Availability, Store};
use crate::timers::Timers;
use ipc::CallId;
use ipc::delivery::OmniboxMode;
use ipc::names::Key;
use ipc::request::Error;
use package::manifest::StorageMode;

/// Requests per second per plugin, and the burst (ipc, section 6).
pub const REQUESTS_PER_SECOND: u32 = 50;
pub const REQUEST_BURST: u32 = 200;
/// Storage requests per second per plugin (storage-and-network, section 1.3).
pub const STORAGE_PER_SECOND: u32 = 200;
/// Log lines per second per plugin taken from a host (ipc, section 4.2).
pub const LOG_LINES_PER_SECOND: u32 = 50;
/// Refused requests within a minute that fail the plugin (ipc, section 6).
pub const MAX_REFUSED_PER_MINUTE: usize = 100;
/// Fetches one plugin may have running at once, and start per minute
/// (storage-and-network, section 2.2).
pub const FETCHES_AT_ONCE: usize = 6;
pub const FETCHES_PER_MINUTE: usize = 60;
/// How long a changed store waits before it is written (storage-and-network, section
/// 1.2), so that a burst of writes is one write.
pub const STORE_DEBOUNCE: Duration = Duration::from_secs(2);

const MINUTE: Duration = Duration::from_secs(60);

/// A message from a plugin's content script, as the browser mapped it (ADR 0035,
/// "Messages"): the tab and frame it came from and the committed origin of the frame's
/// document, never what the page claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageMessage {
    pub tab: ipc::TabId,
    pub frame: ipc::text::Text<{ ipc::limits::MAX_FRAME_ID }>,
    pub origin: ipc::text::Text<{ ipc::limits::MAX_URL }>,
    pub data: ipc::text::Text<{ ipc::limits::MAX_PAGE_MESSAGE }>,
}

/// Who carries out a request the supervisor hands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carrier {
    /// The browser, on its UI thread.
    Browser,
    /// The network worker.
    Network,
}

/// What the supervisor keeps per plugin for its requests.
pub(super) struct Requests {
    pub(super) store: Store,
    pub(super) timers: Timers,
    pub(super) gestures: Gestures,
    /// Whether one of its widgets is visible (timers may be shorter then).
    pub(super) visible: bool,
    general: Bucket,
    storage: Bucket,
    log: Bucket,
    logs_dropped: u64,
    notify: Window,
    tab_open: Window,
    tab_write: Window,
    workspace_write: Window,
    theme_apply: Window,
    page_post: Window,
    omnibox: Window,
    fetch: Window,
    refused: Window,
    /// Calls of the current instance not answered yet.
    pub(super) calls: BTreeSet<CallId>,
    /// The fetches among them.
    pub(super) fetches: BTreeSet<CallId>,
    /// Deliveries waiting for the instance to finish loading.
    pub(super) pending: VecDeque<Delivery>,
    /// When the changed store is written.
    pub(super) persist_due: Option<Instant>,
}

impl Requests {
    pub(super) fn new(spec: &PluginSpec) -> Self {
        // A kept store is locked until the browser read it (`open_store`): requests
        // before then get 423 rather than an empty store that would overwrite it.
        let store = match spec.storage.mode {
            StorageMode::Sealed | StorageMode::Local => Store::locked(spec.storage.quota_mib),
            StorageMode::Session => Store::new(spec.storage.quota_mib),
        };
        Self {
            store,
            timers: Timers::default(),
            gestures: Gestures::default(),
            visible: false,
            general: Bucket::new(REQUESTS_PER_SECOND, REQUEST_BURST),
            storage: Bucket::new(STORAGE_PER_SECOND, STORAGE_PER_SECOND),
            log: Bucket::new(LOG_LINES_PER_SECOND, LOG_LINES_PER_SECOND),
            logs_dropped: 0,
            // host-api, sections 3.2 and 3.3.
            notify: Window::new(1, Duration::from_secs(10)),
            tab_open: Window::new(10, MINUTE),
            tab_write: Window::new(60, MINUTE),
            workspace_write: Window::new(30, MINUTE),
            // host-api, section 3.2: enough for a theme that follows the time of day
            // or the page, too few to flicker the window.
            theme_apply: Window::new(10, MINUTE),
            // The bound the browser keeps on messages from a tab's content scripts
            // (ADR 0035, "Messages"), for the other direction.
            page_post: Window::new(50, Duration::from_secs(1)),
            omnibox: Window::new(20, Duration::from_secs(1)),
            fetch: Window::new(FETCHES_PER_MINUTE, MINUTE),
            refused: Window::new(MAX_REFUSED_PER_MINUTE, MINUTE),
            calls: BTreeSet::new(),
            fetches: BTreeSet::new(),
            pending: VecDeque::new(),
            persist_due: None,
        }
    }
}

fn rate_limited(detail: &str) -> Error {
    broker::error(ErrorCode::RateLimited, detail)
}

fn is_storage(request: &PluginRequest) -> bool {
    matches!(
        request,
        PluginRequest::StorageGet { .. }
            | PluginRequest::StorageSet { .. }
            | PluginRequest::StorageDelete { .. }
            | PluginRequest::StorageList { .. }
            | PluginRequest::StorageUsage {}
    )
}

/// What became of a request.
enum Outcome {
    /// Answered now.
    Answer(CallResult),
    /// Handed to a carrier; answered through [`Supervisor::reply`].
    Carried,
}

impl Supervisor {
    /// A request from a loaded instance of `plugin` in `host`; `body` is its attachment.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn request(
        &mut self,
        plugin: &str,
        host: HostId,
        instance: InstanceId,
        call: CallId,
        request: PluginRequest,
        body: Option<Vec<u8>>,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        // The host keeps calls unique and at most 32 outstanding; breaking either means
        // the host itself is broken.
        if !p.requests.calls.insert(call) {
            self.kill(
                host,
                Doom::Violation(format!("call {call} is outstanding already")),
                out,
            );
            return;
        }
        if p.requests.calls.len() > ipc::limits::MAX_OUTSTANDING_CALLS {
            self.kill(
                host,
                Doom::Violation("a 33rd outstanding call".to_string()),
                out,
            );
            return;
        }
        let outcome = self.decide(plugin, host, instance, call, request, body, now, out);
        let Outcome::Answer(result) = outcome else {
            return;
        };
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        p.requests.calls.remove(&call);
        let refused = matches!(
            &result,
            CallResult::Err(e) if matches!(
                e.code,
                ErrorCode::Invalid | ErrorCode::Denied | ErrorCode::RateLimited
            )
        );
        out.push(Action::Send {
            host,
            message: BrowserMessage::Deliver {
                instance,
                delivery: Delivery::Reply { call, result },
                attachment: None,
            },
            attachment: None,
        });
        if refused && !p.requests.refused.take(now) {
            self.fail(
                plugin,
                &format!("more than {MAX_REFUSED_PER_MINUTE} of its requests were refused within a minute"),
                true,
                now,
                out,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn decide(
        &mut self,
        plugin: &str,
        host: HostId,
        instance: InstanceId,
        call: CallId,
        request: PluginRequest,
        body: Option<Vec<u8>>,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> Outcome {
        use Outcome::Answer;
        use PluginRequest as R;
        let Some(p) = self.plugins.get_mut(plugin) else {
            return Answer(CallResult::Err(broker::error(
                ErrorCode::Unavailable,
                "the plugin is gone",
            )));
        };
        if let Err(e) = broker::check(&request, &p.grants) {
            return Answer(CallResult::Err(e));
        }
        let r = &mut p.requests;
        let within = match &request {
            R::Ack { .. } => true,
            _ if is_storage(&request) => r.storage.take(now),
            _ => r.general.take(now),
        };
        if !within {
            return Answer(CallResult::Err(rate_limited(
                "over the plugin's request rate",
            )));
        }
        let ok = |response| Answer(CallResult::Ok(response));
        let answer = |result: Result<Response, Error>| {
            Answer(match result {
                Ok(response) => CallResult::Ok(response),
                Err(e) => CallResult::Err(e),
            })
        };
        let carry = |carrier: Carrier,
                     request: PluginRequest,
                     body: Option<Vec<u8>>,
                     grants: &Grants,
                     out: &mut Vec<Action>| {
            out.push(Action::Carry {
                plugin: plugin.to_string(),
                instance,
                call,
                grants: grants.clone(),
                carrier,
                request,
                body: body.map(Arc::from),
            });
            Outcome::Carried
        };
        let window = |w: &mut Window, detail: &str| {
            if w.take(now) {
                Ok(())
            } else {
                Err(Answer(CallResult::Err(rate_limited(detail))))
            }
        };
        match request {
            R::Ack { batch } if p.in_flight == Some(batch) => {
                p.in_flight = None;
                out.push(Action::Release {
                    plugin: plugin.to_string(),
                    batch,
                });
                ok(Response::Done {})
            }
            R::Ack { .. } => Answer(CallResult::Err(broker::error(
                ErrorCode::Invalid,
                "no such batch is waiting for an acknowledgement",
            ))),
            R::StorageGet { key } => answer(r.store.get(&key)),
            R::StorageList {
                prefix,
                after,
                limit,
            } => answer(r.store.list(prefix.as_ref(), after.as_ref(), limit)),
            R::StorageUsage {} => answer(r.store.usage()),
            R::StorageSet { key, value } => {
                let result = r.store.set(&key, value);
                if result.is_ok() && p.spec.storage.mode != StorageMode::Session {
                    r.persist_due.get_or_insert(now + STORE_DEBOUNCE);
                }
                answer(result)
            }
            R::StorageDelete { key } => {
                let result = r.store.delete(&key);
                if r.store.dirty() && p.spec.storage.mode != StorageMode::Session {
                    r.persist_due.get_or_insert(now + STORE_DEBOUNCE);
                }
                answer(result)
            }
            R::ConfigGet {} => ok(Response::Config {
                config: p.spec.config.clone(),
            }),
            R::TimerSet {
                timer,
                after_ms,
                every_ms,
            } => answer(
                r.timers
                    .set(
                        &timer,
                        Duration::from_millis(after_ms),
                        every_ms.map(Duration::from_millis),
                        r.visible,
                        now,
                    )
                    .map(|()| Response::Done {}),
            ),
            R::TimerClear { timer } => {
                r.timers.clear(&timer);
                ok(Response::Done {})
            }
            R::Notify { ref actions, .. } => {
                let unknown = actions
                    .iter()
                    .flat_map(|a| a.iter())
                    .any(|a| !p.spec.commands.contains(a.command.as_str()));
                if unknown {
                    return Answer(CallResult::Err(broker::error(
                        ErrorCode::Invalid,
                        "a notice button names a command the plugin does not declare",
                    )));
                }
                if let Err(refused) = window(&mut r.notify, "one notice per 10 s") {
                    return refused;
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::TabsList { .. }
            | R::TabGet { .. }
            | R::WorkspacesList {}
            | R::GroupsList {}
            | R::DownloadsList {} => carry(Carrier::Browser, request, None, &p.grants, out),
            R::TabOpen { .. } => {
                if let Err(refused) = window(&mut r.tab_open, "10 tabs opened per minute") {
                    return refused;
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::TabClose { .. }
            | R::TabActivate { .. }
            | R::TabMove { .. }
            | R::TabPin { .. }
            | R::TabMute { .. } => {
                if let Err(refused) = window(&mut r.tab_write, "60 tab changes per minute") {
                    return refused;
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::WorkspaceCreate { .. }
            | R::WorkspaceRename { .. }
            | R::WorkspaceStyle { .. }
            | R::GroupCreate { .. }
            | R::GroupRename { .. }
            | R::GroupRecolour { .. } => {
                if let Err(refused) =
                    window(&mut r.workspace_write, "30 workspace changes per minute")
                {
                    return refused;
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::ThemeApply { .. } => {
                if let Err(refused) = window(&mut r.theme_apply, "10 theme changes per minute") {
                    return refused;
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::PagePost { .. } => {
                if let Err(refused) = window(&mut r.page_post, "50 page messages per second") {
                    return refused;
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::OmniboxSuggestions { .. } => {
                if let Err(refused) = window(&mut r.omnibox, "20 suggestion answers per second") {
                    return refused;
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::ClipboardWrite { ref gesture, .. } | R::SettingsOpen { ref gesture } => {
                if !r.gestures.redeem(gesture, now) {
                    return Answer(CallResult::Err(broker::error(
                        ErrorCode::Denied,
                        "needs a gesture on the plugin's own control in the last 2 s",
                    )));
                }
                carry(Carrier::Browser, request, None, &p.grants, out)
            }
            R::NetFetch { stream: true, .. } => Answer(CallResult::Err(broker::error(
                ErrorCode::Unavailable,
                "streamed fetches are not available yet",
            ))),
            R::NetFetch { .. } => {
                if r.fetches.len() >= FETCHES_AT_ONCE {
                    return Answer(CallResult::Err(rate_limited("6 fetches at once")));
                }
                if let Err(refused) = window(&mut r.fetch, "60 fetches per minute") {
                    return refused;
                }
                r.fetches.insert(call);
                carry(Carrier::Network, request, body, &p.grants, out)
            }
            R::NetCancel { call: fetch } => {
                if r.fetches.remove(&fetch) {
                    r.calls.remove(&fetch);
                    out.push(Action::CancelFetch {
                        instance,
                        call: fetch,
                    });
                    out.push(Action::Send {
                        host,
                        message: BrowserMessage::Deliver {
                            instance,
                            delivery: Delivery::Reply {
                                call: fetch,
                                result: CallResult::Err(broker::error(
                                    ErrorCode::Canceled,
                                    "canceled by the plugin",
                                )),
                            },
                            attachment: None,
                        },
                        attachment: None,
                    });
                }
                ok(Response::Done {})
            }
            interface @ (R::WidgetRender { .. }
            | R::WidgetPatch { .. }
            | R::ModalOpen { .. }
            | R::ModalUpdate { .. }
            | R::ModalClose { .. }
            | R::MenuOpen { .. }) => Answer(self.carry_out(plugin, interface, now, out)),
            other @ (R::EventsSet { .. }
            | R::WidgetBadge { .. }
            | R::CapabilityRequest { .. }
            | R::HistoryQuery { .. }
            | R::ShieldPage { .. }
            | R::PageSnapshot { .. }) => Answer(CallResult::Err(broker::not_available(&other))),
        }
    }

    /// The result of a request handed to a carrier. Dropped when the instance is gone
    /// or the call is not outstanding (a canceled fetch); `attachment` is a fetch's
    /// body.
    pub fn reply(
        &mut self,
        instance: InstanceId,
        call: CallId,
        result: CallResult,
        attachment: Option<Arc<[u8]>>,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let Some((plugin, host)) = self.instances.get(&instance).cloned() else {
            return out;
        };
        let Some(p) = self.plugins.get_mut(&plugin) else {
            return out;
        };
        let Run::Loaded { last_active, .. } = &mut p.run else {
            return out;
        };
        if !p.requests.calls.remove(&call) {
            return out;
        }
        p.requests.fetches.remove(&call);
        *last_active = now;
        let attachment = attachment.filter(|bytes| !bytes.is_empty());
        let announced = attachment.as_deref().and_then(Attachment::of);
        out.push(Action::Send {
            host,
            message: BrowserMessage::Deliver {
                instance,
                delivery: Delivery::Reply { call, result },
                attachment: announced,
            },
            attachment,
        });
        out
    }

    /// The user used one of the plugin's commands (a notice button or a menu entry): a
    /// `command` delivery with the gesture-scoped `context` the browser built from the
    /// entry's `receives`, and a fresh gesture token (`token`, random, from the caller),
    /// loading the plugin when it is not.
    pub fn command(
        &mut self,
        plugin: &str,
        command: Key,
        context: CommandContext,
        token: ipc::names::Token,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(p) = self.plugins.get_mut(plugin) else {
            return out;
        };
        if !p.spec.commands.contains(command.as_str()) {
            out.push(report(
                Some(plugin),
                Severity::Warning,
                "a command it does not declare was asked for and ignored".to_string(),
            ));
            return out;
        }
        p.requests.gestures.mint(token.clone(), now);
        let delivery = Delivery::Command {
            command,
            context,
            gesture: token,
        };
        self.deliver(plugin, delivery, WakeReason::Command, now, &mut out);
        out
    }

    /// A message from one of the plugin's content scripts, which the browser already
    /// mapped to its tab, frame and committed origin. Dropped, with a report, when the
    /// plugin does not hold `page.scripts`: its scripts may still be running in a page
    /// until it navigates, but their messages stop with the grant.
    pub fn page_message(
        &mut self,
        plugin: &str,
        message: PageMessage,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(p) = self.plugins.get(plugin) else {
            return out;
        };
        if !p.grants.capabilities.contains(&Capability::PageScripts) {
            out.push(report(
                Some(plugin),
                Severity::Warning,
                "a message from its content scripts came without page.scripts and was dropped"
                    .to_string(),
            ));
            return out;
        }
        let delivery = Delivery::PageMessage {
            tab: message.tab,
            frame: message.frame,
            origin: message.origin,
            data: message.data,
        };
        self.deliver(plugin, delivery, WakeReason::PageMessage, now, &mut out);
        out
    }

    /// What the user typed in the address bar for the plugin, numbered by the browser,
    /// in `mode`: the text after its keyword or prefix, which needs `omnibox.keyword`,
    /// or the whole input, which needs `omnibox.suggest` (ADR 0075). Dropped, with a
    /// report, when the plugin does not hold that capability: the browser checks the
    /// grant before it sends, and this keeps a revoke that raced the input from reaching
    /// the plugin.
    pub fn omnibox_input(
        &mut self,
        plugin: &str,
        input: u32,
        text: ipc::text::Text<{ ipc::limits::MAX_OMNIBOX_TEXT }>,
        mode: OmniboxMode,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(p) = self.plugins.get(plugin) else {
            return out;
        };
        let needs = match mode {
            OmniboxMode::Keyword | OmniboxMode::Prefix => Capability::OmniboxKeyword,
            OmniboxMode::Live => Capability::OmniboxSuggest,
        };
        if !p.grants.capabilities.contains(&needs) {
            out.push(report(
                Some(plugin),
                Severity::Warning,
                format!(
                    "address-bar input came without {} and was dropped",
                    needs.name()
                ),
            ));
            return out;
        }
        let delivery = Delivery::OmniboxInput { input, text, mode };
        self.deliver(plugin, delivery, WakeReason::OmniboxInput, now, &mut out);
        out
    }

    /// Whether one of the plugin's widgets is visible, which allows shorter timers. The
    /// browser reports it whenever the plugin's placed copies change.
    pub fn set_visible(&mut self, plugin: &str, visible: bool) {
        if let Some(p) = self.plugins.get_mut(plugin) {
            p.requests.visible = visible;
        }
    }

    /// New configuration values, already validated against the plugin's schema: kept
    /// for `config_get` and the next `start`, and delivered as `config_changed` to a
    /// loaded instance.
    pub fn set_config(&mut self, plugin: &str, config: Json, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(p) = self.plugins.get_mut(plugin) else {
            return out;
        };
        if p.spec.config == config {
            return out;
        }
        p.spec.config = config.clone();
        if matches!(p.run, Run::Loaded { .. }) {
            self.deliver_now(plugin, Delivery::ConfigChanged { config }, now, &mut out);
        }
        out
    }

    /// Opens the plugin's kept store with what was kept (`None`: nothing yet): a local
    /// store once its file was read, a sealed one once the plugins keyring unlocked it.
    pub fn open_store(&mut self, plugin: &str, kept: Option<&[u8]>) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(p) = self.plugins.get_mut(plugin) else {
            return out;
        };
        if p.requests.store.availability() == Availability::Open {
            return out;
        }
        if let Err(e) = p.requests.store.open(kept) {
            out.push(report(
                Some(plugin),
                Severity::Error,
                format!("its store cannot be read and stays locked: {e}"),
            ));
        }
        out
    }

    /// Empties the plugin's store ("Clear data"); a kept store is written empty.
    pub fn clear_store(&mut self, plugin: &str, now: Instant) {
        if let Some(p) = self.plugins.get_mut(plugin) {
            p.requests.store.clear();
            if p.requests.store.dirty() && p.spec.storage.mode != StorageMode::Session {
                p.requests.persist_due.get_or_insert(now);
            }
        }
    }

    /// The store's mode and size in bytes, for the plugin's page.
    pub fn store_usage(&self, plugin: &str) -> Option<(StorageMode, u64, Availability)> {
        let p = self.plugins.get(plugin)?;
        Some((
            p.spec.storage.mode,
            p.requests.store.bytes(),
            p.requests.store.availability(),
        ))
    }

    /// A log line of the plugin, limited to 50 per second; the count of dropped lines is
    /// reported with the next line that passes.
    pub(super) fn log_line(
        &mut self,
        plugin: &str,
        level: LogLevel,
        text: String,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        if !p.requests.log.take(now) {
            p.requests.logs_dropped += 1;
            return;
        }
        let dropped = std::mem::take(&mut p.requests.logs_dropped);
        if dropped > 0 {
            out.push(report(
                Some(plugin),
                Severity::Warning,
                format!("{dropped} log lines dropped: over {LOG_LINES_PER_SECOND} per second"),
            ));
        }
        out.push(Action::Log {
            plugin: plugin.to_string(),
            level,
            text,
        });
    }

    /// Sends `delivery` to the plugin's instance: now when it is loaded, after loading
    /// when it is loading, and after waking it for `reason` when it is unloaded.
    /// Dropped when the plugin is disabled or cannot be woken.
    pub(super) fn deliver(
        &mut self,
        plugin: &str,
        delivery: Delivery,
        reason: WakeReason,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        if p.disabled.is_some() {
            return;
        }
        match p.run {
            Run::Loaded { .. } => self.deliver_now(plugin, delivery, now, out),
            Run::Loading { .. } => p.requests.pending.push_back(delivery),
            Run::Unloaded => {
                if self.wake(plugin, reason, now, out)
                    && let Some(p) = self.plugins.get_mut(plugin)
                {
                    p.requests.pending.push_back(delivery);
                }
            }
        }
    }

    pub(super) fn deliver_now(
        &mut self,
        plugin: &str,
        delivery: Delivery,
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
        *last_active = now;
        out.push(Action::Send {
            host: *host,
            message: BrowserMessage::Deliver {
                instance: *instance,
                delivery,
                attachment: None,
            },
            attachment: None,
        });
    }

    /// The deliveries held while the plugin loaded.
    pub(super) fn deliver_pending(&mut self, plugin: &str, now: Instant, out: &mut Vec<Action>) {
        let pending = match self.plugins.get_mut(plugin) {
            Some(p) => std::mem::take(&mut p.requests.pending),
            None => return,
        };
        for delivery in pending {
            self.deliver_now(plugin, delivery, now, out);
        }
    }

    /// The instance is gone: its outstanding calls will not be answered, its running
    /// fetches are canceled and what waited for it to load is dropped.
    pub(super) fn forget_instance(
        &mut self,
        plugin: &str,
        instance: InstanceId,
        out: &mut Vec<Action>,
    ) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        for call in std::mem::take(&mut p.requests.fetches) {
            out.push(Action::CancelFetch { instance, call });
        }
        p.requests.calls.clear();
        p.requests.pending.clear();
    }

    /// Timers that are due, and stores whose writes are due.
    pub(super) fn tick_requests(&mut self, now: Instant, out: &mut Vec<Action>) {
        let mut fired = Vec::new();
        for (id, p) in self.plugins.iter_mut() {
            if p.disabled.is_some() {
                p.requests.timers.clear_all();
                continue;
            }
            for timer in p.requests.timers.fire(p.requests.visible, now) {
                fired.push((id.clone(), timer));
            }
            if p.requests.persist_due.is_some_and(|due| now >= due) {
                p.requests.persist_due = None;
                if let Some(bytes) = p.requests.store.encode() {
                    out.push(Action::Persist {
                        plugin: id.clone(),
                        mode: p.spec.storage.mode,
                        bytes,
                    });
                }
            }
        }
        for (plugin, timer) in fired {
            let Ok(timer) = Key::new(timer) else {
                continue;
            };
            self.deliver(
                &plugin,
                Delivery::Timer { timer },
                WakeReason::Timer,
                now,
                out,
            );
        }
    }

    /// The earliest timer or store write.
    pub(super) fn requests_deadline(&self) -> Option<Instant> {
        self.plugins
            .values()
            .filter(|p| p.disabled.is_none())
            .flat_map(|p| [p.requests.timers.next_due(), p.requests.persist_due])
            .flatten()
            .min()
    }

    /// Every store with unwritten changes, written now (the browser is exiting).
    pub fn flush_stores(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        for (id, p) in self.plugins.iter_mut() {
            if p.requests.persist_due.take().is_some()
                && let Some(bytes) = p.requests.store.encode()
            {
                out.push(Action::Persist {
                    plugin: id.clone(),
                    mode: p.spec.storage.mode,
                    bytes,
                });
            }
        }
        out
    }
}
