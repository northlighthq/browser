//! Event bus: who receives which events, and their queues.
//!
//! Emission sits on hot paths (tab updates while pages load), so an event nobody
//! receives must cost almost nothing: [`Bus::emit`] first reads one atomic flag per
//! kind and builds the payload only when some receiver gets that kind. A receiver gets
//! an event only if it declared the kind, the user has not switched it off for that
//! receiver, and it holds the capability the kind needs; [`events::redact`] then strips
//! what it may not see. There is no other way to a receiver.
//!
//! Each receiver has a bounded queue. Events with a coalescing key replace the queued
//! one with the same key; when the queue is full, new events are dropped and counted,
//! and the next batch starts with `plugin.events_dropped`. A receiver gets its next
//! batch only after acknowledging the previous one, so a slow receiver fills its own
//! queue and nothing else. Flushes are rate-limited per receiver so bursts are batched.
//!
//! The bus is pure logic with the clock passed in; the browser keeps it on the UI
//! thread and delivers batches from posted tasks, never inside the emitting code.

use crate::capabilities::Capability;
use crate::events::{self, Event, EventKind, EventRules, KindRules, Requirement};
use crate::scope::{ContainerId, Reach};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Events a receiver can have queued; beyond that, events are dropped and counted.
pub const QUEUE_CAPACITY: usize = 256;
/// Events in one batch, the dropped-events notice included: one `events` delivery of
/// the plugin protocol carries at most this many.
pub const BATCH_SIZE: usize = ipc::limits::MAX_EVENTS;
/// Shortest time between two batches to the same receiver.
pub const FLUSH_INTERVAL: Duration = Duration::from_millis(16);

/// What a receiver declared and was granted. Receivers are identified by a plugin ID
/// (`org.example.tabcounter`) or the name of a built-in receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    pub receiver: String,
    /// Capabilities the user granted.
    pub grants: BTreeSet<Capability>,
    /// Event kinds the receiver declared (its manifest's `events`).
    pub events: BTreeSet<EventKind>,
    /// The user's event switches; a kind without one is on unless it needs a High-grade
    /// capability (`EventKind::on_by_default`).
    pub switches: BTreeMap<EventKind, bool>,
    /// The protected containers the user allowed for it; they exist for it only while
    /// it also holds `containers.protected` (`scope::Reach::of`).
    pub containers: BTreeSet<ContainerId>,
}

impl Subscription {
    /// Whether this receiver gets events of `kind`: declared, switched on, and either
    /// granted the kind's capability or (for events about its own contributions) owner.
    pub fn receives(&self, kind: EventKind) -> bool {
        let permitted = match kind.requirement() {
            Requirement::Capability(c) => self.grants.contains(&c),
            Requirement::Own => true,
            Requirement::Internal => false,
        };
        let switched_on = self
            .switches
            .get(&kind)
            .copied()
            .unwrap_or_else(|| kind.on_by_default());
        permitted && switched_on && self.events.contains(&kind)
    }

    /// The tabs, groups and downloads that exist for this receiver (`scope`).
    pub fn reach(&self) -> Reach {
        Reach::of(&self.grants, &self.containers)
    }
}

/// Events for one receiver, delivered together and acknowledged with `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub receiver: String,
    pub id: u64,
    pub events: Vec<Event>,
}

/// Batches ready now, and when to flush again for receivers whose rate limit holds
/// back pending events (`None`: nothing pending, or only receivers awaiting an
/// acknowledgement, which schedules the next flush itself).
#[derive(Debug, Default)]
pub struct Flush {
    pub batches: Vec<Batch>,
    pub next: Option<Instant>,
}

struct Receiver {
    subscription: Subscription,
    queue: VecDeque<Event>,
    dropped: u64,
    /// The batch delivered and not yet acknowledged.
    in_flight: Option<u64>,
    next_batch: u64,
    last_flush: Option<Instant>,
}

impl Receiver {
    fn has_pending(&self) -> bool {
        !self.queue.is_empty() || self.dropped > 0
    }
}

pub struct Bus {
    /// Per kind: does any receiver get it? Read on every emission.
    listening: [AtomicBool; EventKind::COUNT],
    receivers: Vec<Receiver>,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        Self {
            listening: std::array::from_fn(|_| AtomicBool::new(false)),
            receivers: Vec::new(),
        }
    }

    /// Adds a receiver, or replaces the one with the same name (its queue is kept, so
    /// changed grants apply to events emitted from now on; queued events were already
    /// redacted for the old grants and viewed for the old reach, so a revocation, or a
    /// protected container taken out of its reach, also clears the queue).
    pub fn subscribe(&mut self, subscription: Subscription) {
        match self
            .receivers
            .iter_mut()
            .find(|r| r.subscription.receiver == subscription.receiver)
        {
            Some(existing) => {
                let revoked = !existing.subscription.grants.is_subset(&subscription.grants)
                    || !existing
                        .subscription
                        .reach()
                        .is_within(&subscription.reach());
                if revoked {
                    existing.queue.clear();
                }
                existing.subscription = subscription;
            }
            None => self.receivers.push(Receiver {
                subscription,
                queue: VecDeque::new(),
                dropped: 0,
                in_flight: None,
                next_batch: 1,
                last_flush: None,
            }),
        }
        self.update_listening();
    }

    /// Removes a receiver and everything queued for it.
    pub fn unsubscribe(&mut self, receiver: &str) {
        self.receivers
            .retain(|r| r.subscription.receiver != receiver);
        self.update_listening();
    }

    /// The user's switch for one receiver and event kind.
    pub fn set_switch(&mut self, receiver: &str, kind: EventKind, on: bool) -> Result<(), String> {
        let found = self
            .receivers
            .iter_mut()
            .find(|r| r.subscription.receiver == receiver)
            .ok_or_else(|| format!("no event receiver {receiver:?}"))?;
        found.subscription.switches.insert(kind, on);
        if !on {
            found.queue.retain(|e| e.kind() != kind);
        }
        self.update_listening();
        Ok(())
    }

    fn update_listening(&self) {
        for &kind in EventKind::ALL {
            let any = self.receivers.iter().any(|r| r.subscription.receives(kind));
            self.listening[kind as usize].store(any, Ordering::Relaxed);
        }
    }

    /// Whether any receiver gets `kind`: one atomic load.
    pub fn is_listening(&self, kind: EventKind) -> bool {
        self.listening[kind as usize].load(Ordering::Relaxed)
    }

    /// Queues the event built by `payload` for every receiver that gets `kind`.
    /// `payload` runs only if some receiver does. Returns whether anything was queued
    /// or dropped, so the caller schedules a flush. For an event that can be about a
    /// tab, group or download that does not exist for every plugin, use
    /// [`Bus::emit_views`].
    pub fn emit(&mut self, kind: EventKind, payload: impl FnOnce() -> Event) -> bool {
        self.emit_views(kind, || {
            let event = payload();
            move |_: &Reach| Some(event.clone())
        })
    }

    /// As [`Bus::emit`], with `payload` building what a receiver of each reach learns
    /// of the event ([`events::view`]; `None`: nothing). Each receiver gets the view
    /// of its own reach (`Subscription::reach`), redacted by its grants.
    pub fn emit_views<V: Fn(&Reach) -> Option<Event>>(
        &mut self,
        kind: EventKind,
        payload: impl FnOnce() -> V,
    ) -> bool {
        if !self.is_listening(kind) {
            return false;
        }
        if kind.requirement() == Requirement::Internal {
            debug_assert!(false, "emitted {kind:?}");
            return false;
        }
        let view = payload();
        let mut changed = false;
        for receiver in &mut self.receivers {
            let subscription = &receiver.subscription;
            if !subscription.receives(kind) {
                continue;
            }
            let Some(seen) = view(&subscription.reach()) else {
                continue;
            };
            if seen.kind() != kind {
                debug_assert!(false, "emitted {seen:?} as {kind:?}");
                continue;
            }
            let Some(event) = events::redact(&seen, &subscription.receiver, &subscription.grants)
            else {
                continue;
            };
            changed = true;
            // The newest event of a key replaces the queued one and takes its turn at
            // the end, so the order of what remains is the order things happened.
            if let Some(key) = event.coalescing_key()
                && let Some(i) = receiver
                    .queue
                    .iter()
                    .position(|q| q.coalescing_key() == Some(key))
            {
                receiver.queue.remove(i);
                receiver.queue.push_back(event);
                continue;
            }
            if receiver.queue.len() >= QUEUE_CAPACITY {
                receiver.dropped += 1;
            } else {
                receiver.queue.push_back(event);
            }
        }
        changed
    }

    /// Takes a batch for every receiver that has events, no unacknowledged batch and
    /// no batch within the last `FLUSH_INTERVAL`.
    pub fn flush(&mut self, now: Instant) -> Flush {
        let mut flush = Flush::default();
        for receiver in &mut self.receivers {
            if receiver.in_flight.is_some() || !receiver.has_pending() {
                continue;
            }
            if let Some(last) = receiver.last_flush
                && now < last + FLUSH_INTERVAL
            {
                let at = last + FLUSH_INTERVAL;
                flush.next = Some(flush.next.map_or(at, |n| n.min(at)));
                continue;
            }
            let mut events = Vec::with_capacity(BATCH_SIZE);
            if receiver.dropped > 0 {
                events.push(Event::EventsDropped {
                    count: receiver.dropped,
                });
                receiver.dropped = 0;
            }
            let take = receiver.queue.len().min(BATCH_SIZE - events.len());
            events.extend(receiver.queue.drain(..take));
            let id = receiver.next_batch;
            receiver.next_batch += 1;
            receiver.in_flight = Some(id);
            receiver.last_flush = Some(now);
            flush.batches.push(Batch {
                receiver: receiver.subscription.receiver.clone(),
                id,
                events,
            });
        }
        flush
    }

    /// Acknowledges batch `id` of `receiver`. Returns whether that receiver has more
    /// events, so the caller schedules a flush.
    pub fn ack(&mut self, receiver: &str, id: u64) -> Result<bool, String> {
        let found = self
            .receivers
            .iter_mut()
            .find(|r| r.subscription.receiver == receiver)
            .ok_or_else(|| format!("no event receiver {receiver:?}"))?;
        if found.in_flight != Some(id) {
            return Err(format!(
                "{receiver} acknowledged batch {id}, but the batch in flight is {:?}",
                found.in_flight
            ));
        }
        found.in_flight = None;
        Ok(found.has_pending())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Location, Requirement};
    use ipc::events::samples::sample_events;

    fn subscription(receiver: &str, grants: &[Capability], events: &[EventKind]) -> Subscription {
        Subscription {
            receiver: receiver.into(),
            grants: grants.iter().copied().collect(),
            events: events.iter().copied().collect(),
            switches: BTreeMap::new(),
            containers: BTreeSet::new(),
        }
    }

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    /// An in-process receiver: flushes, records and acknowledges, as a plugin host would.
    fn deliver(bus: &mut Bus, now: Instant) -> Vec<Batch> {
        let flush = bus.flush(now);
        for batch in &flush.batches {
            bus.ack(&batch.receiver, batch.id).unwrap();
        }
        flush.batches
    }

    #[test]
    fn an_event_nobody_receives_is_never_built() {
        let mut bus = Bus::new();
        for &kind in EventKind::ALL {
            assert!(!bus.is_listening(kind));
            assert!(!bus.emit(kind, || panic!("payload built for {kind:?}")));
        }
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead],
            &[EventKind::TabClosed],
        ));
        assert!(!bus.emit(EventKind::TabCreated, || panic!("payload built")));
        assert!(bus.emit(EventKind::TabClosed, || Event::TabClosed { tab: 1 }));
    }

    /// The views of an event about a private tab: the event itself for a receiver
    /// holding `tabs.private`, nothing for others.
    fn private_only(event: &Event) -> impl Fn(&Reach) -> Option<Event> + use<> {
        let event = event.clone();
        move |reach: &Reach| reach.private.then(|| event.clone())
    }

    #[test]
    fn a_receiver_holding_tabs_private_gets_a_withheld_event_with_its_grades_fields() {
        let mut bus = Bus::new();
        let start = Instant::now();
        let private = Event::NavigationCommitted {
            tab: 7,
            location: Location::of("https://bank.test/account?id=7", ""),
        };
        let grants = [
            Capability::TabsRead,
            Capability::TabsOrigins,
            Capability::TabsPrivate,
        ];
        bus.subscribe(subscription(
            "p",
            &grants,
            &[EventKind::NavigationCommitted],
        ));
        assert!(bus.emit_views(EventKind::NavigationCommitted, || private_only(&private)));
        let batches = deliver(&mut bus, start);
        assert_eq!(batches.len(), 1);
        let Event::NavigationCommitted { tab, location } = &batches[0].events[0] else {
            panic!("{batches:?}");
        };
        assert_eq!(*tab, 7);
        assert_eq!(location.origin.as_deref(), Some("https://bank.test"));
        assert_eq!(location.url, None);

        // Revoked: nothing it had queued, and no private event from then on.
        assert!(bus.emit_views(EventKind::NavigationCommitted, || private_only(&private)));
        bus.subscribe(subscription(
            "p",
            &grants[..2],
            &[EventKind::NavigationCommitted],
        ));
        assert!(!bus.emit_views(EventKind::NavigationCommitted, || private_only(&private)));
        assert!(deliver(&mut bus, at(start, 100)).is_empty());
    }

    /// The views of an event about a tab of protected container 3: the event itself
    /// for a receiver whose reach includes the container, nothing for others.
    fn in_container_3(event: &Event) -> impl Fn(&Reach) -> Option<Event> + use<> {
        let event = event.clone();
        move |reach: &Reach| reach.containers.contains(&3).then(|| event.clone())
    }

    #[test]
    fn a_container_taken_out_of_a_receivers_reach_drops_what_it_had_queued() {
        let mut bus = Bus::new();
        let start = Instant::now();
        let closed = Event::TabClosed { tab: 9 };
        let grants = [Capability::TabsRead, Capability::ContainersProtected];
        let mut allowed = subscription("p", &grants, &[EventKind::TabClosed]);
        allowed.containers = [3, 4].into();
        bus.subscribe(allowed.clone());
        assert!(bus.emit_views(EventKind::TabClosed, || in_container_3(&closed)));
        assert_eq!(
            deliver(&mut bus, start)[0].events,
            std::slice::from_ref(&closed)
        );

        // Container 3 turned off, the grant kept: the queued event goes, and no event
        // of the container is queued from then on.
        assert!(bus.emit_views(EventKind::TabClosed, || in_container_3(&closed)));
        let mut narrowed = allowed.clone();
        narrowed.containers = [4].into();
        bus.subscribe(narrowed);
        assert!(!bus.emit_views(EventKind::TabClosed, || in_container_3(&closed)));
        assert!(deliver(&mut bus, at(start, 100)).is_empty());

        // Allowed again, then the grant revoked with the container still allowed.
        bus.subscribe(allowed.clone());
        assert!(bus.emit_views(EventKind::TabClosed, || in_container_3(&closed)));
        let mut revoked = allowed.clone();
        revoked.grants.remove(&Capability::ContainersProtected);
        bus.subscribe(revoked);
        assert!(!bus.emit_views(EventKind::TabClosed, || in_container_3(&closed)));
        assert!(deliver(&mut bus, at(start, 200)).is_empty());

        // Widening keeps what is queued.
        let mut narrowed = allowed.clone();
        narrowed.containers = [3].into();
        bus.subscribe(narrowed);
        assert!(bus.emit_views(EventKind::TabClosed, || in_container_3(&closed)));
        bus.subscribe(allowed);
        assert_eq!(deliver(&mut bus, at(start, 300))[0].events, [closed]);
    }

    #[test]
    fn an_event_withheld_from_plugins_reaches_no_receiver_whatever_its_grants() {
        let mut bus = Bus::new();
        // Every grant but the one that lets a plugin know of private tabs.
        let without: Vec<Capability> = Capability::ALL
            .into_iter()
            .filter(|c| *c != Capability::TabsPrivate)
            .collect();
        bus.subscribe(subscription("a", &without, EventKind::ALL));
        let start = Instant::now();
        for event in sample_events() {
            let kind = event.kind();
            if kind.requirement() == Requirement::Internal {
                continue;
            }
            assert!(!bus.emit_views(kind, || private_only(&event)), "{event:?}");
        }
        assert!(deliver(&mut bus, start).is_empty());
    }

    #[test]
    fn delivery_needs_declaration_switch_and_grant() {
        // For every kind: each of the three conditions alone blocks delivery.
        for event in sample_events() {
            let kind = event.kind();
            let Requirement::Capability(capability) = kind.requirement() else {
                continue;
            };
            let cases = [
                // (declared, switched on, granted) -> delivered
                (true, true, true, true),
                (false, true, true, false),
                (true, false, true, false),
                (true, true, false, false),
            ];
            for (declared, on, granted, delivered) in cases {
                let mut bus = Bus::new();
                let grants: &[Capability] = if granted { &[capability] } else { &[] };
                let events: &[EventKind] = if declared { &[kind] } else { &[] };
                let mut s = subscription("a", grants, events);
                s.switches.insert(kind, on);
                bus.subscribe(s);
                assert_eq!(bus.is_listening(kind), delivered, "{kind:?}");
                bus.emit(kind, || event.clone());
                let got = deliver(&mut bus, Instant::now());
                assert_eq!(
                    !got.is_empty(),
                    delivered,
                    "{kind:?} {declared} {on} {granted}"
                );
            }
        }
    }

    #[test]
    fn high_grade_events_need_the_switch_turned_on() {
        let mut bus = Bus::new();
        bus.subscribe(subscription(
            "a",
            &[Capability::DownloadsRead],
            &[EventKind::DownloadStarted],
        ));
        assert!(!bus.is_listening(EventKind::DownloadStarted));
        bus.set_switch("a", EventKind::DownloadStarted, true)
            .unwrap();
        assert!(bus.is_listening(EventKind::DownloadStarted));
        assert!(
            bus.set_switch("nobody", EventKind::TabClosed, true)
                .is_err()
        );
    }

    #[test]
    fn receivers_get_events_redacted_to_their_own_grants() {
        let mut bus = Bus::new();
        let kinds = [EventKind::NavigationCommitted];
        bus.subscribe(subscription("low", &[Capability::TabsRead], &kinds));
        bus.subscribe(subscription(
            "high",
            &[Capability::TabsRead, Capability::TabsUrls],
            &kinds,
        ));
        let full = Event::NavigationCommitted {
            tab: 3,
            location: Location::of("https://a.test/secret", "A"),
        };
        bus.emit(EventKind::NavigationCommitted, || full.clone());
        let batches = deliver(&mut bus, Instant::now());
        let of = |name: &str| {
            batches
                .iter()
                .find(|b| b.receiver == name)
                .unwrap()
                .events
                .clone()
        };
        assert_eq!(
            of("low"),
            vec![Event::NavigationCommitted {
                tab: 3,
                location: Location::default()
            }]
        );
        assert_eq!(of("high"), vec![full]);
    }

    #[test]
    fn hotkey_events_reach_only_the_binding_owner() {
        let mut bus = Bus::new();
        let kinds = [EventKind::HotkeyPressed];
        bus.subscribe(subscription("org.example.a", &Capability::ALL, &kinds));
        bus.subscribe(subscription("org.example.b", &Capability::ALL, &kinds));
        bus.emit(EventKind::HotkeyPressed, || Event::HotkeyPressed {
            owner: ipc::text::Text::truncated("org.example.a"),
            command: ipc::text::Text::truncated("reset"),
        });
        let batches = deliver(&mut bus, Instant::now());
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].receiver, "org.example.a");
    }

    #[test]
    fn overflow_produces_exactly_one_dropped_notice_with_the_count() {
        let start = Instant::now();
        let mut bus = Bus::new();
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead],
            &[EventKind::TabClosed],
        ));
        let extra = 37;
        for tab in 0..(QUEUE_CAPACITY + extra) as u32 {
            bus.emit(EventKind::TabClosed, || Event::TabClosed { tab });
        }
        let mut delivered = Vec::new();
        let mut now = start;
        loop {
            let batches = deliver(&mut bus, now);
            if batches.is_empty() {
                break;
            }
            delivered.extend(batches.into_iter().flat_map(|b| b.events));
            now += FLUSH_INTERVAL;
        }
        assert_eq!(
            delivered[0],
            Event::EventsDropped {
                count: extra as u64
            }
        );
        let notices = delivered
            .iter()
            .filter(|e| matches!(e, Event::EventsDropped { .. }))
            .count();
        assert_eq!(notices, 1);
        // The first QUEUE_CAPACITY events arrive, in order; the rest were dropped.
        let tabs: Vec<u32> = delivered[1..]
            .iter()
            .map(|e| match e {
                Event::TabClosed { tab } => *tab,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(tabs, (0..QUEUE_CAPACITY as u32).collect::<Vec<_>>());
    }

    #[test]
    fn a_batch_with_the_dropped_notice_still_fits_one_delivery() {
        let mut bus = Bus::new();
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead],
            &[EventKind::TabClosed],
        ));
        for tab in 0..(QUEUE_CAPACITY + 3) as u32 {
            bus.emit(EventKind::TabClosed, || Event::TabClosed { tab });
        }
        let first = deliver(&mut bus, Instant::now());
        let events = &first[0].events;
        assert_eq!(events.len(), ipc::limits::MAX_EVENTS);
        assert_eq!(events[0], Event::EventsDropped { count: 3 });
        assert_eq!(events[1], Event::TabClosed { tab: 0 });
    }

    #[test]
    fn coalescing_keeps_the_last_event_per_key_in_the_order_things_happened() {
        let mut bus = Bus::new();
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead],
            &[EventKind::TabLoading, EventKind::TabLoaded],
        ));
        bus.emit(EventKind::TabLoading, || Event::TabLoading { tab: 1 });
        bus.emit(EventKind::TabLoading, || Event::TabLoading { tab: 2 });
        bus.emit(EventKind::TabLoaded, || Event::TabLoaded { tab: 2 });
        bus.emit(EventKind::TabLoading, || Event::TabLoading { tab: 1 });
        let events: Vec<Event> = deliver(&mut bus, Instant::now())
            .into_iter()
            .flat_map(|b| b.events)
            .collect();
        assert_eq!(
            events,
            vec![
                Event::TabLoading { tab: 2 },
                Event::TabLoaded { tab: 2 },
                Event::TabLoading { tab: 1 },
            ]
        );
    }

    #[test]
    fn coalescing_replaces_even_when_the_queue_is_full() {
        let mut bus = Bus::new();
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead],
            &[EventKind::TabLoading, EventKind::TabClosed],
        ));
        bus.emit(EventKind::TabLoading, || Event::TabLoading { tab: 1 });
        for tab in 1..QUEUE_CAPACITY as u32 {
            bus.emit(EventKind::TabClosed, || Event::TabClosed { tab });
        }
        bus.emit(EventKind::TabLoading, || Event::TabLoading { tab: 1 });
        let batches = deliver(&mut bus, Instant::now());
        assert!(!matches!(batches[0].events[0], Event::EventsDropped { .. }));
    }

    #[test]
    fn next_batch_waits_for_the_acknowledgement_and_the_interval() {
        let start = Instant::now();
        let mut bus = Bus::new();
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead],
            &[EventKind::TabClosed],
        ));
        for tab in 0..(BATCH_SIZE as u32 + 5) {
            bus.emit(EventKind::TabClosed, || Event::TabClosed { tab });
        }
        let first = bus.flush(start);
        assert_eq!(first.batches.len(), 1);
        assert_eq!(first.batches[0].events.len(), BATCH_SIZE);
        // Unacknowledged: nothing more, and no timer (the acknowledgement reschedules).
        let waiting = bus.flush(at(start, 100));
        assert!(waiting.batches.is_empty());
        assert_eq!(waiting.next, None);
        assert!(bus.ack("a", first.batches[0].id + 1).is_err());
        assert_eq!(bus.ack("a", first.batches[0].id), Ok(true));
        // Acknowledged at once: the rate limit holds the rest until the interval passed.
        let early = bus.flush(at(start, 5));
        assert!(early.batches.is_empty());
        assert_eq!(early.next, Some(start + FLUSH_INTERVAL));
        let second = bus.flush(start + FLUSH_INTERVAL);
        assert_eq!(second.batches[0].events.len(), 5);
        assert_eq!(bus.ack("a", second.batches[0].id), Ok(false));
    }

    #[test]
    fn a_slow_receiver_does_not_hold_back_others() {
        let mut bus = Bus::new();
        let kinds = [EventKind::TabClosed];
        bus.subscribe(subscription("slow", &[Capability::TabsRead], &kinds));
        bus.subscribe(subscription("fast", &[Capability::TabsRead], &kinds));
        let start = Instant::now();
        bus.emit(EventKind::TabClosed, || Event::TabClosed { tab: 1 });
        let first = bus.flush(start);
        assert_eq!(first.batches.len(), 2);
        bus.ack("fast", first.batches[1].id).unwrap();
        bus.emit(EventKind::TabClosed, || Event::TabClosed { tab: 2 });
        let second = bus.flush(start + FLUSH_INTERVAL);
        let receivers: Vec<&str> = second.batches.iter().map(|b| b.receiver.as_str()).collect();
        assert_eq!(receivers, ["fast"]);
    }

    #[test]
    fn revoking_a_grant_stops_delivery_and_clears_the_queue() {
        let mut bus = Bus::new();
        let kinds = [EventKind::NavigationCommitted];
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead, Capability::TabsUrls],
            &kinds,
        ));
        bus.emit(EventKind::NavigationCommitted, || {
            Event::NavigationCommitted {
                tab: 1,
                location: Location::of("https://a.test/x", ""),
            }
        });
        bus.subscribe(subscription("a", &[Capability::TabsRead], &kinds));
        assert!(deliver(&mut bus, Instant::now()).is_empty());
        bus.subscribe(subscription("a", &[], &kinds));
        assert!(!bus.is_listening(EventKind::NavigationCommitted));
        bus.unsubscribe("a");
        assert!(bus.ack("a", 1).is_err());
    }

    #[test]
    fn switching_a_kind_off_drops_its_queued_events() {
        let mut bus = Bus::new();
        bus.subscribe(subscription(
            "a",
            &[Capability::TabsRead],
            &[EventKind::TabClosed, EventKind::TabLoaded],
        ));
        bus.emit(EventKind::TabClosed, || Event::TabClosed { tab: 1 });
        bus.emit(EventKind::TabLoaded, || Event::TabLoaded { tab: 1 });
        bus.set_switch("a", EventKind::TabClosed, false).unwrap();
        let events: Vec<Event> = deliver(&mut bus, Instant::now())
            .into_iter()
            .flat_map(|b| b.events)
            .collect();
        assert_eq!(events, vec![Event::TabLoaded { tab: 1 }]);
    }
}
