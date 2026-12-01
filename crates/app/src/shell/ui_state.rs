//! The state pushed to the UI page: one JSON message describing everything the page shows,
//! built from the shell state and sent on the page's subscription after every change.
//!
//! These types are the wire format; `cargo test` generates their TypeScript for the UI
//! page (`ui/src/bindings/`).

use super::*;

/// State pushed to the UI page as JSON.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiState<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"state\""))]
    kind: &'static str,
    tabs: Vec<UiTab<'a>>,
    active: Option<TabId>,
    url: &'a str,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    downloads: &'a [DownloadEntry],
    find: Option<UiFind>,
    /// Zoom of the active tab in percent.
    zoom: u32,
    /// Target of the link under the pointer (empty: none).
    status: &'a str,
    compact: bool,
    /// The oldest question waiting in the active tab.
    prompt: Option<UiPrompt<'a>>,
    light: bool,
    suggestions: &'a [UiSuggestion],
    workspaces: &'a [Workspace],
    groups: &'a [Group],
    settings: UiSettings<'a>,
    settings_open: bool,
    /// The dock shows the active tab's DevTools (see `dock`).
    dock_open: bool,
    active_workspace: WorkspaceId,
    split: Option<TabId>,
    containers: &'a [Container],
    /// A message for the user, such as why a container cannot be opened; shown until
    /// the UI dismisses it.
    notice: Option<&'a str>,
    /// Every action a hotkey can run, with its chords.
    shortcuts: Vec<UiShortcut>,
    gestures: Vec<UiGesture>,
    /// The action waiting for a new shortcut (`Command::RecordShortcut`).
    recording: Option<actions::Action>,
    shortcut_notice: Option<UiShortcutNotice>,
    /// Blocking in the active tab.
    shield: UiShield,
    /// The context menu on screen.
    menu: Option<UiMenu<'a>>,
    /// The site card on screen (its contents come in `UiSiteCard`).
    card: Option<UiCardRef>,
    /// The "Passwords & keys" settings.
    passwords: passwords::UiPasswords,
    /// The window has no frame of its own: the top bar draws minimize, maximize and
    /// close (see `FRAMELESS`).
    window_buttons: bool,
}

/// Blocking in the active tab, as the address bar shows it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiShield {
    /// Requests blocked since the page started loading.
    blocked: u32,
    /// The page is a web page, so blocking can be allowed on its site.
    applies: bool,
    /// Blocking is allowed on the page's site for this session.
    allowed: bool,
}

/// The settings as the UI shows them.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiSettings<'a> {
    search: EngineId,
    custom_engines: &'a [CustomEngine],
    remote_suggestions: bool,
    follow_system: bool,
    ad_blocking: bool,
    privacy: crate::privacy::Choices,
    /// The filter lists and their state.
    filters: &'a shield::FilterStatus,
    /// The folder downloads go to, and whether it was chosen in the settings.
    download_dir: &'a str,
    custom_download_dir: bool,
    /// The memory budget in MiB; `None` where the platform has no memory budget.
    #[cfg_attr(test, ts(type = "number | null"))]
    memory_budget_mb: Option<u64>,
    address_bar: AddressBar,
    sidebar_side: SidebarSide,
    dock_side: DockSide,
}

/// Matches of the current search in the active tab.
#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiFind {
    /// 1-based index of the highlighted match, 0 when there is none.
    pub(super) current: i32,
    pub(super) count: i32,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiTab<'a> {
    id: TabId,
    title: &'a str,
    url: &'a str,
    loading: bool,
    /// Frozen or discarded.
    sleeping: bool,
    pinned: bool,
    favicon: Option<&'a str>,
    audible: bool,
    muted: bool,
    /// A question from this tab is waiting for the user.
    waiting: bool,
    /// Its DevTools are open (shown in the dock while the tab is active).
    devtools: bool,
    workspace: WorkspaceId,
    group: Option<GroupId>,
    session: Session,
}

pub(super) fn push_state() {
    let message = with_shell(|s| {
        let subscriber = s.subscriber.clone()?;
        let active = s.tabs.active();
        let current = active.and_then(|id| s.entries.get(&id));
        let state = UiState {
            kind: "state",
            tabs: s
                .tabs
                .ids()
                .iter()
                .filter_map(|id| {
                    s.entries.get(id).map(|e| UiTab {
                        id: *id,
                        title: &e.title,
                        url: &e.url,
                        loading: e.loading,
                        sleeping: e.frozen || e.discarded(),
                        pinned: e.pinned,
                        favicon: e.favicon.as_deref(),
                        audible: e.audible,
                        muted: e.muted,
                        waiting: s.prompts.iter().any(|p| p.tab == *id),
                        devtools: e.devtools.is_some(),
                        workspace: e.workspace,
                        group: e.group,
                        session: e.session,
                    })
                })
                .collect(),
            active,
            url: current.map_or("", |e| e.url.as_str()),
            loading: current.is_some_and(|e| e.loading),
            can_go_back: current.is_some_and(|e| e.can_go_back),
            can_go_forward: current.is_some_and(|e| e.can_go_forward),
            downloads: &s.downloads,
            find: s.find,
            // Bounded by the largest zoom step (500 %).
            zoom: current.map_or(100, |e| zoom::percent(e.zoom).round() as u32),
            status: &s.status,
            compact: s.compact,
            light: LIGHT_THEME.load(Ordering::Relaxed),
            suggestions: &s.suggestions,
            workspaces: s.spaces.workspaces(),
            groups: s.spaces.groups(),
            settings: UiSettings {
                search: s.search,
                custom_engines: &s.custom_engines,
                remote_suggestions: s.remote_suggestions,
                follow_system: s.follow_system,
                ad_blocking: s.ad_blocking,
                privacy: s.privacy,
                filters: &s.filters,
                download_dir: s
                    .download_dir
                    .as_deref()
                    .and_then(|d| d.to_str())
                    .unwrap_or(""),
                custom_download_dir: s.custom_download_dir.is_some(),
                memory_budget_mb: cfg!(target_os = "linux")
                    .then_some(s.policy.budget_bytes / (1024 * 1024)),
                address_bar: s.address_bar,
                sidebar_side: s.sidebar_side,
                dock_side: s.dock.side,
            },
            settings_open: s.settings_open,
            dock_open: s.dock.open,
            active_workspace: s.active_workspace,
            split: s.split,
            window_buttons: FRAMELESS,
            containers: s.containers.list(),
            notice: s.notice.as_deref(),
            shortcuts: actions::Action::ALL
                .into_iter()
                .filter(|a| a.bindable_to_keys())
                .map(|action| UiShortcut {
                    action,
                    chords: s
                        .keymap
                        .chords(action)
                        .iter()
                        .map(Chord::to_string)
                        .collect(),
                    customized: s.keymap.is_customized(action),
                })
                .collect(),
            gestures: Gesture::ALL
                .into_iter()
                .map(|gesture| UiGesture {
                    gesture,
                    action: s.gestures.action(gesture),
                    customized: s.gestures.is_customized(gesture),
                })
                .collect(),
            recording: s.recording,
            shortcut_notice: s.shortcut_notice.clone(),
            shield: {
                let site = current.and_then(|e| shield::site(&e.url));
                UiShield {
                    blocked: current
                        .and_then(|e| e.browser.as_ref())
                        .map_or(0, |b| shield::blocked(b.identifier())),
                    applies: site.is_some(),
                    allowed: site.is_some_and(|s| shield::is_site_allowed(&s)),
                }
            },
            menu: s.menu.as_ref().filter(|m| m.open).map(|m| UiMenu {
                token: m.token,
                items: &m.built.items,
                x: m.x,
                y: m.y,
                native: m.native,
                keep_focus: m.keep_focus,
                target: match &m.target {
                    MenuSubject::Ui { target, .. } => Some(target),
                    _ => None,
                },
                context: m.context,
            }),
            passwords: passwords::ui_state(s),
            card: s.card.as_ref().filter(|c| c.open).map(|c| UiCardRef {
                token: c.token,
                card: c.kind,
            }),
            prompt: s
                .prompts
                .iter()
                .find(|p| Some(p.tab) == active)
                .map(|p| UiPrompt {
                    id: p.id,
                    kind: p.kind,
                    origin: &p.origin,
                    message: &p.message,
                    default_text: &p.default_text,
                }),
        };
        match serde_json::to_string(&state) {
            Ok(json) => Some((subscriber, json)),
            Err(e) => {
                eprintln!("error: cannot serialize UI state: {e}");
                None
            }
        }
    });
    if let Some((subscriber, json)) = message {
        send(&subscriber, &json);
    }
}
