//! Events as the browser hands them out: which capability each kind needs, and what a
//! receiver may see of one.
//!
//! The kinds and payloads are the plugin protocol's (`ipc::events`, re-exported here).
//! Every event kind names the capability a receiver needs, and fields that reveal more
//! than that capability (a tab's origin, its full address) name theirs. [`redact`] is
//! the only way an event leaves the browser: it drops the event for a receiver without
//! the base capability and removes every field the receiver may not see.

use crate::capabilities::{Capability, Grade};
pub use ipc::events::{Event, EventKind, Location, Setting, origin_of};
use std::collections::BTreeSet;

/// What a receiver needs to get an event of some kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    /// A granted capability.
    Capability(Capability),
    /// Nothing: the event is about the receiver's own contribution (its hotkey), and
    /// only the owner gets it.
    Own,
    /// Produced by the bus for one receiver (`plugin.events_dropped`); never emitted.
    Internal,
}

use Requirement::{Internal, Own};
const fn needs(capability: Capability) -> Requirement {
    Requirement::Capability(capability)
}

/// The browser's rules for each event kind.
pub trait KindRules {
    /// What a receiver needs to get events of this kind.
    fn requirement(self) -> Requirement;
    /// Whether a receiver that declared this kind gets it before the user switched it
    /// on: events that need a capability of grade High stay off until then.
    fn on_by_default(self) -> bool;
}

impl KindRules for EventKind {
    fn requirement(self) -> Requirement {
        use Capability::*;
        match self {
            EventKind::TabCreated => needs(TabsRead),
            EventKind::TabClosed => needs(TabsRead),
            EventKind::TabActivated => needs(TabsRead),
            EventKind::TabMoved => needs(TabsRead),
            EventKind::TabPinned => needs(TabsRead),
            EventKind::TabMuted => needs(TabsRead),
            EventKind::TabAudible => needs(TabsRead),
            EventKind::TabSlept => needs(TabsRead),
            EventKind::TabWoke => needs(TabsRead),
            EventKind::TabDiscarded => needs(TabsRead),
            EventKind::TabLoading => needs(TabsRead),
            EventKind::TabLoaded => needs(TabsRead),
            EventKind::NavigationCommitted => needs(TabsRead),
            EventKind::NavigationFailed => needs(TabsRead),
            EventKind::NavigationZoomChanged => needs(TabsRead),
            EventKind::FindStarted => needs(TabsRead),
            EventKind::FindEnded => needs(TabsRead),
            EventKind::WorkspaceCreated => needs(WorkspacesRead),
            EventKind::WorkspaceSwitched => needs(WorkspacesRead),
            EventKind::WorkspaceRenamed => needs(WorkspacesRead),
            EventKind::WorkspaceMoved => needs(WorkspacesRead),
            EventKind::WorkspaceDeleted => needs(WorkspacesRead),
            EventKind::WorkspaceStyled => needs(WorkspacesRead),
            EventKind::GroupCreated => needs(WorkspacesRead),
            EventKind::GroupRenamed => needs(WorkspacesRead),
            EventKind::GroupRecoloured => needs(WorkspacesRead),
            EventKind::GroupCollapsed => needs(WorkspacesRead),
            EventKind::GroupDissolved => needs(WorkspacesRead),
            EventKind::GroupClosed => needs(WorkspacesRead),
            EventKind::GroupMoved => needs(WorkspacesRead),
            EventKind::SplitOpened => needs(TabsRead),
            EventKind::SplitClosed => needs(TabsRead),
            EventKind::SplitResized => needs(TabsRead),
            EventKind::DownloadStarted => needs(DownloadsRead),
            EventKind::DownloadProgressed => needs(DownloadsRead),
            EventKind::DownloadCompleted => needs(DownloadsRead),
            EventKind::DownloadCanceled => needs(DownloadsRead),
            EventKind::WindowFocused => needs(BrowserEvents),
            EventKind::WindowBlurred => needs(BrowserEvents),
            EventKind::WindowThemeChanged => needs(BrowserEvents),
            EventKind::WindowCompactChanged => needs(BrowserEvents),
            EventKind::SettingsOpened => needs(BrowserEvents),
            EventKind::SettingsClosed => needs(BrowserEvents),
            EventKind::SettingsChanged => needs(BrowserEvents),
            EventKind::GestureSidebarEmptyMiddleClick => needs(BrowserEvents),
            EventKind::GestureSidebarEmptyDoubleClick => needs(BrowserEvents),
            EventKind::HotkeyPressed => Own,
            EventKind::EventsDropped => Internal,
            EventKind::BrowserStarted => needs(BrowserEvents),
        }
    }

    fn on_by_default(self) -> bool {
        match self.requirement() {
            Requirement::Capability(c) => c.grade() < Grade::High,
            Own | Internal => true,
        }
    }
}

/// The bus's rules for one event.
pub trait EventRules {
    /// Events with the same key replace each other while queued: only the latest
    /// progress of a download, loading state of a tab or split position matters.
    fn coalescing_key(&self) -> Option<(EventKind, u32)>;
    /// The only receiver of an event about one receiver's own contribution.
    fn owner(&self) -> Option<&str>;
}

impl EventRules for Event {
    fn coalescing_key(&self) -> Option<(EventKind, u32)> {
        match self {
            Event::DownloadProgressed { download, .. } => Some((self.kind(), *download)),
            Event::TabLoading { tab } | Event::NavigationZoomChanged { tab, .. } => {
                Some((self.kind(), *tab))
            }
            Event::SplitResized { .. } => Some((self.kind(), 0)),
            _ => None,
        }
    }

    fn owner(&self) -> Option<&str> {
        match self {
            Event::HotkeyPressed { owner, .. } => Some(owner.as_str()),
            _ => None,
        }
    }
}

fn location_mut(event: &mut Event) -> Option<&mut Location> {
    match event {
        Event::TabCreated { location, .. }
        | Event::NavigationCommitted { location, .. }
        | Event::NavigationFailed { location, .. } => Some(location),
        _ => None,
    }
}

/// The event as `receiver`, holding `grants`, may see it: `None` when it lacks the
/// event's base capability or the event belongs to another receiver, otherwise the
/// event without the fields of a higher grade than it holds.
pub fn redact(event: &Event, receiver: &str, grants: &BTreeSet<Capability>) -> Option<Event> {
    match event.kind().requirement() {
        Requirement::Capability(c) if !grants.contains(&c) => return None,
        Requirement::Capability(_) => {}
        Own if event.owner() != Some(receiver) => return None,
        Own => {}
        // Built by the bus for one receiver; never passed through `redact`.
        Internal => return None,
    }
    let mut event = event.clone();
    if let Some(location) = location_mut(&mut event) {
        redact_location(location, grants);
    }
    Some(event)
}

/// The capabilities whose data a redacted `event` carries, for the audit counts: its
/// base capability, and the grade of location it still holds (full address or origin).
pub fn carried(event: &Event) -> Vec<Capability> {
    let mut out = Vec::new();
    if let Requirement::Capability(c) = event.kind().requirement() {
        out.push(c);
    }
    let mut event = event.clone();
    if let Some(location) = location_mut(&mut event) {
        if location.url.is_some() || location.title.is_some() {
            out.push(Capability::TabsUrls);
        } else if location.origin.is_some() {
            out.push(Capability::TabsOrigins);
        }
    }
    out
}

/// Leaves in a tab's location only what `grants` show: the address and title with
/// `tabs.urls`, the origin with `tabs.origins` or `tabs.urls`. Events and the
/// `tabs_*` answers use the same rule.
pub fn redact_location(location: &mut Location, grants: &BTreeSet<Capability>) {
    let urls = grants.contains(&Capability::TabsUrls);
    if !urls {
        location.url = None;
        location.title = None;
    }
    if !urls && !grants.contains(&Capability::TabsOrigins) {
        location.origin = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::events::samples::sample_events;

    #[test]
    fn an_event_carries_the_grade_of_location_left_after_redaction() {
        for event in sample_events() {
            let all: BTreeSet<Capability> = Capability::ALL.into_iter().collect();
            let Some(full) = redact(&event, "r", &all) else {
                continue;
            };
            let base = match event.kind().requirement() {
                Requirement::Capability(c) => c,
                _ => continue,
            };
            let only_base = redact(&event, "r", &[base].into()).unwrap();
            assert_eq!(carried(&only_base), [base], "{:?}", event.kind());
            if location_mut(&mut event.clone()).is_some_and(|l| l.url.is_some()) {
                assert_eq!(carried(&full), [base, Capability::TabsUrls]);
                let origins = redact(&event, "r", &[base, Capability::TabsOrigins].into()).unwrap();
                assert_eq!(carried(&origins), [base, Capability::TabsOrigins]);
            }
        }
    }

    fn grants(list: &[Capability]) -> BTreeSet<Capability> {
        list.iter().copied().collect()
    }

    /// The capabilities an event kind or one of its fields needs.
    const EVENT_CAPABILITIES: [Capability; 7] = [
        Capability::BrowserEvents,
        Capability::TabsRead,
        Capability::WorkspacesRead,
        Capability::TabsOrigins,
        Capability::TabsUrls,
        Capability::DownloadsRead,
        Capability::ShieldRead,
    ];

    /// Every subset of the event capabilities, each alone and together with every other
    /// capability of the catalog, so rules are checked for every grant set that can
    /// matter (every subset of the whole catalog would be 2^20 sets per event).
    fn every_grant_set() -> Vec<BTreeSet<Capability>> {
        let others: Vec<Capability> = Capability::ALL
            .into_iter()
            .filter(|c| !EVENT_CAPABILITIES.contains(c))
            .collect();
        let mut sets = Vec::new();
        for mask in 0..1u32 << EVENT_CAPABILITIES.len() {
            let set: BTreeSet<Capability> = EVENT_CAPABILITIES
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, c)| *c)
                .collect();
            let mut with_others = set.clone();
            with_others.extend(others.iter().copied());
            sets.push(set);
            sets.push(with_others);
        }
        sets
    }

    #[test]
    fn every_event_requirement_is_one_of_the_event_capabilities() {
        for &kind in EventKind::ALL {
            if let Requirement::Capability(c) = kind.requirement() {
                assert!(EVENT_CAPABILITIES.contains(&c), "{kind:?} needs {c:?}");
            }
        }
    }

    #[test]
    fn private_tabs_have_no_location_even_for_receivers_granted_every_capability() {
        let url = "https://bank.test/account?id=7";
        assert_eq!(Location::of_tab(url, "Account", true), Location::default());
        assert_eq!(
            Location::of_tab(url, "Account", false),
            Location::of(url, "Account")
        );
        let event = Event::NavigationCommitted {
            tab: 1,
            location: Location::of_tab(url, "", true),
        };
        let all: BTreeSet<Capability> = Capability::ALL.into_iter().collect();
        let Some(Event::NavigationCommitted { location, .. }) =
            redact(&event, "org.example.a", &all)
        else {
            panic!("not delivered with every grant");
        };
        assert_eq!(location, Location::default());
    }

    #[test]
    fn nothing_is_delivered_without_the_base_capability() {
        for event in sample_events() {
            let Requirement::Capability(base) = event.kind().requirement() else {
                continue;
            };
            for set in every_grant_set() {
                let out = redact(&event, "org.example.a", &set);
                assert_eq!(out.is_some(), set.contains(&base), "{event:?} {set:?}");
            }
        }
    }

    #[test]
    fn no_field_of_a_higher_grade_survives_without_its_capability() {
        for event in sample_events() {
            for set in every_grant_set() {
                let Some(mut out) = redact(&event, "org.example.a", &set) else {
                    continue;
                };
                let Some(location) = location_mut(&mut out) else {
                    // Events without a location are delivered unchanged.
                    assert_eq!(out, event);
                    continue;
                };
                let urls = set.contains(&Capability::TabsUrls);
                let origins = urls || set.contains(&Capability::TabsOrigins);
                assert_eq!(location.url.is_some(), urls, "{event:?} {set:?}");
                assert_eq!(location.title.is_some(), urls, "{event:?} {set:?}");
                assert_eq!(location.origin.is_some(), origins, "{event:?} {set:?}");
            }
        }
    }

    #[test]
    fn redaction_by_grade_matches_the_navigation_example() {
        let event = Event::NavigationCommitted {
            tab: 7,
            location: Location::of("https://example.org/path?q=secret", "Example"),
        };
        let read = redact(&event, "p", &grants(&[Capability::TabsRead])).unwrap();
        assert_eq!(
            read,
            Event::NavigationCommitted {
                tab: 7,
                location: Location::default()
            }
        );
        let origins = redact(
            &event,
            "p",
            &grants(&[Capability::TabsRead, Capability::TabsOrigins]),
        )
        .unwrap();
        assert_eq!(
            origins,
            Event::NavigationCommitted {
                tab: 7,
                location: Location {
                    origin: Some(ipc::text::Text::truncated("https://example.org")),
                    url: None,
                    title: None
                }
            }
        );
        let urls = redact(
            &event,
            "p",
            &grants(&[Capability::TabsRead, Capability::TabsUrls]),
        )
        .unwrap();
        assert_eq!(urls, event);
    }

    #[test]
    fn own_events_reach_only_their_owner_and_internal_ones_nobody() {
        let all = grants(&Capability::ALL);
        let hotkey = Event::HotkeyPressed {
            owner: ipc::text::Text::truncated("org.example.a"),
            command: ipc::text::Text::truncated("reset"),
        };
        assert_eq!(
            redact(&hotkey, "org.example.a", &BTreeSet::new()),
            Some(hotkey.clone())
        );
        assert_eq!(redact(&hotkey, "org.example.b", &all), None);
        assert_eq!(redact(&Event::EventsDropped { count: 1 }, "p", &all), None);
    }

    #[test]
    fn high_grade_events_are_off_until_switched_on() {
        for &kind in EventKind::ALL {
            let expected = match kind.requirement() {
                Requirement::Capability(c) => c.grade() < Grade::High,
                Own | Internal => true,
            };
            assert_eq!(kind.on_by_default(), expected, "{kind:?}");
        }
        assert!(!EventKind::DownloadStarted.on_by_default());
        assert!(EventKind::TabCreated.on_by_default());
    }

    #[test]
    fn coalescing_keys_separate_downloads_and_tabs() {
        let a = Event::DownloadProgressed {
            download: 1,
            received: 1,
            total: 2,
        };
        let b = Event::DownloadProgressed {
            download: 2,
            received: 1,
            total: 2,
        };
        assert_ne!(a.coalescing_key(), b.coalescing_key());
        assert_ne!(
            Event::TabLoading { tab: 1 }.coalescing_key(),
            Event::NavigationZoomChanged {
                tab: 1,
                percent: 90
            }
            .coalescing_key()
        );
        assert_eq!(Event::TabClosed { tab: 1 }.coalescing_key(), None);
    }
}
