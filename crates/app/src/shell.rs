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

use crate::commands::{self, Command};
use crate::corners::{self, Corner};
use crate::downloads;
use crate::error_page;
use crate::governor::{self, Action, Policy, TabFacts};
use crate::history::{self, Visit};
use crate::icon;
#[cfg(target_os = "linux")]
use crate::memstat::{self, Monitor};
use crate::menu_actions::MenuAction;
use crate::menus::{
    self, Built, Context, Facts, MenuData, MenuItem, MenuTarget, Param, WorkspaceChoice,
};
use crate::omnibox::{self, SearchEngine};
use crate::prompts;
#[cfg(target_os = "linux")]
use crate::scope;
use crate::settings::{self, Settings};
use crate::shield;
use crate::spaces::{self, Group, GroupId, Spaces, Workspace, WorkspaceId};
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
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Width of the sidebar UI view (navigation, address bar and tabs), in DIP.
const SIDEBAR_WIDTH: i32 = 248;
/// Width of the sidebar in compact mode (icons only), in DIP.
const COMPACT_SIDEBAR_WIDTH: i32 = 52;
/// Gap between the page and the window edges, so the page sits on the window background.
const PAGE_MARGIN: i32 = 8;
/// Window background behind the page, as ARGB, in the dark and light themes. They match
/// `--ground` in `ui/src/styles.css`.
const WINDOW_BACKGROUND: u32 = 0xFF1C_1C1E;
const LIGHT_BACKGROUND: u32 = 0xFFF2_F0EC;
/// Corner radius of the page area, in DIP.
const PAGE_RADIUS: i32 = 10;
/// Largest favicon edge requested from a page, in pixels (16 DIP at 2x scale).
const FAVICON_SIZE: u32 = 32;
/// Most address-bar suggestions shown at once.
const MAX_SUGGESTIONS: usize = 6;
const WINDOW_SIZE: Size = Size {
    width: 1280,
    height: 800,
};
const NEW_TAB_URL: &str = "about:blank";
const UI_HTML: &str = include_str!("../ui/dist/index.html");

/// Key in the browser's `extra_info` that marks the UI browser for the renderer process.
const UI_BROWSER_KEY: &str = "browser_ui";
/// Extra-info key marking the split view's divider, which may only move the split.
const DIVIDER_KEY: &str = "browser_divider";
/// The divider between split pages: a tiny page built with the UI (`ui/divider.html`).
const DIVIDER_HTML: &str = include_str!("../ui/dist/divider.html");
/// Narrowest share of the page area either split page keeps.
const MIN_SPLIT: f64 = 0.2;

/// How often the governor re-evaluates background tabs.
const GOVERNOR_INTERVAL_MS: i64 = 2000;
/// How often the memory thread measures the browser's processes.
#[cfg(target_os = "linux")]
const MEMORY_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
/// Time for a compression request to show up in the measurement before judging it.
const COMPRESS_COOLDOWN: Duration = Duration::from_secs(6);
/// After a compression frees too little, discarding is used for this long instead.
const COMPRESS_BACKOFF: Duration = Duration::from_secs(60);

/// Live browsers (UI + tabs). The message loop quits when the count reaches zero.
static OPEN_BROWSERS: AtomicUsize = AtomicUsize::new(0);
/// The light theme is on; the window background follows it (see `background`).
static LIGHT_THEME: AtomicBool = AtomicBool::new(false);

/// The window background in the current theme.
fn background() -> u32 {
    if LIGHT_THEME.load(Ordering::Relaxed) {
        LIGHT_BACKGROUND
    } else {
        WINDOW_BACKGROUND
    }
}

static BROWSER_ROUTER: OnceLock<Arc<BrowserSideRouter>> = OnceLock::new();
static RENDERER_ROUTER: OnceLock<Arc<RendererSideRouter>> = OnceLock::new();
/// Renderer-process record of which browsers are the UI (set from `extra_info`).
static UI_BROWSERS: Mutex<Option<HashSet<i32>>> = Mutex::new(None);

thread_local! {
    static SHELL: RefCell<Shell> = RefCell::new(Shell::default());
}

#[derive(Default)]
struct Shell {
    window: Option<Window>,
    content: Option<Panel>,
    content_layout: Option<BoxLayout>,
    /// Corner masks, one set per page (two in split view).
    corner_masks: Vec<CornerMask>,
    /// Share of the page area the left page takes in split view; `None`: half.
    split_ratio: Option<f64>,
    /// The divider between split pages while split view is on, and its browser.
    divider: Option<(BrowserView, OverlayController)>,
    divider_browser: Option<Browser>,
    ui_view: Option<BrowserView>,
    ui_browser: Option<Browser>,
    ui_url: String,
    subscriber: Option<Arc<Mutex<dyn BrowserSideCallback>>>,
    tabs: TabList,
    entries: HashMap<TabId, TabEntry>,
    next_id: TabId,
    closing: bool,
    policy: Policy,
    memory: Option<Monitor>,
    last_discard: Option<Instant>,
    /// Last compression: when, the governed memory before it, and the bytes requested.
    last_compress: Option<(Instant, u64, u64)>,
    compress_backoff_until: Option<Instant>,
    download_dir: Option<std::path::PathBuf>,
    /// Downloads of this session, oldest first.
    downloads: Vec<DownloadEntry>,
    /// The sidebar shows icons only.
    compact: bool,
    /// URLs of closed tabs, most recent last, for Ctrl+Shift+T.
    closed: Vec<String>,
    /// Result of the search in the active tab while the find bar is open.
    find: Option<UiFind>,
    /// Target of the link under the pointer in the active tab (empty: none).
    status: String,
    /// Questions waiting for the user, oldest first.
    prompts: Vec<Prompt>,
    next_prompt: u32,
    /// Where interface preferences are saved; `None` until `open`.
    settings_file: Option<std::path::PathBuf>,
    /// Pages visited in this session (memory only, see `history`).
    history: Vec<Visit>,
    /// Address-bar suggestions for the input the UI last asked about.
    suggestions: Vec<UiSuggestion>,
    /// Settings the UI shows and changes (see `settings::Settings`).
    search: SearchEngine,
    follow_system: bool,
    ad_blocking: bool,
    /// The download folder chosen in the settings, if any (`download_dir` is the one used).
    custom_download_dir: Option<std::path::PathBuf>,
    memory_budget_mb: Option<u64>,
    /// The settings cover the page area.
    settings_open: bool,
    /// Workspaces and tab groups (see `spaces`), and the workspace on screen.
    spaces: Spaces,
    active_workspace: WorkspaceId,
    /// Tab shown next to the active one in split view.
    split: Option<TabId>,
    /// Service worker versions, followed through DevTools on the UI browser.
    workers: Workers,
    worker_observer: Option<Registration>,
    /// Tabs being discarded whose service workers are stopped once the tab is closed.
    worker_stops: Vec<TabId>,
    /// The open context menu, or the last one (see `OpenMenu`).
    menu: Option<OpenMenu>,
    next_menu: u32,
    /// The profile is a throwaway one (`guard::is_throwaway`): developer entries show.
    throwaway: bool,
}

/// One rounded corner of a page, an image in the window colour drawn over the page.
#[derive(Clone)]
struct CornerMask {
    /// Which page it rounds: 0 the left (or only) one, 1 the right one in split view.
    page: usize,
    corner: Corner,
    /// Its contents are the label button showing the image. The button is not kept here:
    /// the view tree owns it, and a reference released after CEF shut down would
    /// destroy the view then and crash in Chromium's accessibility code.
    overlay: OverlayController,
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

struct TabEntry {
    /// `None` while the tab is discarded.
    view: Option<BrowserView>,
    browser: Option<Browser>,
    title: String,
    url: String,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    frozen: bool,
    /// The user pinned this tab; the UI lists pinned tabs above the others.
    pinned: bool,
    /// The page's favicon as a PNG `data:` URL, re-encoded by the browser process.
    favicon: Option<String>,
    /// The browser is being closed to discard the tab; keep the tab entry.
    discarding: bool,
    /// The page started an audio stream since it last navigated.
    played_audio: bool,
    /// Audio streams are playing now (`played_audio` remembers any since navigation).
    audible: bool,
    muted: bool,
    /// Zoom level requested for this tab (see `zoom`).
    zoom: f64,
    /// Workspace the tab belongs to.
    workspace: WorkspaceId,
    /// Group the tab belongs to, always one of its workspace.
    group: Option<GroupId>,
    /// The user typed into an editable field since the page last navigated.
    user_input: bool,
    background_since: Option<Instant>,
}

impl TabEntry {
    fn new(url: &str) -> Self {
        Self {
            view: None,
            browser: None,
            title: String::new(),
            url: url.to_string(),
            loading: true,
            can_go_back: false,
            can_go_forward: false,
            frozen: false,
            pinned: false,
            favicon: None,
            discarding: false,
            played_audio: false,
            audible: false,
            muted: false,
            zoom: 0.0,
            workspace: 0,
            group: None,
            user_input: false,
            background_since: None,
        }
    }

    fn discarded(&self) -> bool {
        self.view.is_none()
    }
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
    active_workspace: WorkspaceId,
    split: Option<TabId>,
    /// The context menu on screen.
    menu: Option<UiMenu<'a>>,
}

/// The settings as the UI shows them.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiSettings<'a> {
    search: SearchEngine,
    follow_system: bool,
    ad_blocking: bool,
    /// The folder downloads go to, and whether it was chosen in the settings.
    download_dir: &'a str,
    custom_download_dir: bool,
    /// The memory budget in MiB; `None` where the platform has no memory budget.
    #[cfg_attr(test, ts(type = "number | null"))]
    memory_budget_mb: Option<u64>,
}

/// An address-bar suggestion; `tab` is set when the page is already open there.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiSuggestion {
    url: String,
    title: String,
    tab: Option<TabId>,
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
    workspace: WorkspaceId,
    group: Option<GroupId>,
}

fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> R {
    SHELL.with(|s| f(&mut s.borrow_mut()))
}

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

/// Creates the main window with one tab. Must run on the UI thread.
pub fn open(
    start_url: &str,
    policy: Policy,
    data_dir: &std::path::Path,
    prefs: Settings,
    throwaway: bool,
) {
    debug_assert_ne!(currently_on(ThreadId::UI), 0);
    LIGHT_THEME.store(prefs.light, Ordering::Relaxed);
    browser_router();
    shield::start(data_dir.join("filter-lists"));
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
        s.search = prefs.search;
        s.follow_system = prefs.follow_system;
        s.ad_blocking = prefs.ad_blocking;
        s.custom_download_dir = prefs.download_dir.clone();
        s.memory_budget_mb = prefs.memory_budget_mb;
        s.spaces = Spaces::restore(&prefs.workspaces);
        s.active_workspace = s.spaces.first();
        s.settings_file = Some(settings::path(data_dir));
        s.throwaway = throwaway;
    });
    schedule_governor();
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

/// Lays out the window: sidebar UI view on the left, content panel filling the rest
/// with a margin around the page.
fn build_window(window: &mut Window, start_url: &str) -> Result<(), String> {
    let horizontal = BoxLayoutSettings {
        horizontal: 1,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    // Pages side by side: one at a time, or two in split view with a gap between.
    let pages = BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: PAGE_MARGIN,
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: Insets {
            top: PAGE_MARGIN,
            left: 0,
            bottom: PAGE_MARGIN,
            right: PAGE_MARGIN,
        },
        ..Default::default()
    };
    View::from(&*window).set_background_color(background());
    let layout = window
        .set_to_box_layout(Some(&horizontal))
        .ok_or("cannot set the window layout")?;

    let ui_url = with_shell(|s| s.ui_url.clone());
    let mut extra = dictionary_value_create().ok_or("cannot create the UI marker")?;
    extra.set_bool(Some(&CefString::from(UI_BROWSER_KEY)), 1);
    let mut ui_client = UiClient::new();
    let mut ui_delegate = UiViewDelegate::new();
    let ui_view = browser_view_create(
        Some(&mut ui_client),
        Some(&CefString::from(ui_url.as_str())),
        // Paint the window background until the UI page renders, instead of white.
        Some(&BrowserSettings {
            background_color: background(),
            // Lets the UI page copy text for menu entries such as "Copy link address"
            // without a click of its own (CEF has no clipboard API). Reading the
            // clipboard (`javascript_dom_paste`) stays off.
            javascript_access_clipboard: State::ENABLED,
            ..Default::default()
        }),
        Some(&mut extra),
        None,
        Some(&mut ui_delegate),
    )
    .ok_or("cannot create the UI view")?;
    let mut ui_as_view = View::from(&ui_view);
    window.add_child_view(Some(&mut ui_as_view));
    layout.set_flex_for_view(Some(&mut ui_as_view), 0);

    let mut panel_delegate = ContentPanelDelegate::new();
    let content =
        panel_create(Some(&mut panel_delegate)).ok_or("cannot create the content panel")?;
    let content_layout = content
        .set_to_box_layout(Some(&pages))
        .ok_or("cannot set the content layout")?;
    let mut content_as_view = View::from(&content);
    content_as_view.set_background_color(background());
    window.add_child_view(Some(&mut content_as_view));
    layout.set_flex_for_view(Some(&mut content_as_view), 1);

    with_shell(|s| {
        s.window = Some(window.clone());
        s.content = Some(content);
        s.content_layout = Some(content_layout);
        s.ui_view = Some(ui_view);
    });

    new_tab(start_url)
}

/// Gives the window the placeholder icon (see `icon`). Without it the desktop shows a
/// generic one, so a failure is only a warning.
fn set_app_icon(window: &Window) {
    let Some(mut image) = image_create() else {
        eprintln!("warning: cannot create the window icon");
        return;
    };
    let pixels = icon::empty_square(4, 6, 12);
    // SIZE is a small constant, so it fits in i32.
    let size = icon::SIZE as i32;
    if image.add_bitmap(
        1.0,
        size,
        size,
        ColorType::RGBA_8888,
        AlphaType::POSTMULTIPLIED,
        Some(&pixels),
    ) == 0
    {
        eprintln!("warning: cannot build the window icon");
        return;
    }
    window.set_window_icon(Some(&mut image));
    window.set_window_app_icon(Some(&mut image));
}

/// Scale factors the corner images are drawn for; CEF picks the closest one.
const MASK_SCALES: [f32; 2] = [1.0, 2.0];

/// The corner image for `corner` in the current window colour, at every scale in
/// `MASK_SCALES`, or `None` if CEF cannot build it.
fn corner_image(corner: Corner) -> Option<Image> {
    let image = image_create()?;
    for scale in MASK_SCALES {
        // PAGE_RADIUS is a small positive constant, so the scaled size fits in usize.
        let size = (PAGE_RADIUS as f32 * scale).round() as usize;
        let pixels = corners::mask_pixels(size, corner, background());
        // `size` is at most 2 * PAGE_RADIUS, so it fits in i32.
        let side = size as i32;
        if image.add_bitmap(
            scale,
            side,
            side,
            ColorType::RGBA_8888,
            AlphaType::POSTMULTIPLIED,
            Some(&pixels),
        ) == 0
        {
            return None;
        }
    }
    Some(image)
}

/// Shows `corner`'s image in the current window colour in every state of `button`, so
/// hovering or pressing the mask does not change it.
fn paint_corner(button: &LabelButton, corner: Corner) {
    let Some(mut image) = corner_image(corner) else {
        eprintln!("warning: cannot build a page corner image; the corner stays as it was");
        return;
    };
    for state in [
        ButtonState::NORMAL,
        ButtonState::HOVERED,
        ButtonState::PRESSED,
        ButtonState::DISABLED,
    ] {
        button.set_image(state, Some(&mut image));
    }
}

/// Covers each page corner with one overlay showing a corner image in the window colour
/// (see `corners`). A label button is the only CEF view that shows an image. Its
/// transparent part still takes the clicks on those few page pixels.
fn add_corner_masks(window: &mut Window) -> Result<(), String> {
    let mut masks = Vec::new();
    // One set per page: split view shows two.
    for (page, corner) in (0..2).flat_map(|page| {
        [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ]
        .map(|corner| (page, corner))
    }) {
        let mut delegate = CornerButtonDelegate::new(corner);
        let button =
            label_button_create(Some(&mut delegate), None).ok_or("cannot create a corner mask")?;
        let side = Size {
            width: PAGE_RADIUS,
            height: PAGE_RADIUS,
        };
        button.set_minimum_size(Some(&side));
        button.set_maximum_size(Some(&side));
        button.set_ink_drop_enabled(0);
        let mut view = View::from(&button);
        // No border: the image must fill the overlay exactly.
        view.set_insets(Some(&Insets::default()));
        view.set_focusable(0);
        paint_corner(&button, corner);
        let overlay = window
            .add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)
            .ok_or("cannot add a corner overlay")?;
        masks.push(CornerMask {
            page,
            corner,
            overlay,
        });
    }
    let content = with_shell(|s| {
        s.corner_masks = masks;
        s.content.clone()
    });
    if content.is_some() {
        place_corner_masks();
    }
    Ok(())
}

/// Moves the corner masks onto the corners of the page. Overlays are positioned in
/// window coordinates; the content panel's offset in the window is taken from screen
/// coordinates (`convert_point_to_window` reports (0, 0) for it in CEF 158).
fn place_corner_masks() {
    let (masks, window) = with_shell(|s| (s.corner_masks.clone(), s.window.clone()));
    let Some(window) = window else {
        return;
    };
    let origin = View::from(&window).bounds_in_screen();
    // Each visible page, left to right, in window coordinates.
    let mut pages: Vec<Rect> = visible_pages()
        .iter()
        .map(|v| {
            let b = v.bounds_in_screen();
            Rect {
                x: b.x - origin.x,
                y: b.y - origin.y,
                ..b
            }
        })
        .collect();
    pages.sort_by_key(|r| r.x);
    for mask in masks {
        let Some(page) = pages.get(mask.page) else {
            mask.overlay.set_visible(0);
            continue;
        };
        let right = page.x + page.width - PAGE_RADIUS;
        let bottom = page.y + page.height - PAGE_RADIUS;
        let (x, y) = match mask.corner {
            Corner::TopLeft => (page.x, page.y),
            Corner::TopRight => (right, page.y),
            Corner::BottomLeft => (page.x, bottom),
            Corner::BottomRight => (right, bottom),
        };
        mask.overlay.set_bounds(Some(&Rect {
            x,
            y,
            width: PAGE_RADIUS,
            height: PAGE_RADIUS,
        }));
        mask.overlay.set_visible(1);
    }
}

/// The page views shown now (the active tab, and the split tab in split view), left to
/// right; none while the settings cover the page area.
fn visible_pages() -> Vec<View> {
    let views = with_shell(|s| {
        if s.settings_open {
            return Vec::new();
        }
        let shown = [s.tabs.active(), s.split];
        s.entries
            .iter()
            .filter(|(id, _)| shown.contains(&Some(**id)))
            .filter_map(|(_, e)| e.view.clone())
            .collect::<Vec<BrowserView>>()
    });
    let mut pages: Vec<View> = views
        .iter()
        .map(View::from)
        .filter(|v| v.is_visible() == 1)
        .collect();
    pages.sort_by_key(|v| v.bounds_in_screen().x);
    pages
}

/// Lays out the pages: in split view the left one takes the split ratio, the divider
/// sits in the gap between them; then the corner masks follow the pages.
fn layout_pages() {
    let (content, layout, ratio) = with_shell(|s| {
        (
            s.content.clone(),
            s.content_layout.clone(),
            s.split_ratio.unwrap_or(0.5),
        )
    });
    let (Some(content), Some(layout)) = (content, layout) else {
        return;
    };
    let mut pages = visible_pages();
    if let [left, right] = pages.as_mut_slice() {
        // Flex weights out of 1000 split the free width in the ratio.
        let share = (ratio * 1000.0).round() as i32;
        layout.set_flex_for_view(Some(left), share);
        layout.set_flex_for_view(Some(right), 1000 - share);
    } else {
        for page in &mut pages {
            layout.set_flex_for_view(Some(page), 1);
        }
    }
    // Changing a flex weight does not mark the panel for layout; without this the
    // pages keep their widths.
    View::from(&content).invalidate_layout();
    content.layout();
    place_overlays();
}

/// Puts the divider in the gap between split pages and the corner masks on the pages.
/// Runs after every layout of the page area (see `ContentPanelDelegate`).
fn place_overlays() {
    let (divider, window) =
        with_shell(|s| (s.divider.as_ref().map(|(_, o)| o.clone()), s.window.clone()));
    if let (Some(divider), Some(window), [left, right]) =
        (divider, window, visible_pages().as_slice())
    {
        let origin = View::from(&window).bounds_in_screen();
        let (l, r) = (left.bounds_in_screen(), right.bounds_in_screen());
        divider.set_bounds(Some(&Rect {
            x: l.x + l.width - origin.x,
            y: l.y - origin.y,
            width: (r.x - (l.x + l.width)).max(1),
            height: l.height,
        }));
        divider.set_visible(1);
    }
    place_corner_masks();
}

/// Creates the divider when split view starts and removes it when it ends. It is a
/// browser (only Views overlays with web content receive mouse input), so it costs a
/// small renderer while split view is on and nothing otherwise.
fn sync_divider() {
    let (split, divider, window) =
        with_shell(|s| (s.split.is_some(), s.divider.is_some(), s.window.clone()));
    if split == divider {
        return;
    }
    if !split {
        if let Some((_, overlay)) = with_shell(|s| s.divider.take()) {
            // Destroying the overlay destroys the view and so closes its browser.
            overlay.destroy();
        }
        return;
    }
    let Some(window) = window else {
        return;
    };
    let mut extra = match dictionary_value_create() {
        Some(extra) => extra,
        None => return eprintln!("error: cannot create the divider marker"),
    };
    extra.set_bool(Some(&CefString::from(DIVIDER_KEY)), 1);
    let mut client = DividerClient::new();
    let Some(view) = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(data_url(DIVIDER_HTML).as_str())),
        Some(&BrowserSettings::default()),
        Some(&mut extra),
        None,
        Some(&mut DividerViewDelegate::new()),
    ) else {
        return eprintln!("error: cannot create the split view divider");
    };
    let Some(overlay) =
        window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 0)
    else {
        return eprintln!("error: cannot add the split view divider");
    };
    with_shell(|s| s.divider = Some((view, overlay)));
}

/// Moves the split to the pointer's screen position, kept within `MIN_SPLIT` of either
/// side; `None` puts it back in the middle.
fn drag_split(screen_x: Option<i32>) -> Result<(), String> {
    let content = with_shell(|s| s.content.clone()).ok_or("the window is not ready")?;
    let area = View::from(&content).bounds_in_screen();
    let usable = (area.width - 2 * PAGE_MARGIN).max(1);
    let ratio = screen_x.map(|x| {
        (f64::from(x - area.x - PAGE_MARGIN) / f64::from(usable)).clamp(MIN_SPLIT, 1.0 - MIN_SPLIT)
    });
    with_shell(|s| s.split_ratio = ratio);
    layout_pages();
    Ok(())
}

/// Opens a tab next to the active one and activates it.
fn new_tab(url: &str) -> Result<(), String> {
    let id = with_shell(|s| {
        s.next_id += 1;
        let id = s.next_id;
        let mut entry = TabEntry::new(url);
        entry.workspace = s.active_workspace;
        s.entries.insert(id, entry);
        s.tabs.add(id);
        id
    });
    if let Err(e) = create_view(id, url) {
        remove_tab(id);
        return Err(e);
    }
    activate(id, true);
    Ok(())
}

/// Creates the browser view for a tab (new or discarded) and attaches it, hidden.
fn create_view(id: TabId, url: &str) -> Result<(), String> {
    let (content, layout) = with_shell(|s| (s.content.clone(), s.content_layout.clone()));
    let (Some(content), Some(layout)) = (content, layout) else {
        return Err("the window is not ready".to_string());
    };
    let mut client = TabClient::new();
    let mut delegate = TabViewDelegate::new(id);
    // A blank tab shows the new tab page. It is a data: URL, which `on_address_change`
    // never records, so the tab keeps `about:blank` as its address and the bar stays empty.
    let load = if url == NEW_TAB_URL {
        data_url(&error_page::new_tab(
            with_shell(|s| s.search).search_url(),
            LIGHT_THEME.load(Ordering::Relaxed),
        ))
    } else {
        url.to_string()
    };
    let view = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(load.as_str())),
        Some(&BrowserSettings::default()),
        None,
        None,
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

/// Pushes the state after a change to workspaces or groups, and saves the workspaces
/// when `save` (groups are not kept between sessions).
fn spaces_changed(result: Result<(), String>, save: bool) -> Result<(), String> {
    if result.is_ok() && save {
        save_settings();
    }
    push_state();
    result
}

/// Shows the first tab of `workspace`, or a new tab when it has none, so the window
/// never shows nothing. `focus` gives the page the keyboard focus (see `Command::Activate`).
fn show_workspace(workspace: WorkspaceId, focus: bool) -> Result<(), String> {
    match with_shell(|s| workspace_tabs(s, workspace).first().copied()) {
        Some(tab) => {
            activate(tab, focus);
            Ok(())
        }
        None => new_tab(NEW_TAB_URL),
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
    s.spaces.check_placement(to, group, pinned)?;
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

/// Puts `tab` in a new group of its own. A tab taken from the middle of another group is
/// first moved after that group, so both groups stay in one block.
fn new_group(s: &mut Shell, tab: TabId) -> Result<(), String> {
    let entry = s.entries.get(&tab).ok_or("no such tab")?;
    if entry.pinned {
        return Err("pinned tabs cannot be in a group".to_string());
    }
    let (workspace, old_group) = (entry.workspace, entry.group);
    let group = s.spaces.add_group(workspace)?;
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
    if let Some(url) = recreate
        && let Err(e) = create_view(id, &url)
    {
        eprintln!("error: {e}");
    }
    if let Some(browser) = resume {
        set_lifecycle_state(&browser, "active");
    }
}

/// Shows the given tab, hides the others and focuses its content. A discarded tab is
/// recreated; a frozen tab is resumed.
fn activate(id: TabId, focus: bool) {
    let now = Instant::now();
    let found = with_shell(|s| {
        let previous = s.tabs.active();
        if !s.tabs.activate(id) {
            return None;
        }
        // Search results and the hovered link belonged to the previous tab.
        if previous != Some(id) {
            s.find = None;
            s.status.clear();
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
    if let Some(url) = recreate
        && let Err(e) = create_view(id, &url)
    {
        eprintln!("error: {e}");
    }
    if let Some(browser) = resume {
        set_lifecycle_state(&browser, "active");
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

fn window_title(page_title: &str) -> String {
    if page_title.is_empty() {
        "Browser".to_string()
    } else {
        page_title.to_string()
    }
}

fn set_window_title(page_title: &str) {
    if let Some(window) = with_shell(|s| s.window.clone()) {
        window.set_title(Some(&CefString::from(window_title(page_title).as_str())));
    }
}

/// Closes a tab. A live tab's browser runs `beforeunload` first, then CEF calls
/// `do_close`, where the view is detached (see `detach_tab`). A discarded tab has no
/// browser and is removed directly.
fn close_tab(id: Option<TabId>) {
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
        if !s.closing {
            tabs::remember_closed(&mut s.closed, &entry.url);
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
            s.content.clone(),
            next,
            s.tabs.is_empty(),
            s.closing,
            s.window.clone(),
        ))
    });
    let Some((view, content, next, empty, closing, window)) = removed else {
        return;
    };
    if let (Some(content), Some(view)) = (content, view) {
        content.remove_child_view(Some(&mut View::from(&view)));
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
    let mut observer = WorkerObserver::new();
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
    struct WorkerObserver {}

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            _message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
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
        let mut origins: HashMap<&str, usize> = HashMap::new();
        for entry in s.entries.values() {
            if let Some(origin) = governor::origin(&entry.url) {
                *origins.entry(origin).or_default() += 1;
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
                    .and_then(|o| origins.get(o).copied())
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
                        .filter(|other| other.browser.is_some() && !other.discarding)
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
                    s.worker_stops.push(id);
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
                Action::Freeze(_) => set_lifecycle_state(&browser, "frozen"),
                // Forced close: skips beforeunload, which would block an unattended discard.
                // Tabs with typed input are never discarded (see the governor policy).
                Action::Discard(_) => {
                    if let Some(host) = browser.host() {
                        host.close_browser(1);
                    }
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

fn with_active_browser(f: impl FnOnce(&Browser)) {
    let browser = with_shell(|s| {
        let id = s.tabs.active()?;
        s.entries.get(&id).and_then(|e| e.browser.clone())
    });
    if let Some(browser) = browser {
        f(&browser);
    }
}

/// Executes a command on the UI thread, outside any handler.
fn run(command: Command) {
    let result = match command {
        Command::Subscribe => Ok(()),
        Command::NewTab => new_tab(NEW_TAB_URL).map(|()| focus_address_bar()),
        Command::OpenTab { url } => new_tab(&url),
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
                Ok(_) => {
                    save_settings();
                    new_tab(NEW_TAB_URL).map(|()| focus_address_bar())
                }
                Err(e) => Err(format!("cannot add a workspace: {e}")),
            }
        }
        Command::SwitchWorkspace { id, focus } => {
            let known = with_shell(|s| {
                let known = s.spaces.has_workspace(id);
                if known {
                    s.active_workspace = id;
                }
                known
            });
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
                .map_err(|e| format!("cannot move workspace {id}: {e}"))
        }
        Command::StyleWorkspace { id, icon, color } => spaces_changed(
            with_shell(|s| s.spaces.style_workspace(id, icon, color)),
            true,
        )
        .map_err(|e| format!("cannot restyle workspace {id}: {e}")),
        Command::NewGroup { tab } => spaces_changed(with_shell(|s| new_group(s, tab)), false)
            .map_err(|e| format!("cannot group tab {tab}: {e}")),
        Command::RenameGroup { id, name } => {
            spaces_changed(with_shell(|s| s.spaces.rename_group(id, &name)), false)
                .map_err(|e| format!("cannot rename group {id}: {e}"))
        }
        Command::SetGroupColor { id, color } => {
            spaces_changed(with_shell(|s| s.spaces.color_group(id, color)), false)
                .map_err(|e| format!("cannot recolor group {id}: {e}"))
        }
        Command::SetGroupCollapsed { id, collapsed } => spaces_changed(
            with_shell(|s| s.spaces.collapse_group(id, collapsed)),
            false,
        )
        .map_err(|e| format!("cannot collapse group {id}: {e}")),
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
                    }
                    Ok(())
                }
                None => Err(format!("cannot split with tab {id}")),
            }
        }
        Command::DragSplit { screen_x } => drag_split(screen_x),
        Command::CloseSplit => {
            let active = with_shell(|s| {
                s.split = None;
                s.tabs.active()
            });
            if let Some(active) = active {
                activate(active, true);
            }
            Ok(())
        }
        Command::Navigate { input } => {
            if let Some(url) = omnibox::resolve(&input, with_shell(|s| s.search)) {
                with_active_browser(|b| {
                    if let Some(frame) = b.main_frame() {
                        frame.load_url(Some(&CefString::from(url.as_str())));
                    }
                });
                focus_active_tab();
            }
            Ok(())
        }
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
            } else {
                with_active_browser(|b| {
                    if let Some(host) = b.host() {
                        let text = CefString::from(text.as_str());
                        host.find(Some(&text), i32::from(forward), 0, i32::from(next));
                    }
                });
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
            }
            Ok(())
        }
        Command::ReopenClosedTab => match with_shell(|s| s.closed.pop()) {
            Some(url) => new_tab(&url),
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
                    Ok(())
                }
                None => Err(format!("cannot mute tab {id}: no such tab")),
            }
        }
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
            Ok(())
        }
        Command::AnswerPrompt { id, accept, text } => answer_prompt(id, accept, &text),
        Command::Suggest { input } => {
            with_shell(|s| {
                let open: Vec<(TabId, &str, &str)> = s
                    .tabs
                    .ids()
                    .iter()
                    .filter_map(|id| {
                        s.entries
                            .get(id)
                            .map(|e| (*id, e.url.as_str(), e.title.as_str()))
                    })
                    .collect();
                let found = history::suggest(&s.history, &open, &input, MAX_SUGGESTIONS);
                s.suggestions = found
                    .into_iter()
                    .map(|f| UiSuggestion {
                        url: f.url,
                        title: f.title,
                        tab: f.tab,
                    })
                    .collect();
            });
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
            push_state();
            save_settings();
            Ok(())
        }
        Command::SetFollowSystemTheme { follow } => {
            with_shell(|s| s.follow_system = follow);
            settings_changed()
        }
        Command::SetSettingsOpen { open } => {
            show_settings(open);
            Ok(())
        }
        Command::SetSearchEngine { engine } => {
            with_shell(|s| s.search = engine);
            settings_changed()
        }
        Command::SetAdBlocking { enabled } => {
            with_shell(|s| s.ad_blocking = enabled);
            shield::set_enabled(enabled);
            settings_changed()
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
                settings_changed()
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
        Command::Home => {
            let home = with_shell(|s| s.search).home_url();
            with_active_browser(|b| {
                if let Some(frame) = b.main_frame() {
                    frame.load_url(Some(&CefString::from(home)));
                }
            });
            focus_active_tab();
            Ok(())
        }
        Command::FocusAddressBar => {
            focus_address_bar();
            Ok(())
        }
        Command::OpenMenu { target, x, y } => open_ui_menu(target, x, y),
        Command::ChooseMenuItem { menu, item } => choose_menu_item(menu, item),
        Command::CloseMenu { menu } => {
            close_menu(menu);
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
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
    let (view, subscriber) = with_shell(|s| (s.ui_view.clone(), s.subscriber.clone()));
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
                        workspace: e.workspace,
                        group: e.group,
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
                follow_system: s.follow_system,
                ad_blocking: s.ad_blocking,
                download_dir: s
                    .download_dir
                    .as_deref()
                    .and_then(|d| d.to_str())
                    .unwrap_or(""),
                custom_download_dir: s.custom_download_dir.is_some(),
                memory_budget_mb: cfg!(target_os = "linux")
                    .then_some(s.policy.budget_bytes / (1024 * 1024)),
            },
            settings_open: s.settings_open,
            active_workspace: s.active_workspace,
            split: s.split,
            menu: s.menu.as_ref().filter(|m| m.open).map(|m| UiMenu {
                token: m.token,
                items: &m.built.items,
                x: m.x,
                y: m.y,
                native: m.native,
                target: match &m.target {
                    MenuSubject::Ui(t) => Some(t),
                    _ => None,
                },
                context: m.context,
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

/// Applies `f` to the tab entry owning `browser`, then refreshes the UI.
/// Returns whether that tab is the active one, or `None` if no tab owns `browser`.
fn update_tab(browser: Option<&mut Browser>, f: impl FnOnce(&mut TabEntry)) -> Option<bool> {
    let browser_id = browser.map(|b| b.identifier())?;
    let is_active = with_shell(|s| {
        let (&id, entry) = s.entries.iter_mut().find(|(_, e)| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        })?;
        f(entry);
        Some(s.tabs.active() == Some(id))
    })?;
    push_state();
    Some(is_active)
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
            }
            Ok(Command::Subscribe) => fail(400, "subscribe must be a persistent query"),
            Ok(command) => {
                post(command);
                match callback.lock() {
                    Ok(cb) => cb.success_str("ok"),
                    Err(_) => eprintln!("error: UI query callback lock is poisoned"),
                }
            }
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

wrap_window_delegate! {
    struct MainWindowDelegate {
        start_url: String,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            WINDOW_SIZE
        }

        // CEF resets view colours to the theme whenever the theme changes, including
        // once at startup, so the background is applied here rather than at creation.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else {
                return;
            };
            if let Err(e) = build_window(window, &self.start_url) {
                eprintln!("error: {e}");
                quit_message_loop();
                return;
            }
            set_app_icon(window);
            window.show();
            if let Err(e) = add_corner_masks(window) {
                eprintln!("warning: {e}; the page keeps square corners");
            }
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            // Close every browser first; the window goes away with the message loop
            // once the last browser reports `on_before_close`.
            let browsers = with_shell(|s| {
                s.closing = true;
                let mut all: Vec<Browser> = s.entries.values().filter_map(|e| e.browser.clone()).collect();
                all.extend(s.ui_browser.clone());
                all.extend(s.divider_browser.clone());
                all
            });
            if browsers.is_empty() {
                return 1;
            }
            for browser in browsers {
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
            }
            0
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }

        // The cef crate's defaults return 0 for these, which made the window fixed-size:
        // no resizing, no maximize, and tiling compositors floated it.
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        // The Wayland app id and X11 class, which compositors use for window rules,
        // icons and .desktop file matching; without them the window has none.
        fn linux_window_properties(
            &self,
            _window: Option<&mut Window>,
            properties: Option<&mut LinuxWindowProperties>,
        ) -> i32 {
            let Some(properties) = properties else {
                return 0;
            };
            properties.wayland_app_id = string_for_cef(crate::profile::APP_DIR_NAME);
            properties.wm_class_class = string_for_cef(crate::profile::APP_DIR_NAME);
            properties.wm_class_name = string_for_cef(crate::profile::APP_DIR_NAME);
            1
        }
    }
}

/// A string to write into a structure CEF owns (an out parameter), which CEF frees.
///
/// The cef crate copies only borrowed strings back into such structures: a string made
/// with `CefString::from(&str)` arrives empty, and a clone of it is freed twice. This one
/// is allocated by CEF's string functions with a destructor CEF calls itself.
fn string_for_cef(value: &str) -> CefString {
    // SAFETY: an all-zero `cef_string_t` is the empty string with no buffer.
    let mut raw: sys::cef_string_t = unsafe { std::mem::zeroed() };
    // SAFETY: `value` is valid UTF-8 of the given length and `raw` an empty string; on
    // failure `raw` stays empty, which CEF treats as unset.
    unsafe { sys::cef_string_utf8_to_utf16(value.as_ptr().cast(), value.len(), &mut raw) };
    CefString::from(raw)
}

wrap_panel_delegate! {
    struct ContentPanelDelegate {}

    impl ViewDelegate {
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            place_overlays();
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

// A page corner mask; its image is redrawn in the window colour on CEF theme changes.
wrap_button_delegate! {
    struct CornerButtonDelegate {
        corner: Corner,
    }

    impl ViewDelegate {
        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(button) = view.and_then(|v| v.as_button()).and_then(|b| b.as_label_button()) {
                paint_corner(&button, self.corner);
            }
        }
    }

    impl ButtonDelegate {}
}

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
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            _target_url: Option<&CefString>,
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
            // The UI page never opens windows.
            1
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

// The split view divider: a page that may only report where it is dragged
// (`Command::DragSplit`, see `UiQueryHandler`) and opens nothing.
wrap_client! {
    pub struct DividerClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DividerLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(DividerRequestHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(DividerContextMenuHandler::new())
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

wrap_request_handler! {
    struct DividerRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // The divider may only ever show its embedded page.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            if url != data_url(DIVIDER_HTML) {
                eprintln!("warning: blocked navigation of the split view divider");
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
        }
    }
}

wrap_life_span_handler! {
    struct DividerLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            _target_url: Option<&CefString>,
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
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
            with_shell(|s| s.divider_browser = browser.cloned());
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // The overlay is destroyed (sync_divider, or with the window); never close the
            // window from here.
            if let Some((_, overlay)) = with_shell(|s| s.divider.take()) {
                overlay.destroy();
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            browser_router().on_before_close(browser.cloned());
            with_shell(|s| s.divider_browser = None);
            browser_closed();
        }
    }
}

wrap_browser_view_delegate! {
    struct DividerViewDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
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
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CONTINUE;
            };
            let Some(kind) = shield::request_type(request.resource_type()) else {
                return ReturnValue::CONTINUE;
            };
            let url = CefString::from(&request.url()).to_string();
            let source = if self.initiator.is_empty() {
                frame.map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default()
            } else {
                self.initiator.clone()
            };
            let method = CefString::from(&request.method()).to_string();
            if shield::should_block(&url, &source, kind, &method) {
                ReturnValue::CANCEL
            } else {
                ReturnValue::CONTINUE
            }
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
            with_shell(|s| match s.downloads.iter_mut().find(|d| d.id == entry.id) {
                Some(existing) => *existing = entry,
                None => s.downloads.push(entry),
            });
            push_state();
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
            update_tab(browser, |e| e.audible = true);
        }

        fn on_audio_stream_stopped(&self, browser: Option<&mut Browser>) {
            update_tab(browser, |e| e.audible = false);
        }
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

/// Updates a tab's entry without refreshing the UI.
fn mark_tab(browser: Option<&mut Browser>, f: impl FnOnce(&mut TabEntry)) {
    let Some(browser_id) = browser.map(|b| b.identifier()) else {
        return;
    };
    with_shell(|s| {
        if let Some(entry) = s.entries.values_mut().find(|e| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        }) {
            f(entry);
        }
    });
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
                (_, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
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
                (_, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
                    callback.cont(PermissionRequestResult::DENY);
                }
            }
            1
        }
    }
}

fn log_denied(origin: &str, unknown: u32) {
    eprintln!(
        "warning: denied a permission request from {origin} for unsupported permissions {unknown:#x}"
    );
}

/// Pushes and saves the state after a settings change.
fn settings_changed() -> Result<(), String> {
    push_state();
    save_settings();
    Ok(())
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
    settings_changed()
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
/// whole window while the content panel and its corner masks are hidden.
fn show_settings(open: bool) {
    let (view, content, window, masks, divider) = with_shell(|s| {
        s.settings_open = open;
        (
            s.ui_view.clone(),
            s.content.clone(),
            s.window.clone(),
            s.corner_masks.clone(),
            s.divider.as_ref().map(|(_, o)| o.clone()),
        )
    });
    if let Some(content) = content {
        View::from(&content).set_visible(i32::from(!open));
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
    if !open {
        layout_pages();
    }
    push_state();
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
                ad_blocking: s.ad_blocking,
                download_dir: s.custom_download_dir.clone(),
                memory_budget_mb: s.memory_budget_mb,
                workspaces: s.spaces.saved(),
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

/// The tab that owns `browser`.
fn tab_of(browser: &Browser) -> Option<TabId> {
    let browser_id = browser.identifier();
    with_shell(|s| {
        s.entries
            .iter()
            .find(|(_, e)| {
                e.browser
                    .as_ref()
                    .is_some_and(|b| b.identifier() == browser_id)
            })
            .map(|(&id, _)| id)
    })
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
    reply(prompt.reply, accept, text);
    push_state();
    Ok(())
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

/// The menu on screen, or the last one shown: choices are matched against it by
/// `token`, so a choice can arrive after the menu reported that it closed.
struct OpenMenu {
    token: u32,
    target: MenuSubject,
    built: Built,
    /// Still on screen.
    open: bool,
    /// Shown by CEF as a native menu rather than drawn by the UI page.
    native: bool,
    /// Where it opened, in UI page coordinates (DIP); unused for native menus.
    x: i32,
    y: i32,
    /// The first context, so tests can tell which menu is open.
    context: &'static str,
}

/// What a menu was opened for.
#[derive(Clone)]
enum MenuSubject {
    Ui(MenuTarget),
    Page(Box<PageMenu>),
    Divider,
}

/// What a page menu needs after CEF's parameters are gone: CEF's context menu
/// parameters are valid only during the callback.
#[derive(Clone)]
struct PageMenu {
    browser: Browser,
    frame: Option<Frame>,
    link: String,
    /// The image, video or audio address.
    source: String,
    selection: String,
    misspelled: String,
    page_url: String,
    /// Where the pointer was, in the page (for "Inspect").
    point: Point,
}

/// The open menu as the UI page sees it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiMenu<'a> {
    token: u32,
    items: &'a [MenuItem],
    x: i32,
    y: i32,
    /// Shown as a native menu: the UI page draws nothing, but can mark the target.
    native: bool,
    target: Option<&'a MenuTarget>,
    context: &'static str,
}

/// An action the UI page carries out itself: inline renaming, animated closing, its
/// own settings items.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPerform<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"perform\""))]
    kind: &'static str,
    action: &'static str,
    target: Option<&'a MenuTarget>,
    value: Option<&'a str>,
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

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Longest selection shown in a menu label, in characters.
const MENU_SELECTION_CHARS: usize = 32;

/// Facts and lists for a menu in the interface, from the UI page's target and the
/// browser's state.
fn ui_menu_parts(
    s: &Shell,
    target: &MenuTarget,
) -> Result<(Vec<Context>, Facts, MenuData), String> {
    let mut facts = Facts::default();
    let mut data = MenuData::default();
    let contexts = target.describe(&mut facts, &mut data);
    let page_url = s
        .tabs
        .active()
        .and_then(|id| s.entries.get(&id))
        .map_or("", |e| e.url.as_str());
    facts
        .set("closed_tabs", !s.closed.is_empty())
        .set("compact", s.compact)
        .set("theme.light", LIGHT_THEME.load(Ordering::Relaxed))
        .set("theme.system", s.follow_system)
        .set("workspace.last", s.spaces.workspaces().len() <= 1)
        .set(
            "page.has_address",
            !page_url.is_empty() && page_url != NEW_TAB_URL,
        );
    match target {
        MenuTarget::Tab { id } => {
            let entry = s.entries.get(id).ok_or_else(|| format!("no tab {id}"))?;
            let others = workspace_tabs(s, entry.workspace)
                .iter()
                .any(|t| t != id && s.entries.get(t).is_some_and(|e| !e.pinned));
            facts
                .set("tab.active", s.tabs.active() == Some(*id))
                .set("tab.pinned", entry.pinned)
                .set("tab.muted", entry.muted)
                .set("tab.audible", entry.audible)
                .set("tab.grouped", entry.group.is_some())
                .set("tab.web", is_web(&entry.url))
                .set("tabs.others", others);
            data.workspaces = s
                .spaces
                .workspaces()
                .iter()
                .filter(|w| w.id != entry.workspace)
                .map(|w| WorkspaceChoice {
                    id: w.id,
                    name: w.name.clone(),
                    color: w.color,
                })
                .collect();
            facts.set("workspaces.others", !data.workspaces.is_empty());
        }
        MenuTarget::Group { id } => {
            let group = s
                .spaces
                .group(*id)
                .ok_or_else(|| format!("no group {id}"))?;
            facts.set("group.collapsed", group.collapsed);
            data.color = Some(group.color);
        }
        MenuTarget::Workspace { id } => {
            let w = s
                .spaces
                .workspaces()
                .iter()
                .find(|w| w.id == *id)
                .ok_or_else(|| format!("no workspace {id}"))?;
            facts.set("workspace.active", *id == s.active_workspace);
            data.color = Some(w.color);
            data.icon = Some(w.icon);
        }
        MenuTarget::Download { id } => {
            let d = s
                .downloads
                .iter()
                .find(|d| d.id == *id)
                .ok_or_else(|| format!("no download {id}"))?;
            facts.set("download.running", d.state == DownloadState::Running);
        }
        _ => {}
    }
    Ok((contexts, facts, data))
}

/// Opens the menu for something in the interface. In the compact sidebar a menu drawn
/// by the UI page would be cut off at the sidebar's edge, so it is shown natively.
fn open_ui_menu(target: MenuTarget, x: i32, y: i32) -> Result<(), String> {
    target.validate()?;
    let (built, contexts, native, view) = with_shell(|s| {
        let (contexts, facts, data) = ui_menu_parts(s, &target)?;
        let built = menus::build(&contexts, &facts, &data);
        Ok::<_, String>((
            built,
            contexts,
            s.compact && !s.settings_open,
            s.ui_view.clone(),
        ))
    })
    .map_err(|e| format!("cannot open a menu: {e}"))?;
    let point = view.map(|v| {
        let origin = View::from(&v).bounds_in_screen();
        Point {
            x: origin.x + x,
            y: origin.y + y,
        }
    });
    show_menu(
        MenuSubject::Ui(target),
        built,
        contexts[0],
        native,
        (x, y),
        point,
    );
    Ok(())
}

/// Records a menu as the open one, tells the UI page, and shows it natively at
/// `screen` if it is native.
fn show_menu(
    target: MenuSubject,
    built: Built,
    context: Context,
    native: bool,
    (x, y): (i32, i32),
    screen: Option<Point>,
) {
    if built.items.is_empty() {
        return;
    }
    let (token, window) = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        let token = s.next_menu;
        s.menu = Some(OpenMenu {
            token,
            target,
            built,
            open: true,
            native,
            x,
            y,
            context: context.name(),
        });
        (token, s.window.clone())
    });
    push_state();
    if !native {
        return;
    }
    let (Some(window), Some(screen)) = (window, screen) else {
        return eprintln!("error: cannot show a menu: the window is not ready");
    };
    let Some(mut model) = menu_model_create(Some(&mut NativeMenuDelegate::new(token))) else {
        return eprintln!("error: cannot create a native menu");
    };
    let items = with_shell(|s| s.menu.as_ref().map(|m| m.built.items.clone())).unwrap_or_default();
    fill_native_menu(&model, &items, &mut 0);
    window.show_menu(Some(&mut model), Some(&screen), MenuAnchorPosition::TOPLEFT);
}

/// Adds `items` to a native menu model; `submenus` counts the submenus added so far.
fn fill_native_menu(model: &MenuModel, items: &[MenuItem], submenus: &mut usize) {
    for item in items {
        match item {
            MenuItem::Action {
                id,
                label,
                chord,
                checked,
                radio,
                enabled,
                ..
            } => {
                let command = menus::native_id(*id);
                let label = CefString::from(label.as_str());
                match checked {
                    // All radio items of a menu belong to one choice.
                    Some(on) if *radio => {
                        model.add_radio_item(command, Some(&label), 1);
                        model.set_checked(command, i32::from(*on));
                    }
                    Some(on) => {
                        model.add_check_item(command, Some(&label));
                        model.set_checked(command, i32::from(*on));
                    }
                    None => {
                        model.add_item(command, Some(&label));
                    }
                }
                model.set_enabled(command, i32::from(*enabled));
                if let Some(c) = chord {
                    model.set_accelerator(
                        command,
                        c.key,
                        i32::from(c.shift),
                        i32::from(c.ctrl),
                        i32::from(c.alt),
                    );
                }
            }
            MenuItem::Separator => {
                model.add_separator();
            }
            MenuItem::Submenu { label, items, .. } => {
                let Some(command) = menus::native_submenu_id(*submenus) else {
                    eprintln!(
                        "error: menu has more than {} submenus; the rest are left out",
                        menus::MAX_SUBMENUS
                    );
                    continue;
                };
                *submenus += 1;
                if let Some(sub) =
                    model.add_sub_menu(command, Some(&CefString::from(label.as_str())))
                {
                    fill_native_menu(&sub, items, submenus);
                }
            }
        }
    }
}

wrap_menu_model_delegate! {
    struct NativeMenuDelegate {
        token: u32,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, command_id: i32, _flags: EventFlags) {
            if let Some(item) = menus::item_of_native(command_id) {
                post(Command::ChooseMenuItem { menu: self.token, item });
            }
        }

        fn menu_closed(&self, _model: Option<&mut MenuModel>) {
            post(Command::CloseMenu { menu: self.token });
        }
    }
}

/// Marks menu `token` closed. A native menu still on screen (when the UI page or a test
/// closes it) is taken down; after it closed by itself, that does nothing.
fn close_menu(token: u32) {
    let changed = with_shell(|s| match s.menu.as_mut() {
        Some(m) if m.token == token && m.open => {
            m.open = false;
            Some(m.native.then(|| s.window.clone()).flatten())
        }
        _ => None,
    });
    if let Some(window) = changed {
        if let Some(window) = window {
            window.cancel_menu();
        }
        push_state();
    }
}

/// Runs the chosen item of a menu, wherever it was shown. This is the one place every
/// menu choice passes through.
fn choose_menu_item(token: u32, item: u32) -> Result<(), String> {
    let chosen = with_shell(|s| {
        let menu = s.menu.as_mut().filter(|m| m.token == token)?;
        if !menus::is_enabled(&menu.built.items, item) {
            return None;
        }
        let (action, param) = menu.built.actions.get(item as usize)?.clone();
        // A native menu still open means the choice came from elsewhere (the UI page
        // or a test); it must not stay on screen.
        let cancel = (menu.native && menu.open)
            .then(|| s.window.clone())
            .flatten();
        menu.open = false;
        Some((action, param, menu.target.clone(), cancel))
    });
    let Some((action, param, target, cancel)) = chosen else {
        return Err(format!("menu {token} has no item {item} to choose"));
    };
    if let Some(window) = cancel {
        window.cancel_menu();
    }
    push_state();
    // Event bus: once it exists, emit the activation (`contribution.menu_invoked`,
    // docs/plugins.md section 9) here, with the action id and the menu's context.
    perform(action, &param, &target).map_err(|e| format!("cannot run {}: {e}", action.id()))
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

fn perform_in_ui(action: MenuAction, target: Option<&MenuTarget>, value: Option<&str>) {
    send_to_ui(&UiPerform {
        kind: "perform",
        action: action.id(),
        target,
        value,
    });
}

/// The frame editing actions apply to: the page's, or the UI page's focused field.
fn edit_frame(target: &MenuSubject) -> Option<Frame> {
    match target {
        MenuSubject::Page(page) => page.frame.clone().or_else(|| page.browser.focused_frame()),
        MenuSubject::Ui(_) => with_shell(|s| s.ui_browser.clone()).and_then(|b| b.focused_frame()),
        MenuSubject::Divider => None,
    }
}

/// Carries out a menu action on what the menu was opened for.
fn perform(action: MenuAction, param: &Param, target: &MenuSubject) -> Result<(), String> {
    let ui = match target {
        MenuSubject::Ui(t) => Some(t),
        _ => None,
    };
    let page = match target {
        MenuSubject::Page(p) => Some(p.as_ref()),
        _ => None,
    };
    let tab = match ui {
        Some(MenuTarget::Tab { id }) => Some(*id),
        _ => None,
    };
    let group = match ui {
        Some(MenuTarget::Group { id }) => Some(*id),
        _ => None,
    };
    let workspace = match ui {
        Some(MenuTarget::Workspace { id }) => {
            with_shell(|s| s.spaces.workspaces().iter().find(|w| w.id == *id).cloned())
        }
        _ => None,
    };
    let need = |what: &str| format!("needs {what}");
    let tab_url = |id: TabId| with_shell(|s| s.entries.get(&id).map(|e| e.url.clone()));
    let open_web = |url: &str| {
        if is_web(url) {
            new_tab(url)
        } else {
            Err(format!("{url:?} is not a web address"))
        }
    };
    let host = || {
        page.and_then(|p| p.browser.host())
            .ok_or_else(|| need("a page"))
    };
    match action {
        MenuAction::TabNew => run(Command::NewTab),
        MenuAction::TabReopen => run(Command::ReopenClosedTab),
        MenuAction::TabNewPrivate | MenuAction::LinkOpenInPrivateTab => {
            return Err("private tabs do not exist yet".into());
        }
        MenuAction::LinkOpenInContainerTab => return Err("container tabs do not exist yet".into()),
        MenuAction::TabDuplicate => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            return open_web(&tab_url(id).unwrap_or_default());
        }
        MenuAction::TabSplit => run(Command::SplitWith {
            id: tab.ok_or_else(|| need("a tab"))?,
        }),
        MenuAction::TabPin | MenuAction::TabUnpin => run(Command::SetPinned {
            id: tab.ok_or_else(|| need("a tab"))?,
            pinned: action == MenuAction::TabPin,
        }),
        MenuAction::TabMute | MenuAction::TabUnmute => run(Command::SetMuted {
            id: tab.ok_or_else(|| need("a tab"))?,
            muted: action == MenuAction::TabMute,
        }),
        MenuAction::TabNewGroup => run(Command::NewGroup {
            tab: tab.ok_or_else(|| need("a tab"))?,
        }),
        MenuAction::TabUngroup => run(Command::MoveTab {
            id: tab.ok_or_else(|| need("a tab"))?,
            before: None,
            workspace: None,
            group: None,
        }),
        MenuAction::TabMoveToWorkspace => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            let Param::Workspace(to) = param else {
                return Err(need("a workspace"));
            };
            if with_shell(|s| s.entries.get(&id).is_some_and(|e| e.pinned)) {
                run(Command::SetPinned { id, pinned: false });
            }
            run(Command::MoveTab {
                id,
                before: None,
                workspace: Some(*to),
                group: None,
            });
        }
        MenuAction::TabCopyAddress => {
            copy_text(&tab_url(tab.ok_or_else(|| need("a tab"))?).unwrap_or_default())
        }
        MenuAction::TabCloseOthers => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            let others: Vec<TabId> = with_shell(|s| {
                let workspace = s
                    .entries
                    .get(&id)
                    .map_or(s.active_workspace, |e| e.workspace);
                workspace_tabs(s, workspace)
                    .into_iter()
                    .filter(|t| *t != id && s.entries.get(t).is_some_and(|e| !e.pinned))
                    .collect()
            });
            for other in others {
                close_tab(Some(other));
            }
        }
        // The UI page animates the row away before asking to close the tab.
        MenuAction::TabClose
        | MenuAction::GroupRename
        | MenuAction::WorkspaceRename
        | MenuAction::WorkspaceManage
        | MenuAction::WorkspaceDelete
        | MenuAction::SettingToggle
        | MenuAction::SettingReset => perform_in_ui(action, ui, None),
        MenuAction::SettingChoose => {
            let Param::Text(value) = param else {
                return Err(need("a value"));
            };
            perform_in_ui(action, ui, Some(value));
        }
        MenuAction::GroupCollapse | MenuAction::GroupExpand => run(Command::SetGroupCollapsed {
            id: group.ok_or_else(|| need("a group"))?,
            collapsed: action == MenuAction::GroupCollapse,
        }),
        MenuAction::GroupSetColor => {
            let Param::Color(color) = param else {
                return Err(need("a colour"));
            };
            run(Command::SetGroupColor {
                id: group.ok_or_else(|| need("a group"))?,
                color: *color,
            });
        }
        MenuAction::GroupUngroup => run(Command::Ungroup {
            id: group.ok_or_else(|| need("a group"))?,
        }),
        MenuAction::GroupClose => run(Command::CloseGroup {
            id: group.ok_or_else(|| need("a group"))?,
        }),
        MenuAction::WorkspaceNew => run(Command::NewWorkspace),
        MenuAction::WorkspaceSwitch => run(Command::SwitchWorkspace {
            id: workspace.ok_or_else(|| need("a workspace"))?.id,
            focus: true,
        }),
        MenuAction::WorkspaceSetIcon | MenuAction::WorkspaceSetColor => {
            let w = workspace.ok_or_else(|| need("a workspace"))?;
            let (icon, color) = match param {
                Param::Icon(icon) => (*icon, w.color),
                Param::Color(color) => (w.icon, *color),
                _ => return Err(need("an icon or a colour")),
            };
            run(Command::StyleWorkspace {
                id: w.id,
                icon,
                color,
            });
        }
        MenuAction::SidebarToggleCompact => run(Command::SetCompact {
            compact: !with_shell(|s| s.compact),
        }),
        MenuAction::ThemeSystem => run(Command::SetFollowSystemTheme { follow: true }),
        MenuAction::ThemeLight | MenuAction::ThemeDark => {
            run(Command::SetFollowSystemTheme { follow: false });
            run(Command::SetTheme {
                light: action == MenuAction::ThemeLight,
            });
        }
        MenuAction::SettingsOpen | MenuAction::SettingsClose => run(Command::SetSettingsOpen {
            open: action == MenuAction::SettingsOpen,
        }),
        MenuAction::DownloadCancel | MenuAction::DownloadCopyName => {
            let Some(MenuTarget::Download { id }) = ui else {
                return Err(need("a download"));
            };
            if action == MenuAction::DownloadCancel {
                run(Command::CancelDownload { id: *id });
            } else {
                let name = with_shell(|s| {
                    s.downloads
                        .iter()
                        .find(|d| d.id == *id)
                        .map(|d| d.name.clone())
                });
                copy_text(&name.ok_or_else(|| format!("no download {id}"))?);
            }
        }
        MenuAction::DownloadsShowFolder => run(Command::ShowDownloads),
        MenuAction::SplitCenter => run(Command::DragSplit { screen_x: None }),
        MenuAction::SplitClose => run(Command::CloseSplit),
        MenuAction::NavBack
        | MenuAction::NavForward
        | MenuAction::NavReload
        | MenuAction::NavStop => {
            let browser = &page.ok_or_else(|| need("a page"))?.browser;
            match action {
                MenuAction::NavBack => browser.go_back(),
                MenuAction::NavForward => browser.go_forward(),
                MenuAction::NavReload => browser.reload(),
                _ => browser.stop_load(),
            }
        }
        MenuAction::PageCopyAddress => {
            let url = match page {
                Some(p) => p.page_url.clone(),
                None => with_shell(|s| {
                    s.tabs
                        .active()
                        .and_then(|id| s.entries.get(&id))
                        .map(|e| e.url.clone())
                })
                .unwrap_or_default(),
            };
            copy_text(&url);
        }
        MenuAction::PageInspect => {
            // Checked again here: developer tools on the real profile would expose its
            // cookies and storage to anything that can drive them.
            if !with_shell(|s| s.throwaway) {
                return Err("developer tools are only available on a throwaway profile".into());
            }
            let point = page.map(|p| p.point.clone());
            host()?.show_dev_tools(None, None, None, point.as_ref());
        }
        MenuAction::AddressPasteAndGo => {
            let frame = edit_frame(target).ok_or_else(|| need("the address bar"))?;
            frame.select_all();
            frame.paste();
            // Processed by the UI page after the paste, which arrives first.
            perform_in_ui(action, ui, None);
        }
        MenuAction::LinkOpenInNewTab => return open_web(&page.ok_or_else(|| need("a link"))?.link),
        MenuAction::LinkDownload => {
            host()?.start_download(Some(&CefString::from(page.map_or("", |p| p.link.as_str()))))
        }
        MenuAction::LinkCopy => copy_text(&page.ok_or_else(|| need("a link"))?.link),
        MenuAction::ImageOpenInNewTab | MenuAction::MediaOpenInNewTab => {
            return open_web(&page.ok_or_else(|| need("an image or video"))?.source);
        }
        MenuAction::ImageDownload | MenuAction::MediaDownload => host()?.start_download(Some(
            &CefString::from(page.map_or("", |p| p.source.as_str())),
        )),
        MenuAction::ImageCopyAddress | MenuAction::MediaCopyAddress => {
            copy_text(&page.ok_or_else(|| need("an image or video"))?.source)
        }
        MenuAction::SelectionSearch => {
            let text = &page.ok_or_else(|| need("a selection"))?.selection;
            return new_tab(&omnibox::search(text, with_shell(|s| s.search)));
        }
        MenuAction::SpellingReplace => {
            let Param::Text(word) = param else {
                return Err(need("a word"));
            };
            host()?.replace_misspelling(Some(&CefString::from(word.as_str())));
        }
        MenuAction::SpellingAddWord => {
            let word = page.map(|p| p.misspelled.clone()).unwrap_or_default();
            host()?.add_word_to_dictionary(Some(&CefString::from(word.as_str())));
        }
        MenuAction::EditUndo
        | MenuAction::EditRedo
        | MenuAction::EditCut
        | MenuAction::EditCopy
        | MenuAction::EditPaste
        | MenuAction::EditPastePlain
        | MenuAction::EditDelete
        | MenuAction::EditSelectAll => {
            let frame = edit_frame(target).ok_or_else(|| need("a text field"))?;
            match action {
                MenuAction::EditUndo => frame.undo(),
                MenuAction::EditRedo => frame.redo(),
                MenuAction::EditCut => frame.cut(),
                MenuAction::EditCopy => frame.copy(),
                MenuAction::EditPaste => frame.paste(),
                MenuAction::EditPastePlain => frame.paste_and_match_style(),
                MenuAction::EditDelete => frame.del(),
                _ => frame.select_all(),
            }
        }
    }
    Ok(())
}

/// Opens the menu for a page from CEF's context menu parameters.
fn open_page_menu(browser: &Browser, frame: Option<&Frame>, params: &ContextMenuParams) {
    let string = |s: CefStringUserfree| CefString::from(&s).to_string();
    let type_flags = cef::sys::cef_context_menu_type_flags_t::from(params.type_flags()).0;
    let edit = cef::sys::cef_context_menu_edit_state_flags_t::from(params.edit_state_flags()).0;
    let has = |flag: cef::sys::cef_context_menu_type_flags_t| type_flags & flag.0 != 0;
    let can = |flag: cef::sys::cef_context_menu_edit_state_flags_t| edit & flag.0 != 0;
    let media_type = params.media_type();
    let link = string(params.link_url());
    let source = string(params.source_url());
    let selection = string(params.selection_text());
    let misspelled = string(params.misspelled_word());
    let page_url = string(params.page_url());
    let mut suggestions = CefStringList::new();
    params.dictionary_suggestions(Some(&mut suggestions));
    let (x, y) = (params.xcoord(), params.ycoord());

    use cef::sys::cef_context_menu_edit_state_flags_t as E;
    use cef::sys::cef_context_menu_type_flags_t as T;
    let image = media_type == ContextMenuMediaType::IMAGE;
    let media =
        media_type == ContextMenuMediaType::VIDEO || media_type == ContextMenuMediaType::AUDIO;
    let id = browser.identifier();
    let (engine, throwaway, view, tab) = with_shell(|s| {
        let tab = s
            .entries
            .iter()
            .find(|(_, e)| e.browser.as_ref().is_some_and(|b| b.identifier() == id));
        (
            s.search,
            s.throwaway,
            tab.and_then(|(_, e)| e.view.clone()),
            tab.map(|(_, e)| (e.loading, e.can_go_back, e.can_go_forward)),
        )
    });
    let Some((loading, can_go_back, can_go_forward)) = tab else {
        return eprintln!("error: context menu for a browser that is not a tab");
    };
    let mut facts = Facts::default();
    facts
        .set("link", has(T::CM_TYPEFLAG_LINK) && !link.is_empty())
        .set("link.web", is_web(&link))
        .set("image", image)
        .set("image.web", image && is_web(&source))
        .set(
            "image.has_address",
            image && !source.is_empty() && !source.starts_with("data:"),
        )
        .set("media", media)
        .set("media.web", media && is_web(&source))
        .set(
            "media.has_address",
            media && !source.is_empty() && !source.starts_with("blob:"),
        )
        .set(
            "media.noun",
            if media_type == ContextMenuMediaType::AUDIO {
                "audio"
            } else {
                "video"
            },
        )
        .set(
            "selection",
            has(T::CM_TYPEFLAG_SELECTION) && !selection.trim().is_empty(),
        )
        .set(
            "selection.text",
            menus::shorten(&selection, MENU_SELECTION_CHARS),
        )
        .set("editable", has(T::CM_TYPEFLAG_EDITABLE))
        .set("misspelled", !misspelled.is_empty())
        .set("can_undo", can(E::CM_EDITFLAG_CAN_UNDO))
        .set("can_redo", can(E::CM_EDITFLAG_CAN_REDO))
        .set("can_cut", can(E::CM_EDITFLAG_CAN_CUT))
        .set("can_copy", can(E::CM_EDITFLAG_CAN_COPY))
        .set("can_paste", can(E::CM_EDITFLAG_CAN_PASTE))
        .set("can_delete", can(E::CM_EDITFLAG_CAN_DELETE))
        .set("can_select_all", can(E::CM_EDITFLAG_CAN_SELECT_ALL))
        .set("can_go_back", can_go_back)
        .set("can_go_forward", can_go_forward)
        .set("loading", loading)
        .set("page.has_address", !page_url.is_empty())
        .set("search.engine", engine.name());
    let data = MenuData {
        suggestions: suggestions
            .into_iter()
            .take(MAX_SPELLING_SUGGESTIONS)
            .collect(),
        ..Default::default()
    };
    let mut contexts = menus::page_contexts(&facts, throwaway);
    let mut built = menus::build(&contexts, &facts, &data);
    // Something with nothing to offer (an inline image without an address): the page's
    // own entries rather than no menu at all.
    if built.items.is_empty() {
        facts
            .set("link", false)
            .set("image", false)
            .set("media", false);
        contexts = menus::page_contexts(&facts, throwaway);
        built = menus::build(&contexts, &facts, &data);
    }
    let screen = view.map(|v| {
        let origin = View::from(&v).bounds_in_screen();
        Point {
            x: origin.x + x,
            y: origin.y + y,
        }
    });
    let page = PageMenu {
        browser: browser.clone(),
        frame: frame.cloned(),
        link,
        source,
        selection,
        misspelled,
        page_url,
        point: Point { x, y },
    };
    show_menu(
        MenuSubject::Page(Box::new(page)),
        built,
        contexts[0],
        true,
        (0, 0),
        screen,
    );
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
            _browser: Option<&mut Browser>,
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
            let screen = with_shell(|s| s.divider.as_ref().map(|(v, _)| View::from(v).bounds_in_screen()))
                .map(|origin| Point { x: origin.x + x, y: origin.y + y });
            let built = menus::build(&[Context::Divider], &Facts::default(), &MenuData::default());
            show_menu(MenuSubject::Divider, built, Context::Divider, true, (0, 0), screen);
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
            _browser: Option<&mut Browser>,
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
            // Popups and target=_blank links open as tabs in this window.
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            if !url.is_empty() {
                post(Command::OpenTab { url });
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

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            browser_closed();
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

fn browser_closed() {
    if OPEN_BROWSERS.fetch_sub(1, Ordering::SeqCst) == 1 {
        quit_message_loop();
    }
}

wrap_display_handler! {
    struct TabDisplayHandler;

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            let mut url = String::new();
            let active = update_tab(browser, |e| {
                e.title = title.clone();
                url = e.url.clone();
            });
            with_shell(|s| history::retitle(&mut s.history, &url, &title));
            if active == Some(true) {
                set_window_title(&title);
            }
        }

        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                let url = url.map(|u| u.to_string()).unwrap_or_default();
                // Error pages are data: URLs; keep showing the address that failed.
                if !url.starts_with("data:") {
                    with_shell(|s| history::record(&mut s.history, &url, ""));
                    update_tab(browser, |e| e.url = url);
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
            update_tab(browser, |e| {
                e.loading = is_loading == 1;
                e.can_go_back = can_go_back == 1;
                e.can_go_forward = can_go_forward == 1;
            });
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
            update_tab(browser, |e| e.url = failed);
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
            match commands::shortcut(event.windows_key_code, event.modifiers) {
                Some(command) => {
                    post(command);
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
            }
        }

        fn on_context_released(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let is_ui_main = browser.as_deref().is_some_and(renderer_is_ui)
                && frame.as_deref().is_some_and(|f| f.is_main() == 1);
            if is_ui_main {
                renderer_router().on_context_released(browser.cloned(), frame.cloned(), context.cloned());
            }
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            i32::from(renderer_router().on_process_message_received(
                browser.cloned(),
                frame.cloned(),
                Some(source_process),
                message.cloned(),
            ))
        }
    }
}
