//! Delivery of the browser's events (see `bus`) from the UI thread.
//!
//! Emitting must be cheap and possible while the shell state is borrowed, so events go
//! into the bus and are delivered later by a posted task, never from inside the code that
//! emitted them.
//!
//! Private tabs and groups do not exist for plugins that do not hold `tabs.private`
//! (ADR 0062), and protected containers' tabs and every private or protected download
//! for none (ADR 0065): each plugin gets the view of its reach (`events::view`).
//! Where each tab, group and download lives (`plugins::scope::Scope`) is read from a
//! record kept beside the bus, not from the shell state, which may be borrowed while an
//! event is emitted; an id missing from it counts as hidden, so a tab created past
//! `Shell::insert_tab` or a download never recorded reaches no plugin.

use super::*;
use plugins::events::{About, Scopes};
use plugins::scope::Scope;

thread_local! {
    /// The event bus, apart from `SHELL` so that events can be emitted while the shell
    /// state is borrowed (see `emit`).
    pub(super) static BUS: RefCell<Bus> = RefCell::new(Bus::new());
    /// A flush of the bus is posted and has not run yet.
    static FLUSH_POSTED: Cell<bool> = const { Cell::new(false) };
    /// Where each tab, group and download of this run lives. Ids last one run and are
    /// never reused, so an id stays after its tab, group or download is gone: the
    /// events that report that still need it.
    static KNOWN: RefCell<Known> = RefCell::new(Known::default());
}

/// Tabs, groups and downloads by id, and where each lives.
#[derive(Default)]
struct Known {
    tabs: HashMap<TabId, Scope>,
    groups: HashMap<GroupId, Scope>,
    downloads: HashMap<u32, Scope>,
}

impl Scopes for Known {
    fn tab(&self, id: TabId) -> Option<Scope> {
        self.tabs.get(&id).copied()
    }
    fn group(&self, id: GroupId) -> Option<Scope> {
        self.groups.get(&id).copied()
    }
    fn download(&self, id: u32) -> Option<Scope> {
        self.downloads.get(&id).copied()
    }
}

/// Whether `event`, as a plugin received it, names a tab, group or download of a
/// protected container (`events::names_protected`), for the audit counts.
pub(super) fn names_protected(event: &Event) -> bool {
    KNOWN.with(|k| plugins::events::names_protected(event, &*k.borrow()))
}

/// Records where tab `id` lives; `Shell::insert_tab` calls it for every tab.
pub(super) fn note_tab(id: TabId, scope: Scope) {
    KNOWN.with(|k| k.borrow_mut().tabs.insert(id, scope));
}

/// Records where group `id` lives; `Shell::add_group` calls it for every group.
pub(super) fn note_group(id: GroupId, scope: Scope) {
    KNOWN.with(|k| k.borrow_mut().groups.insert(id, scope));
}

/// Records where download `id` (a file the browser saves itself included) came from,
/// when it is first listed; `None` for a page the browser could not place, which keeps
/// it from every plugin.
pub(super) fn note_download(id: u32, scope: Option<Scope>) {
    KNOWN.with(|k| {
        let mut known = k.borrow_mut();
        match scope {
            Some(scope) => known.downloads.insert(id, scope),
            None => known.downloads.remove(&id),
        }
    });
}

/// Name of the built-in event receiver that prints events (`--log-events`).
const LOG_RECEIVER: &str = "browser.log";

/// Reports that something happened. `payload` runs only if a receiver gets `kind`,
/// so an event nobody receives costs one atomic load. Call it after the change took
/// effect, on the UI thread, outside `with_shell` if `payload` reads the shell state;
/// `payload` must not emit. Delivery happens later, in a posted task.
pub(super) fn emit(kind: EventKind, payload: impl FnOnce() -> Event) {
    emit_about(kind, About::default(), payload);
}

/// As `emit`, with what the event's fields do not say: the tabs of a split for
/// `split.closed` and `split.resized`, and the tabs that follow where a tab or group
/// moved, for a plugin that does not know of the tab it moved before (`About`).
/// Without it such events reach no plugin.
pub(super) fn emit_about(kind: EventKind, about: About, payload: impl FnOnce() -> Event) {
    debug_assert_ne!(currently_on(ThreadId::UI), 0);
    let views = || {
        let event = payload();
        move |reach: &plugins::scope::Reach| {
            KNOWN.with(|k| plugins::events::view(&event, &*k.borrow(), &about, reach))
        }
    };
    if BUS.with(|bus| bus.borrow_mut().emit_views(kind, views)) {
        post_flush(0);
    }
}

/// Posts one flush of the bus, unless one is already on its way.
fn post_flush(delay_ms: i64) {
    if FLUSH_POSTED.with(|posted| posted.replace(true)) {
        return;
    }
    let mut task = FlushEventsTask::new();
    if post_delayed_task(ThreadId::UI, Some(&mut task), delay_ms) != 1 {
        FLUSH_POSTED.with(|posted| posted.set(false));
        eprintln!("error: cannot post an event delivery to the UI thread");
    }
}

/// Delivers the batches that are due and schedules the next flush.
fn flush_events() {
    FLUSH_POSTED.with(|posted| posted.set(false));
    let now = Instant::now();
    let flush = BUS.with(|bus| bus.borrow_mut().flush(now));
    let mut more = false;
    for batch in flush.batches {
        match batch.receiver.as_str() {
            LOG_RECEIVER => {
                for event in &batch.events {
                    match serde_json::to_string(event) {
                        Ok(json) => eprintln!("event: {json}"),
                        Err(e) => eprintln!("error: cannot serialize an event: {e}"),
                    }
                }
            }
            // A plugin acknowledges its batch itself, through `release`.
            #[cfg(target_os = "linux")]
            plugin if plugin_hosts::deliver(plugin, batch.id, batch.events.clone()) => continue,
            other => eprintln!("error: no delivery path for event receiver {other}"),
        }
        match BUS.with(|bus| bus.borrow_mut().ack(&batch.receiver, batch.id)) {
            Ok(pending) => more |= pending,
            Err(e) => eprintln!("error: {e}"),
        }
    }
    let next = flush
        .next
        .map(|at| at.saturating_duration_since(now))
        .or(more.then_some(bus::FLUSH_INTERVAL));
    if let Some(delay) = next {
        post_flush(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX).max(1));
    }
}

/// A plugin is done with its batch `id` (acknowledged, or dropped by its host): the bus
/// may send it the next one.
#[cfg(target_os = "linux")]
pub(super) fn release(receiver: &str, id: u64) {
    match BUS.with(|bus| bus.borrow_mut().ack(receiver, id)) {
        Ok(true) => post_flush(0),
        Ok(false) => {}
        Err(e) => eprintln!("error: {e}"),
    }
}

/// The built-in receiver behind `--log-events`: every event a plugin with low- and
/// medium-grade capabilities could receive, printed to stderr. Addresses, titles and
/// download names need High-grade capabilities, so they never reach the log.
pub(super) fn log_subscription() -> Subscription {
    Subscription {
        receiver: LOG_RECEIVER.to_string(),
        grants: [
            Capability::BrowserEvents,
            Capability::TabsRead,
            Capability::WorkspacesRead,
        ]
        .into(),
        events: EventKind::ALL.iter().copied().collect(),
        switches: Default::default(),
        containers: Default::default(),
    }
}

wrap_task! {
    struct FlushEventsTask {}

    impl Task {
        fn execute(&self) {
            flush_events();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_group_or_download_is_unknown_until_recorded() {
        let known = Known::default();
        assert_eq!(known.tab(1), None);
        assert_eq!(known.group(1), None);
        assert_eq!(known.download(1), None);
    }

    #[test]
    fn the_shell_records_where_every_tab_and_group_it_adds_lives() {
        let mut s = Shell::default();
        let workspace = s.spaces.workspaces()[0].id;
        let plain = s.containers.add().unwrap();
        let sealed = s
            .containers
            .add_protected(
                "00112233445566778899aabbccddeeff",
                session::Protection::Cookies,
            )
            .unwrap();
        s.insert_tab(901, TabEntry::new("https://a.example/", Session::Default));
        s.insert_tab(
            902,
            TabEntry::new("https://a.example/", Session::Private { id: 1 }),
        );
        let container = Session::Container { id: plain };
        s.insert_tab(903, TabEntry::new("https://a.example/", container));
        let protected = Session::Container { id: sealed };
        s.insert_tab(904, TabEntry::new("https://a.example/", protected));
        let public = s.add_group(workspace, None).unwrap();
        let private = s.add_group(workspace, Some(1)).unwrap();
        KNOWN.with(|k| {
            let k = k.borrow();
            assert_eq!(k.tab(901), Some(Scope::Open));
            assert_eq!(k.tab(902), Some(Scope::Private));
            assert_eq!(k.tab(903), Some(Scope::Open));
            assert_eq!(k.tab(904), Some(Scope::Protected(sealed)));
            assert_eq!(k.group(public), Some(Scope::Open));
            assert_eq!(k.group(private), Some(Scope::Private));
        });
    }
}
