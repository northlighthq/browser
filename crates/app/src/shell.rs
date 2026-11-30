//! The browser window: our own HTML UI on top, one page view per tab below.
//!
//! The window is built with CEF Views. The UI is a CEF browser view that loads an
//! embedded HTML page and talks to this module through CEF's message router. Every
//! view uses CEF's Alloy style: CEF allows only one Chrome-style browser view per
//! window, and Alloy carries none of Chrome's UI. Permission requests are denied
//! until the browser has its own prompts.
//!
//! All state lives on the CEF UI thread. CEF calls that can re-enter our handlers
//! are never made while the state is borrowed: handlers either update plain data or
//! post a [`Command`] to run as a separate UI-thread task.

use crate::actions;
use crate::bus::{self, Bus, Subscription};
use crate::certificate;
use crate::commands::{self, Command};
use crate::cookies::{self, CookieFields, CookieList};
use crate::corners::{self, Corner};
use crate::devtools;
use crate::dock::{self, DockSide};
use crate::downloads;
use crate::error_page;
use crate::events::{Capability, Event, EventKind, Location, Setting};
use crate::governor::{self, Action, Policy, TabFacts};
use crate::history::{self, Visit};
use crate::icon;
use crate::keymap::{self, BindError, Chord, Gesture, Gestures, Keymap, Target};
#[cfg(target_os = "linux")]
use crate::memstat::{self, Monitor};
use crate::menu_actions::MenuAction;
use crate::menus::{
    self, Built, ContainerChoice, Context, Facts, MenuData, MenuItem, MenuTarget, Param,
    WorkspaceChoice,
};
use crate::omnibox::{self, SearchEngine};
use crate::prompts;
#[cfg(target_os = "linux")]
use crate::scope;
use crate::search::{self, CustomEngine, CustomRef, EngineId, Template};
use crate::session::{self, Container, ContainerId, Containers, Open, PrivateId, Session};
use crate::settings::{self, AddressBar, Settings, SidebarSide};
use crate::shield::{self, inject, lists::FilterList};
use crate::sitecard::{
    self, CardKind, CardSession, CertFacts, LockCard, Pending, PermissionAnswer, ShieldCard,
    SiteAddress, SslFacts, StorageUse,
};
use crate::spaces::{self, Group, GroupId, Spaces, Workspace, WorkspaceId};
use crate::suggest;
use crate::surface;
use crate::tabs::{self, TabId, TabList};
use crate::workers::Workers;
use crate::zoom;
use cef::wrapper::message_router::{
    BrowserSideCallback, BrowserSideHandler, BrowserSideRouter, MessageRouterBrowserSide,
    MessageRouterBrowserSideHandlerCallbacks, MessageRouterConfig, MessageRouterRendererSide,
    MessageRouterRendererSideHandlerCallbacks, RendererSideRouter,
};
use cef::*;
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod passwords;
mod state;
use state::*;
mod event_bus;
use event_bus::*;
mod window;
use window::*;
mod layout;
use layout::*;
mod split_view;
use split_view::*;
mod top_bar;
use top_bar::*;
mod corner_masks;
use corner_masks::*;
mod overlay;
use overlay::*;
mod site_cards;
use site_cards::*;
mod menu;
use menu::*;
mod inspector;
use inspector::*;

/// Recent sites shown on the new tab page: two rows at common window widths.
const NEW_TAB_SITES: usize = 8;
/// Largest favicon edge requested from a page, in pixels (16 DIP at 2x scale).
const FAVICON_SIZE: u32 = 32;
/// Most address-bar suggestions from open tabs and history shown at once.
const MAX_SUGGESTIONS: usize = 6;
/// Most address-bar suggestions shown at once, including the search engine's.
const MAX_ALL_SUGGESTIONS: usize = 8;
const NEW_TAB_URL: &str = "about:blank";
const UI_HTML: &str = include_str!("../ui/dist/index.html");

/// Key in the browser's `extra_info` that marks the UI browser for the renderer process.
const UI_BROWSER_KEY: &str = "browser_ui";

/// Delay before blocked-request counts are shown, so a page that triggers hundreds of
/// blocks refreshes the UI a few times, not once per request.
const BLOCKED_REFRESH_MS: i64 = 500;

/// How often the governor re-evaluates background tabs.
const GOVERNOR_INTERVAL_MS: i64 = 2000;
/// How often the memory thread measures the browser's processes.
#[cfg(target_os = "linux")]
const MEMORY_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
/// Time for a compression request to show up in the measurement before judging it.
const COMPRESS_COOLDOWN: Duration = Duration::from_secs(6);
/// After a compression frees too little, discarding is used for this long instead.
const COMPRESS_BACKOFF: Duration = Duration::from_secs(60);

static BROWSER_ROUTER: OnceLock<Arc<BrowserSideRouter>> = OnceLock::new();
static RENDERER_ROUTER: OnceLock<Arc<RendererSideRouter>> = OnceLock::new();
/// Renderer-process record of which browsers are the UI (set from `extra_info`).
static UI_BROWSERS: Mutex<Option<HashSet<i32>>> = Mutex::new(None);

/// A remote suggestion request (see `suggest`): debounced, then running.
struct PendingSuggest {
    /// The `suggest_generation` it belongs to.
    generation: u64,
    /// The suggestion endpoint URL with the query in it.
    url: String,
    /// The query sent, and the engine's search template that suggestions open.
    query: String,
    search_url: String,
    /// `None` until the debounce delay is over.
    request: Option<Urlrequest>,
}

/// A question waiting for the user: a page dialog or a permission request. Its CEF
/// callback is answered exactly once, by `answer_prompt` or `drop_prompts`.
struct Prompt {
    id: u32,
    tab: TabId,
    kind: PromptKind,
    /// Who asks: the page's origin (`https://host`).
    origin: String,
    message: String,
    default_text: String,
    reply: PromptReply,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum PromptKind {
    Alert,
    Confirm,
    Prompt,
    /// "Leave this page?" from a `beforeunload` handler.
    Leave,
    Permission,
}

enum PromptReply {
    Js(JsdialogCallback),
    Permission(PermissionPromptCallback),
    /// The callback and the media types requested, granted as a whole or not at all.
    Media(MediaAccessCallback, u32),
}

/// The prompt shown for the active tab.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPrompt<'a> {
    id: u32,
    kind: PromptKind,
    origin: &'a str,
    message: &'a str,
    default_text: &'a str,
}

/// A download as shown in the UI.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct DownloadEntry {
    id: u32,
    /// File name on disk (not the full path).
    name: String,
    #[cfg_attr(test, ts(type = "number"))]
    received: i64,
    /// Negative when the server sent no size.
    #[cfg_attr(test, ts(type = "number"))]
    total: i64,
    state: DownloadState,
    #[serde(skip)]
    cancel: Option<DownloadItemCallback>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum DownloadState {
    Running,
    Done,
    Canceled,
}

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

/// An action's hotkeys as the settings show them.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiShortcut {
    action: actions::Action,
    /// Chords as the browser prints them (`Ctrl+Shift+T`).
    chords: Vec<String>,
    /// The user changed them; the defaults can be restored.
    customized: bool,
}

/// A sidebar gesture and the action it runs (`None`: off).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiGesture {
    gesture: Gesture,
    action: Option<actions::Action>,
    customized: bool,
}

/// Why a recorded shortcut was not bound: another action has it (`conflict`, which
/// the user can replace) or it cannot be a shortcut (`reason`).
#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiShortcutNotice {
    action: actions::Action,
    chord: String,
    conflict: Option<actions::Action>,
    reason: Option<String>,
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

/// An address-bar suggestion; `tab` is set when the page is already open there.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiSuggestion {
    kind: SuggestionKind,
    /// The page to open. For a search suggestion, the engine's search URL for it, so
    /// that choosing what an engine suggested always searches and never opens an
    /// address the engine chose.
    url: String,
    /// The page title, or the suggested query.
    title: String,
    tab: Option<TabId>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum SuggestionKind {
    /// An open tab.
    Tab,
    /// A page visited in this session.
    History,
    /// A query suggested by the search engine.
    Search,
}

/// Matches of the current search in the active tab.
#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiFind {
    /// 1-based index of the highlighted match, 0 when there is none.
    current: i32,
    count: i32,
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

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

fn browser_router() -> &'static Arc<BrowserSideRouter> {
    BROWSER_ROUTER.get_or_init(|| {
        let router = BrowserSideRouter::new(MessageRouterConfig::default());
        router.add_handler(Arc::new(UiQueryHandler), true);
        router
    })
}

fn renderer_router() -> &'static Arc<RendererSideRouter> {
    RENDERER_ROUTER.get_or_init(|| RendererSideRouter::new(MessageRouterConfig::default()))
}

/// Creates the main window with one tab. Must run on the UI thread. With `log_events`,
/// events are printed to stderr (see `log_subscription`).
pub fn open(
    start_url: &str,
    policy: Policy,
    data_dir: &std::path::Path,
    prefs: Settings,
    reserved_containers: &[ContainerId],
    log_events: bool,
    throwaway: bool,
) {
    debug_assert_ne!(currently_on(ThreadId::UI), 0);
    if log_events {
        BUS.with(|bus| bus.borrow_mut().subscribe(log_subscription()));
    }
    LIGHT_THEME.store(prefs.light, Ordering::Relaxed);
    browser_router();
    passwords::start(
        data_dir,
        prefs.auto_lock_minutes,
        crate::guard::apply_ptrace_plan().clone(),
        throwaway,
    );
    shield::start(
        data_dir.join("filter-lists"),
        prefs.filter_lists.clone(),
        |status| {
            let mut task = FilterStatusTask::new(status);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the filter lists' state to the UI thread");
            }
        },
    );
    let ui_url = data_url(UI_HTML);
    let memory = memory_monitor();
    shield::set_enabled(prefs.ad_blocking);
    let download_dir = match &prefs.download_dir {
        Some(dir) => Some(dir.clone()),
        None => download_directory()
            .map_err(|e| eprintln!("warning: no download directory ({e}); downloads are disabled"))
            .ok(),
    };
    with_shell(|s| {
        s.ui_url = ui_url;
        s.policy = policy;
        s.memory = memory;
        s.download_dir = download_dir;
        s.compact = prefs.compact;
        s.address_bar = prefs.address_bar;
        s.sidebar_side = prefs.sidebar_side;
        // Validated by `Settings::sanitized`.
        s.dock.side = prefs.dock_side;
        s.dock.share_right = prefs.dock_width;
        s.dock.share_bottom = prefs.dock_height;
        s.search = prefs.search;
        s.custom_engines = prefs.custom_engines.clone();
        s.remote_suggestions = prefs.remote_suggestions;
        s.follow_system = prefs.follow_system;
        s.ad_blocking = prefs.ad_blocking;
        s.filters = shield::FilterStatus::starting(&prefs.filter_lists);
        s.filter_lists = prefs.filter_lists.clone();
        s.custom_download_dir = prefs.download_dir.clone();
        s.memory_budget_mb = prefs.memory_budget_mb;
        s.spaces = Spaces::restore(&prefs.workspaces);
        s.active_workspace = s.spaces.first();
        let (containers, warnings) = Containers::restore(&prefs.containers, reserved_containers);
        for w in warnings {
            eprintln!("warning: {w}");
        }
        s.containers = containers;
        s.deleted_containers = prefs.deleted_containers.clone();
        s.data_dir = data_dir.to_path_buf();
        s.settings_file = Some(settings::path(data_dir));
        // Validated by `Settings::sanitized`, which reported what it dropped.
        s.keymap = Keymap::restore(&prefs.shortcuts).0;
        s.gestures = Gestures::restore(&prefs.gestures).0;
        s.throwaway = throwaway;
    });
    schedule_governor();
    // Before the window, whose first tab reports itself.
    emit(EventKind::BrowserStarted, || Event::BrowserStarted {});
    let mut delegate = MainWindowDelegate::new(start_url.to_string());
    if window_create_top_level(Some(&mut delegate)).is_none() {
        eprintln!("error: CEF failed to create the main window");
        quit_message_loop();
    }
}

/// Starts renderer placement and memory measurement, which the memory budget needs.
/// Without a monitor the governor still freezes background tabs but never compresses
/// or discards them.
#[cfg(target_os = "linux")]
fn memory_monitor() -> Option<Monitor> {
    if let Some(scope) = scope::current()
        && let Err(e) = scope::spawn_placement(scope)
    {
        eprintln!("warning: {e}; renderers stay in the browser's cgroup");
    }
    match memstat::spawn(MEMORY_SAMPLE_INTERVAL) {
        Ok(monitor) => Some(monitor),
        Err(e) => {
            eprintln!("warning: {e}; the memory budget is disabled");
            None
        }
    }
}

/// The memory budget relies on cgroups, `memory.reclaim` and zram, which only Linux
/// has; elsewhere the feature does not exist rather than being reported as missing.
#[cfg(not(target_os = "linux"))]
fn memory_monitor() -> Option<Monitor> {
    None
}

/// Stands in for `memstat::Monitor` where there is no memory budget. It has no values,
/// so the compiler knows the code that uses a monitor never runs there.
#[cfg(not(target_os = "linux"))]
enum Monitor {}

#[cfg(not(target_os = "linux"))]
impl Monitor {
    fn request_reclaim(&self, _bytes: u64, _renderers: HashSet<u32>) {
        match *self {}
    }

    fn governed(&self) -> Option<u64> {
        match *self {}
    }

    fn reclaim_available(&self) -> bool {
        match *self {}
    }
}

/// Opens `dir` in the desktop's file manager. Only directories the browser owns are
/// passed here, never a downloaded file, so nothing downloaded is ever executed.
#[cfg(target_os = "linux")]
fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // `spawn` returns once the process starts; the file manager runs on its own.
    std::process::Command::new("xdg-open")
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot open {} with xdg-open: {e}", dir.display()))
}

/// Opens `dir` in Explorer. Only directories the browser owns are passed here, never a
/// downloaded file, so nothing downloaded is ever executed.
#[cfg(windows)]
fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::process::Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot open {} with explorer.exe: {e}", dir.display()))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn open_directory(_dir: &std::path::Path) -> Result<(), String> {
    Err(format!(
        "showing downloads is not supported on {}",
        std::env::consts::OS
    ))
}

/// The XDG download directory, reading the xdg-user-dirs configuration if present.
#[cfg(not(windows))]
fn download_directory() -> Result<std::path::PathBuf, String> {
    let env = |k: &str| std::env::var(k).ok();
    let config_home = env("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let user_dirs =
        config_home.and_then(|c| std::fs::read_to_string(c.join("user-dirs.dirs")).ok());
    downloads::directory(env, user_dirs.as_deref()).ok_or_else(|| "HOME is not set".to_string())
}

/// The user's Downloads folder.
#[cfg(windows)]
fn download_directory() -> Result<std::path::PathBuf, String> {
    downloads::windows_downloads_folder()
}

fn data_url(html: &str) -> String {
    let encoded = CefString::from(&base64_encode(Some(html.as_bytes()))).to_string();
    format!("data:text/html;charset=utf-8;base64,{encoded}")
}

/// Runs `expression` in the UI page through DevTools as a user gesture and returns the
/// message id its result arrives with (in `UiDevToolsObserver`).
fn evaluate_as_gesture(ui: &Browser, expression: &str) -> Result<i32, String> {
    let host = ui.host().ok_or("no host for the browser UI")?;
    let mut params = dictionary_value_create().ok_or("cannot create DevTools parameters")?;
    params.set_string(
        Some(&CefString::from("expression")),
        Some(&CefString::from(expression)),
    );
    params.set_bool(Some(&CefString::from("userGesture")), 1);
    params.set_bool(Some(&CefString::from("returnByValue")), 1);
    let id = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Runtime.evaluate")),
        Some(&mut params),
    );
    if id == 0 {
        return Err("DevTools refused the request".to_string());
    }
    Ok(id)
}

/// Posts `task` to run on the UI thread after `delay_ms`.
fn schedule(mut task: Task, delay_ms: i64) {
    if post_delayed_task(ThreadId::UI, Some(&mut task), delay_ms) != 1 {
        eprintln!("error: cannot schedule a task for the menu surface");
    }
}

// ---------------------------------------------------------------------------
// Site cards
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// The dock: developer tools beside or below the pages (see `dock`)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// DevTools' connection to the page they inspect
// ---------------------------------------------------------------------------

/// Opens a tab and activates it, in the session `open` calls for (see
/// `session::session_for`). In `group` it goes to the end of that group, in the group's
/// workspace; otherwise next to the active tab, or after the active tab's group so that
/// every group stays in one block.
fn new_tab(url: &str, open: Open, group: Option<GroupId>) -> Result<(), String> {
    let mut closed = None;
    let opened = with_shell(|s| {
        let workspace = match group {
            Some(g) => s.spaces.group(g).ok_or("no such group")?.workspace,
            None => s.active_workspace,
        };
        let mut last = s.last_private;
        let session = session::session_for(open, s.spaces.container_of(workspace), || {
            last += 1;
            last
        });
        if let Session::Container { id } = session
            && let Err(e) = s.containers.unlock(id, &passwords::unlocked_keyrings(s))
        {
            let text = e.to_string();
            closed = Some(e);
            return Err(text);
        }
        s.spaces.check_placement(workspace, group, false, session)?;
        s.last_private = last;
        s.next_id += 1;
        let id = s.next_id;
        let mut entry = TabEntry::new(url, session);
        entry.workspace = workspace;
        entry.group = group;
        let beside = group.or_else(|| {
            let active = s.tabs.active()?;
            s.entries.get(&active).and_then(|e| e.group)
        });
        s.entries.insert(id, entry);
        s.tabs.add(id);
        if let Some(beside) = beside {
            let in_group = |t: &TabId| s.entries.get(t).is_some_and(|e| e.group == Some(beside));
            let members: Vec<TabId> = s
                .tabs
                .ids()
                .iter()
                .copied()
                .filter(|t| *t != id && in_group(t))
                .collect();
            let before = spaces::group_end(s.tabs.ids(), &members);
            if !members.is_empty() && before != Some(id) {
                s.tabs.move_before(id, before);
            }
        }
        Ok::<_, String>((id, workspace))
    });
    // A protected container opens once its keyring is unlocked; the tab opens then.
    if let Some(session::Closed::Locked { keyring, name }) = closed {
        let retry = url.to_string();
        let asked = passwords::unlock_then(
            &keyring,
            Box::new(move || {
                if let Err(e) = new_tab(&retry, open, group) {
                    eprintln!("error: {e}");
                }
            }),
        );
        if let Err(e) = &asked {
            // Shown to the user: a container that cannot be unlocked must not fail
            // silently.
            with_shell(|s| s.notice = Some(format!("Cannot open a tab in \"{name}\": {e}.")));
            push_state();
        }
        return asked;
    }
    let (id, workspace) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            push_state();
            return Err(format!("cannot open a tab for {url}: {e}"));
        }
    };
    if let Err(e) = create_view(id, url) {
        remove_tab(id);
        return Err(e);
    }
    let private = is_private_tab(id);
    emit(EventKind::TabCreated, || Event::TabCreated {
        tab: id,
        workspace,
        location: Location::of_tab(url, "", private),
    });
    activate(id, true);
    Ok(())
}

/// The new tab page's background photo (`assets/new-tab-braies.jpg`, CC0) as a `data:`
/// URL, encoded once. `None`, with a warning, if CEF cannot encode it: the page then
/// keeps its plain colour.
fn new_tab_photo() -> Option<&'static str> {
    static PHOTO: OnceLock<Option<String>> = OnceLock::new();
    PHOTO
        .get_or_init(|| {
            let bytes = include_bytes!("../assets/new-tab-braies.jpg");
            let encoded = CefString::from(&base64_encode(Some(bytes))).to_string();
            if encoded.is_empty() {
                eprintln!("warning: cannot encode the new tab page's photo; it shows without one");
                return None;
            }
            Some(format!("data:image/jpeg;base64,{encoded}"))
        })
        .as_deref()
}

/// Creates the browser view for a tab (new or discarded) and attaches it, hidden.
fn create_view(id: TabId, url: &str) -> Result<(), String> {
    let (content, layout, session) = with_shell(|s| {
        (
            s.content.clone(),
            s.content_layout.clone(),
            s.entries.get(&id).map(|e| e.session),
        )
    });
    let (Some(content), Some(layout)) = (content, layout) else {
        return Err("the window is not ready".to_string());
    };
    let session = session.ok_or_else(|| format!("no tab {id}"))?;
    // A tab of another session must never fall back to the default context.
    let mut context = request_context(session)?;
    let mut client = TabClient::new();
    let mut delegate = TabViewDelegate::new(id);
    // A blank tab shows the new tab page. It is a data: URL, which `on_address_change`
    // never records, so the tab keeps `about:blank` as its address and the bar stays empty.
    let load = if url == NEW_TAB_URL {
        let html = with_shell(|s| {
            let engine = default_engine(s);
            let template = Template::parse(engine.search_url)
                .map_err(|e| format!("cannot show the new tab page: the search URL {e}"))?;
            // Only the profile's own session lists recent sites: a private tab or a
            // container must not show what was browsed elsewhere.
            let (pinned, sites) = if session == Session::Default {
                let pinned: Vec<error_page::Pinned> = s
                    .tabs
                    .ids()
                    .iter()
                    .filter_map(|t| s.entries.get(t))
                    .filter(|e| {
                        e.pinned
                            && e.session == Session::Default
                            && e.workspace == s.active_workspace
                    })
                    .map(|e| error_page::Pinned {
                        title: &e.title,
                        url: &e.url,
                        favicon: e.favicon.as_deref(),
                    })
                    .collect();
                // History keeps no favicons: a recent site shows the one of an open
                // tab of the profile's session on the same host, if any.
                let favicon_of = |url: &str| {
                    let host = history::host_of(url);
                    s.entries
                        .values()
                        .filter(|e| {
                            e.session == Session::Default && history::host_of(&e.url) == host
                        })
                        .find_map(|e| e.favicon.as_deref())
                };
                let recent = history::recent_sites(&s.history, NEW_TAB_SITES)
                    .into_iter()
                    .map(|v| error_page::Pinned {
                        title: &v.title,
                        url: &v.url,
                        favicon: favicon_of(&v.url),
                    })
                    .collect();
                (pinned, recent)
            } else {
                (Vec::new(), Vec::new())
            };
            Ok::<_, String>(error_page::new_tab(
                template,
                engine.name,
                &pinned,
                &sites,
                new_tab_photo(),
                LIGHT_THEME.load(Ordering::Relaxed),
            ))
        })?;
        data_url(&html)
    } else {
        url.to_string()
    };
    let view = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(load.as_str())),
        Some(&BrowserSettings::default()),
        None,
        context.as_mut(),
        Some(&mut delegate),
    )
    .ok_or_else(|| format!("cannot create a tab for {url}"))?;

    // Register the view before it joins the window: CEF creates the browser (and
    // calls `on_browser_created`) once the view is attached.
    with_shell(|s| {
        if let Some(entry) = s.entries.get_mut(&id) {
            entry.view = Some(view.clone());
            entry.loading = true;
        }
    });
    let mut as_view = View::from(&view);
    as_view.set_visible(0);
    content.add_child_view(Some(&mut as_view));
    layout.set_flex_for_view(Some(&mut as_view), 1);
    Ok(())
}

/// The request context of `session`: `None` for the default session (CEF's global
/// context), else the session's own, created on first use and kept in `Shell::contexts`
/// while the session has tabs.
fn request_context(session: Session) -> Result<Option<RequestContext>, String> {
    if session == Session::Default {
        return Ok(None);
    }
    let (existing, cache_path) = with_shell(|s| {
        let cache_path = match session {
            Session::Container { id } => s
                .containers
                .unlock(id, &passwords::unlocked_keyrings(s))
                .map(|()| Some(session::container_dir(&s.data_dir, id))),
            _ => Ok(None),
        };
        (s.contexts.get(&session).cloned(), cache_path)
    });
    // The gate applies to every browser of a container, also when a tab is recreated:
    // a locked keyring is asked for, and the tab is opened again by the user.
    let cache_path = match cache_path {
        Ok(path) => path,
        Err(session::Closed::Locked { keyring, name }) => {
            if let Err(e) = passwords::unlock_then(&keyring, Box::new(|| {})) {
                eprintln!("error: {e}");
            }
            return Err(format!(
                "the container \"{name}\" is locked; unlock its keyring and open the tab again"
            ));
        }
        Err(e) => return Err(e.to_string()),
    };
    if let Some(context) = existing {
        return Ok(Some(context));
    }
    // An empty `cache_path` makes CEF keep the context's cookies, storage and cache in
    // memory only (`cef_request_context_settings_t`, "incognito mode"); every context
    // created this way is a separate one. A container's path is inside the profile root,
    // as CEF requires, and CEF creates the directory.
    let settings = RequestContextSettings {
        cache_path: cache_path
            .map(|p| CefString::from(p.to_string_lossy().as_ref()))
            .unwrap_or_default(),
        ..Default::default()
    };
    let context = request_context_create_context(Some(&settings), None)
        .ok_or_else(|| format!("cannot create the request context of {session:?}"))?;
    with_shell(|s| s.contexts.insert(session, context.clone()));
    Ok(Some(context))
}

/// Pushes the state after a change to workspaces or groups, and saves the workspaces
/// when `save` (groups are not kept between sessions).
fn spaces_changed(result: Result<(), String>, save: bool) -> Result<(), String> {
    if result.is_ok() && save {
        save_settings();
    }
    push_state();
    result
}

/// Pushes the state after a change to the containers and saves them.
fn containers_changed(result: Result<(), String>) -> Result<(), String> {
    if result.is_ok() {
        save_settings();
    }
    push_state();
    result
}

/// Forgets a container and closes its tabs. Its data stays on disk until the next start
/// removes it (see `session::remove_leftovers`): CEF may still be writing to it.
fn delete_container(id: ContainerId) -> Result<(), String> {
    let session = Session::Container { id };
    let removed = with_shell(|s| {
        s.containers.remove(id)?;
        // Recorded before the settings are saved, so the data goes at the next start
        // and only because the user deleted the container.
        if !s.deleted_containers.contains(&id) {
            s.deleted_containers.push(id);
        }
        s.spaces.forget_container(id);
        let tabs: Vec<TabId> = s
            .tabs
            .ids()
            .iter()
            .copied()
            .filter(|t| s.entries.get(t).is_some_and(|e| e.session == session))
            .collect();
        Ok::<_, String>((tabs, s.contexts.remove(&session)))
    });
    match removed {
        Ok((tabs, context)) => {
            drop(context);
            for tab in tabs {
                close_tab(Some(tab));
            }
            containers_changed(Ok(()))
        }
        Err(e) => Err(format!("cannot delete container {id}: {e}")),
    }
}

/// Shows the first tab of `workspace`, or a new tab when it has none, so the window
/// never shows nothing. `focus` gives the page the keyboard focus (see `Command::Activate`).
fn show_workspace(workspace: WorkspaceId, focus: bool) -> Result<(), String> {
    match with_shell(|s| workspace_tabs(s, workspace).first().copied()) {
        Some(tab) => {
            activate(tab, focus);
            Ok(())
        }
        None => new_tab(NEW_TAB_URL, Open::Normal, None),
    }
}

/// Places tab `id` (see `Command::MoveTab`). Returns whether the active tab left the
/// workspace on screen. On error nothing changes.
fn move_tab(
    s: &mut Shell,
    id: TabId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
    group: Option<GroupId>,
) -> Result<bool, String> {
    let entry = s.entries.get(&id).ok_or("no such tab")?;
    let (from, old_group, pinned) = (entry.workspace, entry.group, entry.pinned);
    let to = workspace.unwrap_or(from);
    s.spaces.check_placement(to, group, pinned, entry.session)?;
    if before.is_some_and(|b| s.entries.get(&b).is_none_or(|e| e.workspace != to)) {
        return Err(format!("tab {before:?} is not in workspace {to}"));
    }
    let previous = s.tabs.clone();
    if !s.tabs.move_before(id, before) {
        return Err(format!("cannot place it before {before:?}"));
    }
    if let Some(entry) = s.entries.get_mut(&id) {
        entry.workspace = to;
        entry.group = group;
    }
    let pinned_ok = tabs::pinned_first(
        &s.tabs
            .ids()
            .iter()
            .map(|t| s.entries.get(t).is_some_and(|e| e.pinned))
            .collect::<Vec<_>>(),
    );
    let blocks_ok = [from, to].iter().all(|&w| {
        spaces::groups_contiguous(
            &workspace_tabs(s, w)
                .iter()
                .map(|t| s.entries.get(t).and_then(|e| e.group))
                .collect::<Vec<_>>(),
        )
    });
    if !pinned_ok || !blocks_ok {
        s.tabs = previous;
        if let Some(entry) = s.entries.get_mut(&id) {
            entry.workspace = from;
            entry.group = old_group;
        }
        return Err(if pinned_ok {
            "a group's tabs stay together".to_string()
        } else {
            "pinned tabs stay first".to_string()
        });
    }
    let entries = &s.entries;
    s.spaces
        .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
    if to != from && s.split == Some(id) {
        s.split = None;
    }
    Ok(to != s.active_workspace && s.tabs.active() == Some(id))
}

/// Moves group `id` with its tabs (see `Command::MoveGroup` and `spaces::move_group`).
/// Returns whether the active tab left the workspace on screen. On error nothing changes.
fn move_group(
    s: &mut Shell,
    id: GroupId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
) -> Result<bool, String> {
    let placed = s
        .tabs
        .ids()
        .iter()
        .map(|&tab| {
            let e = s
                .entries
                .get(&tab)
                .ok_or(format!("no entry for tab {tab}"))?;
            Ok(spaces::Placement {
                tab,
                workspace: e.workspace,
                group: e.group,
                pinned: e.pinned,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let from = s.spaces.group(id).map(|g| g.workspace);
    // Applied to a copy first: `reorder` can still refuse, and then nothing changes.
    let mut spaces = s.spaces.clone();
    let moved = spaces.move_group(id, before, workspace, &placed)?;
    if !s.tabs.reorder(moved.iter().map(|p| p.tab).collect()) {
        return Err("the tab list changed during the move".to_string());
    }
    let to = spaces.group(id).map(|g| g.workspace);
    s.spaces = spaces;
    for p in &moved {
        if let Some(entry) = s.entries.get_mut(&p.tab) {
            entry.workspace = p.workspace;
        }
    }
    let in_group = |s: &Shell, tab: TabId| s.entries.get(&tab).is_some_and(|e| e.group == Some(id));
    if to != from && s.split.is_some_and(|t| in_group(s, t)) {
        s.split = None;
    }
    Ok(to != Some(s.active_workspace) && s.tabs.active().is_some_and(|t| in_group(s, t)))
}

/// Puts `tab` in a new group of its own. A tab taken from the middle of another group is
/// first moved after that group, so both groups stay in one block.
fn new_group(s: &mut Shell, tab: TabId) -> Result<(), String> {
    let entry = s.entries.get(&tab).ok_or("no such tab")?;
    if entry.pinned {
        return Err("pinned tabs cannot be in a group".to_string());
    }
    let (workspace, old_group) = (entry.workspace, entry.group);
    // A group made from a private tab is a private group of that tab's session.
    let group = s.spaces.add_group(workspace, entry.session.private_id())?;
    if let Some(old) = old_group {
        let members: Vec<TabId> = s
            .tabs
            .ids()
            .iter()
            .copied()
            .filter(|t| *t != tab && s.entries.get(t).is_some_and(|e| e.group == Some(old)))
            .collect();
        let before = spaces::group_end(s.tabs.ids(), &members);
        if before != Some(tab) {
            s.tabs.move_before(tab, before);
        }
    }
    if let Some(entry) = s.entries.get_mut(&tab) {
        entry.group = Some(group);
    }
    let entries = &s.entries;
    s.spaces
        .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
    Ok(())
}

fn workspace_name(s: &Shell, id: WorkspaceId) -> Option<String> {
    let workspace = s.spaces.workspaces().iter().find(|w| w.id == id)?;
    Some(workspace.name.clone())
}

fn group_name(s: &Shell, id: GroupId) -> Option<String> {
    let group = s.spaces.groups().iter().find(|g| g.id == id)?;
    Some(group.name.clone())
}

/// The name a unit enum (an icon, a colour) has on the wire: `home`, `blue`.
fn wire_name(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        other => format!("{other:?}"),
    }
}

/// Tabs of `workspace` in list order.
fn workspace_tabs(s: &Shell, workspace: u32) -> Vec<TabId> {
    s.tabs
        .ids()
        .iter()
        .copied()
        .filter(|id| s.entries.get(id).is_some_and(|e| e.workspace == workspace))
        .collect()
}

/// Brings a tab back to life without activating it: recreates a discarded tab and
/// resumes a frozen one. Used for the tab shown in split view.
fn wake(id: TabId) {
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&id)?;
        entry.background_since = None;
        let resume = entry.frozen.then(|| entry.browser.clone()).flatten();
        entry.frozen = false;
        Some((entry.discarded().then(|| entry.url.clone()), resume))
    });
    let Some((recreate, resume)) = found else {
        return;
    };
    revive(id, recreate, resume);
}

/// Recreates a discarded tab's view from `recreate` (its address) or resumes a frozen
/// tab's `resume` browser, and reports that the tab woke.
fn revive(id: TabId, recreate: Option<String>, resume: Option<Browser>) {
    let woke = recreate.is_some() || resume.is_some();
    if let Some(url) = recreate
        && let Err(e) = create_view(id, &url)
    {
        eprintln!("error: {e}");
    }
    if let Some(browser) = resume {
        set_lifecycle_state(&browser, "active");
    }
    if woke {
        emit(EventKind::TabWoke, || Event::TabWoke { tab: id });
    }
}

/// Shows the given tab, hides the others and focuses its content. A discarded tab is
/// recreated; a frozen tab is resumed.
fn activate(id: TabId, focus: bool) {
    dismiss_menu();
    let now = Instant::now();
    let mut changes = (None, None, false);
    let mut searched = None;
    let found = with_shell(|s| {
        let previous = s.tabs.active();
        let (previous_workspace, previous_split) = (s.active_workspace, s.split);
        if !s.tabs.activate(id) {
            return None;
        }
        // Search results and the hovered link belonged to the previous tab.
        if previous != Some(id) {
            s.find = None;
            s.status.clear();
            searched = s.searching.take();
        }
        // Activating the other half of a split swaps the halves; any other tab ends it.
        if s.split == Some(id) {
            s.split = previous.filter(|&p| p != id);
        } else if previous != Some(id) {
            s.split = None;
        }
        if let Some(workspace) = s.entries.get(&id).map(|e| e.workspace) {
            s.active_workspace = workspace;
        }
        changes = (
            (previous != Some(id)).then_some(id),
            (s.active_workspace != previous_workspace).then_some(s.active_workspace),
            previous_split.is_some() && s.split.is_none(),
        );
        if let Some(prev) = previous.filter(|&p| p != id)
            && let Some(entry) = s.entries.get_mut(&prev)
        {
            entry.background_since = Some(now);
        }
        let entry = s.entries.get_mut(&id)?;
        entry.background_since = None;
        let resume = entry.frozen.then(|| entry.browser.clone()).flatten();
        entry.frozen = false;
        Some((entry.discarded().then(|| entry.url.clone()), resume))
    });
    let Some((recreate, resume)) = found else {
        return;
    };
    revive(id, recreate, resume);
    let (activated, workspace, split_closed) = changes;
    if let Some(tab) = searched {
        emit(EventKind::FindEnded, || Event::FindEnded { tab });
    }
    if let Some(tab) = activated {
        emit(EventKind::TabActivated, || Event::TabActivated { tab });
    }
    if let Some(workspace) = workspace {
        emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
            workspace,
        });
    }
    if split_closed {
        emit(EventKind::SplitClosed, || Event::SplitClosed {});
    }

    let (views, content, window, title) = with_shell(|s| {
        let views: Vec<(BrowserView, bool)> = s
            .entries
            .iter()
            .filter_map(|(&tab, e)| {
                e.view
                    .clone()
                    .map(|v| (v, tab == id || s.split == Some(tab)))
            })
            .collect();
        let title = s
            .entries
            .get(&id)
            .map(|e| e.title.clone())
            .unwrap_or_default();
        (views, s.content.clone(), s.window.clone(), title)
    });
    for (view, visible) in &views {
        View::from(view).set_visible(i32::from(*visible));
    }
    if content.is_some() {
        sync_divider();
        sync_dock(false);
        layout_pages();
    }
    if let Some((view, _)) = views.iter().find(|(_, visible)| *visible).filter(|_| focus) {
        View::from(view).request_focus();
    }
    if window.is_some() {
        set_window_title(&title);
    }
    push_state();
}

/// Closes a tab. A live tab's browser runs `beforeunload` first, then CEF calls
/// `do_close`, where the view is detached (see `detach_tab`). A discarded tab has no
/// browser and is removed directly.
fn close_tab(id: Option<TabId>) {
    dismiss_menu();
    if let Some(id) = id.or_else(|| with_shell(|s| s.tabs.active())) {
        passwords::tab_closed(id);
    }
    let target = with_shell(|s| {
        let id = id.or(s.tabs.active())?;
        let entry = s.entries.get(&id)?;
        Some((id, entry.browser.clone()))
    });
    match target {
        Some((_, Some(browser))) => {
            if let Some(host) = browser.host() {
                host.close_browser(0);
            }
        }
        Some((id, None)) => remove_tab(id),
        None => {}
    }
}

/// Detaches a closing tab's view, which destroys its browser. In CEF Views, detaching
/// the view is what closes a browser without closing the whole window. A discarded tab
/// keeps its entry; a closed tab is removed.
fn detach_tab(browser_id: i32) {
    let found = with_shell(|s| {
        let (&id, entry) = s.entries.iter_mut().find(|(_, e)| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        })?;
        let discarding = entry.discarding;
        let view = if discarding {
            entry.discarding = false;
            entry.frozen = false;
            entry.user_input = false;
            entry.played_audio = false;
            entry.loading = false;
            entry.browser = None;
            entry.view.take()
        } else {
            entry.view.clone()
        };
        Some((id, discarding, view, s.content.clone()))
    });
    let Some((id, discarding, view, content)) = found else {
        return;
    };
    if let (Some(content), Some(view)) = (content, view) {
        content.remove_child_view(Some(&mut View::from(&view)));
    }
    if discarding {
        // Their page is gone: its DevTools close too.
        close_devtools(id);
        push_state();
    } else {
        remove_tab(id);
    }
}

/// Removes a tab entry and selects the next tab; closes the window after the last tab.
fn remove_tab(id: TabId) {
    // Questions from the closing tab are declined.
    drop_prompts(|p| p.tab == id);
    let removed = with_shell(|s| {
        let entry = s.entries.remove(&id)?;
        if !s.closing && entry.session.records_history() {
            tabs::remember_closed(&mut s.closed, &entry.url, entry.session);
        }
        // The last tab of a private session: release its context, which discards the
        // session's data once CEF has destroyed the tab's browser.
        let ends = session::ends_with(entry.session, s.entries.values().map(|e| e.session));
        let ended = ends.then(|| s.contexts.remove(&entry.session)).flatten();
        if ends {
            // What the session's sites were allowed ends with it.
            s.permission_answers.retain(|a| a.session != entry.session);
        }
        if s.split == Some(id) {
            s.split = None;
        }
        let was_active = s.tabs.active() == Some(id);
        s.tabs.remove(id);
        let entries = &s.entries;
        s.spaces
            .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
        // The next tab comes from the same workspace while it has any left.
        let mut next = s.tabs.active();
        if was_active {
            let same = workspace_tabs(s, entry.workspace);
            if next.is_none_or(|n| !same.contains(&n))
                && let Some(&first) = same.first()
            {
                next = Some(first);
            }
        }
        Some((
            entry.view,
            entry.devtools,
            entry.devtools_browser,
            entry.bridge.map(Bridge::stop),
            s.content.clone(),
            next,
            s.tabs.is_empty(),
            s.closing,
            s.window.clone(),
            ended,
        ))
    });
    let Some((
        view,
        devtools,
        devtools_browser,
        bridge,
        content,
        next,
        empty,
        closing,
        window,
        ended,
    )) = removed
    else {
        return;
    };
    // Released outside the shell borrow: CEF objects may call back when they go.
    drop(ended);
    emit(EventKind::TabClosed, || Event::TabClosed { tab: id });
    if let (Some(content), Some(view)) = (content, view) {
        content.remove_child_view(Some(&mut View::from(&view)));
    }
    // Its DevTools close with it; their view leaves the dock once their browser closes
    // (`detach_devtools`), as a tab's does.
    drop(bridge);
    if let Some(devtools) = devtools {
        if let Some(host) = devtools_browser.as_ref().and_then(|b| b.host()) {
            host.close_browser(1);
        }
        with_shell(|s| s.dock.closing.push((devtools_browser, devtools)));
    }
    if empty && !closing {
        // Closing the last tab closes the window, as in other browsers.
        if let Some(window) = window {
            window.close();
        }
    } else if let Some(next) = next {
        activate(next, true);
    } else {
        push_state();
    }
}

/// Moves a page to a Page Lifecycle state ("frozen" or "active") through DevTools.
fn set_lifecycle_state(browser: &Browser, state: &str) {
    devtools(browser, "Page.setWebLifecycleState", &[("state", state)]);
}

/// Sends a DevTools command to a page without waiting for its result.
fn devtools(browser: &Browser, method: &str, params: &[(&str, &str)]) {
    let Some(host) = browser.host() else {
        return;
    };
    let Some(mut dict) = dictionary_value_create() else {
        eprintln!("error: cannot create DevTools parameters for {method}");
        return;
    };
    for (key, value) in params {
        dict.set_string(Some(&CefString::from(*key)), Some(&CefString::from(*value)));
    }
    if host.execute_dev_tools_method(0, Some(&CefString::from(method)), Some(&mut dict)) == 0 {
        eprintln!("error: DevTools command {method} failed");
    }
}

/// Follows service worker versions through the DevTools `ServiceWorker` domain on the
/// UI browser, which reports the workers of every origin in the profile (see
/// `workers`). Without it, discarding a tab leaves its running worker to Chromium's
/// idle timeout.
fn follow_service_workers(ui: &Browser) {
    let Some(host) = ui.host() else {
        eprintln!(
            "warning: no host for the browser UI; service workers of discarded tabs are left running"
        );
        return;
    };
    let mut observer = UiDevToolsObserver::new();
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut observer)) else {
        eprintln!(
            "warning: cannot observe DevTools events; service workers of discarded tabs are left running"
        );
        return;
    };
    with_shell(|s| s.worker_observer = Some(registration));
    devtools(ui, "ServiceWorker.enable", &[]);
}

wrap_dev_tools_message_observer! {
    struct UiDevToolsObserver {}

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let (top_bar, surface, dock_part) = with_shell(|s| {
                let top_bar = s.top_bar_request == Some(message_id);
                if top_bar {
                    s.top_bar_request = None;
                }
                let surface = s.surface_request == Some(message_id);
                if surface {
                    s.surface_request = None;
                }
                let header = s.dock.header_request == Some(message_id);
                if header {
                    s.dock.header_request = None;
                }
                let splitter = s.dock.splitter_request == Some(message_id);
                if splitter {
                    s.dock.splitter_request = None;
                }
                (top_bar, surface, (header || splitter).then_some(if header { "header" } else { "splitter" }))
            });
            if let Some(part) = dock_part {
                // `openDockHeader` and `openDockSplitter` return whether the window opened.
                let opened = success == 1
                    && serde_json::from_slice::<serde_json::Value>(result.unwrap_or_default())
                        .is_ok_and(|v| v["result"]["value"] == true);
                if !opened {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("error: the browser UI could not open the dock's {part}: {detail}");
                }
                return;
            }
            if surface {
                let opened = success == 1
                    && serde_json::from_slice::<serde_json::Value>(result.unwrap_or_default())
                        .is_ok_and(|v| v["result"]["value"] == true);
                if !opened {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("warning: the browser UI could not open its menu surface: {detail}; menus are native");
                }
                return;
            }
            if top_bar {
                // `openTopBar` returns whether the window opened (see `ensure_top_bar`).
                let opened = success == 1
                    && serde_json::from_slice::<serde_json::Value>(result.unwrap_or_default())
                        .is_ok_and(|v| v["result"]["value"] == true);
                if !opened {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("error: the browser UI could not open the top bar: {detail}");
                }
                return;
            }
            if success == 0 {
                let detail = String::from_utf8_lossy(result.unwrap_or_default());
                eprintln!("error: DevTools command on the browser UI failed: {detail}");
            }
        }

        fn on_dev_tools_event(&self, _browser: Option<&mut Browser>, method: Option<&CefString>, params: Option<&[u8]>) {
            if method.is_some_and(|m| m.to_string() == "ServiceWorker.workerVersionUpdated")
                && let Err(e) = with_shell(|s| s.workers.update(params.unwrap_or_default()))
            {
                eprintln!("error: {e}");
            }
        }
    }
}

/// Whether compressing memory may be tried now: zram is available, some tab may be
/// compressed (see `governor::compressible`; frozen tabs are coldest, but throttled
/// background tabs of a multi-tab site qualify too), the previous request had time to
/// take effect, and it actually freed memory. Requests target the renderers of those
/// tabs, so none is made while only tabs just left are in the background.
fn can_compress(s: &mut Shell, facts: &[TabFacts], used: Option<u64>, now: Instant) -> bool {
    if !s.memory.as_ref().is_some_and(Monitor::reclaim_available)
        || !facts.iter().any(|f| governor::compressible(&s.policy, f))
    {
        return false;
    }
    if s.compress_backoff_until.is_some_and(|until| now < until) {
        return false;
    }
    if let Some((at, before, requested)) = s.last_compress {
        if now.duration_since(at) < COMPRESS_COOLDOWN {
            return false;
        }
        // Freed less than a quarter of the request: the kernel has no more cold
        // memory to give, so fall back to discarding for a while.
        let freed = before.saturating_sub(used.unwrap_or(before));
        s.last_compress = None;
        if freed < requested / 4 {
            s.compress_backoff_until = Some(now + COMPRESS_BACKOFF);
            return false;
        }
    }
    true
}

/// Renderer client ids of every frame of a browser (see `governor::frame_client_id`).
fn frame_renderers(browser: &Browser) -> Vec<u32> {
    let mut ids = CefStringList::new();
    browser.frame_identifiers(Some(&mut ids));
    ids.into_iter()
        .filter_map(|id| governor::frame_client_id(&id))
        .collect()
}

fn schedule_governor() {
    let mut task = GovernorTask::new();
    if post_delayed_task(ThreadId::UI, Some(&mut task), GOVERNOR_INTERVAL_MS) != 1 {
        eprintln!("error: cannot schedule the tab governor");
    }
}

/// Collects tab facts, asks the policy what to do and applies it.
fn govern() {
    let now = Instant::now();
    let decided = with_shell(|s| {
        if s.closing {
            return None;
        }
        // Pages share locks and storage only within one session.
        let mut origins: HashMap<(Session, &str), usize> = HashMap::new();
        for entry in s.entries.values() {
            if let Some(origin) = governor::origin(&entry.url) {
                *origins.entry((entry.session, origin)).or_default() += 1;
            }
        }
        let active = s.tabs.active();
        let facts: Vec<TabFacts> = s
            .entries
            .iter()
            .map(|(&id, e)| TabFacts {
                id,
                // The tab shown in split view is on screen too.
                active: active == Some(id) || s.split == Some(id),
                frozen: e.frozen,
                discarded: e.discarded() || e.discarding,
                audible: e.played_audio,
                loading: e.loading || e.browser.is_none(),
                user_input: e.user_input,
                same_origin_tabs: governor::origin(&e.url)
                    .and_then(|o| origins.get(&(e.session, o)).copied())
                    .unwrap_or(1),
                background_for: e
                    .background_since
                    .map_or(Duration::ZERO, |since| now.duration_since(since)),
            })
            .collect();
        let used = s.memory.as_ref().and_then(Monitor::governed);
        let since_last_discard = s.last_discard.map(|at| now.duration_since(at));
        let can_compress = can_compress(s, &facts, used, now);
        let actions = governor::decide(&s.policy, &facts, used, since_last_discard, can_compress);
        let mut work = Vec::new();
        // Workers are stopped only once their discarded page is gone: a page that is
        // still closing can send one more request and restart its worker.
        let mut stop_workers = Vec::new();
        let mut waiting = Vec::new();
        for id in std::mem::take(&mut s.worker_stops) {
            match s.entries.get(&id) {
                Some(e) if e.discarding => waiting.push(id),
                Some(e) if e.discarded() => {
                    let live: Vec<&str> = s
                        .entries
                        .values()
                        .filter(|other| {
                            other.browser.is_some()
                                && !other.discarding
                                && other.session == Session::Default
                        })
                        .map(|other| other.url.as_str())
                        .collect();
                    stop_workers.extend(s.workers.to_stop_on_discard(&e.url, &live));
                }
                // Closed, or reopened by the user in the meantime.
                _ => {}
            }
        }
        s.worker_stops = waiting;
        for action in actions {
            let id = match action {
                Action::Freeze(id) | Action::Discard(id) => id,
                Action::Compress(bytes) => {
                    if let Some(monitor) = &s.memory {
                        let mut tabs: Vec<(bool, Vec<u32>)> = facts
                            .iter()
                            .filter_map(|f| {
                                let browser = s.entries.get(&f.id)?.browser.as_ref()?;
                                Some((
                                    governor::compressible(&s.policy, f),
                                    frame_renderers(browser),
                                ))
                            })
                            .collect();
                        if let Some(ui) = &s.ui_browser {
                            tabs.push((false, frame_renderers(ui)));
                        }
                        monitor.request_reclaim(bytes, governor::compressible_renderers(&tabs));
                        s.last_compress = Some((now, used.unwrap_or(0), bytes));
                    }
                    continue;
                }
            };
            let Some(entry) = s.entries.get_mut(&id) else {
                continue;
            };
            let Some(browser) = entry.browser.clone() else {
                continue;
            };
            match action {
                Action::Freeze(_) => entry.frozen = true,
                Action::Discard(_) => {
                    entry.discarding = true;
                    s.last_discard = Some(now);
                    // The DevTools session on the UI browser sees the workers of the
                    // default session only; stopping by origin there would hit that
                    // session's worker, not this tab's. Other sessions' workers are
                    // left to Chromium's idle timeout.
                    if entry.session == Session::Default {
                        s.worker_stops.push(id);
                    }
                }
                Action::Compress(_) => {}
            }
            work.push((action, browser));
        }
        Some((work, stop_workers, s.ui_browser.clone()))
    });

    if let Some((work, stop_workers, ui_browser)) = decided {
        let changed = !work.is_empty();
        for (action, browser) in work {
            match action {
                Action::Freeze(tab) => {
                    set_lifecycle_state(&browser, "frozen");
                    emit(EventKind::TabSlept, || Event::TabSlept { tab });
                }
                // Forced close: skips beforeunload, which would block an unattended discard.
                // Tabs with typed input are never discarded (see the governor policy).
                Action::Discard(tab) => {
                    if let Some(host) = browser.host() {
                        host.close_browser(1);
                    }
                    emit(EventKind::TabDiscarded, || Event::TabDiscarded { tab });
                }
                Action::Compress(_) => {}
            }
        }
        if let Some(ui) = &ui_browser {
            for version in &stop_workers {
                devtools(ui, "ServiceWorker.stopWorker", &[("versionId", version)]);
            }
        }
        if changed {
            push_state();
        }
        schedule_governor();
    }
}

/// Executes a command on the UI thread, outside any handler.
fn run(command: Command) {
    let result = match command {
        Command::Subscribe => Ok(()),
        Command::NewTab => new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar()),
        Command::NewPrivateTab => {
            new_tab(NEW_TAB_URL, Open::Private, None).map(|()| focus_address_bar())
        }
        Command::NewPrivateGroup => new_tab(NEW_TAB_URL, Open::Private, None).and_then(|()| {
            let grouped = with_shell(|s| {
                let tab = s.tabs.active().ok_or("no active tab")?;
                new_group(s, tab).map(|()| tab)
            });
            let tab = grouped.as_ref().ok().copied();
            spaces_changed(grouped.map(|_| ()), false)
                .map(|()| {
                    let placed = tab.and_then(|t| {
                        with_shell(|s| s.entries.get(&t).map(|e| (e.group, e.workspace)))
                    });
                    if let Some((Some(group), workspace)) = placed {
                        emit(EventKind::GroupCreated, || Event::GroupCreated {
                            group,
                            workspace,
                        });
                    }
                    focus_address_bar();
                })
                .map_err(|e| format!("cannot make a private group: {e}"))
        }),
        Command::NewTabInGroup { group } => {
            match with_shell(|s| s.spaces.group(group).map(|g| g.private)) {
                Some(private) => {
                    let open = private.map_or(Open::Normal, Open::InPrivateGroup);
                    new_tab(NEW_TAB_URL, open, Some(group)).map(|()| focus_address_bar())
                }
                None => Err(format!("cannot add a tab to group {group}: no such group")),
            }
        }
        Command::OpenTab { url } => new_tab(&url, Open::Normal, None),
        Command::NewContainerTab { container } => {
            new_tab(NEW_TAB_URL, Open::InContainer(container), None).map(|()| focus_address_bar())
        }
        Command::NewContainer => containers_changed(with_shell(|s| s.containers.add().map(|_| ())))
            .map_err(|e| format!("cannot add a container: {e}")),
        Command::RenameContainer { id, name } => {
            containers_changed(with_shell(|s| s.containers.rename(id, &name)))
                .map_err(|e| format!("cannot rename container {id}: {e}"))
        }
        Command::SetContainerColor { id, color } => {
            containers_changed(with_shell(|s| s.containers.recolor(id, color)))
                .map_err(|e| format!("cannot recolor container {id}: {e}"))
        }
        Command::DeleteContainer { id } => delete_container(id),
        Command::SetWorkspaceContainer { id, container } => {
            let bound = with_shell(|s| {
                if let Some(c) = container {
                    s.containers.bindable(c, &passwords::unlocked_keyrings(s))?;
                }
                s.spaces.set_container(id, container)
            });
            spaces_changed(bound, true)
                .map_err(|e| format!("cannot set the container of workspace {id}: {e}"))
        }
        Command::DismissNotice => {
            with_shell(|s| s.notice = None);
            push_state();
            Ok(())
        }
        Command::CloseTab { id } => {
            close_tab(id);
            Ok(())
        }
        Command::Activate { id, focus } => {
            activate(id, focus);
            Ok(())
        }
        Command::SetPinned { id, pinned } => {
            // Pinned tabs stay at the start of the list: a newly pinned tab joins the
            // end of that block, an unpinned one leads the rest.
            let found = with_shell(|s| {
                let entry = s.entries.get_mut(&id)?;
                entry.pinned = pinned;
                // Pinned tabs are listed apart, never in a group.
                if pinned {
                    entry.group = None;
                }
                let entries = &s.entries;
                s.spaces
                    .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
                let first_unpinned = s
                    .tabs
                    .ids()
                    .iter()
                    .copied()
                    .find(|&t| t != id && s.entries.get(&t).is_some_and(|e| !e.pinned));
                s.tabs.move_before(id, first_unpinned);
                Some(())
            });
            match found {
                Some(()) => {
                    push_state();
                    emit(EventKind::TabPinned, || Event::TabPinned {
                        tab: id,
                        pinned,
                    });
                    Ok(())
                }
                None => Err(format!("cannot pin tab {id}: no such tab")),
            }
        }
        Command::MoveTab {
            id,
            before,
            workspace,
            group,
        } => match with_shell(|s| move_tab(s, id, before, workspace, group)) {
            Ok(left_screen) => {
                if let Some(to) = with_shell(|s| s.entries.get(&id).map(|e| e.workspace)) {
                    emit(EventKind::TabMoved, || Event::TabMoved {
                        tab: id,
                        before,
                        workspace: to,
                        group,
                    });
                }
                // The active tab went to another workspace: show one of this workspace.
                if left_screen {
                    show_workspace(with_shell(|s| s.active_workspace), true)
                } else {
                    push_state();
                    Ok(())
                }
            }
            Err(e) => {
                push_state();
                Err(format!("cannot move tab {id}: {e}"))
            }
        },
        Command::NextTab | Command::PreviousTab => {
            let step = if command == Command::NextTab { 1 } else { -1 };
            // Cycle through the tabs of the workspace on screen only.
            let next = with_shell(|s| {
                let ids = workspace_tabs(s, s.active_workspace);
                tabs::step_in(&ids, s.tabs.active(), step)
            });
            if let Some(id) = next {
                activate(id, true);
            }
            Ok(())
        }
        Command::NewWorkspace => {
            let added = with_shell(|s| {
                let id = s.spaces.add_workspace()?;
                s.active_workspace = id;
                Ok::<_, String>(id)
            });
            match added {
                Ok(workspace) => {
                    save_settings();
                    emit(EventKind::WorkspaceCreated, || Event::WorkspaceCreated {
                        workspace,
                    });
                    emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                        workspace,
                    });
                    new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar())
                }
                Err(e) => Err(format!("cannot add a workspace: {e}")),
            }
        }
        Command::NewContainerWorkspace { container } => {
            let added = with_shell(|s| {
                s.containers
                    .bindable(container, &passwords::unlocked_keyrings(s))?;
                let (name, color) = s
                    .containers
                    .get(container)
                    .map(|c| (c.name.clone(), c.color))
                    .ok_or_else(|| format!("no container {container}"))?;
                let id = s.spaces.add_workspace()?;
                let icon = s
                    .spaces
                    .workspaces()
                    .iter()
                    .find(|w| w.id == id)
                    .map(|w| w.icon)
                    .ok_or_else(|| format!("workspace {id} vanished"))?;
                s.spaces.rename_workspace(id, &name)?;
                s.spaces.style_workspace(id, icon, color)?;
                s.spaces.set_container(id, Some(container))?;
                s.active_workspace = id;
                Ok::<_, String>(id)
            });
            match added {
                Ok(workspace) => {
                    save_settings();
                    emit(EventKind::WorkspaceCreated, || Event::WorkspaceCreated {
                        workspace,
                    });
                    emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                        workspace,
                    });
                    // The workspace's container makes this tab a container tab.
                    new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar())
                }
                Err(e) => Err(format!(
                    "cannot add a workspace for container {container}: {e}"
                )),
            }
        }
        Command::SwitchWorkspace { id, focus } => {
            let (known, switched) = with_shell(|s| {
                let known = s.spaces.has_workspace(id);
                let switched = known && s.active_workspace != id;
                if known {
                    s.active_workspace = id;
                }
                (known, switched)
            });
            if switched {
                emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                    workspace: id,
                });
            }
            if known {
                show_workspace(id, focus)
            } else {
                Err(format!(
                    "cannot switch to workspace {id}: no such workspace"
                ))
            }
        }
        Command::SwitchWorkspaceAt { index } => {
            match with_shell(|s| s.spaces.workspaces().get(index).map(|w| w.id)) {
                Some(id) => {
                    post(Command::SwitchWorkspace { id, focus: true });
                    Ok(())
                }
                // Alt+digit beyond the last workspace does nothing, like Ctrl+9 with few tabs.
                None => Ok(()),
            }
        }
        Command::RenameWorkspace { id, name } => {
            spaces_changed(with_shell(|s| s.spaces.rename_workspace(id, &name)), true)
                .map(|()| {
                    if let Some(name) = with_shell(|s| workspace_name(s, id)) {
                        emit(EventKind::WorkspaceRenamed, || Event::WorkspaceRenamed {
                            workspace: id,
                            name,
                        });
                    }
                })
                .map_err(|e| format!("cannot rename workspace {id}: {e}"))
        }
        Command::DeleteWorkspace { id } => {
            let removed = with_shell(|s| {
                s.spaces.remove_workspace(id)?;
                let tabs = workspace_tabs(s, id);
                let shown = s.active_workspace == id;
                if shown {
                    s.active_workspace = s.spaces.first();
                }
                Ok::<_, String>((tabs, shown.then_some(s.active_workspace)))
            });
            match removed {
                Ok((tabs, switch_to)) => {
                    save_settings();
                    emit(EventKind::WorkspaceDeleted, || Event::WorkspaceDeleted {
                        workspace: id,
                    });
                    if let Some(workspace) = switch_to {
                        emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                            workspace,
                        });
                    }
                    // Show another workspace first, so closing the tabs never leaves the
                    // window without a tab on screen.
                    let shown = switch_to.map_or(Ok(()), |w| show_workspace(w, true));
                    for tab in tabs {
                        close_tab(Some(tab));
                    }
                    push_state();
                    shown
                }
                Err(e) => Err(format!("cannot delete workspace {id}: {e}")),
            }
        }
        Command::MoveWorkspace { id, before } => {
            spaces_changed(with_shell(|s| s.spaces.move_workspace(id, before)), true)
                .map(|()| {
                    emit(EventKind::WorkspaceMoved, || Event::WorkspaceMoved {
                        workspace: id,
                        before,
                    })
                })
                .map_err(|e| format!("cannot move workspace {id}: {e}"))
        }
        Command::StyleWorkspace { id, icon, color } => spaces_changed(
            with_shell(|s| s.spaces.style_workspace(id, icon, color)),
            true,
        )
        .map(|()| {
            emit(EventKind::WorkspaceStyled, || Event::WorkspaceStyled {
                workspace: id,
                icon: wire_name(icon),
                color: wire_name(color),
            })
        })
        .map_err(|e| format!("cannot restyle workspace {id}: {e}")),
        Command::NewGroup { tab } => spaces_changed(with_shell(|s| new_group(s, tab)), false)
            .map(|()| {
                let placed = with_shell(|s| s.entries.get(&tab).map(|e| (e.group, e.workspace)));
                if let Some((Some(group), workspace)) = placed {
                    emit(EventKind::GroupCreated, || Event::GroupCreated {
                        group,
                        workspace,
                    });
                }
            })
            .map_err(|e| format!("cannot group tab {tab}: {e}")),
        Command::RenameGroup { id, name } => {
            spaces_changed(with_shell(|s| s.spaces.rename_group(id, &name)), false)
                .map(|()| {
                    if let Some(name) = with_shell(|s| group_name(s, id)) {
                        emit(EventKind::GroupRenamed, || Event::GroupRenamed {
                            group: id,
                            name,
                        });
                    }
                })
                .map_err(|e| format!("cannot rename group {id}: {e}"))
        }
        Command::SetGroupColor { id, color } => {
            spaces_changed(with_shell(|s| s.spaces.color_group(id, color)), false)
                .map(|()| {
                    emit(EventKind::GroupRecoloured, || Event::GroupRecoloured {
                        group: id,
                        color: wire_name(color),
                    })
                })
                .map_err(|e| format!("cannot recolor group {id}: {e}"))
        }
        Command::SetGroupCollapsed { id, collapsed } => spaces_changed(
            with_shell(|s| s.spaces.collapse_group(id, collapsed)),
            false,
        )
        .map(|()| {
            emit(EventKind::GroupCollapsed, || Event::GroupCollapsed {
                group: id,
                collapsed,
            })
        })
        .map_err(|e| format!("cannot collapse group {id}: {e}")),
        Command::MoveGroup {
            id,
            before,
            workspace,
        } => match with_shell(|s| move_group(s, id, before, workspace)) {
            Ok(left_screen) => {
                if let Some(to) = with_shell(|s| s.spaces.group(id).map(|g| g.workspace)) {
                    emit(EventKind::GroupMoved, || Event::GroupMoved {
                        group: id,
                        before,
                        workspace: to,
                    });
                }
                // The active tab went to another workspace: show one of this workspace.
                if left_screen {
                    show_workspace(with_shell(|s| s.active_workspace), true)
                } else {
                    push_state();
                    Ok(())
                }
            }
            Err(e) => {
                push_state();
                Err(format!("cannot move group {id}: {e}"))
            }
        },
        Command::Ungroup { id } => spaces_changed(
            with_shell(|s| {
                s.spaces.remove_group(id)?;
                for entry in s.entries.values_mut().filter(|e| e.group == Some(id)) {
                    entry.group = None;
                }
                Ok(())
            }),
            false,
        )
        .map(|()| {
            emit(EventKind::GroupDissolved, || Event::GroupDissolved {
                group: id,
            })
        })
        .map_err(|e| format!("cannot ungroup {id}: {e}")),
        Command::CloseGroup { id } => {
            let members: Vec<TabId> = with_shell(|s| {
                s.tabs
                    .ids()
                    .iter()
                    .copied()
                    .filter(|t| s.entries.get(t).is_some_and(|e| e.group == Some(id)))
                    .collect()
            });
            if members.is_empty() {
                Err(format!("cannot close group {id}: no such group"))
            } else {
                for tab in members {
                    close_tab(Some(tab));
                }
                emit(EventKind::GroupClosed, || Event::GroupClosed { group: id });
                Ok(())
            }
        }
        Command::SplitWith { id } => {
            let ok = with_shell(|s| {
                let active = s.tabs.active()?;
                (active != id && s.entries.contains_key(&id)).then(|| s.split = Some(id))
            });
            match ok {
                Some(()) => {
                    let active = with_shell(|s| s.tabs.active());
                    if let Some(active) = active {
                        // The split tab may be frozen or discarded: bring it back first.
                        wake(id);
                        activate(active, true);
                        emit(EventKind::SplitOpened, || Event::SplitOpened {
                            left: active,
                            right: id,
                        });
                    }
                    Ok(())
                }
                None => Err(format!("cannot split with tab {id}")),
            }
        }
        Command::DragSplit { screen_x } => drag_split(screen_x).map(|()| {
            emit(EventKind::SplitResized, || Event::SplitResized {
                // The ratio is clamped to [MIN_SPLIT, 1 - MIN_SPLIT].
                percent: (with_shell(|s| s.split_ratio).unwrap_or(0.5) * 100.0).round() as u32,
            })
        }),
        Command::ToggleDevTools => toggle_devtools(),
        Command::CloseDevTools => devtools_allowed().map(|()| slide_devtools_out()),
        Command::SetDockSide { side } => devtools_allowed().map(|()| {
            set_dock_side(side);
            push_state();
            save_settings();
        }),
        Command::DragDock { screen } => devtools_allowed()
            .and_then(|()| drag_dock(screen))
            .map(|()| save_dock_later()),
        Command::CloseSplit => {
            let (active, was_split) = with_shell(|s| (s.tabs.active(), s.split.take().is_some()));
            if let Some(active) = active {
                activate(active, true);
            }
            if was_split {
                emit(EventKind::SplitClosed, || Event::SplitClosed {});
            }
            Ok(())
        }
        Command::Navigate { input } => with_shell(|s| {
            let engine = default_engine(s);
            let template = Template::parse(engine.search_url)
                .map_err(|e| format!("cannot search with {}: the search URL {e}", engine.name))?;
            omnibox::resolve(&input, template, &s.custom_engines).map_err(|refused| {
                // Shown to the user: the input is neither opened nor searched. The input
                // itself is not repeated, in the notice or in the log.
                let message = refused.to_string();
                s.notice = Some(format!("{}{}.", message[..1].to_uppercase(), &message[1..]));
                format!("address bar input refused: {message}")
            })
        })
        .inspect_err(|_| push_state())
        .map(|resolved| {
            if let Some(url) = resolved {
                with_active_browser(|b| {
                    if let Some(frame) = b.main_frame() {
                        frame.load_url(Some(&CefString::from(url.as_str())));
                    }
                });
                focus_active_tab();
            }
        }),
        Command::Back => {
            with_active_browser(|b| b.go_back());
            Ok(())
        }
        Command::Forward => {
            with_active_browser(|b| b.go_forward());
            Ok(())
        }
        Command::Reload => {
            with_active_browser(|b| b.reload());
            Ok(())
        }
        Command::Stop => {
            with_active_browser(|b| b.stop_load());
            Ok(())
        }
        Command::FocusFind => {
            let (view, subscriber) = with_shell(|s| (s.ui_view.clone(), s.subscriber.clone()));
            if let Some(view) = view {
                View::from(&view).request_focus();
            }
            if let Some(subscriber) = subscriber {
                send(&subscriber, r#"{"type":"focus-find"}"#);
            }
            Ok(())
        }
        Command::Find {
            text,
            forward,
            next,
        } => {
            if text.is_empty() {
                with_active_browser(|b| {
                    if let Some(host) = b.host() {
                        host.stop_finding(1);
                    }
                });
                with_shell(|s| s.find = None);
                push_state();
                end_search();
            } else {
                with_active_browser(|b| {
                    if let Some(host) = b.host() {
                        let text = CefString::from(text.as_str());
                        host.find(Some(&text), i32::from(forward), 0, i32::from(next));
                    }
                });
                let started = with_shell(|s| {
                    let active = s.tabs.active()?;
                    (s.searching != Some(active)).then(|| {
                        s.searching = Some(active);
                        active
                    })
                });
                if let Some(tab) = started {
                    emit(EventKind::FindStarted, || Event::FindStarted { tab });
                }
            }
            Ok(())
        }
        Command::StopFind => {
            with_active_browser(|b| {
                if let Some(host) = b.host() {
                    host.stop_finding(1);
                }
            });
            with_shell(|s| s.find = None);
            push_state();
            end_search();
            Ok(())
        }
        Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
            let target = with_shell(|s| {
                let entry = s.entries.get_mut(&s.tabs.active()?)?;
                let level = match command {
                    Command::ZoomIn => zoom::step(entry.zoom, true)?,
                    Command::ZoomOut => zoom::step(entry.zoom, false)?,
                    _ => 0.0,
                };
                entry.zoom = level;
                Some((entry.browser.clone()?, level))
            });
            if let Some((browser, level)) = target {
                if let Some(host) = browser.host() {
                    host.set_zoom_level(level);
                }
                push_state();
                if let Some(tab) = tab_of(&browser) {
                    emit(EventKind::NavigationZoomChanged, || {
                        Event::NavigationZoomChanged {
                            tab,
                            // Bounded by the largest zoom step (500 %).
                            percent: zoom::percent(level).round() as u32,
                        }
                    });
                }
            }
            Ok(())
        }
        // In the session it was closed in: a container tab goes back to its container.
        Command::ReopenClosedTab => match with_shell(|s| s.closed.pop()) {
            Some((url, session)) => new_tab(&url, Open::FromOpener(session), None),
            None => Ok(()),
        },
        Command::SetMuted { id, muted } => {
            let browser = with_shell(|s| {
                let entry = s.entries.get_mut(&id)?;
                entry.muted = muted;
                Some(entry.browser.clone())
            });
            match browser {
                Some(browser) => {
                    if let Some(host) = browser.and_then(|b| b.host()) {
                        host.set_audio_muted(i32::from(muted));
                    }
                    push_state();
                    emit(EventKind::TabMuted, || Event::TabMuted { tab: id, muted });
                    Ok(())
                }
                None => Err(format!("cannot mute tab {id}: no such tab")),
            }
        }
        Command::MinimizeWindow => match with_shell(|s| s.window.clone()) {
            Some(window) => {
                window.minimize();
                Ok(())
            }
            None => Err("cannot minimize: the window is not ready".to_string()),
        },
        Command::ToggleMaximizeWindow => match with_shell(|s| s.window.clone()) {
            Some(window) if window.is_maximized() == 1 => {
                window.restore();
                Ok(())
            }
            Some(window) => {
                window.maximize();
                Ok(())
            }
            None => Err("cannot maximize: the window is not ready".to_string()),
        },
        Command::CloseWindow => match with_shell(|s| s.window.clone()) {
            Some(window) => {
                window.close();
                Ok(())
            }
            None => Err("cannot close: the window is not ready".to_string()),
        },
        Command::SetCompact { compact } => {
            let (view, window) = with_shell(|s| {
                s.compact = compact;
                (s.ui_view.clone(), s.window.clone())
            });
            // The UI view's preferred width depends on `compact`; relayout to apply it.
            if let Some(view) = view {
                View::from(&view).invalidate_layout();
            }
            if let Some(window) = window {
                window.layout();
            }
            push_state();
            save_settings();
            emit(EventKind::WindowCompactChanged, || {
                Event::WindowCompactChanged { compact }
            });
            Ok(())
        }
        Command::SetAddressBar { position } => {
            with_shell(|s| s.address_bar = position);
            ensure_top_bar();
            apply_layout();
            settings_changed(Setting::AddressBar)
        }
        Command::SetSidebarSide { side } => {
            with_shell(|s| s.sidebar_side = side);
            apply_layout();
            settings_changed(Setting::SidebarSide)
        }
        Command::AnswerPrompt { id, accept, text } => answer_prompt(id, accept, &text),
        Command::Suggest { input } => {
            with_shell(|s| {
                let open: Vec<(TabId, &str, &str)> = s
                    .tabs
                    .ids()
                    .iter()
                    .filter_map(|id| {
                        // Private pages are never suggested, not even as open tabs.
                        s.entries
                            .get(id)
                            .filter(|e| e.session.records_history())
                            .map(|e| (*id, e.url.as_str(), e.title.as_str()))
                    })
                    .collect();
                let found = history::suggest(&s.history, &open, &input, MAX_SUGGESTIONS);
                s.suggestions = found
                    .into_iter()
                    .map(|f| UiSuggestion {
                        kind: if f.tab.is_some() {
                            SuggestionKind::Tab
                        } else {
                            SuggestionKind::History
                        },
                        url: f.url,
                        title: f.title,
                        tab: f.tab,
                    })
                    .collect();
            });
            ask_for_suggestions(&input);
            push_state();
            Ok(())
        }
        Command::SetTheme { light } => {
            LIGHT_THEME.store(light, Ordering::Relaxed);
            let (window, content, masks) =
                with_shell(|s| (s.window.clone(), s.content.clone(), s.corner_masks.clone()));
            if let Some(window) = window {
                View::from(&window).set_background_color(background());
            }
            if let Some(content) = content {
                View::from(&content).set_background_color(background());
            }
            for mask in masks {
                let button = mask.overlay.contents_view().and_then(|v| v.as_button());
                if let Some(button) = button.and_then(|b| b.as_label_button()) {
                    paint_corner(&button, mask.corner);
                }
            }
            let (panels, dock_masks, devtools) = with_shell(|s| {
                let d = &s.dock;
                let panels: Vec<View> = [&s.stage, &d.spacer, &d.panel, &d.column]
                    .into_iter()
                    .filter_map(|p| p.as_ref().map(View::from))
                    .collect();
                let devtools: Vec<Browser> = s
                    .entries
                    .values()
                    .filter_map(|e| e.devtools_browser.clone())
                    .collect();
                (panels, d.masks.clone(), devtools)
            });
            for panel in panels {
                panel.set_background_color(background());
            }
            for (corner, mask) in dock_masks {
                let button = mask.contents_view().and_then(|v| v.as_button());
                if let Some(button) = button.and_then(|b| b.as_label_button()) {
                    paint_corner(&button, corner);
                }
            }
            for browser in &devtools {
                theme_devtools(browser);
            }
            push_state();
            save_settings();
            emit(EventKind::WindowThemeChanged, || {
                Event::WindowThemeChanged { light }
            });
            Ok(())
        }
        Command::SetFollowSystemTheme { follow } => {
            with_shell(|s| s.follow_system = follow);
            settings_changed(Setting::FollowSystemTheme)
        }
        Command::SetSettingsOpen { open } => {
            show_settings(open);
            Ok(())
        }
        Command::SetSearchEngine { engine } => {
            if with_shell(|s| search::engine(engine, &s.custom_engines).is_some()) {
                with_shell(|s| s.search = engine);
                settings_changed(Setting::SearchEngine)
            } else {
                Err(format!(
                    "cannot search with {engine:?}: there is no such engine"
                ))
            }
        }
        Command::SaveSearchEngine {
            id,
            name,
            search_url,
            suggest_url,
            keyword,
        } => with_shell(|s| {
            search::saved(
                &s.custom_engines,
                id,
                name,
                search_url,
                suggest_url,
                keyword,
            )
            .map(|engines| s.custom_engines = engines)
            .map_err(|e| format!("cannot save the search engine: {e}"))
        })
        .and_then(|()| settings_changed(Setting::SearchEngines)),
        Command::RemoveSearchEngine { id } => {
            let removed = with_shell(|s| {
                let before = s.custom_engines.len();
                s.custom_engines.retain(|e| e.id != id);
                if s.search == EngineId::Custom(CustomRef { custom: id }) {
                    s.search = EngineId::default();
                }
                s.custom_engines.len() < before
            });
            if removed {
                settings_changed(Setting::SearchEngines)
            } else {
                Err(format!(
                    "cannot remove search engine {id}: there is no such engine"
                ))
            }
        }
        Command::SetRemoteSuggestions { enabled } => {
            let request = with_shell(|s| {
                s.remote_suggestions = enabled;
                if enabled {
                    return None;
                }
                s.suggestions.retain(|x| x.kind != SuggestionKind::Search);
                s.suggest_pending.take().and_then(|p| p.request)
            });
            if let Some(request) = request {
                request.cancel();
            }
            settings_changed(Setting::RemoteSuggestions)
        }
        Command::SetAdBlocking { enabled } => {
            with_shell(|s| s.ad_blocking = enabled);
            shield::set_enabled(enabled);
            settings_changed(Setting::AdBlocking)
        }
        Command::SetFilterList { list, enabled } => {
            let lists = with_shell(|s| {
                s.filter_lists.retain(|l| *l != list);
                if enabled {
                    s.filter_lists.push(list);
                }
                s.filter_lists.clone()
            });
            shield::configure(lists);
            settings_changed(Setting::FilterLists)
        }
        Command::UpdateFilterLists => {
            shield::update_now();
            Ok(())
        }
        Command::SetSiteAllowed { allowed } => {
            let active = with_shell(|s| {
                let id = s.tabs.active()?;
                s.entries
                    .get(&id)
                    .map(|e| (e.url.clone(), e.browser.clone()))
            });
            match active.and_then(|(url, browser)| Some((shield::site(&url)?, browser))) {
                Some((site, browser)) => {
                    shield::set_site_allowed(&site, allowed);
                    // Rules already applied to the page stay until it loads again.
                    if let Some(browser) = browser {
                        browser.reload();
                    }
                    push_state();
                    Ok(())
                }
                None => {
                    Err("the active tab shows no web page whose site could be allowed".to_string())
                }
            }
        }
        Command::SetDownloadDir { path } => match path.map(std::path::PathBuf::from) {
            Some(dir) if !dir.is_absolute() => Err(format!(
                "cannot save downloads in {}: not an absolute path",
                dir.display()
            )),
            custom => {
                let dir = match &custom {
                    Some(dir) => Some(dir.clone()),
                    None => download_directory()
                        .map_err(|e| {
                            eprintln!(
                                "warning: no download directory ({e}); downloads are disabled"
                            )
                        })
                        .ok(),
                };
                with_shell(|s| {
                    s.custom_download_dir = custom;
                    s.download_dir = dir;
                });
                settings_changed(Setting::DownloadDir)
            }
        },
        Command::SetMemoryBudget { mib } => set_memory_budget(mib),
        Command::CancelDownload { id } => {
            match with_shell(|s| {
                s.downloads
                    .iter_mut()
                    .find(|d| d.id == id)
                    .map(|d| d.cancel.take())
            }) {
                Some(Some(callback)) => {
                    callback.cancel();
                    Ok(())
                }
                Some(None) => Err(format!("cannot cancel download {id}: it is not running")),
                None => Err(format!("cannot cancel download {id}: no such download")),
            }
        }
        Command::ShowDownloads => match with_shell(|s| s.download_dir.clone()) {
            Some(dir) => open_directory(&dir),
            None => Err("cannot show downloads: no download directory".to_string()),
        },
        Command::Home => with_shell(|s| match s.search {
            EngineId::Builtin(engine) => Ok(engine.home_url().to_string()),
            EngineId::Custom(_) => {
                let engine = default_engine(s);
                Template::parse(engine.search_url)
                    .map(|t| format!("{}/", t.origin()))
                    .map_err(|e| {
                        format!(
                            "cannot open the start page of {}: the search URL {e}",
                            engine.name
                        )
                    })
            }
        })
        .map(|home| {
            with_active_browser(|b| {
                if let Some(frame) = b.main_frame() {
                    frame.load_url(Some(&CefString::from(home.as_str())));
                }
            });
            focus_active_tab();
        }),
        Command::FocusAddressBar => {
            focus_address_bar();
            Ok(())
        }
        Command::RunAction { action } => run_action(action),
        Command::Gesture { gesture, clipboard } => {
            match gesture {
                Gesture::SidebarEmptyMiddleClick => {
                    emit(EventKind::GestureSidebarEmptyMiddleClick, || {
                        Event::GestureSidebarEmptyMiddleClick {}
                    })
                }
                Gesture::SidebarEmptyDoubleClick => {
                    emit(EventKind::GestureSidebarEmptyDoubleClick, || {
                        Event::GestureSidebarEmptyDoubleClick {}
                    })
                }
            }
            match with_shell(|s| s.gestures.action(gesture)) {
                Some(actions::Action::OpenTabFromClipboard) => {
                    open_tab_from_clipboard(clipboard.as_deref())
                }
                Some(action) => run_action(action),
                None => Ok(()),
            }
        }
        Command::RecordShortcut { action } => {
            with_shell(|s| {
                s.recording = action;
                s.shortcut_notice = None;
            });
            push_state();
            Ok(())
        }
        Command::BindShortcut {
            action,
            chord,
            replace,
        } => match chord.parse::<Chord>() {
            Ok(chord) => bind_shortcut(action, chord, replace),
            Err(e) => Err(format!("cannot bind a shortcut to {action:?}: {e}")),
        },
        Command::UnbindShortcut { action, chord } => match chord.parse::<Chord>() {
            Ok(chord) => {
                with_shell(|s| {
                    s.keymap.unbind(action, chord);
                    s.shortcut_notice = None;
                });
                settings_changed(Setting::Shortcuts)
            }
            Err(e) => Err(format!("cannot unbind a shortcut of {action:?}: {e}")),
        },
        Command::ResetShortcuts { action } => {
            with_shell(|s| {
                s.keymap.reset(action);
                s.shortcut_notice = None;
            });
            settings_changed(Setting::Shortcuts)
        }
        Command::SetGesture { gesture, action } => {
            with_shell(|s| s.gestures.set(gesture, action));
            settings_changed(Setting::Gestures)
        }
        Command::OpenMenu {
            target,
            x,
            y,
            top_bar,
        } => open_ui_menu(target, x, y, top_bar),
        Command::ChooseMenuItem { menu, item } => choose_menu_item(menu, item),
        Command::CloseMenu { menu, refocus } => {
            close_menu(menu, refocus);
            Ok(())
        }
        Command::LayoutMenu { menu, root, subs } => layout_menu(menu, root, &subs),
        Command::ShowSurface { token, veil } => {
            show_surface(token, veil.as_deref());
            Ok(())
        }
        Command::SurfaceDrawn { token } => {
            hide_veil(Some(token));
            Ok(())
        }
        Command::ReleaseSurface { token } => {
            release_surface(token);
            Ok(())
        }
        Command::PlaceDropdown { area } => place_dropdown(area),
        Command::OpenSiteCard {
            card,
            anchor,
            field,
            top_bar,
        } => open_site_card(card, anchor, field, top_bar),
        Command::CloseSiteCard { card, refocus } => {
            close_site_card(card, refocus);
            Ok(())
        }
        Command::LayoutSiteCard { card, size } => layout_site_card(card, size),
        Command::ClearSiteData { card } => clear_site_data(card),
        Command::SiteCardAction {
            card,
            section,
            key,
            on,
        } => card_action(card, &section, &key, on),
        Command::DeleteCookie { card, index } => delete_card_cookie(card, index),
        Command::ClearSiteStorage { card, storage } => clear_card_storage(card, storage),
        Command::CopyCertificate { card, index } => copy_card_certificate(card, index),
        Command::PasswordCard { token, action } => passwords::card_action(token, action),
        Command::LayoutPasswordCard { token, size } => passwords::layout_card(token, size),
        Command::Passwords { action } => passwords::run_settings(action),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
    }
}

/// The default search engine. Settings are sanitized when loaded and removing the
/// default engine resets it, so the lookup fails only on a bug; that is reported and
/// the built-in default is used.
fn default_engine(s: &Shell) -> search::Engine<'_> {
    search::engine(s.search, &s.custom_engines).unwrap_or_else(|| {
        eprintln!(
            "error: the default search engine {:?} is missing; searching with {}",
            s.search,
            SearchEngine::default().name()
        );
        search::builtin(SearchEngine::default())
    })
}

/// Whether the active tab belongs to a private session, where nothing typed is ever
/// sent for remote suggestions. Checked before every remote suggestion request (see
/// `ask_for_suggestions`); with no active tab, input is treated as private.
fn active_tab_is_private(s: &Shell) -> bool {
    s.tabs
        .active()
        .and_then(|id| s.entries.get(&id))
        .is_none_or(|e| e.session.private_id().is_some())
}

/// Supersedes any remote suggestion request and, when remote suggestions are on and
/// `input` may be sent (`suggest::request`), schedules a request for it after the
/// debounce delay.
fn ask_for_suggestions(input: &str) {
    let (superseded, scheduled) = with_shell(|s| {
        s.suggest_generation += 1;
        let superseded = s.suggest_pending.take().and_then(|p| p.request);
        if !s.remote_suggestions {
            return (superseded, None);
        }
        let private = active_tab_is_private(s);
        let Some(ask) = suggest::request(input, private, default_engine(s), &s.custom_engines)
        else {
            return (superseded, None);
        };
        let pending = PendingSuggest {
            generation: s.suggest_generation,
            url: ask.url,
            query: ask.query.to_string(),
            search_url: ask.search_url.to_string(),
            request: None,
        };
        s.suggest_pending = Some(pending);
        (superseded, Some(s.suggest_generation))
    });
    // Cancelled outside the borrow: cancelling completes the request at once.
    if let Some(request) = superseded {
        request.cancel();
    }
    if let Some(generation) = scheduled {
        let mut task = SuggestTask::new(generation, false);
        if post_delayed_task(ThreadId::UI, Some(&mut task), suggest::DEBOUNCE_MS) != 1 {
            eprintln!("error: cannot schedule a search suggestion request");
        }
    }
}

/// Sends the request for `generation` once the debounce delay is over, unless newer
/// input superseded it.
fn send_suggestion_request(generation: u64) {
    let url = with_shell(|s| {
        s.suggest_pending
            .as_ref()
            .filter(|p| p.generation == generation && p.request.is_none())
            .map(|p| p.url.clone())
    });
    let Some(url) = url else { return };
    match suggest::fetch(&url, generation, suggestions_arrived) {
        Ok(request) => {
            let finished = with_shell(|s| match s.suggest_pending.as_mut() {
                Some(p) if p.generation == generation => {
                    p.request = Some(request);
                    None
                }
                _ => Some(request),
            });
            // Already answered or superseded while starting.
            if let Some(request) = finished {
                request.cancel();
                return;
            }
            let mut task = SuggestTask::new(generation, true);
            if post_delayed_task(ThreadId::UI, Some(&mut task), suggest::TIMEOUT_MS) != 1 {
                eprintln!("error: cannot schedule the search suggestion timeout");
            }
        }
        Err(e) => {
            with_shell(|s| s.suggest_pending = None);
            eprintln!("warning: no search suggestions: {e}");
        }
    }
}

/// Gives up the request for `generation` if it is still running.
fn suggestion_timeout(generation: u64) {
    let request = with_shell(|s| {
        if s.suggest_pending
            .as_ref()
            .is_some_and(|p| p.generation == generation)
        {
            s.suggest_pending.take().and_then(|p| p.request)
        } else {
            None
        }
    });
    if let Some(request) = request {
        eprintln!(
            "warning: the search engine did not suggest anything within {} ms",
            suggest::TIMEOUT_MS
        );
        request.cancel();
    }
}

/// Shows the engine's suggestions after the local ones, if they answer the current input.
fn suggestions_arrived(generation: u64, outcome: suggest::Outcome) {
    let pending = with_shell(|s| {
        if s.suggest_pending
            .as_ref()
            .is_some_and(|p| p.generation == generation)
        {
            s.suggest_pending.take()
        } else {
            None
        }
    });
    // Superseded, timed out or turned off: nobody waits for this answer.
    let Some(pending) = pending else { return };
    let found = outcome.and_then(|body| suggest::parse(&body, &pending.query));
    let template = Template::parse(&pending.search_url).map_err(|e| format!("the search URL {e}"));
    match found.and_then(|found| template.map(|t| (found, t))) {
        Ok((found, template)) => {
            with_shell(|s| {
                let room = MAX_ALL_SUGGESTIONS.saturating_sub(s.suggestions.len());
                s.suggestions
                    .extend(found.into_iter().take(room).map(|text| UiSuggestion {
                        kind: SuggestionKind::Search,
                        url: template.expand(&text),
                        title: text,
                        tab: None,
                    }));
            });
            push_state();
        }
        Err(e) => eprintln!("warning: no search suggestions: {e}"),
    }
}

wrap_task! {
    struct SuggestTask {
        generation: u64,
        timeout: bool,
    }

    impl Task {
        fn execute(&self) {
            if self.timeout {
                suggestion_timeout(self.generation);
            } else {
                send_suggestion_request(self.generation);
            }
        }
    }
}

/// Runs a bindable action. The clipboard action needs the text a gesture supplies
/// (`Command::Gesture`) and is refused here.
fn run_action(action: actions::Action) -> Result<(), String> {
    match (action, action.command()) {
        (_, Some(command)) => {
            run(command);
            Ok(())
        }
        (actions::Action::ToggleCompact, None) => {
            let compact = with_shell(|s| !s.compact);
            run(Command::SetCompact { compact });
            Ok(())
        }
        (actions::Action::NewContainerTab, None) => {
            perform_in_ui(MenuAction::ContainerPicker, None, None);
            Ok(())
        }
        (other, None) => Err(format!(
            "cannot run {other:?} without a gesture: it needs the clipboard"
        )),
    }
}

/// Opens the clipboard's text in a new tab if it is a web address (see
/// `omnibox::clipboard_url`), otherwise a blank tab with the address bar focused. The
/// text is never logged, not even in errors.
fn open_tab_from_clipboard(clipboard: Option<&str>) -> Result<(), String> {
    match clipboard.and_then(omnibox::clipboard_url) {
        Some(url) => new_tab(&url, Open::Normal, None)
            .map_err(|_| "cannot open the clipboard's address in a new tab".to_string()),
        None => new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar()),
    }
}

/// Binds a recorded or chosen chord, or keeps the reason it was not bound for the
/// settings to show (which is not an error: the user is told there).
fn bind_shortcut(action: actions::Action, chord: Chord, replace: bool) -> Result<(), String> {
    let bound = with_shell(|s| {
        s.recording = None;
        let result = s.keymap.bind(action, chord, replace);
        s.shortcut_notice = match &result {
            Ok(()) => None,
            Err(BindError::Conflict(other)) => Some(UiShortcutNotice {
                action,
                chord: chord.to_string(),
                conflict: Some(*other),
                reason: None,
            }),
            Err(BindError::Refused(why)) => Some(UiShortcutNotice {
                action,
                chord: chord.to_string(),
                conflict: None,
                reason: Some(why.clone()),
            }),
        };
        result.is_ok()
    });
    if bound {
        settings_changed(Setting::Shortcuts)
    } else {
        push_state();
        Ok(())
    }
}

fn focus_active_tab() {
    let view = with_shell(|s| {
        let id = s.tabs.active()?;
        s.entries.get(&id).and_then(|e| e.view.clone())
    });
    if let Some(view) = view {
        View::from(&view).request_focus();
    }
}

fn focus_address_bar() {
    let (view, subscriber) = with_shell(|s| {
        let top_bar = s
            .top_bar
            .clone()
            .filter(|_| s.address_bar == AddressBar::Top);
        (top_bar.or_else(|| s.ui_view.clone()), s.subscriber.clone())
    });
    if let Some(view) = view {
        View::from(&view).request_focus();
    }
    if let Some(subscriber) = subscriber {
        send(&subscriber, r#"{"type":"focus-address-bar"}"#);
    }
}

/// Posts a command to run as its own UI-thread task.
fn post(command: Command) {
    let mut task = CommandTask::new(command);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post a browser command to the UI thread");
    }
}

fn send(subscriber: &Arc<Mutex<dyn BrowserSideCallback>>, json: &str) {
    match subscriber.lock() {
        Ok(callback) => callback.success_str(json),
        Err(_) => eprintln!("error: UI subscription lock is poisoned"),
    }
}

fn push_state() {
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

fn is_ui_browser(browser: &Browser) -> bool {
    with_shell(|s| {
        s.ui_browser
            .as_ref()
            .is_some_and(|b| b.identifier() == browser.identifier())
    })
}

// ---------------------------------------------------------------------------
// UI <-> browser bridge
// ---------------------------------------------------------------------------

struct UiQueryHandler;

impl BrowserSideHandler for UiQueryHandler {
    fn on_query_str(
        &self,
        browser: Option<Browser>,
        frame: Option<Frame>,
        _query_id: i64,
        request: &str,
        persistent: bool,
        callback: Arc<Mutex<dyn BrowserSideCallback>>,
    ) -> bool {
        // Only the main frame of the UI browser may drive the browser; the split view
        // divider may only move the split.
        let main_frame = frame.as_ref().is_some_and(|f| f.is_main() == 1);
        let divider = main_frame
            && browser.as_ref().is_some_and(|b| {
                with_shell(|s| {
                    s.divider_browser
                        .as_ref()
                        .is_some_and(|d| d.is_same(Some(&mut b.clone())) == 1)
                })
            });
        if divider {
            return match commands::parse(request) {
                Ok(command @ Command::DragSplit { .. }) => {
                    post(command);
                    if let Ok(cb) = callback.lock() {
                        cb.success_str("ok");
                    }
                    true
                }
                _ => {
                    if let Ok(cb) = callback.lock() {
                        cb.failure(403, "not allowed");
                    }
                    true
                }
            };
        }
        let trusted = browser.as_ref().is_some_and(is_ui_browser) && main_frame;
        let fail = |code: i32, message: &str| match callback.lock() {
            Ok(cb) => cb.failure(code, message),
            Err(_) => eprintln!("error: UI query callback lock is poisoned"),
        };
        if !trusted {
            fail(403, "not allowed");
            return true;
        }
        match commands::parse(request) {
            Ok(Command::Subscribe) if persistent => {
                with_shell(|s| s.subscriber = Some(callback.clone()));
                push_state();
                // The UI page is ready: open the top bar if the settings put it there.
                ensure_top_bar();
                ensure_surface();
            }
            Ok(Command::Subscribe) => fail(400, "subscribe must be a persistent query"),
            Ok(command) => match refusal(&command) {
                Some(reason) => fail(400, &reason),
                None => {
                    post(command);
                    match callback.lock() {
                        Ok(cb) => cb.success_str("ok"),
                        Err(_) => eprintln!("error: UI query callback lock is poisoned"),
                    }
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                fail(400, &e);
            }
        }
        true
    }

    fn on_query_canceled(&self, _browser: Option<Browser>, _frame: Option<Frame>, _query_id: i64) {
        with_shell(|s| s.subscriber = None);
    }
}

/// Why a command from the UI is refused before it runs, so the UI can show it. Only
/// saving a search engine is checked here (the settings page shows the problem next to
/// the form); `run` checks it again against the engines as they are by then.
fn refusal(command: &Command) -> Option<String> {
    let Command::SaveSearchEngine {
        id,
        name,
        search_url,
        suggest_url,
        keyword,
    } = command
    else {
        return None;
    };
    with_shell(|s| {
        search::saved(
            &s.custom_engines,
            *id,
            name.clone(),
            search_url.clone(),
            suggest_url.clone(),
            keyword.clone(),
        )
        .err()
    })
}

wrap_task! {
    struct CommandTask {
        command: Command,
    }

    impl Task {
        fn execute(&self) {
            run(self.command.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Window and views
// ---------------------------------------------------------------------------

wrap_browser_view_delegate! {
    struct UiViewDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let (compact, open, window) = with_shell(|s| (s.compact, s.settings_open, s.window.clone()));
            let width = match window {
                // The settings cover the page area (see `show_settings`).
                Some(window) if open => View::from(&window).size().width,
                _ if compact => COMPACT_SIDEBAR_WIDTH,
                _ => SIDEBAR_WIDTH,
            };
            Size { width, height: WINDOW_SIZE.height }
        }
    }

    impl BrowserViewDelegate {
        // The only popups the UI page may open are its top bar and its surface (see
        // `on_before_popup`).
        fn delegate_for_popup_browser_view(
            &self,
            _browser_view: Option<&mut BrowserView>,
            _settings: Option<&BrowserSettings>,
            _client: Option<&mut Client>,
            is_devtools: i32,
        ) -> Option<BrowserViewDelegate> {
            if is_devtools != 0 {
                return None;
            }
            match with_shell(|s| s.opening.front().copied()) {
                Some(Popup::Surface) => Some(SurfaceViewDelegate::new()),
                Some(Popup::DockHeader) => Some(DockPartViewDelegate::new(DOCK_HEADER_HEIGHT)),
                Some(Popup::DockSplitter) => Some(DockPartViewDelegate::new(PAGE_MARGIN)),
                _ => Some(TopBarViewDelegate::new()),
            }
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: i32,
        ) -> i32 {
            // DevTools (remote debugging on a throwaway profile) get a window of their own.
            let Some(popup) = popup_browser_view.filter(|_| is_devtools == 0) else {
                return 0;
            };
            let popup_kind = with_shell(|s| s.opening.pop_front());
            if let Some(part @ (Popup::DockHeader | Popup::DockSplitter)) = popup_kind {
                if let Err(e) = adopt_dock_part(popup, part) {
                    eprintln!("error: cannot show a part of the dock: {e}");
                    // Closed rather than shown as a stray window.
                    if let Some(host) = popup.browser().and_then(|b| b.host()) {
                        host.close_browser(1);
                    }
                }
                return 1;
            }
            if popup_kind == Some(Popup::Surface) {
                return match adopt_surface(popup) {
                    Ok(()) => 1,
                    Err(e) => {
                        eprintln!("warning: {e}; menus are native");
                        // Closed rather than shown as a stray window.
                        if let Some(host) = popup.browser().and_then(|b| b.host()) {
                            host.close_browser(1);
                        }
                        1
                    }
                };
            }
            match adopt_top_bar(popup) {
                Ok(()) => 1,
                Err(e) => {
                    eprintln!("error: cannot show the top bar: {e}");
                    // CEF then shows it in a window of its own, which is visible and
                    // can be closed, rather than losing it.
                    0
                }
            }
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    struct TabViewDelegate {
        tab: TabId,
    }

    impl ViewDelegate {
        // Next to no preferred width: the page area's box layout then shares nearly all of
        // its width by the flex weights, which is how split view applies its ratio
        // (`layout_pages`). Not 0x0: CEF reads an empty size as "use the default", and a
        // web view's default is its current size, which leaves no width to share.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let bound = with_shell(|s| {
                let entry = s.entries.get_mut(&self.tab)?;
                entry.browser = browser.cloned();
                Some(())
            });
            if bound.is_none() {
                eprintln!("error: browser created for unknown tab {}", self.tab);
            }
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// ---------------------------------------------------------------------------
// Clients and handlers (browser process)
// ---------------------------------------------------------------------------

wrap_client! {
    pub struct UiClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(UiLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(UiRequestHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            i32::from(browser_router().on_process_message_received(
                browser.cloned(),
                frame.cloned(),
                source_process,
                message.cloned(),
            ))
        }
    }
}

wrap_life_span_handler! {
    struct UiLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            settings: Option<&mut BrowserSettings>,
            extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // The UI page opens two windows, both blank pages from its main frame: its
            // top bar (see `adopt_top_bar`) while the address bar is set to the top and
            // there is none yet, and its surface for menus (see `adopt_surface`) once.
            let from_ui = browser.as_deref().is_some_and(is_ui_browser)
                && frame.is_some_and(|f| f.is_main() == 1);
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            let name = target_frame_name.map(|n| n.to_string()).unwrap_or_default();
            let blank = url.is_empty() || url == "about:blank";
            let popup = with_shell(|s| match name.as_str() {
                TOP_BAR_NAME if s.top_bar.is_none() => {
                    Some(Popup::TopBar)
                }
                SURFACE_NAME if s.surface.is_none() && s.surface_browser.is_none() => {
                    Some(Popup::Surface)
                }
                // The dock exists on throwaway profiles only (see `build_window`).
                DOCK_HEADER_NAME
                    if s.dock.panel.is_some()
                        && s.dock.header.is_none()
                        && s.dock.header_browser.is_none() =>
                {
                    Some(Popup::DockHeader)
                }
                DOCK_SPLITTER_NAME
                    if s.dock.panel.is_some()
                        && s.dock.splitter.is_none()
                        && s.dock.splitter_browser.is_none() =>
                {
                    Some(Popup::DockSplitter)
                }
                _ => None,
            });
            let Some(popup) = popup.filter(|_| from_ui && blank) else {
                eprintln!("warning: blocked a window opened by the browser UI");
                return 1;
            };
            with_shell(|s| s.opening.push_back(popup));
            if let Some(client) = client {
                *client = Some(match popup {
                    Popup::TopBar => TopBarClient::new(),
                    Popup::Surface => SurfaceClient::new(),
                    Popup::DockHeader => DockPartClient::new(true),
                    Popup::DockSplitter => DockPartClient::new(false),
                });
            }
            // Not the UI's marker: the top bar's document gets no bridge of its own.
            if let Some(extra_info) = extra_info {
                *extra_info = None;
            }
            if let Some(settings) = settings {
                settings.background_color = background();
            }
            0
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
            let browser = browser.cloned();
            with_shell(|s| s.ui_browser = browser.clone());
            if let Some(browser) = &browser {
                follow_service_workers(browser);
            }
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let mut task = DetachUiTask::new();
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the browser UI");
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            browser_router().on_before_close(browser.cloned());
            with_shell(|s| {
                s.ui_browser = None;
                s.subscriber = None;
                s.worker_observer = None;
            });
            browser_closed();
        }
    }
}

wrap_request_handler! {
    struct UiRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // The UI browser may only ever show the embedded UI page.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            let allowed = with_shell(|s| url == s.ui_url);
            if !allowed {
                eprintln!("warning: blocked navigation of the browser UI");
                return 1;
            }
            browser_router().on_before_browse(browser.cloned(), frame.cloned());
            0
        }

        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: i32,
            _error_string: Option<&CefString>,
        ) {
            browser_router().on_render_process_terminated(browser.cloned());
            eprintln!("error: the browser UI process terminated");
        }
    }
}

wrap_client! {
    pub struct TabClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(TabLifeSpanHandler::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(TabDisplayHandler::new())
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(TabFindHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(TabLoadHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(PromptPermissionHandler::new())
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(TabDialogHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(TabContextMenuHandler::new())
        }

        fn audio_handler(&self) -> Option<AudioHandler> {
            Some(AudioActivityHandler::new())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(SaveDownloadHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TabRequestHandler::new())
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            // Tabs have no UI bridge; their renderers only ask for cosmetic rules and
            // report login forms.
            match (browser, frame, message) {
                (Some(browser), Some(frame), Some(message)) => i32::from(
                    passwords::on_tab_message(browser, frame, message)
                        || inject::on_browser_message(browser, frame, message),
                ),
                _ => 0,
            }
        }
    }
}

wrap_request_handler! {
    struct TabRequestHandler;

    impl RequestHandler {
        // Called on the IO thread for every request of a tab.
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            let initiator = request_initiator.map(|i| i.to_string()).unwrap_or_default();
            Some(BlockingResourceHandler::new(initiator))
        }
    }
}

wrap_resource_request_handler! {
    struct BlockingResourceHandler {
        initiator: String,
    }

    impl ResourceRequestHandler {
        // Every path returns explicitly: the cef crate's default value means cancel.
        fn on_before_resource_load(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CONTINUE;
            };
            let browser_id = browser.as_deref().map(|b| b.identifier());
            let Some(kind) = shield::request_type(request.resource_type()) else {
                // A top-level navigation: the count starts again with the new page.
                if let Some(id) = browser_id {
                    shield::reset_blocked(id);
                }
                return ReturnValue::CONTINUE;
            };
            let url = CefString::from(&request.url()).to_string();
            let is_main = frame.as_deref().is_some_and(|f| f.is_main() == 1);
            let source = if self.initiator.is_empty() {
                frame.map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default()
            } else {
                self.initiator.clone()
            };
            // Per-site exceptions follow the tab's top-level page. A main-frame request comes
            // from that page (its initiator is current even while the browser's record of
            // the frame still shows the previous page); a subframe's is asked of the browser.
            let top = if is_main {
                source.clone()
            } else {
                browser
                    .as_deref()
                    .and_then(|b| b.main_frame())
                    .map(|f| CefString::from(&f.url()).to_string())
                    .unwrap_or_default()
            };
            let method = CefString::from(&request.method()).to_string();
            let Some(blocked) = shield::should_block(&url, &source, &top, kind, &method) else {
                return ReturnValue::CONTINUE;
            };
            if let Some(id) = browser_id
                && shield::record_blocked(id, &blocked)
            {
                let mut task = BlockedCountTask::new();
                post_delayed_task(ThreadId::UI, Some(&mut task), BLOCKED_REFRESH_MS);
            }
            ReturnValue::CANCEL
        }
    }
}

wrap_download_handler! {
    struct SaveDownloadHandler;

    impl DownloadHandler {
        // The cef crate's default answer cancels every download.
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _request_method: Option<&CefString>) -> i32 {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            let (Some(callback), Some(dir)) = (callback, with_shell(|s| s.download_dir.clone())) else {
                eprintln!("error: download cancelled: no download directory");
                return 0;
            };
            if let Err(e) = std::fs::create_dir_all(&dir) {
                eprintln!("error: download cancelled: cannot create {}: {e}", dir.display());
                return 0;
            }
            let name = downloads::sanitize(&suggested_name.map(|n| n.to_string()).unwrap_or_default());
            let path = downloads::unique_path(&dir, &name, std::path::Path::exists);
            callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return };
            let path = CefString::from(&item.full_path()).to_string();
            // The path is empty until the destination is chosen in `on_before_download`.
            if path.is_empty() {
                return;
            }
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(path);
            let state = if item.is_complete() == 1 {
                DownloadState::Done
            } else if item.is_canceled() == 1 {
                DownloadState::Canceled
            } else {
                DownloadState::Running
            };
            let entry = DownloadEntry {
                id: item.id(),
                name,
                received: item.received_bytes(),
                total: item.total_bytes(),
                state,
                // Kept only while running: it is how the download is canceled.
                cancel: (state == DownloadState::Running).then(|| callback.cloned()).flatten(),
            };
            let (id, received, total) = (entry.id, entry.received, entry.total);
            let started = entry.name.clone();
            let previous = with_shell(|s| match s.downloads.iter_mut().find(|d| d.id == entry.id) {
                Some(existing) => Some(std::mem::replace(existing, entry).state),
                None => {
                    s.downloads.push(entry);
                    None
                }
            });
            push_state();
            if previous.is_none() {
                emit(EventKind::DownloadStarted, || Event::DownloadStarted { download: id, name: started });
            }
            match (previous, state) {
                (Some(DownloadState::Running) | None, DownloadState::Done) => {
                    emit(EventKind::DownloadCompleted, || Event::DownloadCompleted { download: id });
                }
                (Some(DownloadState::Running) | None, DownloadState::Canceled) => {
                    emit(EventKind::DownloadCanceled, || Event::DownloadCanceled { download: id });
                }
                (_, DownloadState::Running) => {
                    emit(EventKind::DownloadProgressed, || Event::DownloadProgressed { download: id, received, total });
                }
                _ => {}
            }
        }
    }
}

wrap_audio_handler! {
    struct AudioActivityHandler;

    impl AudioHandler {
        // Called on the UI thread whenever the page starts an audio stream. Returning
        // false keeps normal playback (true would capture and mute it); the call itself
        // tells us the tab plays audio, which protects it from freezing and discarding.
        fn audio_parameters(&self, browser: Option<&mut Browser>, _params: Option<&mut AudioParameters>) -> i32 {
            mark_tab(browser, |e| e.played_audio = true);
            0
        }

        fn on_audio_stream_started(&self, browser: Option<&mut Browser>, _params: Option<&AudioParameters>, _channels: i32) {
            set_audible(browser, true);
        }

        fn on_audio_stream_stopped(&self, browser: Option<&mut Browser>) {
            set_audible(browser, false);
        }
    }
}

/// Records whether a tab plays audio and reports a change.
fn set_audible(browser: Option<&mut Browser>, audible: bool) {
    let tab = browser.as_deref().and_then(tab_of);
    let mut changed = false;
    update_tab(browser, |e| {
        changed = e.audible != audible;
        e.audible = audible;
    });
    if let (Some(tab), true) = (tab, changed) {
        emit(EventKind::TabAudible, || Event::TabAudible { tab, audible });
    }
}

wrap_find_handler! {
    struct TabFindHandler;

    impl FindHandler {
        fn on_find_result(
            &self,
            browser: Option<&mut Browser>,
            _identifier: i32,
            count: i32,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: i32,
            _final_update: i32,
        ) {
            let Some(browser_id) = browser.map(|b| b.identifier()) else { return };
            let is_active = with_shell(|s| {
                let active = s.tabs.active().and_then(|id| s.entries.get(&id))?;
                let matches = active.browser.as_ref()?.identifier() == browser_id;
                if matches {
                    s.find = Some(UiFind { current: active_match_ordinal.max(0), count: count.max(0) });
                }
                Some(matches)
            });
            if is_active == Some(true) {
                push_state();
            }
        }
    }
}

wrap_permission_handler! {
    struct PromptPermissionHandler;

    impl PermissionHandler {
        // Requests the UI can describe (`prompts`) are asked about; anything else, or a
        // request from a browser that is not a tab, is denied without asking.
        fn on_request_media_access_permission(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            match (browser.and_then(|b| tab_of(b)), prompts::media_words(requested_permissions)) {
                (Some(tab), Ok(words)) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    prompts::sentence(&words),
                    String::new(),
                    PromptReply::Media(callback.clone(), requested_permissions),
                ),
                (tab, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
                    if let Some(tab) = tab {
                        remember_permission(tab, &origin, UNDESCRIBED_PERMISSION, false, true);
                    }
                    callback.cancel();
                }
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            match (browser.and_then(|b| tab_of(b)), prompts::permission_words(requested_permissions)) {
                (Some(tab), Ok(words)) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    prompts::sentence(&words),
                    String::new(),
                    PromptReply::Permission(callback.clone()),
                ),
                (tab, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
                    if let Some(tab) = tab {
                        remember_permission(tab, &origin, UNDESCRIBED_PERMISSION, false, true);
                    }
                    callback.cont(PermissionRequestResult::DENY);
                }
            }
            1
        }
    }
}

/// What the lock card says a site asked for when the browser could not describe it.
const UNDESCRIBED_PERMISSION: &str = "use something the browser cannot describe";

fn log_denied(origin: &str, unknown: u32) {
    eprintln!(
        "warning: denied a permission request from {origin} for unsupported permissions {unknown:#x}"
    );
}

/// Pushes and saves the state after a settings change, and reports it.
fn settings_changed(setting: Setting) -> Result<(), String> {
    push_state();
    save_settings();
    emit(EventKind::SettingsChanged, || Event::SettingsChanged {
        setting,
    });
    Ok(())
}

/// Ends the search reported by `find.started`, if one is going on.
fn end_search() {
    if let Some(tab) = with_shell(|s| s.searching.take()) {
        emit(EventKind::FindEnded, || Event::FindEnded { tab });
    }
}

/// Sets the memory budget from the settings and applies it at the next governor tick.
#[cfg(target_os = "linux")]
fn set_memory_budget(mib: Option<u64>) -> Result<(), String> {
    if mib.is_some_and(|m| m < settings::MIN_MEMORY_BUDGET_MB) {
        return Err(format!(
            "cannot set a memory budget below {} MiB",
            settings::MIN_MEMORY_BUDGET_MB
        ));
    }
    with_shell(|s| {
        s.memory_budget_mb = mib;
        s.policy.budget_bytes = mib.map_or(Policy::default().budget_bytes, |m| m * 1024 * 1024);
    });
    settings_changed(Setting::MemoryBudget)
}

/// The memory budget exists only on Linux (see `memory_monitor`).
#[cfg(not(target_os = "linux"))]
fn set_memory_budget(_mib: Option<u64>) -> Result<(), String> {
    Err(format!(
        "there is no memory budget on {}",
        std::env::consts::OS
    ))
}

/// Shows the settings over the page area, or the pages again: the UI view takes the
/// whole window while the page column (top bar and pages) and the corner masks are
/// hidden.
fn show_settings(open: bool) {
    dismiss_menu();
    let (view, column, window, masks, divider, changed) = with_shell(|s| {
        let changed = s.settings_open != open;
        s.settings_open = open;
        (
            s.ui_view.clone(),
            s.column.clone(),
            s.window.clone(),
            s.corner_masks.clone(),
            s.divider.as_ref().map(|(_, o)| o.clone()),
            changed,
        )
    });
    if let Some(column) = column {
        View::from(&column).set_visible(i32::from(!open));
    }
    for mask in &masks {
        mask.overlay.set_visible(i32::from(!open));
    }
    if let Some(divider) = divider {
        divider.set_visible(i32::from(!open));
    }
    if let Some(view) = view {
        View::from(&view).invalidate_layout();
    }
    if let Some(window) = window {
        window.layout();
    }
    sync_dock(false);
    if !open {
        layout_pages();
    }
    push_state();
    match (changed, open) {
        (false, _) => {}
        (true, true) => emit(EventKind::SettingsOpened, || Event::SettingsOpened {}),
        (true, false) => emit(EventKind::SettingsClosed, || Event::SettingsClosed {}),
    }
}

/// Saves the interface preferences on a worker thread: the UI thread never touches the
/// disk.
fn save_settings() {
    let (file, prefs) = with_shell(|s| {
        (
            s.settings_file.clone(),
            Settings {
                light: LIGHT_THEME.load(Ordering::Relaxed),
                follow_system: s.follow_system,
                compact: s.compact,
                search: s.search,
                custom_engines: s.custom_engines.clone(),
                remote_suggestions: s.remote_suggestions,
                ad_blocking: s.ad_blocking,
                filter_lists: s.filter_lists.clone(),
                download_dir: s.custom_download_dir.clone(),
                memory_budget_mb: s.memory_budget_mb,
                workspaces: s.spaces.saved(),
                containers: s.containers.saved(),
                deleted_containers: s.deleted_containers.clone(),
                address_bar: s.address_bar,
                sidebar_side: s.sidebar_side,
                dock_side: s.dock.side,
                dock_width: s.dock.share_right,
                dock_height: s.dock.share_bottom,
                rejected: Vec::new(),
                shortcuts: s.keymap.saved(),
                gestures: s.gestures.saved(),
                auto_lock_minutes: s.passwords.auto_lock_minutes(),
            },
        )
    });
    let Some(file) = file else { return };
    let spawned = std::thread::Builder::new()
        .name("settings".into())
        .spawn(move || {
            if let Err(e) = settings::save(&file, &prefs) {
                eprintln!("warning: {e}; interface settings are not kept");
            }
        });
    if let Err(e) = spawned {
        eprintln!(
            "warning: cannot start the settings thread: {e}; interface settings are not kept"
        );
    }
}

/// Opens `url`, which the page in `opener` asked for, in a new tab of the opener's
/// session and group. Refused when the opener is not a known tab: guessing a session
/// could carry a private page's cookies into the default one. Runs on the UI thread.
fn open_from(opener: Option<&Browser>, url: String) {
    let place = opener
        .and_then(tab_of)
        .and_then(|tab| with_shell(|s| s.entries.get(&tab).map(|e| (e.session, e.group))));
    let Some((session, group)) = place else {
        eprintln!("error: refused to open a page from an unknown tab");
        return;
    };
    let mut task = OpenTabTask::new(url, session, group);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post opening a tab to the UI thread");
    }
}

wrap_task! {
    struct OpenTabTask {
        url: String,
        session: Session,
        group: Option<GroupId>,
    }

    impl Task {
        fn execute(&self) {
            // The opener's group may have gone meanwhile; the session stays the same.
            let group = self.group.filter(|&g| with_shell(|s| s.spaces.group(g).is_some()));
            if let Err(e) = new_tab(&self.url, Open::FromOpener(self.session), group) {
                eprintln!("error: {e}");
            }
        }
    }
}

/// Queues a question for the user; the UI shows it when its tab is active.
fn queue_prompt(
    tab: TabId,
    kind: PromptKind,
    origin: String,
    message: String,
    default_text: String,
    reply: PromptReply,
) {
    with_shell(|s| {
        s.next_prompt = s.next_prompt.wrapping_add(1);
        let id = s.next_prompt;
        s.prompts.push(Prompt {
            id,
            tab,
            kind,
            origin,
            message,
            default_text,
            reply,
        });
    });
    push_state();
}

/// Sends the user's answer to the page or permission request.
fn reply(reply: PromptReply, accept: bool, text: &str) {
    match reply {
        PromptReply::Js(callback) => callback.cont(i32::from(accept), Some(&CefString::from(text))),
        PromptReply::Permission(callback) => callback.cont(if accept {
            PermissionRequestResult::ACCEPT
        } else {
            PermissionRequestResult::DENY
        }),
        PromptReply::Media(callback, requested) if accept => callback.cont(requested),
        PromptReply::Media(callback, _) => callback.cancel(),
    }
}

/// Answers prompt `id`. Returns an error if no such prompt is waiting.
fn answer_prompt(id: u32, accept: bool, text: &str) -> Result<(), String> {
    let prompt = with_shell(|s| {
        let index = s.prompts.iter().position(|p| p.id == id)?;
        Some(s.prompts.remove(index))
    })
    .ok_or_else(|| format!("cannot answer prompt {id}: no such prompt"))?;
    if prompt.kind == PromptKind::Permission {
        remember_permission(prompt.tab, &prompt.origin, &prompt.message, accept, false);
    }
    reply(prompt.reply, accept, text);
    push_state();
    Ok(())
}

/// Remembers an answer to a permission request of tab `tab`'s page for the lock card.
fn remember_permission(tab: TabId, origin: &str, what: &str, allowed: bool, automatic: bool) {
    with_shell(|s| {
        let Some(session) = s.entries.get(&tab).map(|e| e.session) else {
            return;
        };
        prompts::remember(
            &mut s.permission_answers,
            prompts::Answer {
                session,
                origin: origin.to_string(),
                what: what.to_string(),
                allowed,
                automatic,
            },
        );
    });
}

/// Declines every waiting prompt that `which` selects (its tab closed, navigated or
/// the page withdrew the request). Declining is the safe answer for all of them.
fn drop_prompts(which: impl Fn(&Prompt) -> bool) {
    let dropped: Vec<Prompt> = with_shell(|s| {
        let (drop, keep) = std::mem::take(&mut s.prompts).into_iter().partition(&which);
        s.prompts = keep;
        drop
    });
    if dropped.is_empty() {
        return;
    }
    for prompt in dropped {
        reply(prompt.reply, false, "");
    }
    push_state();
}

/// Text for the UI page to put on the clipboard (CEF has no clipboard API).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiCopy<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"copy\""))]
    kind: &'static str,
    text: &'a str,
}

/// Sends a message to the UI page.
fn send_to_ui(message: &impl Serialize) {
    let (subscriber, json) = match with_shell(|s| s.subscriber.clone()) {
        Some(subscriber) => match serde_json::to_string(message) {
            Ok(json) => (subscriber, json),
            Err(e) => return eprintln!("error: cannot serialize a UI message: {e}"),
        },
        None => return eprintln!("error: the UI page is not listening"),
    };
    send(&subscriber, &json);
}

fn copy_text(text: &str) {
    send_to_ui(&UiCopy { kind: "copy", text });
}

/// Gives CEF's own menu model an entry if it has none, so that CEF calls
/// `run_context_menu`, which replaces the menu; the entry is never shown.
fn keep_model_non_empty(model: &MenuModel) {
    if model.count() == 0 {
        model.add_item(menus::NATIVE_ID_FIRST, Some(&CefString::from("")));
    }
}

/// Most spelling suggestions shown, as in Chromium's own menu.
const MAX_SPELLING_SUGGESTIONS: usize = 5;

wrap_context_menu_handler! {
    struct TabContextMenuHandler;

    impl ContextMenuHandler {
        // CEF's own menu is never shown (`run_context_menu` dismisses it), but it must
        // not be empty: CEF skips `run_context_menu` for an empty model.
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                keep_model_non_empty(model);
            }
        }

        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            // CEF waits for exactly one answer; its menu is replaced, so it is
            // dismissed at once and ours is shown separately.
            if let Some(callback) = callback {
                callback.cancel();
            }
            if let (Some(browser), Some(params)) = (browser, params) {
                open_page_menu(browser, frame.as_deref(), params);
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    struct UiContextMenuHandler;

    impl ContextMenuHandler {
        // The UI page opens its own menus; Chromium's (back, reload, print, view source
        // of the UI page) must never appear, even if the page fails to.
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                model.clear();
            }
        }

        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    struct DividerContextMenuHandler;

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                keep_model_non_empty(model);
            }
        }

        // The divider's bridge may only move the split, so its menu is opened here, in
        // the browser process, rather than by the divider page.
        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            let Some(params) = params else { return 1 };
            let (x, y) = (params.xcoord(), params.ycoord());
            let Some(view) = with_shell(|s| s.divider.as_ref().map(|(v, _)| View::from(v))) else {
                return 1;
            };
            let data = MenuData {
                keymap: with_shell(|s| s.keymap.clone()),
                ..MenuData::default()
            };
            let built = menus::build(&[Context::Divider], &Facts::default(), &data);
            let anchor = Anchor { view, x, y, opener: Opener::Divider, keep_focus: false };
            show_menu(MenuSubject::Divider, built, Context::Divider, anchor);
            1
        }
    }
}

wrap_jsdialog_handler! {
    struct TabDialogHandler;

    impl JsdialogHandler {
        // `alert`, `confirm` and `prompt`: Alloy shows nothing, so the UI asks.
        fn on_jsdialog(
            &self,
            browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            _suppress_message: Option<&mut i32>,
        ) -> i32 {
            let (Some(tab), Some(callback)) = (browser.and_then(|b| tab_of(b)), callback) else {
                return 0;
            };
            let url = origin_url.map(|u| u.to_string()).unwrap_or_default();
            let kind = if dialog_type == JsdialogType::CONFIRM {
                PromptKind::Confirm
            } else if dialog_type == JsdialogType::PROMPT {
                PromptKind::Prompt
            } else {
                PromptKind::Alert
            };
            queue_prompt(
                tab,
                kind,
                governor::origin(&url).unwrap_or(&url).to_string(),
                message_text.map(|m| m.to_string()).unwrap_or_default(),
                default_prompt_text.map(|m| m.to_string()).unwrap_or_default(),
                PromptReply::Js(callback.clone()),
            );
            1
        }

        fn on_before_unload_dialog(
            &self,
            browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            _is_reload: i32,
            callback: Option<&mut JsdialogCallback>,
        ) -> i32 {
            let Some(browser) = browser else { return 0 };
            let (Some(tab), Some(callback)) = (tab_of(browser), callback) else {
                return 0;
            };
            let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
            // Browsers no longer show the page's own text here; it was used for scams.
            queue_prompt(
                tab,
                PromptKind::Leave,
                governor::origin(&url).unwrap_or(&url).to_string(),
                "Changes you made may not be saved.".to_string(),
                String::new(),
                PromptReply::Js(callback.clone()),
            );
            1
        }

        // The page navigated or closed: its open dialogs no longer apply.
        fn on_reset_dialog_state(&self, browser: Option<&mut Browser>) {
            if let Some(tab) = browser.and_then(|b| tab_of(b)) {
                drop_prompts(|p| p.tab == tab && !matches!(p.kind, PromptKind::Permission));
            }
        }
    }
}

wrap_life_span_handler! {
    struct TabLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // Popups and target=_blank links open as tabs in this window, in the
            // opener's session.
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            if !url.is_empty() {
                open_from(browser.as_deref(), url);
            }
            1
        }

        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            if let Some(browser) = browser {
                let mut task = DetachTabTask::new(browser.identifier());
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot schedule closing a tab");
                }
            }
            // Handled: the view is detached instead of closing the window.
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                shield::reset_blocked(browser.identifier());
            }
            browser_closed();
        }
    }
}

wrap_task! {
    struct FilterStatusTask {
        status: shield::FilterStatus,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|s| s.filters = self.status.clone());
            push_state();
        }
    }
}

// Shows the latest blocked-request counts; posted at most once per `BLOCKED_REFRESH_MS`
// (see `shield::record_blocked`).
wrap_task! {
    struct BlockedCountTask {}

    impl Task {
        fn execute(&self) {
            shield::take_blocked_changes();
            push_state();
            refresh_shield_card();
        }
    }
}

wrap_task! {
    struct GovernorTask {}

    impl Task {
        fn execute(&self) {
            govern();
        }
    }
}

wrap_task! {
    struct DetachTabTask {
        browser_id: i32,
    }

    impl Task {
        fn execute(&self) {
            detach_tab(self.browser_id);
        }
    }
}

wrap_task! {
    struct DetachUiTask {}

    impl Task {
        fn execute(&self) {
            let Some(view) = with_shell(|s| s.ui_view.take()) else { return };
            let mut view = View::from(&view);
            // The UI view is a direct child of the window.
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: the browser UI view has no parent panel to leave"),
            }
        }
    }
}

wrap_display_handler! {
    struct TabDisplayHandler;

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            let mut url = String::new();
            let mut recorded = false;
            let active = update_tab(browser, |e| {
                e.title = title.clone();
                url = e.url.clone();
                recorded = e.session.records_history();
            });
            if recorded {
                with_shell(|s| history::retitle(&mut s.history, &url, &title));
            }
            if active == Some(true) {
                set_window_title(&title);
            }
        }

        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                let url = url.map(|u| u.to_string()).unwrap_or_default();
                // Error pages are data: URLs; keep showing the address that failed.
                if !url.starts_with("data:") {
                    let mut recorded = false;
                    let tab = browser.as_deref().and_then(tab_of);
                    let committed = url.clone();
                    update_tab(browser, |e| {
                        e.url = url;
                        recorded = e.session.records_history();
                    });
                    // Private pages never reach the address bar's suggestions.
                    if recorded {
                        with_shell(|s| history::record(&mut s.history, &committed, ""));
                    }
                    if let Some(tab) = tab {
                        let private = is_private_tab(tab);
                        emit(EventKind::NavigationCommitted, || Event::NavigationCommitted {
                            tab,
                            location: Location::of_tab(&committed, "", private),
                        });
                    }
                }
            }
        }

        // The link target under the pointer, shown at the bottom of the sidebar so the
        // destination is visible before clicking. Only the active tab's counts.
        fn on_status_message(&self, browser: Option<&mut Browser>, value: Option<&CefString>) {
            let Some(browser_id) = browser.map(|b| b.identifier()) else { return };
            let text = value.map(|v| v.to_string()).unwrap_or_default();
            let changed = with_shell(|s| {
                let active = s.tabs.active().and_then(|id| s.entries.get(&id))?;
                if active.browser.as_ref()?.identifier() != browser_id || s.status == text {
                    return None;
                }
                s.status = text;
                Some(())
            });
            if changed.is_some() {
                push_state();
            }
        }

        // Fetches the page's first http(s) favicon through the browser process, which
        // decodes it; the UI only ever receives a re-encoded PNG.
        fn on_favicon_urlchange(&self, browser: Option<&mut Browser>, icon_urls: Option<&mut CefStringList>) {
            let Some(browser) = browser else { return };
            // A list built from the raw pointer borrows CEF's list and does not free it.
            let url = icon_urls
                .map(|list| {
                    let raw: *mut cef::sys::_cef_string_list_t = list.into();
                    CefStringList::from(raw).into_iter().collect::<Vec<_>>()
                })
                .unwrap_or_default()
                .into_iter()
                .find(|u| u.starts_with("https://") || u.starts_with("http://"));
            let Some(url) = url else {
                update_tab(Some(browser), |e| e.favicon = None);
                return;
            };
            let Some(host) = browser.host() else { return };
            let mut callback = FaviconCallback::new(browser.identifier());
            host.download_image(Some(&CefString::from(url.as_str())), 1, FAVICON_SIZE, 0, Some(&mut callback));
        }
    }
}

wrap_download_image_callback! {
    struct FaviconCallback {
        browser_id: i32,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(&self, _image_url: Option<&CefString>, _http_status_code: i32, image: Option<&mut Image>) {
            let favicon = image.and_then(|image| {
                // CEF returns nothing unless both size out-parameters are provided.
                let (mut width, mut height) = (0, 0);
                let png = image.as_png(1.0, 1, Some(&mut width), Some(&mut height))?;
                let mut bytes = vec![0u8; png.size()];
                png.data(Some(&mut bytes), 0);
                let encoded = CefString::from(&base64_encode(Some(&bytes))).to_string();
                Some(format!("data:image/png;base64,{encoded}"))
            });
            let changed = with_shell(|s| {
                let entry = s.entries.values_mut().find(|e| {
                    e.browser.as_ref().is_some_and(|b| b.identifier() == self.browser_id)
                })?;
                entry.favicon = favicon;
                Some(())
            });
            if changed.is_some() {
                push_state();
            }
        }
    }
}

wrap_load_handler! {
    struct TabLoadHandler;

    impl LoadHandler {
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition_type: TransitionType) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                // A menu over the page belonged to the previous document.
                if browser.as_deref().and_then(tab_of).is_some_and(is_shown_tab) {
                    dismiss_menu();
                }
                // A new document: typed input and audio belonged to the previous one.
                mark_tab(browser, |e| {
                    e.user_input = false;
                    e.played_audio = false;
                });
            }
        }

        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: i32,
            can_go_back: i32,
            can_go_forward: i32,
        ) {
            let tab = browser.as_deref().and_then(tab_of);
            update_tab(browser, |e| {
                e.loading = is_loading == 1;
                e.can_go_back = can_go_back == 1;
                e.can_go_forward = can_go_forward == 1;
            });
            if is_loading == 0 && tab.is_some_and(is_shown_tab) {
                // The suggestions' snapshots show the page as it was.
                refresh_dropdown();
            }
            match (tab, is_loading == 1) {
                (Some(tab), true) => emit(EventKind::TabLoading, || Event::TabLoading { tab }),
                (Some(tab), false) => emit(EventKind::TabLoaded, || Event::TabLoaded { tab }),
                (None, _) => {}
            }
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let code = sys::cef_errorcode_t::from(error_code);
            // Aborted loads (stop button, downloads, replaced navigations) are not errors.
            if code == sys::cef_errorcode_t::ERR_ABORTED {
                return;
            }
            let Some(frame) = frame.filter(|f| f.is_main() == 1) else {
                return;
            };
            let url = failed_url.map(|u| u.to_string()).unwrap_or_default();
            let text = error_text.map(|t| t.to_string()).unwrap_or_default();
            // A failed navigation never commits, so record the address that failed.
            let failed = url.clone();
            let tab = browser.as_deref().and_then(tab_of);
            update_tab(browser, |e| e.url = failed);
            if let Some(tab) = tab {
                let private = is_private_tab(tab);
                emit(EventKind::NavigationFailed, || Event::NavigationFailed {
                    tab,
                    error: code as i32,
                    location: Location::of_tab(&url, "", private),
                });
            }
            let page = data_url(&error_page::render(&url, &text, code as i32, LIGHT_THEME.load(Ordering::Relaxed)));
            frame.load_url(Some(&CefString::from(page.as_str())));
        }
    }
}

/// The native event CEF passes along with a key event.
#[cfg(target_os = "linux")]
type OsEvent = sys::XEvent;
#[cfg(windows)]
type OsEvent = sys::MSG;

wrap_keyboard_handler! {
    struct ShortcutHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(event) = event else {
                return 0;
            };
            if event.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            // The login dropdown's keys, while it is open over a page (see `passwords`).
            const SHIFT_CONTROL_ALT: u32 = (1 << 1) | (1 << 2) | (1 << 3);
            if !browser.as_deref().is_some_and(is_ui_browser) && event.modifiers & SHIFT_CONTROL_ALT == 0 {
                let key = match event.windows_key_code {
                    0x28 => "Down",
                    0x26 => "Up",
                    0x0D => "Enter",
                    0x1B => "Escape",
                    _ => "",
                };
                if !key.is_empty() && passwords::dropdown_key(key) {
                    return 1;
                }
            }
            let chord = Chord::new(event.windows_key_code, event.modifiers);
            // While the settings wait for a new shortcut, keys pressed in the UI are
            // taken as that shortcut instead of running one.
            let recording = browser.as_deref().is_some_and(is_ui_browser)
                && with_shell(|s| s.recording.is_some());
            if recording {
                if !chord.is_modifier_key() {
                    let mut task = RecordShortcutTask::new(event.windows_key_code, event.modifiers);
                    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                        eprintln!("error: cannot post a recorded shortcut to the UI thread");
                    }
                }
                return 1;
            }
            let altgr = keymap::types_with_altgr(event.modifiers, cfg!(windows));
            let target = with_shell(|s| {
                s.keymap.lookup(chord).filter(|_| !altgr).map(|t| match t {
                    Target::Action(action) => Ok(action),
                    Target::Plugin { owner, command } => Err((owner.to_string(), command.to_string())),
                })
            });
            match target {
                Some(Ok(action)) => {
                    post_action(action);
                    1
                }
                // Only the plugin that owns the binding hears about it.
                Some(Err((owner, command))) => {
                    emit(EventKind::HotkeyPressed, || Event::HotkeyPressed { owner, command });
                    1
                }
                None => {
                    // Typing into a page's form: protect the tab from being discarded.
                    if event.focus_on_editable_field == 1 {
                        mark_tab(browser, |e| e.user_input = true);
                    }
                    0
                }
            }
        }
    }
}

/// Runs a hotkey's action as its own UI-thread task.
fn post_action(action: actions::Action) {
    post(Command::RunAction { action });
}

wrap_task! {
    struct RecordShortcutTask {
        key_code: i32,
        modifiers: u32,
    }

    impl Task {
        fn execute(&self) {
            let chord = Chord::new(self.key_code, self.modifiers);
            let Some(action) = with_shell(|s| s.recording) else { return };
            if chord == keymap::CANCEL {
                with_shell(|s| s.recording = None);
                push_state();
            } else if let Err(e) = bind_shortcut(action, chord, false) {
                eprintln!("error: {e}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Renderer process: expose the query function to the UI page only
// ---------------------------------------------------------------------------

fn renderer_is_ui(browser: &Browser) -> bool {
    UI_BROWSERS
        .lock()
        .ok()
        .and_then(|set| set.as_ref().map(|s| s.contains(&browser.identifier())))
        .unwrap_or(false)
}

wrap_render_process_handler! {
    pub struct AppRenderProcessHandler;

    impl RenderProcessHandler {
        fn on_web_kit_initialized(&self) {
            // Once per renderer, after its sandbox is up (see `heap`).
            crate::heap::spawn_trimmer();
        }

        fn on_browser_created(&self, browser: Option<&mut Browser>, extra_info: Option<&mut DictionaryValue>) {
            // The UI page and the split view divider get the query bridge; what each may
            // ask is checked in the browser process (UiQueryHandler).
            let is_ui = extra_info.is_some_and(|d| {
                d.bool(Some(&CefString::from(UI_BROWSER_KEY))) == 1 || d.bool(Some(&CefString::from(DIVIDER_KEY))) == 1
            });
            if let (true, Some(browser)) = (is_ui, browser)
                && let Ok(mut set) = UI_BROWSERS.lock() {
                    set.get_or_insert_with(HashSet::new).insert(browser.identifier());
                }
        }

        fn on_browser_destroyed(&self, browser: Option<&mut Browser>) {
            if let (Some(browser), Ok(mut set)) = (browser, UI_BROWSERS.lock())
                && let Some(set) = set.as_mut() {
                    set.remove(&browser.identifier());
                }
        }

        fn on_context_created(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let is_ui_main = browser.as_deref().is_some_and(renderer_is_ui)
                && frame.as_deref().is_some_and(|f| f.is_main() == 1);
            if is_ui_main {
                renderer_router().on_context_created(browser.cloned(), frame.cloned(), context.cloned());
            } else if let Some(frame) = frame
                && !browser.as_deref().is_some_and(renderer_is_ui)
            {
                // Web content: the login script first, before any page script, then
                // ask for the cosmetic rules of the new document.
                if let Some(context) = context.as_deref() {
                    crate::logins::inject::install(frame, context);
                }
                inject::request_rules(frame);
            }
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(RendererLoadHandler::new())
        }

        fn on_context_released(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let is_ui_main = browser.as_deref().is_some_and(renderer_is_ui)
                && frame.as_deref().is_some_and(|f| f.is_main() == 1);
            if is_ui_main {
                renderer_router().on_context_released(browser.cloned(), frame.cloned(), context.cloned());
            } else if let Some(frame) = frame.as_deref()
                && !browser.as_deref().is_some_and(renderer_is_ui)
            {
                crate::logins::inject::forget(frame);
            }
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            if let Some(message) = message.as_deref()
                && !browser.as_deref().is_some_and(renderer_is_ui)
                && (inject::on_renderer_message(frame.as_deref(), message)
                    || crate::logins::inject::on_renderer_message(frame.as_deref(), message))
            {
                return 1;
            }
            i32::from(renderer_router().on_process_message_received(
                browser.cloned(),
                frame.cloned(),
                Some(source_process),
                message.cloned(),
            ))
        }
    }
}

wrap_load_handler! {
    struct RendererLoadHandler;

    impl LoadHandler {
        // Called in the renderer when a frame has loaded: its classes and ids select the
        // generic cosmetic rules that apply to it.
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            if let Some(frame) = frame
                && !browser.as_deref().is_some_and(renderer_is_ui)
            {
                inject::report_classes(frame);
            }
        }
    }
}
