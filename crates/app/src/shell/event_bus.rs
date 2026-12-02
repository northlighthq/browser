//! Delivery of the browser's events (see `bus`) from the UI thread.
//!
//! Emitting must be cheap and possible while the shell state is borrowed, so events go
//! into the bus and are delivered later by a posted task, never from inside the code that
//! emitted them.

use super::*;

thread_local! {
    /// The event bus, apart from `SHELL` so that events can be emitted while the shell
    /// state is borrowed (see `emit`).
    pub(super) static BUS: RefCell<Bus> = RefCell::new(Bus::new());
    /// A flush of the bus is posted and has not run yet.
    static FLUSH_POSTED: Cell<bool> = const { Cell::new(false) };
}

/// Name of the built-in event receiver that prints events (`--log-events`).
const LOG_RECEIVER: &str = "browser.log";

/// Reports that something happened. `payload` runs only if a receiver gets `kind`,
/// so an event nobody receives costs one atomic load. Call it after the change took
/// effect, on the UI thread, outside `with_shell` if `payload` reads the shell state;
/// `payload` must not emit. Delivery happens later, in a posted task.
pub(super) fn emit(kind: EventKind, payload: impl FnOnce() -> Event) {
    debug_assert_ne!(currently_on(ThreadId::UI), 0);
    if BUS.with(|bus| bus.borrow_mut().emit(kind, payload)) {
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
