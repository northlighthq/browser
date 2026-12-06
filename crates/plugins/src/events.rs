//! Events as the browser hands them out: which capability each kind needs, and what a
//! receiver may see of one.
//!
//! The kinds and payloads are the plugin protocol's (`ipc::events`, re-exported here).
//! Every event kind names the capability a receiver needs, and fields that reveal more
//! than that capability (a tab's origin, its full address) name theirs. [`redact`] is
//! the only way an event leaves the browser: it drops the event for a receiver without
//! the base capability and removes every field the receiver may not see.
//!
//! Some tabs, groups and downloads do not exist for a plugin (`scope`): private ones
//! without `tabs.private` (ADR 0062), a protected container's unless the plugin holds
//! `containers.protected` and the user allowed it that container (ADR 0065). [`public_view`] decides, for every kind, what of an event a plugin may learn
//! when it names one of them, before its other grants are looked at; [`view`] applies
//! it with what the browser recorded of each item and the plugin's reach.

use crate::capabilities::{Capability, Grade};
use crate::scope::{Reach, Scope};
pub use ipc::events::{Event, EventKind, Location, Setting, origin_of};
use ipc::{GroupId, TabId};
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

/// Which tabs, groups and downloads do not exist for one plugin.
pub trait Privacy {
    /// Whether tab `id` is hidden. A tab the browser does not know of counts as
    /// hidden, so an event about it reaches no plugin.
    fn hidden_tab(&self, id: TabId) -> bool;
    /// Whether group `id` is hidden; an unknown group counts as hidden.
    fn hidden_group(&self, id: GroupId) -> bool;
    /// Whether download `id` is hidden; an unknown download counts as hidden.
    fn hidden_download(&self, id: u32) -> bool;
}

/// Where each tab, group and download lives, as the browser recorded it when it first
/// saw it; `None` for one it did not record.
pub trait Scopes {
    fn tab(&self, id: TabId) -> Option<Scope>;
    fn group(&self, id: GroupId) -> Option<Scope>;
    fn download(&self, id: u32) -> Option<Scope>;
}

/// The items `scopes` records, hidden or not for a plugin of reach `reach`.
struct Seen<'a, S: Scopes> {
    scopes: &'a S,
    reach: &'a Reach,
}

impl<S: Scopes> Privacy for Seen<'_, S> {
    fn hidden_tab(&self, id: TabId) -> bool {
        !self.scopes.tab(id).is_some_and(|s| self.reach.sees(s))
    }
    fn hidden_group(&self, id: GroupId) -> bool {
        !self.scopes.group(id).is_some_and(|s| self.reach.sees(s))
    }
    fn hidden_download(&self, id: u32) -> bool {
        !self
            .scopes
            .download(id)
            .is_some_and(|s| self.reach.sees_files_of(s))
    }
}

/// What a plugin of reach `reach` learns of `event`, with `scopes` what the browser
/// recorded of the items it names ([`public_view`]).
pub fn view(event: &Event, scopes: &impl Scopes, about: &About, reach: &Reach) -> Option<Event> {
    public_view(event, &Seen { scopes, reach }, about)
}

/// Whether `event`, as a plugin received it, names a tab, group or download that
/// `scopes` records in a protected container: data the plugin got only through
/// `containers.protected`, counted for the audit. `split.closed` and `split.resized`
/// name no tab in their fields and are not counted.
pub fn names_protected(event: &Event, scopes: &impl Scopes) -> bool {
    struct Protected<'a, S: Scopes>(&'a S);
    impl<S: Scopes> Privacy for Protected<'_, S> {
        fn hidden_tab(&self, id: TabId) -> bool {
            matches!(self.0.tab(id), Some(Scope::Protected(_)))
        }
        fn hidden_group(&self, id: GroupId) -> bool {
            matches!(self.0.group(id), Some(Scope::Protected(_)))
        }
        fn hidden_download(&self, id: u32) -> bool {
            matches!(self.0.download(id), Some(Scope::Protected(_)))
        }
    }
    let about = About {
        split: Some(Vec::new()),
        following: None,
    };
    // Unchanged only when it names no protected item: one would withhold the event or
    // drop the field that names it.
    public_view(event, &Protected(scopes), &about).as_ref() != Some(event)
}

/// What the browser knows about an event that its fields do not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    /// The tabs a `split.closed` or `split.resized` is about: the two halves.
    pub split: Option<Vec<TabId>>,
    /// For `tab.moved` and `group.moved` with a `before`: the tabs of the list from
    /// `before` to its end, in order. A plugin for which `before` is hidden is told of
    /// the first of them it knows of, or of the end of the list: where the tab or group
    /// sits among the tabs it knows.
    pub following: Option<Vec<TabId>>,
}

/// What a plugin learns of `event` when the items `privacy` hides do not exist for it:
/// `None` when the event is about a hidden tab, group or download, or names one in a
/// way that cannot be left out; otherwise the event, with a hidden opener dropped and a
/// hidden `before` replaced by the first tab after it that is not hidden
/// (`About::following`). Events whose fields do not say what they are about
/// (`split.closed`, `split.resized`) need `About::split`, and are withheld without it.
pub fn public_view(event: &Event, privacy: &impl Privacy, about: &About) -> Option<Event> {
    let tab = |id: &TabId| privacy.hidden_tab(*id);
    let group = |id: &GroupId| privacy.hidden_group(*id);
    let download = |id: &u32| privacy.hidden_download(*id);
    // A hidden `before`: where the tab or group sits among the tabs a plugin knows.
    let before = |b: &Option<TabId>| match b {
        Some(b) if tab(b) => about
            .following
            .as_ref()
            .map(|after| after.iter().copied().find(|t| !tab(t))),
        other => Some(*other),
    };
    let mut event = event.clone();
    let keep = match &mut event {
        Event::TabCreated {
            tab: id, opener, ..
        } => {
            if opener.as_ref().is_some_and(tab) {
                *opener = None;
            }
            !tab(id)
        }
        Event::TabClosed { tab: id }
        | Event::TabActivated { tab: id }
        | Event::TabPinned { tab: id, .. }
        | Event::TabMuted { tab: id, .. }
        | Event::TabAudible { tab: id, .. }
        | Event::TabSlept { tab: id }
        | Event::TabWoke { tab: id }
        | Event::TabDiscarded { tab: id }
        | Event::TabLoading { tab: id }
        | Event::TabLoaded { tab: id }
        | Event::NavigationCommitted { tab: id, .. }
        | Event::NavigationFailed { tab: id, .. }
        | Event::NavigationZoomChanged { tab: id, .. }
        | Event::FindStarted { tab: id }
        | Event::FindEnded { tab: id } => !tab(id),
        Event::TabMoved {
            tab: id,
            before: b,
            group: g,
            ..
        } => match before(b) {
            Some(public) if !tab(id) && !g.as_ref().is_some_and(group) => {
                *b = public;
                true
            }
            _ => false,
        },
        Event::GroupCreated { group: id, .. }
        | Event::GroupRenamed { group: id, .. }
        | Event::GroupRecoloured { group: id, .. }
        | Event::GroupCollapsed { group: id, .. }
        | Event::GroupDissolved { group: id }
        | Event::GroupClosed { group: id } => !group(id),
        Event::GroupMoved {
            group: id,
            before: b,
            ..
        } => match before(b) {
            Some(public) if !group(id) => {
                *b = public;
                true
            }
            _ => false,
        },
        Event::SplitOpened { left, right } => !tab(left) && !tab(right),
        Event::DownloadStarted { download: id, .. }
        | Event::DownloadProgressed { download: id, .. }
        | Event::DownloadCompleted { download: id }
        | Event::DownloadCanceled { download: id } => !download(id),
        Event::SplitClosed {} | Event::SplitResized { .. } => about
            .split
            .as_ref()
            .is_some_and(|tabs| !tabs.iter().any(tab)),
        Event::WorkspaceCreated { .. }
        | Event::WorkspaceSwitched { .. }
        | Event::WorkspaceRenamed { .. }
        | Event::WorkspaceMoved { .. }
        | Event::WorkspaceDeleted { .. }
        | Event::WorkspaceStyled { .. }
        | Event::WindowFocused {}
        | Event::WindowBlurred {}
        | Event::WindowThemeChanged { .. }
        | Event::WindowCompactChanged { .. }
        | Event::SettingsOpened {}
        | Event::SettingsClosed {}
        | Event::SettingsChanged { .. }
        | Event::GestureSidebarEmptyMiddleClick {}
        | Event::GestureSidebarEmptyDoubleClick {}
        | Event::HotkeyPressed { .. }
        | Event::EventsDropped { .. }
        | Event::BrowserStarted {} => true,
    };
    keep.then_some(event)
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

    /// Tabs, groups and downloads by id: the ids listed are hidden, every other one is
    /// not.
    struct Private {
        tabs: Vec<TabId>,
        groups: Vec<GroupId>,
        downloads: Vec<u32>,
    }

    impl Privacy for Private {
        fn hidden_tab(&self, id: TabId) -> bool {
            self.tabs.contains(&id)
        }
        fn hidden_group(&self, id: GroupId) -> bool {
            self.groups.contains(&id)
        }
        fn hidden_download(&self, id: u32) -> bool {
            self.downloads.contains(&id)
        }
    }

    const NONE_PRIVATE: Private = Private {
        tabs: Vec::new(),
        groups: Vec::new(),
        downloads: Vec::new(),
    };

    /// Every id the samples use, tabs, groups and downloads alike.
    fn all_private() -> Private {
        Private {
            tabs: (0..16).collect(),
            groups: (0..16).collect(),
            downloads: (0..16).collect(),
        }
    }

    /// The kinds that name no tab, group or download, from the catalog
    /// (events-and-contributions, section 1.2): the only ones a hidden item cannot
    /// withhold.
    const NAME_NO_ITEM: [EventKind; 18] = [
        EventKind::WorkspaceCreated,
        EventKind::WorkspaceSwitched,
        EventKind::WorkspaceRenamed,
        EventKind::WorkspaceMoved,
        EventKind::WorkspaceDeleted,
        EventKind::WorkspaceStyled,
        EventKind::WindowFocused,
        EventKind::WindowBlurred,
        EventKind::WindowThemeChanged,
        EventKind::WindowCompactChanged,
        EventKind::SettingsOpened,
        EventKind::SettingsClosed,
        EventKind::SettingsChanged,
        EventKind::GestureSidebarEmptyMiddleClick,
        EventKind::GestureSidebarEmptyDoubleClick,
        EventKind::HotkeyPressed,
        EventKind::EventsDropped,
        EventKind::BrowserStarted,
    ];

    #[test]
    fn no_event_of_any_kind_about_a_hidden_tab_group_or_download_reaches_a_plugin() {
        let split = About {
            split: Some(vec![1, 3]),
            following: None,
        };
        for event in sample_events() {
            let kind = event.kind();
            let names_none = NAME_NO_ITEM.contains(&kind);
            // Everything hidden: only the kinds that name no item get through.
            assert_eq!(
                public_view(&event, &all_private(), &split).is_some(),
                names_none,
                "{event:?}"
            );
            // Nothing private: every event is left as it is.
            assert_eq!(
                public_view(&event, &NONE_PRIVATE, &split).as_ref(),
                Some(&event),
                "{event:?}"
            );
        }
    }

    #[test]
    fn split_events_without_their_tabs_are_withheld() {
        for event in [Event::SplitClosed {}, Event::SplitResized { percent: 40 }] {
            assert_eq!(public_view(&event, &NONE_PRIVATE, &About::default()), None);
            let one_private = About {
                split: Some(vec![1, 2]),
                following: None,
            };
            let private = Private {
                tabs: vec![2],
                groups: Vec::new(),
                downloads: Vec::new(),
            };
            assert_eq!(public_view(&event, &private, &one_private), None);
            assert_eq!(
                public_view(&event, &NONE_PRIVATE, &one_private),
                Some(event.clone())
            );
        }
        let opened = Event::SplitOpened { left: 1, right: 2 };
        let right = Private {
            tabs: vec![2],
            groups: Vec::new(),
            downloads: Vec::new(),
        };
        assert_eq!(public_view(&opened, &right, &About::default()), None);
    }

    #[test]
    fn a_private_opener_is_dropped_from_a_public_tabs_creation() {
        let created = |opener| Event::TabCreated {
            tab: 1,
            workspace: 0,
            location: Location::default(),
            opener,
        };
        let private = Private {
            tabs: vec![2],
            groups: Vec::new(),
            downloads: Vec::new(),
        };
        assert_eq!(
            public_view(&created(Some(2)), &private, &About::default()),
            Some(created(None))
        );
        assert_eq!(
            public_view(&created(Some(3)), &private, &About::default()),
            Some(created(Some(3)))
        );
    }

    #[test]
    fn a_move_before_a_private_tab_names_the_next_public_tab_or_is_withheld() {
        let private = Private {
            tabs: vec![5, 6],
            groups: Vec::new(),
            downloads: Vec::new(),
        };
        let moved = |before| Event::TabMoved {
            tab: 1,
            before,
            workspace: 0,
            group: None,
        };
        let group_moved = |before| Event::GroupMoved {
            group: 3,
            before,
            workspace: 0,
        };
        let after = |p: &[TabId]| About {
            split: None,
            following: Some(p.to_vec()),
        };
        for event in [moved as fn(Option<TabId>) -> Event, group_moved] {
            let expect = event;
            // Before a public tab: as it is, whatever the browser says about a private one.
            assert_eq!(
                public_view(&event(Some(4)), &private, &About::default()),
                Some(expect(Some(4)))
            );
            // Before a hidden tab: before the next one that is not, or at the end.
            assert_eq!(
                public_view(&event(Some(5)), &private, &after(&[5, 6, 7, 8])),
                Some(expect(Some(7)))
            );
            assert_eq!(
                public_view(&event(Some(5)), &private, &after(&[5, 6])),
                Some(expect(None))
            );
            // Without the tabs that follow, the move is withheld.
            assert_eq!(
                public_view(&event(Some(5)), &private, &About::default()),
                None
            );
        }
        // A public tab in a private group cannot exist; such a move is withheld too.
        let in_private_group = Event::TabMoved {
            tab: 1,
            before: None,
            workspace: 0,
            group: Some(9),
        };
        let group = Private {
            tabs: Vec::new(),
            groups: vec![9],
            downloads: Vec::new(),
        };
        assert_eq!(
            public_view(&in_private_group, &group, &About::default()),
            None
        );
    }

    #[test]
    fn a_hidden_download_withholds_exactly_the_kinds_that_need_downloads_read() {
        // Every kind about a download names it, so that a new one is withheld from the
        // start; no other kind is withheld by a hidden download.
        let downloads = Private {
            tabs: Vec::new(),
            groups: Vec::new(),
            downloads: (0..16).collect(),
        };
        for event in sample_events() {
            let about_download =
                event.kind().requirement() == Requirement::Capability(Capability::DownloadsRead);
            let split = About {
                split: Some(vec![1, 3]),
                following: None,
            };
            assert_eq!(
                public_view(&event, &downloads, &split).is_none(),
                about_download,
                "{event:?}"
            );
        }
    }

    /// Every tab, group and download in `0`, or none recorded with `None`.
    struct All(Option<Scope>);

    impl Scopes for All {
        fn tab(&self, _: TabId) -> Option<Scope> {
            self.0
        }
        fn group(&self, _: GroupId) -> Option<Scope> {
            self.0
        }
        fn download(&self, _: u32) -> Option<Scope> {
            self.0
        }
    }

    #[test]
    fn an_event_about_a_protected_container_reaches_only_a_plugin_allowed_that_container() {
        let split = About {
            split: Some(vec![1, 3]),
            following: Some(vec![1, 2, 3]),
        };
        let lists: [BTreeSet<u32>; 3] = [BTreeSet::new(), [3].into(), [4, 99].into()];
        for set in every_grant_set() {
            for allowed in &lists {
                let reach = Reach::of(&set, allowed);
                let holds = set.contains(&Capability::ContainersProtected) && allowed.contains(&3);
                for event in sample_events() {
                    let names_none = NAME_NO_ITEM.contains(&event.kind());
                    let seen = view(&event, &All(Some(Scope::Protected(3))), &split, &reach);
                    if holds {
                        assert_eq!(seen, Some(event.clone()), "{event:?} {set:?}");
                    } else {
                        assert_eq!(seen.is_some(), names_none, "{event:?} {set:?} {allowed:?}");
                    }
                    // Unrecorded items stay hidden whatever is allowed.
                    assert_eq!(
                        view(&event, &All(None), &split, &reach).is_some(),
                        names_none,
                        "{event:?} {set:?} {allowed:?}"
                    );
                    assert_eq!(
                        view(&event, &All(Some(Scope::Open)), &split, &reach),
                        Some(event.clone()),
                        "{event:?} {set:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn exactly_the_events_naming_a_protected_item_are_counted_as_such() {
        let unnamed = |kind: EventKind| {
            NAME_NO_ITEM.contains(&kind)
                || matches!(kind, EventKind::SplitClosed | EventKind::SplitResized)
        };
        for event in sample_events() {
            let kind = event.kind();
            assert_eq!(
                names_protected(&event, &All(Some(Scope::Protected(3)))),
                !unnamed(kind),
                "{event:?}"
            );
            for other in [All(Some(Scope::Open)), All(Some(Scope::Private)), All(None)] {
                assert!(!names_protected(&event, &other), "{event:?}");
            }
        }
    }

    #[test]
    fn private_items_reach_only_holders_of_tabs_private_and_their_downloads_nobody() {
        let split = About {
            split: Some(vec![1, 3]),
            following: Some(vec![1, 2, 3]),
        };
        for set in every_grant_set() {
            let reach = Reach::of(&set, &[3].into());
            let holds = set.contains(&Capability::TabsPrivate);
            for event in sample_events() {
                let kind = event.kind();
                let download =
                    kind.requirement() == Requirement::Capability(Capability::DownloadsRead);
                let expected = NAME_NO_ITEM.contains(&kind) || (holds && !download);
                assert_eq!(
                    view(&event, &All(Some(Scope::Private)), &split, &reach).is_some(),
                    expected,
                    "{event:?} {set:?}"
                );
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
