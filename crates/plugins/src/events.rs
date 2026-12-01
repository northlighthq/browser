//! Events: typed notifications about what already happened in the browser.
//!
//! Events are what plugins (and the browser's own subscribers) observe. They never ask
//! anything and nobody answers them, so no browser thread ever waits for a receiver.
//!
//! Every event kind names the capability a receiver needs, and fields that reveal more
//! than that capability (a tab's origin, its full address) name theirs. [`redact`] is
//! the only way an event leaves the browser: it drops the event for a receiver without
//! the base capability and removes every field the receiver may not see. The catalog
//! lists only kinds the browser emits; kinds planned for later milestones are listed
//! in `docs/plugins.md`.

use crate::{GroupId, TabId, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A named right a receiver of events holds. Event-related capabilities only; the
/// request capabilities of the plugin API come with plugin hosts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
pub enum Capability {
    /// Window focus, theme, compact mode, settings opened, closed and changed, startup,
    /// sidebar gestures.
    #[serde(rename = "browser.events")]
    BrowserEvents,
    /// Tab identifiers and state, without addresses or titles.
    #[serde(rename = "tabs.read")]
    TabsRead,
    /// Workspace and group names, icons and colours.
    #[serde(rename = "workspaces.read")]
    WorkspacesRead,
    /// The origin (scheme, host, port) of tabs and navigations.
    #[serde(rename = "tabs.origins")]
    TabsOrigins,
    /// Full addresses of tabs and navigations, which can carry session tokens.
    #[serde(rename = "tabs.urls")]
    TabsUrls,
    /// Download file names, sizes and states.
    #[serde(rename = "downloads.read")]
    DownloadsRead,
}

/// How much a capability reveals; it decides how consent is asked and whether events
/// that need it are on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grade {
    Low,
    Medium,
    High,
}

impl Capability {
    #[cfg(test)]
    pub const ALL: [Capability; 6] = [
        Capability::BrowserEvents,
        Capability::TabsRead,
        Capability::WorkspacesRead,
        Capability::TabsOrigins,
        Capability::TabsUrls,
        Capability::DownloadsRead,
    ];

    pub fn grade(self) -> Grade {
        match self {
            Capability::BrowserEvents => Grade::Low,
            Capability::TabsRead | Capability::WorkspacesRead => Grade::Medium,
            Capability::TabsOrigins | Capability::TabsUrls | Capability::DownloadsRead => {
                Grade::High
            }
        }
    }
}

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

/// Generates `EventKind` with its wire names, so the names live in one place.
macro_rules! event_kinds {
    ($($variant:ident = $name:literal => $requirement:expr,)*) => {
        /// The kind of an [`Event`], without its payload. Indexes the bus's per-kind
        /// "anyone listening?" flags.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
        pub enum EventKind {
            $(#[serde(rename = $name)] $variant,)*
        }

        impl EventKind {
            /// Every kind, in declaration order (`kind as usize` is its index).
            pub const ALL: &[EventKind] = &[$(EventKind::$variant,)*];
            pub const COUNT: usize = Self::ALL.len();

            /// The `domain.action` name used on the wire.
            #[cfg(test)]
            pub fn name(self) -> &'static str {
                match self {
                    $(EventKind::$variant => $name,)*
                }
            }

            pub fn requirement(self) -> Requirement {
                use Capability::*;
                match self {
                    $(EventKind::$variant => $requirement,)*
                }
            }
        }
    };
}

use Requirement::{Internal, Own};
const fn needs(capability: Capability) -> Requirement {
    Requirement::Capability(capability)
}

event_kinds! {
    TabCreated = "tab.created" => needs(TabsRead),
    TabClosed = "tab.closed" => needs(TabsRead),
    TabActivated = "tab.activated" => needs(TabsRead),
    TabMoved = "tab.moved" => needs(TabsRead),
    TabPinned = "tab.pinned" => needs(TabsRead),
    TabMuted = "tab.muted" => needs(TabsRead),
    TabAudible = "tab.audible" => needs(TabsRead),
    TabSlept = "tab.slept" => needs(TabsRead),
    TabWoke = "tab.woke" => needs(TabsRead),
    TabDiscarded = "tab.discarded" => needs(TabsRead),
    TabLoading = "tab.loading" => needs(TabsRead),
    TabLoaded = "tab.loaded" => needs(TabsRead),
    NavigationCommitted = "navigation.committed" => needs(TabsRead),
    NavigationFailed = "navigation.failed" => needs(TabsRead),
    NavigationZoomChanged = "navigation.zoom_changed" => needs(TabsRead),
    FindStarted = "find.started" => needs(TabsRead),
    FindEnded = "find.ended" => needs(TabsRead),
    WorkspaceCreated = "workspace.created" => needs(WorkspacesRead),
    WorkspaceSwitched = "workspace.switched" => needs(WorkspacesRead),
    WorkspaceRenamed = "workspace.renamed" => needs(WorkspacesRead),
    WorkspaceMoved = "workspace.moved" => needs(WorkspacesRead),
    WorkspaceDeleted = "workspace.deleted" => needs(WorkspacesRead),
    WorkspaceStyled = "workspace.styled" => needs(WorkspacesRead),
    GroupCreated = "group.created" => needs(WorkspacesRead),
    GroupRenamed = "group.renamed" => needs(WorkspacesRead),
    GroupRecoloured = "group.recoloured" => needs(WorkspacesRead),
    GroupCollapsed = "group.collapsed" => needs(WorkspacesRead),
    GroupDissolved = "group.dissolved" => needs(WorkspacesRead),
    GroupClosed = "group.closed" => needs(WorkspacesRead),
    GroupMoved = "group.moved" => needs(WorkspacesRead),
    SplitOpened = "split.opened" => needs(TabsRead),
    SplitClosed = "split.closed" => needs(TabsRead),
    SplitResized = "split.resized" => needs(TabsRead),
    DownloadStarted = "download.started" => needs(DownloadsRead),
    DownloadProgressed = "download.progressed" => needs(DownloadsRead),
    DownloadCompleted = "download.completed" => needs(DownloadsRead),
    DownloadCanceled = "download.canceled" => needs(DownloadsRead),
    WindowFocused = "window.focused" => needs(BrowserEvents),
    WindowBlurred = "window.blurred" => needs(BrowserEvents),
    WindowThemeChanged = "window.theme_changed" => needs(BrowserEvents),
    WindowCompactChanged = "window.compact_changed" => needs(BrowserEvents),
    SettingsOpened = "settings.opened" => needs(BrowserEvents),
    SettingsClosed = "settings.closed" => needs(BrowserEvents),
    SettingsChanged = "settings.changed" => needs(BrowserEvents),
    GestureSidebarEmptyMiddleClick = "gesture.sidebar_empty_middle_click" => needs(BrowserEvents),
    GestureSidebarEmptyDoubleClick = "gesture.sidebar_empty_double_click" => needs(BrowserEvents),
    HotkeyPressed = "contribution.hotkey_pressed" => Own,
    EventsDropped = "plugin.events_dropped" => Internal,
    BrowserStarted = "browser.started" => needs(BrowserEvents),
}

impl EventKind {
    /// Whether a receiver that declared this kind gets it before the user switched it
    /// on: events that need a capability of grade High stay off until then.
    pub fn on_by_default(self) -> bool {
        match self.requirement() {
            Requirement::Capability(c) => c.grade() < Grade::High,
            Own | Internal => true,
        }
    }
}

/// A preference that changed (`settings.changed`). Values are not included: the
/// download folder is a file system path, which no receiver may see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    Theme,
    FollowSystemTheme,
    SearchEngine,
    AdBlocking,
    DownloadDir,
    MemoryBudget,
    Shortcuts,
    Gestures,
    AddressBar,
    SidebarSide,
    /// The list of custom search engines (added, edited or removed).
    SearchEngines,
    RemoteSuggestions,
    FilterLists,
    /// Privacy signals, cookies, tracking parameters and background connections.
    Privacy,
}

/// Where a tab is or navigated to. Each field needs more than the event's base
/// capability: `origin` needs `tabs.origins` (or `tabs.urls`), `url` and `title` need
/// `tabs.urls`. [`redact`] clears what the receiver may not see.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
pub struct Location {
    pub origin: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
}

impl Location {
    /// The full location of `url` with `title` (empty: none); the origin is derived.
    pub fn of(url: &str, title: &str) -> Self {
        Self {
            origin: origin_of(url),
            url: Some(url.to_string()),
            title: (!title.is_empty()).then(|| title.to_string()),
        }
    }

    /// The location of a tab's page, or none at all for a tab in a private session:
    /// what a private tab shows is never passed on, whatever the receiver's grants.
    pub fn of_tab(url: &str, title: &str, private: bool) -> Self {
        if private {
            Self::default()
        } else {
            Self::of(url, title)
        }
    }
}

/// `scheme://host[:port]` of a hierarchical URL, without user name or password;
/// `None` for URLs without an authority (`about:blank`, `data:`), whose origin is opaque.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Credentials in the authority are never part of an origin.
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host.is_empty() && scheme != "file" {
        return None;
    }
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        host.to_ascii_lowercase()
    ))
}

/// A notification about something that happened. Serialized with its kind's name in
/// `kind`, as the plugin SDK receives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(tag = "kind")]
pub enum Event {
    #[serde(rename = "tab.created")]
    TabCreated {
        tab: TabId,
        workspace: WorkspaceId,
        location: Location,
    },
    #[serde(rename = "tab.closed")]
    TabClosed { tab: TabId },
    #[serde(rename = "tab.activated")]
    TabActivated { tab: TabId },
    /// The tab's new place: just before `before` (`None`: at the end), in `workspace`
    /// and `group`.
    #[serde(rename = "tab.moved")]
    TabMoved {
        tab: TabId,
        before: Option<TabId>,
        workspace: WorkspaceId,
        group: Option<GroupId>,
    },
    #[serde(rename = "tab.pinned")]
    TabPinned { tab: TabId, pinned: bool },
    #[serde(rename = "tab.muted")]
    TabMuted { tab: TabId, muted: bool },
    #[serde(rename = "tab.audible")]
    TabAudible { tab: TabId, audible: bool },
    /// Frozen by the tab governor: its page runs no code until it wakes.
    #[serde(rename = "tab.slept")]
    TabSlept { tab: TabId },
    #[serde(rename = "tab.woke")]
    TabWoke { tab: TabId },
    /// Unloaded by the tab governor; it reloads when shown.
    #[serde(rename = "tab.discarded")]
    TabDiscarded { tab: TabId },
    #[serde(rename = "tab.loading")]
    TabLoading { tab: TabId },
    #[serde(rename = "tab.loaded")]
    TabLoaded { tab: TabId },
    #[serde(rename = "navigation.committed")]
    NavigationCommitted { tab: TabId, location: Location },
    /// `error` is Chromium's network error code (negative).
    #[serde(rename = "navigation.failed")]
    NavigationFailed {
        tab: TabId,
        error: i32,
        location: Location,
    },
    #[serde(rename = "navigation.zoom_changed")]
    NavigationZoomChanged { tab: TabId, percent: u32 },
    /// The find bar searches this tab. The search text is never included.
    #[serde(rename = "find.started")]
    FindStarted { tab: TabId },
    #[serde(rename = "find.ended")]
    FindEnded { tab: TabId },
    #[serde(rename = "workspace.created")]
    WorkspaceCreated { workspace: WorkspaceId },
    #[serde(rename = "workspace.switched")]
    WorkspaceSwitched { workspace: WorkspaceId },
    #[serde(rename = "workspace.renamed")]
    WorkspaceRenamed {
        workspace: WorkspaceId,
        name: String,
    },
    /// Placed just before `before` (`None`: at the end).
    #[serde(rename = "workspace.moved")]
    WorkspaceMoved {
        workspace: WorkspaceId,
        before: Option<WorkspaceId>,
    },
    #[serde(rename = "workspace.deleted")]
    WorkspaceDeleted { workspace: WorkspaceId },
    /// `icon` and `color` are the names the browser uses (`home`, `blue`).
    #[serde(rename = "workspace.styled")]
    WorkspaceStyled {
        workspace: WorkspaceId,
        icon: String,
        color: String,
    },
    #[serde(rename = "group.created")]
    GroupCreated {
        group: GroupId,
        workspace: WorkspaceId,
    },
    #[serde(rename = "group.renamed")]
    GroupRenamed { group: GroupId, name: String },
    #[serde(rename = "group.recoloured")]
    GroupRecoloured { group: GroupId, color: String },
    #[serde(rename = "group.collapsed")]
    GroupCollapsed { group: GroupId, collapsed: bool },
    /// The group is gone; its tabs stay.
    #[serde(rename = "group.dissolved")]
    GroupDissolved { group: GroupId },
    /// The group's tabs were closed.
    #[serde(rename = "group.closed")]
    GroupClosed { group: GroupId },
    /// The group and its tabs now sit just before tab `before` (`None`: at the end of
    /// the list) in `workspace`.
    #[serde(rename = "group.moved")]
    GroupMoved {
        group: GroupId,
        before: Option<TabId>,
        workspace: WorkspaceId,
    },
    #[serde(rename = "split.opened")]
    SplitOpened { left: TabId, right: TabId },
    #[serde(rename = "split.closed")]
    SplitClosed {},
    /// Share of the page area the left page takes, in percent.
    #[serde(rename = "split.resized")]
    SplitResized { percent: u32 },
    /// `name` is the file name only, never a path.
    #[serde(rename = "download.started")]
    DownloadStarted { download: u32, name: String },
    /// `total` is negative when the server sent no size.
    #[serde(rename = "download.progressed")]
    DownloadProgressed {
        download: u32,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        received: i64,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        total: i64,
    },
    #[serde(rename = "download.completed")]
    DownloadCompleted { download: u32 },
    #[serde(rename = "download.canceled")]
    DownloadCanceled { download: u32 },
    #[serde(rename = "window.focused")]
    WindowFocused {},
    #[serde(rename = "window.blurred")]
    WindowBlurred {},
    #[serde(rename = "window.theme_changed")]
    WindowThemeChanged { light: bool },
    #[serde(rename = "window.compact_changed")]
    WindowCompactChanged { compact: bool },
    #[serde(rename = "settings.opened")]
    SettingsOpened {},
    #[serde(rename = "settings.closed")]
    SettingsClosed {},
    #[serde(rename = "settings.changed")]
    SettingsChanged { setting: Setting },
    /// Middle-click on empty space in the sidebar. The event says nothing about what
    /// the gesture's binding did (the clipboard is never revealed).
    #[serde(rename = "gesture.sidebar_empty_middle_click")]
    GestureSidebarEmptyMiddleClick {},
    #[serde(rename = "gesture.sidebar_empty_double_click")]
    GestureSidebarEmptyDoubleClick {},
    /// A hotkey bound to `owner`'s command was pressed; only `owner` receives it.
    #[serde(rename = "contribution.hotkey_pressed")]
    HotkeyPressed { owner: String, command: String },
    /// The receiver's queue overflowed and `count` events were lost; it should
    /// resynchronise through list requests.
    #[serde(rename = "plugin.events_dropped")]
    EventsDropped {
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        count: u64,
    },
    #[serde(rename = "browser.started")]
    BrowserStarted {},
}

impl Event {
    pub fn kind(&self) -> EventKind {
        match self {
            Event::TabCreated { .. } => EventKind::TabCreated,
            Event::TabClosed { .. } => EventKind::TabClosed,
            Event::TabActivated { .. } => EventKind::TabActivated,
            Event::TabMoved { .. } => EventKind::TabMoved,
            Event::TabPinned { .. } => EventKind::TabPinned,
            Event::TabMuted { .. } => EventKind::TabMuted,
            Event::TabAudible { .. } => EventKind::TabAudible,
            Event::TabSlept { .. } => EventKind::TabSlept,
            Event::TabWoke { .. } => EventKind::TabWoke,
            Event::TabDiscarded { .. } => EventKind::TabDiscarded,
            Event::TabLoading { .. } => EventKind::TabLoading,
            Event::TabLoaded { .. } => EventKind::TabLoaded,
            Event::NavigationCommitted { .. } => EventKind::NavigationCommitted,
            Event::NavigationFailed { .. } => EventKind::NavigationFailed,
            Event::NavigationZoomChanged { .. } => EventKind::NavigationZoomChanged,
            Event::FindStarted { .. } => EventKind::FindStarted,
            Event::FindEnded { .. } => EventKind::FindEnded,
            Event::WorkspaceCreated { .. } => EventKind::WorkspaceCreated,
            Event::WorkspaceSwitched { .. } => EventKind::WorkspaceSwitched,
            Event::WorkspaceRenamed { .. } => EventKind::WorkspaceRenamed,
            Event::WorkspaceMoved { .. } => EventKind::WorkspaceMoved,
            Event::WorkspaceDeleted { .. } => EventKind::WorkspaceDeleted,
            Event::WorkspaceStyled { .. } => EventKind::WorkspaceStyled,
            Event::GroupCreated { .. } => EventKind::GroupCreated,
            Event::GroupRenamed { .. } => EventKind::GroupRenamed,
            Event::GroupRecoloured { .. } => EventKind::GroupRecoloured,
            Event::GroupCollapsed { .. } => EventKind::GroupCollapsed,
            Event::GroupDissolved { .. } => EventKind::GroupDissolved,
            Event::GroupClosed { .. } => EventKind::GroupClosed,
            Event::GroupMoved { .. } => EventKind::GroupMoved,
            Event::SplitOpened { .. } => EventKind::SplitOpened,
            Event::SplitClosed { .. } => EventKind::SplitClosed,
            Event::SplitResized { .. } => EventKind::SplitResized,
            Event::DownloadStarted { .. } => EventKind::DownloadStarted,
            Event::DownloadProgressed { .. } => EventKind::DownloadProgressed,
            Event::DownloadCompleted { .. } => EventKind::DownloadCompleted,
            Event::DownloadCanceled { .. } => EventKind::DownloadCanceled,
            Event::WindowFocused { .. } => EventKind::WindowFocused,
            Event::WindowBlurred { .. } => EventKind::WindowBlurred,
            Event::WindowThemeChanged { .. } => EventKind::WindowThemeChanged,
            Event::WindowCompactChanged { .. } => EventKind::WindowCompactChanged,
            Event::SettingsOpened { .. } => EventKind::SettingsOpened,
            Event::SettingsClosed { .. } => EventKind::SettingsClosed,
            Event::SettingsChanged { .. } => EventKind::SettingsChanged,
            Event::GestureSidebarEmptyMiddleClick { .. } => {
                EventKind::GestureSidebarEmptyMiddleClick
            }
            Event::GestureSidebarEmptyDoubleClick { .. } => {
                EventKind::GestureSidebarEmptyDoubleClick
            }
            Event::HotkeyPressed { .. } => EventKind::HotkeyPressed,
            Event::EventsDropped { .. } => EventKind::EventsDropped,
            Event::BrowserStarted { .. } => EventKind::BrowserStarted,
        }
    }

    /// Events with the same key replace each other while queued: only the latest
    /// progress of a download, loading state of a tab or split position matters.
    pub fn coalescing_key(&self) -> Option<(EventKind, u32)> {
        match self {
            Event::DownloadProgressed { download, .. } => Some((self.kind(), *download)),
            Event::TabLoading { tab } | Event::NavigationZoomChanged { tab, .. } => {
                Some((self.kind(), *tab))
            }
            Event::SplitResized { .. } => Some((self.kind(), 0)),
            _ => None,
        }
    }

    /// The only receiver of an event about one receiver's own contribution.
    pub fn owner(&self) -> Option<&str> {
        match self {
            Event::HotkeyPressed { owner, .. } => Some(owner),
            _ => None,
        }
    }

    fn location_mut(&mut self) -> Option<&mut Location> {
        match self {
            Event::TabCreated { location, .. }
            | Event::NavigationCommitted { location, .. }
            | Event::NavigationFailed { location, .. } => Some(location),
            _ => None,
        }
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
    if let Some(location) = event.location_mut() {
        let urls = grants.contains(&Capability::TabsUrls);
        if !urls {
            location.url = None;
            location.title = None;
        }
        if !urls && !grants.contains(&Capability::TabsOrigins) {
            location.origin = None;
        }
    }
    Some(event)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// One event of every kind, with every field a receiver could be denied filled in.
    pub fn sample_events() -> Vec<Event> {
        let location = || Location::of("https://user:pw@example.org:8443/a?token=1", "Title");
        let events = vec![
            Event::TabCreated {
                tab: 1,
                workspace: 0,
                location: location(),
            },
            Event::TabClosed { tab: 1 },
            Event::TabActivated { tab: 1 },
            Event::TabMoved {
                tab: 1,
                before: None,
                workspace: 0,
                group: Some(2),
            },
            Event::TabPinned {
                tab: 1,
                pinned: true,
            },
            Event::TabMuted {
                tab: 1,
                muted: true,
            },
            Event::TabAudible {
                tab: 1,
                audible: true,
            },
            Event::TabSlept { tab: 1 },
            Event::TabWoke { tab: 1 },
            Event::TabDiscarded { tab: 1 },
            Event::TabLoading { tab: 1 },
            Event::TabLoaded { tab: 1 },
            Event::NavigationCommitted {
                tab: 1,
                location: location(),
            },
            Event::NavigationFailed {
                tab: 1,
                error: -105,
                location: location(),
            },
            Event::NavigationZoomChanged {
                tab: 1,
                percent: 110,
            },
            Event::FindStarted { tab: 1 },
            Event::FindEnded { tab: 1 },
            Event::WorkspaceCreated { workspace: 1 },
            Event::WorkspaceSwitched { workspace: 1 },
            Event::WorkspaceRenamed {
                workspace: 1,
                name: "Work".into(),
            },
            Event::WorkspaceMoved {
                workspace: 1,
                before: None,
            },
            Event::WorkspaceDeleted { workspace: 1 },
            Event::WorkspaceStyled {
                workspace: 1,
                icon: "home".into(),
                color: "blue".into(),
            },
            Event::GroupCreated {
                group: 2,
                workspace: 0,
            },
            Event::GroupRenamed {
                group: 2,
                name: "News".into(),
            },
            Event::GroupRecoloured {
                group: 2,
                color: "red".into(),
            },
            Event::GroupCollapsed {
                group: 2,
                collapsed: true,
            },
            Event::GroupDissolved { group: 2 },
            Event::GroupClosed { group: 2 },
            Event::GroupMoved {
                group: 2,
                before: None,
                workspace: 1,
            },
            Event::SplitOpened { left: 1, right: 3 },
            Event::SplitClosed {},
            Event::SplitResized { percent: 40 },
            Event::DownloadStarted {
                download: 1,
                name: "report.txt".into(),
            },
            Event::DownloadProgressed {
                download: 1,
                received: 10,
                total: 100,
            },
            Event::DownloadCompleted { download: 1 },
            Event::DownloadCanceled { download: 1 },
            Event::WindowFocused {},
            Event::WindowBlurred {},
            Event::WindowThemeChanged { light: true },
            Event::WindowCompactChanged { compact: true },
            Event::SettingsOpened {},
            Event::SettingsClosed {},
            Event::SettingsChanged {
                setting: Setting::Theme,
            },
            Event::GestureSidebarEmptyMiddleClick {},
            Event::GestureSidebarEmptyDoubleClick {},
            Event::HotkeyPressed {
                owner: "org.example.a".into(),
                command: "reset".into(),
            },
            Event::EventsDropped { count: 3 },
            Event::BrowserStarted {},
        ];
        // Exactly one sample per kind, in catalog order.
        assert_eq!(
            events.iter().map(Event::kind).collect::<Vec<_>>(),
            EventKind::ALL
        );
        events
    }

    fn grants(list: &[Capability]) -> BTreeSet<Capability> {
        list.iter().copied().collect()
    }

    /// Every subset of the capabilities, so rules are checked for every grant set.
    fn every_grant_set() -> Vec<BTreeSet<Capability>> {
        (0..1u32 << Capability::ALL.len())
            .map(|mask| {
                Capability::ALL
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(_, c)| *c)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn every_kind_has_one_sample_and_a_matching_wire_name() {
        for event in sample_events() {
            let json = serde_json::to_value(&event).unwrap();
            assert_eq!(json["kind"], event.kind().name(), "{event:?}");
            let back: Event = serde_json::from_value(json).unwrap();
            assert_eq!(back, event);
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
                let Some(location) = out.location_mut() else {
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
                    origin: Some("https://example.org".into()),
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
            owner: "org.example.a".into(),
            command: "reset".into(),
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
    fn origins_drop_credentials_paths_and_case() {
        assert_eq!(
            origin_of("HTTPS://User:Pw@Example.ORG:8443/a?b#c").as_deref(),
            Some("https://example.org:8443")
        );
        assert_eq!(
            origin_of("http://a.test?x=1").as_deref(),
            Some("http://a.test")
        );
        assert_eq!(
            origin_of("file:///home/u/a.html").as_deref(),
            Some("file://")
        );
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(origin_of("data:text/html,<p>x"), None);
        assert_eq!(origin_of("https://"), None);
        assert_eq!(origin_of("://host"), None);
        assert_eq!(origin_of("ja vascript://x"), None);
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
