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

use crate::developer::devtools;
use crate::developer::dock::{self, DockSide};
use crate::input::actions;
use crate::input::keymap::{self, BindError, Chord, Gesture, Gestures, Keymap, Target};
use crate::input::menu_actions::MenuAction;
use crate::input::menus::{
    self, Built, ContainerChoice, Context, Facts, MenuData, MenuItem, MenuTarget, Param,
    WorkspaceChoice,
};
use crate::memory::governor::{self, Action, Policy, TabFacts};
#[cfg(target_os = "linux")]
use crate::memory::memstat::{self, Monitor};
use crate::memory::workers::Workers;
use crate::navigation::bookmarks;
use crate::navigation::downloads;
use crate::navigation::error_page;
use crate::navigation::history::{self, Visit};
use crate::navigation::omnibox::{self, SearchEngine};
use crate::navigation::search::{self, CustomEngine, CustomRef, EngineId, Template};
use crate::navigation::suggest;
use crate::security::certificate;
use crate::security::cookies::{self, CookieFields, CookieList};
use crate::security::prompts;
use crate::security::shield::{self, inject, lists::FilterList};
use crate::security::sitecard::{
    self, CardKind, CardSession, CertFacts, LockCard, Pending, PermissionAnswer, ShieldCard,
    SiteAddress, SslFacts, StorageUse,
};
use crate::settings::{self, Accent, AddressBar, Corners, Density, Settings, SidebarSide};
#[cfg(target_os = "linux")]
use crate::system::scope;
use crate::ui::bus::{self, Bus, Subscription};
use crate::ui::commands::{self, Command};
use crate::ui::corners::{self, Corner};
use crate::ui::events::{Capability, Event, EventKind, Location, Setting};
use crate::ui::icon;
use crate::ui::surface;
use crate::workspace::session::{
    self, Container, ContainerId, Containers, Open, PrivateId, Session,
};
use crate::workspace::spaces::{self, Group, GroupId, Spaces, Workspace, WorkspaceId};
use crate::workspace::tabs::{self, TabId, TabList};
use crate::workspace::zoom;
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

/// Width of the sidebar UI view (navigation, address bar and tabs), in DIP.
const SIDEBAR_WIDTH: i32 = 248;
/// Width of the sidebar in compact mode (icons only), in DIP.
const COMPACT_SIDEBAR_WIDTH: i32 = 52;
/// Recent sites shown on the new tab page: two rows at common window widths.
const NEW_TAB_SITES: usize = 8;
/// Gap between the page and the window edges, so the page sits on the window background.
const PAGE_MARGIN: i32 = 8;
/// Height of the top bar (navigation buttons and address bar) above the pages, in DIP,
/// including the gap above the page.
const TOP_BAR_HEIGHT: i32 = 40;
/// Window name the UI page gives its top bar (`window.open`); see `on_before_popup`.
const TOP_BAR_NAME: &str = "browser-top-bar";
/// The window draws its own title bar (the top bar, with the window buttons) instead of
/// the system's frame. Windows only: there CEF turns the top bar's draggable regions into
/// the title bar's (moving, snapping, double-click to maximize). On Linux the frame stays
/// the compositor's, which also keeps Wayland's server-side decorations.
const FRAMELESS: bool = cfg!(windows);
/// Window name of the surface the UI page draws menus and dropdowns into over the
/// window (see `adopt_surface`).
const SURFACE_NAME: &str = "browser-surface";
/// Window names the UI page gives the dock's header and splitter (`window.open`); see
/// `on_before_popup`.
const DOCK_HEADER_NAME: &str = "browser-dock-header";
const DOCK_SPLITTER_NAME: &str = "browser-dock-splitter";
/// Height of the dock's header (its name, tools and buttons), in DIP: the height of
/// `.dock-header` in `ui/src/styles.css`.
const DOCK_HEADER_HEIGHT: i32 = 36;
/// Interval of the dock's motion steps, in ms. Each step is placed by the time elapsed,
/// so a late step skips ahead instead of slowing the motion down.
const DOCK_STEP_MS: i64 = 8;
/// How long the splitter rests before its new position is saved, in ms.
const DOCK_SAVE_MS: i64 = 400;
/// Window background behind the page, as ARGB, in the dark and light themes. They match
/// `--ground` in `ui/src/styles.css`.
const WINDOW_BACKGROUND: u32 = 0xFF1C_1C1E;
const LIGHT_BACKGROUND: u32 = 0xFFF2_F0EC;
/// Corner radius of the page area, in DIP.
const PAGE_RADIUS: i32 = 10;
/// Largest favicon edge requested from a page, in pixels (16 DIP at 2x scale).
const FAVICON_SIZE: u32 = 32;
/// Most address-bar suggestions from open tabs and history shown at once.
const MAX_SUGGESTIONS: usize = 8;
/// Most address-bar suggestions shown at once, including the search engine's.
const MAX_ALL_SUGGESTIONS: usize = 8;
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
    /// The event bus, apart from `SHELL` so that events can be emitted while the shell
    /// state is borrowed (see `emit`).
    static BUS: RefCell<Bus> = RefCell::new(Bus::new());
    /// A flush of the bus is posted and has not run yet.
    static FLUSH_POSTED: Cell<bool> = const { Cell::new(false) };
}

/// Name of the built-in event receiver that prints events (`--log-events`).
const LOG_RECEIVER: &str = "browser.log";

#[derive(Default)]
struct Shell {
    window: Option<Window>,
    /// The page column next to the sidebar: the top bar (when shown) above the stage.
    column: Option<Panel>,
    /// The pages (`content`) and, on throwaway profiles, the dock after them (see
    /// `create_dock`).
    stage: Option<Panel>,
    stage_layout: Option<BoxLayout>,
    content: Option<Panel>,
    content_layout: Option<BoxLayout>,
    /// The row below the top bar: the sidebar and the page column.
    row: Option<Panel>,
    /// The top bar: a window the UI page opens and draws into (see `adopt_top_bar`).
    /// Created the first time the address bar moves to the top; hidden, not closed,
    /// when it moves back.
    top_bar: Option<BrowserView>,
    top_bar_browser: Option<Browser>,
    /// DevTools message asking the UI page to open the top bar, until it answers.
    top_bar_request: Option<i32>,
    /// The surface over the window that menus and dropdowns are drawn on (see
    /// `adopt_surface`): only its overlay controller is kept, the view tree owns the view.
    surface: Option<OverlayController>,
    surface_browser: Option<Browser>,
    surface_request: Option<i32>,
    /// The windows the UI page is opening, in order, from `on_before_popup` until their
    /// views exist: at startup it may open the top bar and the surface back to back.
    opening: std::collections::VecDeque<Popup>,
    /// What the surface shows now (see `SurfaceUse`).
    surface_use: Option<SurfaceUse>,
    /// The overlay that covers the surface while it gets its size (see `add_veil`), and
    /// the use it covers.
    veil: Option<OverlayController>,
    veil_token: Option<u32>,
    address_bar: AddressBar,
    sidebar_side: SidebarSide,
    /// The interface's look (see `settings::Accent` and the others).
    accent: Accent,
    density: Density,
    corners: Corners,
    glass: bool,
    /// Corner masks, one set per page (two in split view).
    corner_masks: Vec<CornerMask>,
    /// Share of the page area the left page takes in split view; `None`: half.
    split_ratio: Option<f64>,
    /// The divider between split pages while split view is on, and its browser.
    divider: Option<(BrowserView, OverlayController)>,
    divider_browser: Option<Browser>,
    /// The panel of developer tools beside or below the pages (see `dock`).
    dock: Dock,
    /// DevTools frontends being given the browser's appearance, by browser id (see
    /// `style_devtools`).
    devtools_styles: HashMap<i32, StyleRun>,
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
    /// URLs of closed tabs and their sessions, most recent last, for Ctrl+Shift+T.
    closed: Vec<(String, Session)>,
    /// Result of the search in the active tab while the find bar is open.
    find: Option<UiFind>,
    /// The tab being searched since the search started (`find.started`), so that each
    /// typed letter does not report a new search.
    searching: Option<TabId>,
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
    /// Counts address-bar inputs, so an answer for older input is recognised and dropped.
    suggest_generation: u64,
    /// The remote suggestion request for the current input, waiting or running.
    suggest_pending: Option<PendingSuggest>,
    /// Settings the UI shows and changes (see `settings::Settings`).
    search: EngineId,
    custom_engines: Vec<CustomEngine>,
    /// The user's bookmarks, newest first (see `bookmarks`).
    bookmarks: Vec<bookmarks::Bookmark>,
    remote_suggestions: bool,
    follow_system: bool,
    ad_blocking: bool,
    filter_lists: Vec<FilterList>,
    /// What the filter-lists worker last reported.
    filters: shield::FilterStatus,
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
    /// The open site card, or the last one (see `OpenCard`).
    card: Option<OpenCard>,
    /// Answers to permission requests while the browser runs, for the lock card.
    permission_answers: Vec<prompts::Answer>,
    /// The profile is a throwaway one (`guard::is_throwaway`): developer entries show.
    throwaway: bool,
    /// Hotkeys and sidebar gestures (see `keymap`).
    keymap: Keymap,
    gestures: Gestures,
    /// The action whose new shortcut the next key pressed in the UI becomes.
    recording: Option<actions::Action>,
    /// Why the last shortcut the user recorded was not bound, until the next attempt.
    shortcut_notice: Option<UiShortcutNotice>,
    /// Request contexts of the sessions other than the default one, kept while any tab
    /// (discarded ones included) belongs to the session. Dropping a private session's
    /// context, once its browsers are gone, is what discards its data.
    contexts: HashMap<Session, RequestContext>,
    /// Last private session id handed out; ids are never reused.
    last_private: PrivateId,
    /// The profile's containers (see `session::Containers`).
    containers: Containers,
    /// Containers deleted whose data directories are removed at the next start; kept in
    /// `settings.json` until then (see `session::remove_leftovers`).
    deleted_containers: Vec<ContainerId>,
    /// Root of the profile, where containers keep their data.
    data_dir: std::path::PathBuf,
    /// A message for the user that the UI shows until it is dismissed.
    notice: Option<String>,
    /// Saved passwords and keyrings (see `passwords`).
    passwords: passwords::Passwords,
}

/// The windows the UI page may open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    TopBar,
    Surface,
    DockHeader,
    DockSplitter,
}

/// The dock (see `dock`): built after the pages in the stage on throwaway profiles,
/// hidden until DevTools open. It holds the splitter, the header and the DevTools of
/// one tab.
#[derive(Default)]
struct Dock {
    /// Before the dock: it takes the room the dock does not take yet (or any more)
    /// while it moves, so the pages keep their size.
    spacer: Option<Panel>,
    /// The splitter beside (or above) the column; its layout follows the side.
    panel: Option<Panel>,
    panel_layout: Option<BoxLayout>,
    /// The header above the tools.
    column: Option<Panel>,
    column_layout: Option<BoxLayout>,
    /// The header and the splitter: windows the UI page opens and draws into, like the
    /// top bar (see `adopt_dock_part`).
    header: Option<BrowserView>,
    header_browser: Option<Browser>,
    header_request: Option<i32>,
    splitter: Option<BrowserView>,
    splitter_browser: Option<Browser>,
    splitter_request: Option<i32>,
    side: DockSide,
    /// The share of the room the dock takes on each side, in permille (see `dock`).
    share_right: u32,
    share_bottom: u32,
    /// The pages keep room for the dock: the active tab's DevTools are on screen.
    open: bool,
    /// How much of the dock is on screen, from 0 to 1.
    shown: f64,
    motion: Option<Motion>,
    /// The page margins in use, with the room for the dock while it is open.
    margins: Option<surface::Margins>,
    /// The dock's length at rest along the stage's axis, without its outer margin
    /// (see `measure_dock`).
    rest: Option<i32>,
    /// Masks for the bottom corners of the tools; the header rounds its own top ones.
    /// Like the page masks, only their overlay controllers are kept.
    masks: Vec<(Corner, OverlayController)>,
    /// Counts drags of the splitter, so that only the last one is saved.
    saves: u64,
    /// DevTools of closed tabs, until their browser has closed.
    closing: Vec<(Option<Browser>, BrowserView)>,
}

impl Dock {
    fn share(&self) -> u32 {
        match self.side {
            DockSide::Right => self.share_right,
            DockSide::Bottom => self.share_bottom,
        }
    }
}

/// The dock sliding in or out.
struct Motion {
    from: f64,
    to: f64,
    started: Instant,
    duration: Duration,
    /// The tab whose DevTools close once the dock has slid out.
    close: Option<TabId>,
}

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
    /// Where the file is on disk, as CEF reports it.
    #[serde(skip)]
    path: std::path::PathBuf,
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
    /// Cookie jar and storage of the tab, fixed for its life (see `session`).
    session: Session,
    /// DevTools for this tab, shown in the dock while the tab is active (throwaway
    /// profiles only), their browser, and the connection between them and the page.
    devtools: Option<BrowserView>,
    devtools_browser: Option<Browser>,
    bridge: Option<Bridge>,
}

impl TabEntry {
    fn new(url: &str, session: Session) -> Self {
        Self {
            session,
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
            devtools: None,
            devtools_browser: None,
            bridge: None,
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
    /// The window has no frame of its own: the top bar draws minimize, maximize and
    /// close (see `FRAMELESS`).
    window_buttons: bool,
    /// The "Passwords & keys" settings.
    passwords: passwords::UiPasswords,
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
    accent: Accent,
    density: Density,
    corners: Corners,
    glass: bool,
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
    /// Its page is bookmarked.
    bookmarked: bool,
}

fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> R {
    SHELL.with(|s| f(&mut s.borrow_mut()))
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

/// Reports that something happened. `payload` runs only if a receiver gets `kind`,
/// so an event nobody receives costs one atomic load. Call it after the change took
/// effect, on the UI thread, outside `with_shell` if `payload` reads the shell state;
/// `payload` must not emit. Delivery happens later, in a posted task.
fn emit(kind: EventKind, payload: impl FnOnce() -> Event) {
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
            // Plugin hosts, which receive batches through their own subscription, do
            // not exist yet; the bus has no other receivers.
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

/// The built-in receiver behind `--log-events`: every event a plugin with low- and
/// medium-grade capabilities could receive, printed to stderr. Addresses, titles and
/// download names need High-grade capabilities, so they never reach the log.
fn log_subscription() -> Subscription {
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
        crate::security::guard::apply_ptrace_plan().clone(),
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
        s.accent = prefs.accent;
        s.density = prefs.density;
        s.corners = prefs.corners;
        s.glass = prefs.glass;
        // Validated by `Settings::sanitized`.
        s.dock.side = prefs.dock_side;
        s.dock.share_right = prefs.dock_width;
        s.dock.share_bottom = prefs.dock_height;
        s.search = prefs.search;
        s.custom_engines = prefs.custom_engines.clone();
        s.bookmarks = prefs.bookmarks.clone();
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

/// The margins of the page area: on the side away from the sidebar, at the bottom and,
/// without the top bar, at the top. The sidebar and the top bar bring their own gap.
fn page_margins(side: SidebarSide, top_bar: bool) -> surface::Margins {
    let (left, right) = match side {
        SidebarSide::Left => (0, PAGE_MARGIN),
        SidebarSide::Right => (PAGE_MARGIN, 0),
    };
    surface::Margins {
        top: if top_bar { 0 } else { PAGE_MARGIN },
        left,
        bottom: PAGE_MARGIN,
        right,
    }
}

/// The layout of the page area: pages side by side (one at a time, or two in split view
/// with a gap between), inside `margins`.
fn page_layout(margins: surface::Margins) -> BoxLayoutSettings {
    BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: PAGE_MARGIN,
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: Insets {
            top: margins.top,
            left: margins.left,
            bottom: margins.bottom,
            right: margins.right,
        },
        ..Default::default()
    }
}

/// Lays out the window: the sidebar UI view on one side, and the page column (the top
/// bar when shown, above the content panel with the pages) filling the rest. The top
/// bar spans the page column rather than the whole window: the sidebar keeps its full
/// height, moving the sidebar to the other side only reorders the window's two
/// children, and the sidebar view is untouched when the top bar comes or goes.
fn build_window(window: &mut Window, start_url: &str) -> Result<(), String> {
    let horizontal = BoxLayoutSettings {
        horizontal: 1,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let vertical = BoxLayoutSettings {
        horizontal: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    View::from(&*window).set_background_color(background());
    // A column: the top bar (added when the UI page opens it, see `adopt_top_bar`) across
    // the whole width, and below it a row with the sidebar and the pages.
    let window_layout = window
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the window layout")?;
    let row = panel_create(Some(&mut ColumnPanelDelegate::new()))
        .ok_or("cannot create the sidebar and page row")?;
    let layout = row
        .set_to_box_layout(Some(&horizontal))
        .ok_or("cannot set the sidebar and page row's layout")?;
    let mut row_as_view = View::from(&row);
    window.add_child_view(Some(&mut row_as_view));
    window_layout.set_flex_for_view(Some(&mut row_as_view), 1);

    let ui_url = with_shell(|s| s.ui_url.clone());
    let mut extra = dictionary_value_create().ok_or("cannot create the UI marker")?;
    extra.set_bool(Some(&CefString::from(UI_BROWSER_KEY)), 1);
    let mut ui_client = UiClient::new();
    let mut ui_delegate = UiViewDelegate::new();
    let ui_view = browser_view_create(
        Some(&mut ui_client),
        Some(&CefString::from(ui_url.as_str())),
        Some(&BrowserSettings {
            // Paint the window background until the UI page renders, instead of white.
            background_color: background(),
            // The UI page may write the clipboard without a click of its own, so menu
            // entries such as "Copy link address" work from native menus too, and read it
            // with `execCommand("paste")` for the sidebar's clipboard gesture. The page is
            // a data: URL, not a secure context, so the asynchronous Clipboard API does
            // not exist there, and Chromium hands it the clipboard's contents only while
            // it handles the user's own input. Tabs keep the defaults, which refuse both.
            javascript_access_clipboard: State::ENABLED,
            javascript_dom_paste: State::ENABLED,
            ..Default::default()
        }),
        Some(&mut extra),
        None,
        Some(&mut ui_delegate),
    )
    .ok_or("cannot create the UI view")?;
    let mut ui_as_view = View::from(&ui_view);
    row.add_child_view(Some(&mut ui_as_view));
    layout.set_flex_for_view(Some(&mut ui_as_view), 0);

    let column = panel_create(Some(&mut ColumnPanelDelegate::new()))
        .ok_or("cannot create the page column")?;
    let column_layout = column
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the page column layout")?;
    let mut column_as_view = View::from(&column);
    row.add_child_view(Some(&mut column_as_view));
    layout.set_flex_for_view(Some(&mut column_as_view), 1);

    let mut panel_delegate = ContentPanelDelegate::new();
    let content =
        panel_create(Some(&mut panel_delegate)).ok_or("cannot create the content panel")?;
    let side = with_shell(|s| s.sidebar_side);
    let margins = page_margins(side, false);
    let content_layout = content
        .set_to_box_layout(Some(&page_layout(margins)))
        .ok_or("cannot set the content layout")?;
    let stage =
        panel_create(Some(&mut StagePanelDelegate::new())).ok_or("cannot create the page area")?;
    let stage_layout = stage
        .set_to_box_layout(Some(&horizontal))
        .ok_or("cannot set the page area's layout")?;
    let mut stage_as_view = View::from(&stage);
    stage_as_view.set_background_color(background());
    column.add_child_view(Some(&mut stage_as_view));
    column_layout.set_flex_for_view(Some(&mut stage_as_view), 1);
    let mut content_as_view = View::from(&content);
    content_as_view.set_background_color(background());
    stage.add_child_view(Some(&mut content_as_view));
    stage_layout.set_flex_for_view(Some(&mut content_as_view), 1);
    with_shell(|s| {
        s.stage = Some(stage.clone());
        s.stage_layout = Some(stage_layout.clone());
    });
    if with_shell(|s| s.throwaway)
        && let Err(e) = create_dock(&stage, &stage_layout)
    {
        eprintln!("error: {e}; developer tools are not available");
    }

    with_shell(|s| {
        s.window = Some(window.clone());
        s.row = Some(row.clone());
        s.column = Some(column);
        s.content = Some(content);
        s.content_layout = Some(content_layout);
        s.dock.margins = Some(margins);
        s.ui_view = Some(ui_view);
    });
    if side == SidebarSide::Right {
        // -1: the last place.
        row.reorder_child_view(Some(&mut ui_as_view), -1);
    }

    if with_shell(|s| s.dock.panel.is_some()) {
        // The dock's margins follow the page area's.
        set_stage_layout();
    }
    new_tab(start_url, Open::Normal, None)
}

/// Applies the layout settings: the sidebar's side, the top bar shown or hidden, and
/// the page margins that go with them. The pages and their corners follow in the next
/// layout (see `ContentPanelDelegate`).
fn apply_layout() {
    let (window, row, ui_view, content, top_bar, side) = with_shell(|s| {
        (
            s.window.clone(),
            s.row.clone(),
            s.ui_view.clone(),
            s.content.clone(),
            s.top_bar.clone(),
            s.sidebar_side,
        )
    });
    let (Some(window), Some(row), Some(_)) = (window, row, content) else {
        return;
    };
    if let Some(ui_view) = ui_view {
        let index = match side {
            SidebarSide::Left => 0,
            // -1: the last place.
            SidebarSide::Right => -1,
        };
        row.reorder_child_view(Some(&mut View::from(&ui_view)), index);
    }
    // The top bar is the window's title bar: always shown, with the address field in it
    // or in the sidebar (`AddressBar`).
    if let Some(bar) = &top_bar {
        View::from(bar).set_visible(1);
    }
    window.layout();
    set_page_margins(true);
    if with_shell(|s| s.dock.panel.is_some()) {
        // The dock's margins follow the page area's.
        set_stage_layout();
    }
}

/// The page area's margins without the dock.
fn base_margins(s: &Shell) -> surface::Margins {
    page_margins(s.sidebar_side, s.top_bar.is_some())
}

/// The page area's margins now: none on the side of the dock while it is in the
/// layout, where its splitter makes the gap.
fn margins_now(s: &Shell) -> surface::Margins {
    let base = base_margins(s);
    if !(s.dock.open || s.dock.motion.is_some()) {
        return base;
    }
    match s.dock.side {
        DockSide::Right => surface::Margins { right: 0, ..base },
        DockSide::Bottom => surface::Margins { bottom: 0, ..base },
    }
}

/// Lays out the pages inside the page area's margins (see `margins_now`): `always`, or
/// only when the margins changed. A box layout's margins are fixed when it is made, so
/// a new one replaces it; flex weights belong to the layout, and `layout_pages` sets
/// them again for the pages on screen.
fn set_page_margins(always: bool) {
    let (content, margins, changed) = with_shell(|s| {
        let margins = margins_now(s);
        (s.content.clone(), margins, s.dock.margins != Some(margins))
    });
    let Some(content) = content.filter(|_| changed || always) else {
        return;
    };
    if changed {
        match content.set_to_box_layout(Some(&page_layout(margins))) {
            Some(layout) => with_shell(|s| {
                s.content_layout = Some(layout);
                s.dock.margins = Some(margins);
            }),
            None => {
                eprintln!("error: cannot set the page layout; the margins stay as they were")
            }
        }
    }
    layout_pages();
}

/// Asks the UI page to open its top bar when the address bar is set to the top and
/// there is none yet. Chromium lets a page open a window only during a user gesture
/// (the popup blocker; lifting it would lift it for web pages too), and the bar must
/// also open at startup, when the user did nothing. The request therefore runs as a
/// gesture through DevTools, which here only the browser process can use; the answer
/// is checked in `UiDevToolsObserver`.
fn ensure_top_bar() {
    let (ui, needed) = with_shell(|s| {
        let needed = s.top_bar.is_none() && s.top_bar_request.is_none();
        (s.ui_browser.clone(), needed)
    });
    let Some(ui) = ui.filter(|_| needed) else {
        return;
    };
    match evaluate_as_gesture(&ui, "openTopBar()") {
        Ok(id) => with_shell(|s| s.top_bar_request = Some(id)),
        Err(e) => eprintln!("error: cannot ask the browser UI to open the top bar: {e}"),
    }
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

/// Asks the UI page to open the surface it draws menus and dropdowns on, once, as soon
/// as it is ready, so that no menu waits for a window to open (see `adopt_surface`).
fn ensure_surface() {
    let (ui, needed) = with_shell(|s| {
        let needed =
            s.surface_browser.is_none() && s.surface.is_none() && s.surface_request.is_none();
        (s.ui_browser.clone(), needed)
    });
    let Some(ui) = ui.filter(|_| needed) else {
        return;
    };
    match evaluate_as_gesture(&ui, "openSurface()") {
        Ok(id) => with_shell(|s| s.surface_request = Some(id)),
        Err(e) => eprintln!(
            "warning: cannot ask the browser UI to open its menu surface: {e}; menus are native"
        ),
    }
}

/// Puts the surface the UI page opened (`window.open`, allowed only for it by
/// `UiLifeSpanHandler::on_before_popup`) in an overlay over the window, hidden until a
/// menu or dropdown is shown. As a popup of the UI page it shares the UI's renderer
/// process, and the UI page draws into its document directly. Browser views cannot be
/// transparent, so what the surface covers is painted under the menu from snapshots.
fn adopt_surface(popup: &BrowserView) -> Result<(), String> {
    let window = with_shell(|s| s.window.clone()).ok_or("the window is not ready")?;
    let overlay = window
        .add_overlay_view(Some(&mut View::from(popup)), DockingMode::CUSTOM, 1)
        .ok_or("cannot add the surface overlay")?;
    overlay.set_bounds(Some(&RESTING));
    overlay.set_visible(1);
    // Out of the focus order until a menu takes the focus (`show_surface`).
    if let Some(view) = overlay.contents_view() {
        view.set_focusable(0);
    }
    with_shell(|s| s.surface = Some(overlay));
    add_veil(&window);
    Ok(())
}

/// Adds the veil: an overlay above the surface showing, for the few frames after the
/// surface moves onto the window, the same pixels the surface's backdrop has. CEF clips
/// an overlay to the window, so the surface's page gets its size only when it is moved
/// there, and its first frame at that size comes later: until then the window showed
/// the bare window colour over the menu's place (or the previous frame stretched), a
/// visible flick. A label button is the only CEF view that shows an image (see the
/// corner masks); it cannot take the focus and is hidden between uses. Only its overlay
/// controller is kept (see `CornerMask`).
fn add_veil(window: &Window) {
    let veil = (|| {
        let button = label_button_create(Some(&mut VeilButtonDelegate::new()), None)?;
        button.set_ink_drop_enabled(0);
        let mut view = View::from(&button);
        // No border: the image must fill the overlay exactly.
        view.set_insets(Some(&Insets::default()));
        view.set_focusable(0);
        let overlay = window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)?;
        overlay.set_visible(0);
        Some(overlay)
    })();
    if veil.is_none() {
        eprintln!("warning: cannot add the menu surface's veil; menus may flicker as they open");
    }
    let old = with_shell(|s| std::mem::replace(&mut s.veil, veil));
    if let Some(old) = old {
        old.destroy();
    }
}

/// Shows the veil over `cover` with `png` (the backdrop the UI page drew for it), so
/// that the surface moving there shows nothing else until it has drawn at its size.
/// `false` when there is no veil or the image is not one of `cover` at `scale`.
fn show_veil(token: u32, cover: &surface::Area, png: &str, scale: f32) -> bool {
    let Some(veil) = with_shell(|s| s.veil.clone()) else {
        return false;
    };
    let shown = (|| {
        let data = png
            .strip_prefix("data:image/png;base64,")
            .ok_or("not a PNG data URL")?;
        if data.len() > VEIL_MAX_LEN {
            return Err("too large".to_string());
        }
        let bytes = base64_decode(Some(&CefString::from(data))).ok_or("not base64")?;
        let mut png = vec![0; bytes.size()];
        bytes.data(Some(&mut png), 0);
        let size = surface::png_size(&png).ok_or("not a PNG")?;
        if !surface::snapshot_fits(size, cover, scale) {
            return Err(format!(
                "{}x{} pixels for {}x{} DIP at scale {scale}",
                size.0, size.1, cover.width, cover.height
            ));
        }
        let mut image = image_create().ok_or("cannot create an image")?;
        if image.add_png(scale, Some(&png)) == 0 {
            return Err("cannot decode the image".to_string());
        }
        let button = veil
            .contents_view()
            .and_then(|v| v.as_button())
            .and_then(|b| b.as_label_button())
            .ok_or("the veil has no button")?;
        for state in [
            ButtonState::NORMAL,
            ButtonState::HOVERED,
            ButtonState::PRESSED,
            ButtonState::DISABLED,
        ] {
            button.set_image(state, Some(&mut image));
        }
        let size = Size {
            width: cover.width,
            height: cover.height,
        };
        button.set_minimum_size(Some(&size));
        button.set_maximum_size(Some(&size));
        Ok::<_, String>(())
    })();
    if let Err(e) = shown {
        eprintln!(
            "warning: cannot show the menu surface's veil: {e}; the menu may flicker as it opens"
        );
        return false;
    }
    veil.set_bounds(Some(&Rect {
        x: cover.x,
        y: cover.y,
        width: cover.width,
        height: cover.height,
    }));
    veil.set_visible(1);
    with_shell(|s| s.veil_token = Some(token));
    schedule(VeilDeadlineTask::new(token), VEIL_DEADLINE_MS);
    true
}

/// Hides the veil (of use `token` only, if given) and drops its image, which shows page
/// pixels.
fn hide_veil(token: Option<u32>) {
    let veil = with_shell(|s| {
        if token.is_some() && s.veil_token != token {
            return None;
        }
        s.veil_token = None;
        s.veil.clone()
    });
    let Some(veil) = veil else { return };
    veil.set_visible(0);
    let button = veil
        .contents_view()
        .and_then(|v| v.as_button())
        .and_then(|b| b.as_label_button());
    if let Some(button) = button {
        for state in [
            ButtonState::NORMAL,
            ButtonState::HOVERED,
            ButtonState::PRESSED,
            ButtonState::DISABLED,
        ] {
            button.set_image(state, None);
        }
    }
}

wrap_task! {
    struct VeilDeadlineTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            if with_shell(|s| s.veil_token == Some(self.token)) {
                eprintln!(
                    "warning: the menu surface did not report its first frame within {VEIL_DEADLINE_MS} ms; it is shown as it is"
                );
                hide_veil(Some(self.token));
            }
        }
    }
}

wrap_button_delegate! {
    struct VeilButtonDelegate {}

    impl ViewDelegate {}

    impl ButtonDelegate {}
}

/// Where the surface rests between uses: one pixel in the window's top left corner, on
/// the sidebar's or the top bar's margin, in the window background colour that its
/// empty page has too. It stays there while the UI page draws the next use into it and
/// moves only to be shown (`show_surface`).
///
/// It is never outside the window: CEF 158 hit-tests a visible overlay there as if it
/// sat at the window's top left, at the size its page last had, so the sidebar under
/// that rectangle took no clicks. Nor is it hidden: showing an overlay that can take the
/// focus takes it. And CEF clips an overlay to the window, so its page has its size only
/// once it is on the window; the veil (`show_veil`) covers the frames until then.
const RESTING: Rect = Rect {
    x: 0,
    y: 0,
    width: 1,
    height: 1,
};
/// Longest the veil may cover the surface if the UI page does not say it has drawn it.
const VEIL_DEADLINE_MS: i64 = 300;
/// Largest veil image the UI page may send, base64-encoded.
const VEIL_MAX_LEN: usize = 16 << 20;
/// Longest wait for the snapshots behind the surface; whatever has not arrived by then
/// is drawn as the window background, with a warning.
const SNAPSHOT_DEADLINE_MS: i64 = 400;
/// Longest wait for the UI page's closing animation before the surface is put away.
const SURFACE_RELEASE_MS: i64 = 400;
/// Interval of the repaints that keep the window drawing while snapshots are pending
/// (see `PokeTask`), in ms.
const SNAPSHOT_POKE_MS: i64 = 7;
/// How far from a menu's anchor views are captured, in DIP: a menu is at most 320 DIP
/// wide (`max-width` in styles.css) and may be moved left by its width to fit, plus its
/// shadow; a submenu on either side doubles that.
const MENU_REACH: i32 = 320 + surface::SHADOW.left;
const MENU_REACH_WITH_SUBMENUS: i32 = 2 * 320 + surface::SHADOW.left;
/// Shadow margins of the address-bar suggestions: none at the top, where the address
/// field is (a snapshot there would freeze the text being typed).
const DROPDOWN_SHADOW: surface::Margins = surface::Margins {
    top: 0,
    ..surface::SHADOW
};

/// Where a menu was opened from, to give the keyboard focus back to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Opener {
    Ui,
    TopBar,
    Tab(TabId),
    Divider,
}

/// What the surface shows now: one menu or the address-bar suggestions.
struct SurfaceUse {
    token: u32,
    /// The address-bar suggestions rather than a menu.
    dropdown: bool,
    /// The keyboard focus stays where it is (a text field's menu, the suggestions):
    /// the surface refuses it (`SurfaceFocusHandler`).
    keep_focus: bool,
    /// Where it goes in the window, once known (menus: once the UI page measured them).
    cover: Option<surface::Area>,
    panels: Vec<UiPanel>,
    /// Snapshots of the views below, in the order they are painted.
    pieces: Vec<Piece>,
    captures: Vec<Capture>,
    /// Observers of finished captures, released with the use (not from inside their
    /// own callback).
    finished: Vec<Registration>,
    /// Scroll positions of the pages a menu covers, watched while it is open.
    probes: Vec<ScrollProbe>,
    /// The surface's contents were sent and have not changed since.
    sent: bool,
    /// The finished snapshots were sent too (the contents go first, without them).
    backdrop_sent: bool,
    /// On the window (moved in by `show_surface`); it then changes size in place.
    on_window: bool,
    started: Instant,
}

/// A snapshot of one view behind the surface.
struct Piece {
    area: surface::Area,
    /// A page: drawn with the page's rounded corners.
    rounded: bool,
    /// The PNG, base64-encoded as DevTools returns it; `None` until it arrives, or when
    /// it failed (the window background is drawn there instead).
    png: Option<String>,
    failed: bool,
    /// Device pixels per DIP, to check the image's size.
    scale: f32,
}

/// Watches a page's scroll position (`Page.getLayoutMetrics`) while a menu covers it:
/// the snapshots under the menu show the page where it was, so the menu closes when
/// the page scrolls (wheel, keyboard, script or pinch).
struct ScrollProbe {
    browser: Browser,
    _registration: Registration,
    /// The request on its way.
    pending: Option<i32>,
    /// The position when the menu opened: page offset and visual viewport scale.
    at: Option<(f64, f64, f64)>,
}

/// How often the pages under an open menu are asked where they are scrolled, in ms.
const SCROLL_PROBE_MS: i64 = 120;

/// A pending `Page.captureScreenshot`.
struct Capture {
    browser_id: i32,
    message: i32,
    piece: usize,
    registration: Registration,
}

/// A panel's place on the surface, relative to the surface (DIP).
#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPanel {
    /// Submenu rows from the root down; empty for the root (or the suggestions).
    path: Vec<u32>,
    x: i32,
    y: i32,
    from_right: bool,
    from_bottom: bool,
}

/// One snapshot under the surface, in window coordinates (DIP).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPiece<'a> {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    rounded: bool,
    /// Base64 PNG; `None`: draw the window background.
    png: Option<&'a str>,
}

/// What the UI page draws on the surface: its place in the window, the panels on it,
/// and the snapshots of what it covers. Pixels of pages reach the UI page this way, in
/// memory only: they are never logged or written anywhere, and the UI page drops them
/// when the surface is put away.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiSurface<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"surface\""))]
    kind: &'static str,
    token: u32,
    dropdown: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    panels: &'a [UiPanel],
    /// Empty when the snapshots sent before still apply (the suggestions changed size).
    pieces: Vec<UiPiece<'a>>,
    /// The window's size, in DIP.
    window_width: i32,
    window_height: i32,
}

/// Size of the window's contents that the screen shows, in DIP: what menus and cards
/// must fit in (see `surface::visible_size`). Without a display, the whole client area.
fn window_size(s: &Shell) -> Option<(i32, i32)> {
    let window = s.window.as_ref()?;
    let c = window.client_area_bounds_in_screen();
    let client = surface::Area {
        x: c.x,
        y: c.y,
        width: c.width,
        height: c.height,
    };
    Some(match window.display() {
        Some(display) => {
            let w = display.work_area();
            let work = surface::Area {
                x: w.x,
                y: w.y,
                width: w.width,
                height: w.height,
            };
            surface::visible_size(client, work)
        }
        None => (client.width, client.height),
    })
}

/// Where the window's client area starts on screen, in DIP: the origin of every view
/// and overlay placed in the window. The window's own bounds include the native frame
/// on Windows (title bar and borders), which would shift everything placed from them by
/// the frame's size.
fn client_origin(window: &Window) -> Rect {
    window.client_area_bounds_in_screen()
}

/// Where `view` is in the window, in DIP. Taken from screen coordinates, as for the
/// corner masks: `convert_point_to_window` reports (0, 0) for views in CEF 158.
fn area_in_window(s: &Shell, view: &View) -> surface::Area {
    let origin = s.window.as_ref().map(client_origin).unwrap_or_default();
    let b = view.bounds_in_screen();
    surface::Area {
        x: b.x - origin.x,
        y: b.y - origin.y,
        width: b.width,
        height: b.height,
    }
}

/// The views a surface can cover, with their browsers, in the order they are painted:
/// the UI, the top bar, the pages (rounded) and the split view divider over them.
fn covered_views(s: &Shell) -> Vec<(surface::Area, Browser, bool)> {
    let mut views = Vec::new();
    let mut add = |view: Option<View>, browser: Option<Browser>, rounded: bool| {
        if let (Some(view), Some(browser)) = (view, browser)
            && view.is_drawn() == 1
        {
            let area = area_in_window(s, &view);
            if area.width > 0 && area.height > 0 {
                views.push((area, browser, rounded));
            }
        }
    };
    add(
        s.ui_view.as_ref().map(View::from),
        s.ui_browser.clone(),
        false,
    );
    add(
        s.top_bar.as_ref().map(View::from),
        s.top_bar_browser.clone(),
        false,
    );
    for id in [s.tabs.active(), s.split].into_iter().flatten() {
        if let Some(entry) = s.entries.get(&id) {
            add(
                entry.view.as_ref().map(View::from),
                entry.browser.clone(),
                true,
            );
        }
    }
    add(
        s.divider.as_ref().map(|(v, _)| View::from(v)),
        s.divider_browser.clone(),
        false,
    );
    // The dock, over the pages: its splitter, header and the active tab's DevTools.
    add(
        s.dock.splitter.as_ref().map(View::from),
        s.dock.splitter_browser.clone(),
        false,
    );
    add(
        s.dock.header.as_ref().map(View::from),
        s.dock.header_browser.clone(),
        false,
    );
    if let Some(entry) = s.tabs.active().and_then(|id| s.entries.get(&id)) {
        add(
            entry.devtools.as_ref().map(View::from),
            entry.devtools_browser.clone(),
            false,
        );
    }
    views
}

/// Starts using the surface for a menu or the suggestions: snapshots of the views
/// within `reach` are requested at once, so they are on their way while the UI page
/// measures what it draws. `false` when there is no surface.
fn begin_surface(token: u32, dropdown: bool, keep_focus: bool, reach: surface::Area) -> bool {
    let views = with_shell(|s| {
        if s.surface.is_none() || s.surface_browser.is_none() {
            return None;
        }
        Some(covered_views(s))
    });
    let Some(views) = views else {
        return false;
    };
    // The same use takes new snapshots in place (the suggestions, while they show).
    let renew = with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.token == token));
    if !renew {
        end_surface();
    }
    let scale = with_shell(|s| s.window.as_ref().and_then(|w| w.display()))
        .map(|d| d.device_scale_factor())
        .unwrap_or(1.0);
    let mut pieces = Vec::new();
    let mut captures = Vec::new();
    for (area, browser, rounded) in views {
        if area.intersect(&reach).is_none() {
            continue;
        }
        let index = pieces.len();
        pieces.push(Piece {
            area,
            rounded,
            png: None,
            failed: false,
            scale,
        });
        match capture(&browser) {
            Ok((message, registration)) => captures.push(Capture {
                browser_id: browser.identifier(),
                message,
                piece: index,
                registration,
            }),
            Err(e) => {
                eprintln!(
                    "warning: cannot take a snapshot under the menu: {e}; its edge there is drawn plain"
                );
                pieces[index].failed = true;
            }
        }
    }
    let pending = !captures.is_empty();
    with_shell(
        |s| match s.surface_use.as_mut().filter(|u| u.token == token) {
            Some(usage) => {
                usage.pieces = pieces;
                let old = std::mem::replace(&mut usage.captures, captures);
                usage
                    .finished
                    .extend(old.into_iter().map(|c| c.registration));
                usage.sent = false;
                usage.backdrop_sent = false;
                usage.started = Instant::now();
            }
            None => {
                s.surface_use = Some(SurfaceUse {
                    token,
                    dropdown,
                    keep_focus,
                    cover: None,
                    panels: Vec::new(),
                    pieces,
                    captures,
                    finished: Vec::new(),
                    probes: Vec::new(),
                    sent: false,
                    backdrop_sent: false,
                    on_window: false,
                    started: Instant::now(),
                });
            }
        },
    );
    if pending {
        schedule(PokeTask::new(token), SNAPSHOT_POKE_MS);
        schedule(SnapshotDeadlineTask::new(token), SNAPSHOT_DEADLINE_MS);
    }
    true
}

/// Posts `task` to run on the UI thread after `delay_ms`.
fn schedule(mut task: Task, delay_ms: i64) {
    if post_delayed_task(ThreadId::UI, Some(&mut task), delay_ms) != 1 {
        eprintln!("error: cannot schedule a task for the menu surface");
    }
}

/// Asks `browser` for a snapshot of its whole view. A clip would be cheaper to encode,
/// but Chromium applies one by resizing the page's view and emulating the clip's
/// viewport, which the page can notice and which redraws it on screen.
fn capture(browser: &Browser) -> Result<(i32, Registration), String> {
    let host = browser.host().ok_or("the page has no host")?;
    let registration = host
        .add_dev_tools_message_observer(Some(&mut CaptureObserver::new()))
        .ok_or("cannot observe DevTools results")?;
    let mut params = dictionary_value_create().ok_or("cannot create DevTools parameters")?;
    params.set_string(
        Some(&CefString::from("format")),
        Some(&CefString::from("png")),
    );
    params.set_bool(Some(&CefString::from("fromSurface")), 1);
    params.set_bool(Some(&CefString::from("captureBeyondViewport")), 0);
    // The fastest PNG compression: the image goes to another process in memory.
    params.set_bool(Some(&CefString::from("optimizeForSpeed")), 1);
    let message = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Page.captureScreenshot")),
        Some(&mut params),
    );
    if message == 0 {
        return Err("DevTools refused the request".to_string());
    }
    Ok((message, registration))
}

wrap_dev_tools_message_observer! {
    struct CaptureObserver {}

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let Some(browser) = browser else { return };
            let result = result.unwrap_or_default();
            if !probed(browser.identifier(), message_id, success == 1, result) {
                captured(browser.identifier(), message_id, success == 1, result);
            }
        }
    }
}

/// Starts watching the scroll position of the pages under menu `token`.
fn watch_scroll(token: u32) {
    let browsers = with_shell(|s| {
        if !s
            .surface_use
            .as_ref()
            .is_some_and(|u| u.token == token && !u.dropdown)
        {
            return Vec::new();
        }
        [s.tabs.active(), s.split]
            .into_iter()
            .flatten()
            .filter_map(|id| s.entries.get(&id)?.browser.clone())
            .collect()
    });
    let mut probes = Vec::new();
    for browser in browsers {
        let registration = browser
            .host()
            .and_then(|h| h.add_dev_tools_message_observer(Some(&mut CaptureObserver::new())));
        match registration {
            Some(registration) => probes.push(ScrollProbe {
                browser,
                _registration: registration,
                pending: None,
                at: None,
            }),
            None => eprintln!(
                "warning: cannot watch a page under the menu; the menu stays open if it scrolls"
            ),
        }
    }
    if probes.is_empty() {
        return;
    }
    with_shell(|s| {
        if let Some(usage) = s.surface_use.as_mut().filter(|u| u.token == token) {
            usage.probes = probes;
        }
    });
    schedule(ScrollProbeTask::new(token), 0);
}

wrap_task! {
    struct ScrollProbeTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let open = with_shell(|s| {
                (s.menu.as_ref().is_some_and(|m| m.token == self.token && m.open)
                    || s.card.as_ref().is_some_and(|c| c.token == self.token && c.open))
                    && s.surface_use.as_ref().is_some_and(|u| u.token == self.token)
            });
            if !open {
                return;
            }
            let idle: Vec<Browser> = with_shell(|s| {
                let usage = s.surface_use.as_ref()?;
                Some(usage.probes.iter().filter(|p| p.pending.is_none()).map(|p| p.browser.clone()).collect())
            })
            .unwrap_or_default();
            for browser in idle {
                let message = browser.host().map_or(0, |h| {
                    h.execute_dev_tools_method(0, Some(&CefString::from("Page.getLayoutMetrics")), None)
                });
                if message != 0 {
                    let id = browser.identifier();
                    with_shell(|s| {
                        let probe = s.surface_use.as_mut()?.probes.iter_mut().find(|p| p.browser.identifier() == id)?;
                        probe.pending = Some(message);
                        Some(())
                    });
                }
            }
            schedule(ScrollProbeTask::new(self.token), SCROLL_PROBE_MS);
        }
    }
}

/// Takes in a scroll probe's answer; `false` if `message` is not one. A page that moved
/// since the menu opened closes the menu.
fn probed(browser_id: i32, message: i32, success: bool, result: &[u8]) -> bool {
    let moved = with_shell(|s| {
        let probe = s
            .surface_use
            .as_mut()?
            .probes
            .iter_mut()
            .find(|p| p.browser.identifier() == browser_id && p.pending == Some(message))?;
        probe.pending = None;
        let position = serde_json::from_slice::<serde_json::Value>(result)
            .ok()
            .filter(|_| success)
            .and_then(|v| {
                let viewport = &v["cssVisualViewport"];
                Some((
                    viewport["pageX"].as_f64()?,
                    viewport["pageY"].as_f64()?,
                    viewport["scale"].as_f64()?,
                ))
            });
        let Some(now) = position else {
            return Some(false);
        };
        let at = *probe.at.get_or_insert(now);
        // Half a CSS pixel absorbs rounding; a scroll moves whole pixels.
        Some(
            (at.0 - now.0).abs() > 0.5
                || (at.1 - now.1).abs() > 0.5
                || (at.2 - now.2).abs() > 0.001,
        )
    });
    if moved == Some(true) {
        dismiss_menu();
    }
    moved.is_some()
}

/// Takes in the result of a capture. Never logs the image: it shows a page.
fn captured(browser_id: i32, message: i32, success: bool, result: &[u8]) {
    let done = with_shell(|s| {
        let usage = s.surface_use.as_mut()?;
        let at = usage
            .captures
            .iter()
            .position(|c| c.browser_id == browser_id && c.message == message)?;
        let capture = usage.captures.remove(at);
        usage.finished.push(capture.registration);
        let piece = usage.pieces.get_mut(capture.piece)?;
        let parsed = serde_json::from_slice::<serde_json::Value>(result).ok();
        let png = parsed
            .as_ref()
            .filter(|_| success)
            .and_then(|v| v["data"].as_str());
        let checked = png.ok_or_else(|| {
            // An error result holds only DevTools' message, never pixels.
            parsed
                .as_ref()
                .and_then(|v| v["message"].as_str())
                .unwrap_or("no image")
                .to_string()
        });
        let checked = checked.and_then(|png| {
            // The first 32 base64 characters hold the 24 header bytes.
            let head = base64_decode(Some(&CefString::from(png.get(..32).unwrap_or(png))))
                .map(|b| {
                    let mut bytes = vec![0; b.size()];
                    b.data(Some(&mut bytes), 0);
                    bytes
                })
                .unwrap_or_default();
            match surface::png_size(&head) {
                Some(size) if surface::snapshot_fits(size, &piece.area, piece.scale) => Ok(png),
                Some((w, h)) => Err(format!(
                    "the image is {w}x{h} pixels for a view of {}x{} DIP at scale {}",
                    piece.area.width, piece.area.height, piece.scale
                )),
                None => Err("the image is not a PNG".to_string()),
            }
        });
        match checked {
            Ok(png) => piece.png = Some(png.to_string()),
            Err(e) => {
                piece.failed = true;
                eprintln!(
                    "warning: snapshot under the menu failed: {e}; its edge there is drawn plain"
                );
            }
        }
        Some(usage.captures.is_empty())
    });
    if done == Some(true) {
        send_surface();
    }
}

/// Sends the surface's contents to the UI page once both its place and its snapshots
/// are known.
fn send_surface() {
    let message = with_shell(|s| {
        let (window_width, window_height) = window_size(s).unwrap_or_default();
        let usage = s.surface_use.as_mut()?;
        let cover = usage.cover?;
        // The menu is sent at once; the snapshots under its edges follow when they
        // arrive, and until then the UI page paints the window colour there.
        let complete = usage.captures.is_empty();
        let include = !usage.sent || (complete && !usage.backdrop_sent);
        if include && complete {
            usage.backdrop_sent = true;
        }
        let pieces = if !include {
            Vec::new()
        } else {
            usage
                .pieces
                .iter()
                .map(|p| UiPiece {
                    x: p.area.x,
                    y: p.area.y,
                    width: p.area.width,
                    height: p.area.height,
                    rounded: p.rounded,
                    png: p.png.as_deref(),
                })
                .collect()
        };
        let json = serde_json::to_string(&UiSurface {
            kind: "surface",
            token: usage.token,
            dropdown: usage.dropdown,
            x: cover.x,
            y: cover.y,
            width: cover.width,
            height: cover.height,
            panels: &usage.panels,
            pieces,
            window_width,
            window_height,
        });
        usage.sent = true;
        Some((json, s.subscriber.clone()))
    });
    match message {
        Some((Ok(json), Some(subscriber))) => send(&subscriber, &json),
        Some((Err(e), _)) => eprintln!("error: cannot serialize the menu surface: {e}"),
        Some((_, None)) => eprintln!("error: the UI page is not listening"),
        None => {}
    }
}

/// Gives the surface its place in the window (still put away) and sends what the UI
/// page needs to draw it.
fn place_surface(token: u32, cover: surface::Area, panels: Vec<UiPanel>) {
    let placed = with_shell(|s| {
        let usage = s.surface_use.as_mut().filter(|u| u.token == token)?;
        usage.cover = Some(cover);
        usage.panels = panels;
        Some((s.surface.clone()?, usage.on_window))
    });
    let Some((overlay, on_window)) = placed else {
        return;
    };
    if on_window {
        // The suggestions changed size: they stay where they are, and the UI page draws
        // them again from the snapshots it has.
        overlay.set_bounds(Some(&Rect {
            x: cover.x,
            y: cover.y,
            width: cover.width,
            height: cover.height,
        }));
    }
    send_surface();
}

/// Places menu `token`'s panels from the sizes the UI page measured.
fn layout_menu(token: u32, root: (i32, i32), subs: &[commands::MenuMeasure]) -> Result<(), String> {
    const MAX: i32 = 100_000;
    let valid = |(w, h): (i32, i32)| (0..MAX).contains(&w) && (0..MAX).contains(&h);
    if !valid(root)
        || subs.len() > 256
        || !subs
            .iter()
            .all(|m| valid(m.size) && valid(m.row) && m.path.len() <= 8)
    {
        return Err("menu sizes out of range".to_string());
    }
    let (anchor, window) = with_shell(|s| {
        let menu = s
            .menu
            .as_ref()
            .filter(|m| m.token == token && m.open && !m.native)?;
        Some(((menu.x, menu.y), window_size(s)?))
    })
    .ok_or_else(|| format!("menu {token} is not open on the surface"))?;
    let root_place = surface::place_root(anchor, root, window);
    let mut placed: HashMap<Vec<u32>, surface::Area> = HashMap::new();
    placed.insert(Vec::new(), root_place.area);
    let mut panels = vec![(Vec::new(), root_place)];
    let mut ordered: Vec<&commands::MenuMeasure> = subs.iter().collect();
    ordered.sort_by_key(|m| m.path.len());
    for sub in ordered {
        let Some((_, parent_path)) = sub.path.split_last() else {
            continue;
        };
        let Some(parent) = placed.get(parent_path).copied() else {
            continue;
        };
        let row = (parent.y + sub.row.0, parent.y + sub.row.1);
        let place = surface::place_sub(parent, row, sub.size, window);
        placed.insert(sub.path.clone(), place.area);
        panels.push((sub.path.clone(), place));
    }
    let areas: Vec<surface::Area> = panels.iter().map(|(_, p)| p.area).collect();
    let cover = surface::cover(&areas, surface::SHADOW, window).ok_or("the menu has no panels")?;
    let panels = panels
        .into_iter()
        .map(|(path, p)| UiPanel {
            path,
            x: p.area.x - cover.x,
            y: p.area.y - cover.y,
            from_right: p.from_right,
            from_bottom: p.from_bottom,
        })
        .collect();
    place_surface(token, cover, panels);
    Ok(())
}

/// Moves surface use `token` onto the window, once the UI page drew it.
fn show_surface(token: u32, veil: Option<&str>) {
    let shown = with_shell(|s| {
        // A menu or card closed meanwhile (a navigation, a tab switch) is not shown at all.
        let menu_open = s.menu.as_ref().is_some_and(|m| m.token == token && m.open)
            || s.card.as_ref().is_some_and(|c| c.token == token && c.open)
            || passwords::owns_surface(s, token);
        let usage = s
            .surface_use
            .as_mut()
            .filter(|u| u.token == token && u.sent && (u.dropdown || menu_open))?;
        usage.on_window = true;
        let cover = usage.cover?;
        let watch = !usage.dropdown && usage.probes.is_empty();
        let keep_focus = usage.keep_focus;
        // A login dropdown arms from the moment it is on screen.
        passwords::surface_shown(s, token);
        Some((s.surface.clone()?, cover, keep_focus, watch))
    });
    let Some((overlay, cover, keep_focus, watch)) = shown else {
        return;
    };
    if watch {
        watch_scroll(token);
    }
    // Already on the window (the suggestions changing size) it needs no veil.
    let at = overlay.bounds();
    let moving =
        (at.x, at.y, at.width, at.height) == (RESTING.x, RESTING.y, RESTING.width, RESTING.height);
    if moving && let Some(png) = veil {
        let scale = with_shell(|s| s.window.as_ref().and_then(|w| w.display()))
            .map(|d| d.device_scale_factor())
            .unwrap_or(1.0);
        show_veil(token, &cover, png, scale);
    }
    overlay.set_bounds(Some(&Rect {
        x: cover.x,
        y: cover.y,
        width: cover.width,
        height: cover.height,
    }));
    if !keep_focus && let Some(view) = overlay.contents_view() {
        view.set_focusable(1);
        view.request_focus();
    }
}

/// Puts the surface above the overlays added since it was (the split view divider):
/// its view moves to a new overlay, which is drawn above all others. The view is held
/// only for the move; afterwards the view tree owns it again.
fn restack_surface() {
    let (overlay, window) = with_shell(|s| (s.surface.take(), s.window.clone()));
    let (Some(overlay), Some(window)) = (overlay, window) else {
        return;
    };
    let Some(mut view) = overlay.contents_view() else {
        return eprintln!("warning: the menu surface has no view; menus are native");
    };
    let bounds = overlay.bounds();
    let visible = overlay.is_visible();
    overlay.destroy();
    match window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 1) {
        Some(overlay) => {
            overlay.set_bounds(Some(&bounds));
            overlay.set_visible(visible);
            with_shell(|s| s.surface = Some(overlay));
            // The veil stays above the surface.
            add_veil(&window);
        }
        None => {
            eprintln!(
                "warning: cannot put the menu surface back over the window; menus are native"
            );
            if let Some(host) = with_shell(|s| s.surface_browser.clone()).and_then(|b| b.host()) {
                host.close_browser(1);
            }
        }
    }
}

/// Ends the current use of the surface and puts it away: off the window, its snapshots
/// released. The UI page drops its copy when it sees the use end.
fn end_surface() {
    let (usage, overlay) = with_shell(|s| (s.surface_use.take(), s.surface.clone()));
    let (Some(usage), Some(overlay)) = (usage, overlay) else {
        return;
    };
    // At rest in the window's corner (see `RESTING`).
    overlay.set_bounds(Some(&RESTING));
    hide_veil(None);
    // Out of the focus order while put away. Its document may still have the focus;
    // it goes back to the window's focused view.
    if let Some(view) = overlay.contents_view() {
        view.set_focusable(0);
    }
    drop(usage);
}

/// Puts the surface away after its closing animation (`ReleaseSurface`), or after
/// `SURFACE_RELEASE_MS` if the UI page does not say so.
fn release_surface(token: u32) {
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.token == token)) {
        end_surface();
    }
}

wrap_task! {
    struct ReleaseSurfaceTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            release_surface(self.token);
        }
    }
}

// Chromium completes a snapshot with the window's next frame, and on Wayland an idle
// window draws none for a long time: measured on Hyprland (CEF 158), a snapshot of a
// still page took 170-200 ms, and 35-45 ms while a panel was repainted every few ms;
// on X11 (Xvfb) it took 17-31 ms either way. Repainting the content panel's background
// (behind the pages, in the same colour) makes the window draw at once.
wrap_task! {
    struct PokeTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let pending = with_shell(|s| {
                let usage = s.surface_use.as_ref().filter(|u| u.token == self.token)?;
                let late = usage.started.elapsed() > Duration::from_millis(SNAPSHOT_DEADLINE_MS as u64);
                (!usage.captures.is_empty() && !late).then(|| s.content.clone()).flatten()
            });
            let Some(content) = pending else { return };
            let view = View::from(&content);
            let color = view.background_color();
            view.set_background_color(color ^ 1);
            view.set_background_color(color);
            schedule(PokeTask::new(self.token), SNAPSHOT_POKE_MS);
        }
    }
}

wrap_task! {
    struct SnapshotDeadlineTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let late = with_shell(|s| {
                let usage = s.surface_use.as_mut().filter(|u| u.token == self.token)?;
                if usage.captures.is_empty() {
                    return None;
                }
                for capture in std::mem::take(&mut usage.captures) {
                    if let Some(piece) = usage.pieces.get_mut(capture.piece) {
                        piece.failed = true;
                    }
                    usage.finished.push(capture.registration);
                }
                Some(())
            });
            if late.is_some() {
                eprintln!(
                    "warning: snapshots under the menu took longer than {SNAPSHOT_DEADLINE_MS} ms; its edge is drawn plain there"
                );
                send_surface();
            }
        }
    }
}

/// Shows, resizes or hides the address-bar suggestions over the page, below the top
/// bar's address field (`area` in the top bar's document).
fn place_dropdown(area: Option<(i32, i32, i32, i32)>) -> Result<(), String> {
    let Some((x, y, width, height)) = area else {
        if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
            end_surface();
        }
        return Ok(());
    };
    const MAX: i32 = 100_000;
    if !(0..MAX).contains(&width) || !(0..MAX).contains(&height) || x.abs() > MAX || y.abs() > MAX {
        return Err("dropdown area out of range".to_string());
    }
    let found = with_shell(|s| {
        let bar = area_in_window(s, &View::from(s.top_bar.as_ref()?));
        Some((
            bar,
            window_size(s)?,
            s.surface_use
                .as_ref()
                .filter(|u| u.dropdown)
                .map(|u| u.token),
        ))
    });
    let Some((bar, window, current)) = found else {
        return Err("there is no top bar".to_string());
    };
    let list = surface::Area {
        x: bar.x + x,
        y: bar.y + y,
        width,
        height,
    };
    let cover = surface::cover(&[list], DROPDOWN_SHADOW, window).ok_or("the dropdown is empty")?;
    let token = match current {
        Some(token) => token,
        None => {
            if with_shell(|s| {
                s.menu.as_ref().is_some_and(|m| m.open) || s.card.as_ref().is_some_and(|c| c.open)
            }) {
                // A menu or card is on the surface; the suggestions wait for it to close.
                return Ok(());
            }
            let token = with_shell(|s| {
                s.next_menu = s.next_menu.wrapping_add(1);
                s.next_menu
            });
            // Everything below the address field down to the window's bottom: the
            // suggestions grow and shrink as the user types, and are drawn again from
            // these snapshots.
            let reach = surface::Area {
                x: cover.x,
                y: cover.y,
                width: cover.width,
                height: window.1 - cover.y,
            };
            if !begin_surface(token, true, true, reach) {
                return Err("the menu surface is not available".to_string());
            }
            token
        }
    };
    let panel = UiPanel {
        path: Vec::new(),
        x: list.x - cover.x,
        y: list.y - cover.y,
        from_right: false,
        from_bottom: false,
    };
    place_surface(token, cover, vec![panel]);
    Ok(())
}

/// Takes new snapshots under the suggestions, when what they cover may have changed (a
/// page loaded, another tab, a new window size).
fn refresh_dropdown() {
    let current = with_shell(|s| {
        let usage = s.surface_use.as_ref().filter(|u| u.dropdown)?;
        Some((
            usage.token,
            usage.cover?,
            usage.panels.clone(),
            window_size(s)?,
        ))
    });
    let Some((token, cover, panels, window)) = current else {
        return;
    };
    let reach = surface::Area {
        height: window.1 - cover.y,
        ..cover
    };
    // The suggestions stay on screen while the new snapshots come.
    if begin_surface(token, true, true, reach) {
        place_surface(token, cover, panels);
    }
}

// ---------------------------------------------------------------------------
// Site cards
// ---------------------------------------------------------------------------

/// Shadow margins of a site card: the menus' (`.site-card` uses the menu's shadow), but
/// none at the top, where the address field is: a snapshot there would freeze the field
/// and its icons (the icon of the open card is highlighted after the snapshot is taken).
const CARD_SHADOW: surface::Margins = surface::Margins {
    top: 0,
    ..surface::SHADOW
};
/// Longest wait for the cookies and storage of a lock card before it is shown; what has
/// not arrived by then shows as loading and fills in when it does.
const CARD_DATA_DEADLINE_MS: i64 = 250;
/// Most cookies read from a jar for one card; the count of the site's cookies stops
/// there.
const MAX_COOKIES_READ: usize = 10_000;

/// The site card on screen, or the last one shown (see `sitecard`).
struct OpenCard {
    token: u32,
    kind: CardKind,
    open: bool,
    /// The tab and browser it describes; the card closes when either changes.
    tab: TabId,
    browser: Browser,
    address: SiteAddress,
    session: CardSession,
    /// The icon that opened it and the address field it opens below, in window
    /// coordinates (DIP).
    anchor: surface::Area,
    field: surface::Area,
    max_height: i32,
    opener: Opener,
    shield: Option<ShieldCard>,
    lock: Option<LockCard>,
    /// Observes the tab's DevTools answers (storage use, clearing), while open.
    observer: Option<Registration>,
    storage_request: Option<i32>,
    /// Clearing the site's data: the DevTools request and whether the cookies are done.
    clear_request: Option<i32>,
    clearing_cookies: bool,
    /// Clearing one storage type: the DevTools request.
    part_clear_request: Option<i32>,
    /// Why the site's storage could not be cleared, if it could not.
    clear_failed: Option<String>,
    /// The cookies the lock card lists, in its order, to delete one by its position.
    listed_cookies: Vec<CookieFields>,
    /// The certificate chain in PEM, the site's first, for "Copy".
    pems: Vec<String>,
    /// Shown: sent to the UI page once, complete or at its deadline; every change is
    /// sent from then on.
    shown: bool,
}

/// The open card as the state names it, so the UI page knows which card to draw.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiCardRef {
    token: u32,
    card: CardKind,
}

/// What a site card shows: sent when it opens and whenever what it shows changes.
/// It never holds a cookie value or a full URL; the UI page drops it when the card
/// closes.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiSiteCard<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"site_card\""))]
    kind: &'static str,
    token: u32,
    card: CardKind,
    /// The site's host (or the page's scheme when it has none).
    site: &'a str,
    session: &'a CardSession,
    /// The icon that opened it, in window coordinates: x, y, width, height (DIP).
    anchor: (i32, i32, i32, i32),
    /// The tallest the card may be, in DIP.
    max_height: i32,
    shield: Option<&'a ShieldCard>,
    lock: Option<&'a LockCard>,
}

fn card_session(s: &Shell, session: Session) -> CardSession {
    match session {
        Session::Default => CardSession::Default,
        Session::Private { .. } => CardSession::Private,
        Session::Container { id } => CardSession::Container {
            name: s
                .containers
                .get(id)
                .map_or_else(|| format!("Container {id}"), |c| c.name.clone()),
        },
    }
}

/// An area the UI page reports in its document, checked for range.
fn ui_area((x, y, width, height): (i32, i32, i32, i32)) -> Result<surface::Area, String> {
    const MAX: i32 = 100_000;
    if x.abs() > MAX || y.abs() > MAX || !(0..MAX).contains(&width) || !(0..MAX).contains(&height) {
        return Err("area out of range".to_string());
    }
    Ok(surface::Area {
        x,
        y,
        width,
        height,
    })
}

/// Opens the shield or lock card of the active tab from the icon at `anchor`, below the
/// address field at `field` (both in the UI page's document, or the top bar's).
fn open_site_card(
    kind: CardKind,
    anchor: (i32, i32, i32, i32),
    field: (i32, i32, i32, i32),
    top_bar: bool,
) -> Result<(), String> {
    let anchor = ui_area(anchor).map_err(|e| format!("cannot open a site card: {e}"))?;
    let field = ui_area(field).map_err(|e| format!("cannot open a site card: {e}"))?;
    // A menu, the suggestions or another card make way.
    dismiss_menu();
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface();
    }
    let found = with_shell(|s| {
        let view = if top_bar {
            View::from(s.top_bar.as_ref()?)
        } else {
            View::from(s.ui_view.as_ref()?)
        };
        let origin = area_in_window(s, &view);
        let tab = s.tabs.active()?;
        let entry = s.entries.get(&tab)?;
        let in_window = |a: surface::Area| surface::Area {
            x: origin.x + a.x,
            y: origin.y + a.y,
            ..a
        };
        Some((
            in_window(anchor),
            in_window(field),
            window_size(s)?,
            tab,
            entry.browser.clone()?,
            entry.url.clone(),
            card_session(s, entry.session),
            entry.session,
        ))
    });
    let Some((anchor, field, window, tab, browser, url, card_session, session)) = found else {
        return Err("cannot open a site card: there is no page in the active tab".to_string());
    };
    let address =
        sitecard::site_address(&url).ok_or("cannot open a site card: the page has no address")?;
    let token = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    });
    let reach = surface::Area {
        x: 0,
        y: 0,
        width: window.0,
        height: window.1,
    };
    if !begin_surface(token, false, false, reach) {
        return Err("cannot open a site card: the surface is not available".to_string());
    }
    let observer = browser
        .host()
        .and_then(|h| h.add_dev_tools_message_observer(Some(&mut CardObserver::new())));
    with_shell(|s| {
        s.card = Some(OpenCard {
            token,
            kind,
            open: true,
            tab,
            browser: browser.clone(),
            address,
            session: card_session,
            anchor,
            field,
            max_height: surface::card_max_height(field, window).min(CARD_MAX_HEIGHT),
            opener: if top_bar { Opener::TopBar } else { Opener::Ui },
            shield: None,
            lock: None,
            observer,
            storage_request: None,
            clear_request: None,
            clearing_cookies: false,
            part_clear_request: None,
            clear_failed: None,
            listed_cookies: Vec::new(),
            pems: Vec::new(),
            shown: false,
        });
    });
    // The state names the card first: the UI page takes its contents only for the
    // card it knows is open.
    push_state();
    match kind {
        CardKind::Shield => {
            refresh_shield_card();
        }
        CardKind::Lock => {
            let lock = lock_card_now(&browser, session, token);
            with_shell(|s| {
                if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
                    card.lock = Some(lock);
                }
            });
            gather_site_data(token);
            schedule(CardDeadlineTask::new(token), CARD_DATA_DEADLINE_MS);
        }
    }
    Ok(())
}

/// The tallest a card is, in DIP; its lists scroll inside it.
const CARD_MAX_HEIGHT: i32 = 560;

/// What the lock card can tell at once: the connection, the certificate and the
/// permission answers. Cookies and storage are asked for separately.
fn lock_card_now(browser: &Browser, session: Session, token: u32) -> LockCard {
    let (scheme, origin) = with_shell(|s| {
        s.card
            .as_ref()
            .filter(|c| c.token == token)
            .map(|c| (c.address.scheme.clone(), c.address.origin.clone()))
    })
    .unwrap_or_default();
    let (ssl, cert, pems) = ssl_facts(browser);
    with_shell(|s| {
        if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
            card.pems = pems;
        }
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let permissions = origin
        .as_deref()
        .map(|origin| {
            with_shell(|s| {
                prompts::answers_for(&s.permission_answers, session, origin)
                    .map(|a| PermissionAnswer {
                        what: a.what.clone(),
                        allowed: a.allowed,
                        automatic: a.automatic,
                    })
                    .collect()
            })
        })
        .unwrap_or_default();
    let web = origin.is_some();
    LockCard {
        connection: sitecard::connection(&scheme, ssl),
        certificate: cert.map(|c| sitecard::certificate(&c, now)),
        cookies: if web { Pending::Loading } else { Pending::None },
        storage: if web { Pending::Loading } else { Pending::None },
        permissions,
        can_clear: web,
        cleared: false,
        clear_error: None,
    }
}

/// The connection and certificate of the page `browser` shows, from its navigation
/// entry; `None` for pages without an SSL status (plain http, browser pages).
/// Also the chain in PEM, the site's certificate first.
fn ssl_facts(browser: &Browser) -> (Option<SslFacts>, Option<CertFacts>, Vec<String>) {
    let Some(ssl) = browser
        .host()
        .and_then(|h| h.visible_navigation_entry())
        .and_then(|e| e.sslstatus())
    else {
        return (None, None, Vec::new());
    };
    let (cert_status, version, content_status) = ssl_flags(&ssl);
    let facts = SslFacts {
        secure_connection: ssl.is_secure_connection() == 1,
        cert_status,
        version,
        content_status,
    };
    let cert = ssl.x509_certificate().map(|c| {
        let principal = |p: Option<X509CertPrincipal>| {
            p.map(|p| {
                let mut orgs = CefStringList::new();
                p.organization_names(Some(&mut orgs));
                let name = CefString::from(&p.display_name()).to_string();
                (name, orgs.into_iter().take(8).collect::<Vec<String>>())
            })
            .unwrap_or_default()
        };
        let (subject, subject_org) = principal(c.subject());
        let (issuer, issuer_org) = principal(c.issuer());
        let bytes = |b: Option<BinaryValue>| {
            b.map(|b| {
                let mut bytes = vec![0; b.size()];
                b.data(Some(&mut bytes), 0);
                bytes
            })
            .unwrap_or_default()
        };
        let der = bytes(c.derencoded());
        let mut chain = Vec::new();
        c.derencoded_issuer_chain(Some(&mut chain));
        let issuers: Vec<Vec<u8>> = chain.into_iter().map(bytes).collect();
        let mut pem_chain = Vec::new();
        c.pemencoded_issuer_chain(Some(&mut pem_chain));
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap_or_default();
        let pems: Vec<String> = std::iter::once(text(bytes(c.pemencoded())))
            .chain(pem_chain.into_iter().map(|b| text(bytes(b))))
            .collect();
        (
            CertFacts {
                subject,
                subject_org,
                issuer,
                issuer_org,
                valid_from: certificate::basetime_to_unix(c.valid_start().val),
                valid_until: certificate::basetime_to_unix(c.valid_expiry().val),
                der,
                issuers,
            },
            pems,
        )
    });
    match cert {
        Some((cert, pems)) => (Some(facts), Some(cert), pems),
        None => (Some(facts), None, Vec::new()),
    }
}

/// `SslStatus::cert_status`, `sslversion` and `content_status` as the integers CEF
/// returns. The cef crate types them as Rust enums, but CEF returns combinations of the
/// status flags (an untrusted authority with an unchecked revocation, EV with revocation
/// checking on), which are not values of those enums, and a newer Chromium may report a
/// version the enum does not list: reading one as the enum would be undefined
/// behaviour, so the raw getters are called as returning `u32`.
fn ssl_flags(ssl: &Sslstatus) -> (u32, u32, u32) {
    let raw = ssl.get_raw();
    // SAFETY: `raw` points to the `cef_sslstatus_t` that `ssl` holds a reference to,
    // alive for this call; CEF does not release `self` in these getters. Each getter
    // returns a `#[repr(u32)]` enum, so calling it through a pointer typed to return
    // `u32` has the same ABI, and the result is never turned into the enum type.
    unsafe {
        let status = &*raw;
        let cert = status.get_cert_status.map_or(0, |f| {
            let f: unsafe extern "C" fn(*mut sys::_cef_sslstatus_t) -> u32 = std::mem::transmute(f);
            f(raw)
        });
        let version = status.get_sslversion.map_or(0, |f| {
            let f: unsafe extern "C" fn(*mut sys::_cef_sslstatus_t) -> u32 = std::mem::transmute(f);
            f(raw)
        });
        let content = status.get_content_status.map_or(0, |f| {
            let f: unsafe extern "C" fn(*mut sys::_cef_sslstatus_t) -> u32 = std::mem::transmute(f);
            f(raw)
        });
        (cert, version, content)
    }
}

/// Asks for the cookies and the storage use of the lock card `token`'s site.
fn gather_site_data(token: u32) {
    let found = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        Some((card.browser.clone(), card.address.clone()))
    });
    let Some((browser, address)) = found else {
        return;
    };
    let Some(origin) = address.origin else {
        return;
    };
    if let Err(e) = visit_cookies(&browser, token, &address.host, false, None) {
        set_cookies(token, Pending::Failed(e));
    }
    let message = browser.host().map_or(0, |h| {
        let mut params = dictionary_value_create();
        if let Some(p) = params.as_mut() {
            p.set_string(
                Some(&CefString::from("origin")),
                Some(&CefString::from(origin.as_str())),
            );
        }
        h.execute_dev_tools_method(
            0,
            Some(&CefString::from("Storage.getUsageAndQuota")),
            params.as_mut(),
        )
    });
    if message == 0 {
        set_storage(
            token,
            Pending::Failed("DevTools refused the request".to_string()),
        );
    } else {
        with_shell(|s| {
            if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
                card.storage_request = Some(message);
            }
        });
    }
}

/// Reads (or with `delete`, deletes) the cookies of `host` in the jar of `browser`'s
/// request context, which is the tab's own: private and container tabs have theirs.
/// The result arrives in `cookies_visited` once CEF has visited the whole jar.
///
/// With `only`, the visit deletes that one cookie (by name, domain and path) and the
/// card reads the jar again afterwards.
fn visit_cookies(
    browser: &Browser,
    token: u32,
    host: &str,
    delete: bool,
    only: Option<CookieFields>,
) -> Result<(), String> {
    let manager = browser
        .host()
        .and_then(|h| h.request_context())
        .and_then(|c| c.cookie_manager(None))
        .ok_or("the tab has no cookie manager")?;
    let visit = Arc::new(CookieVisit {
        token,
        host: host.to_string(),
        delete,
        only,
        found: Mutex::new(Vec::new()),
        total: AtomicUsize::new(0),
        started: AtomicBool::new(false),
    });
    let mut visitor = SiteCookieVisitor::new(visit.clone());
    if manager.visit_all_cookies(Some(&mut visitor)) != 1 {
        return Err("the cookies cannot be read".to_string());
    }
    visit.started.store(true, Ordering::Release);
    Ok(())
}

/// One visit of a cookie jar. CEF calls the visitor on the UI thread once per cookie
/// (or not at all for an empty jar) and releases it when the visit is over; the last
/// reference going away reports the result.
struct CookieVisit {
    token: u32,
    host: String,
    delete: bool,
    /// The one cookie to delete, if not all of the site's.
    only: Option<CookieFields>,
    found: Mutex<Vec<CookieFields>>,
    total: AtomicUsize,
    /// CEF accepted the visit. A refused one reports nothing: its caller reports the
    /// failure, which an empty result must not overwrite.
    started: AtomicBool,
}

/// What a finished visit found: the site's cookies (at most `MAX_COOKIES_READ`) and how
/// many it has.
struct Visited {
    found: Vec<CookieFields>,
    total: usize,
}

impl Drop for CookieVisit {
    fn drop(&mut self) {
        if !*self.started.get_mut() {
            return;
        }
        let found = std::mem::take(self.found.get_mut().unwrap_or_else(|e| e.into_inner()));
        let total = *self.total.get_mut();
        let mut task = CookiesVisitedTask::new(
            self.token,
            self.delete,
            self.only.is_some(),
            Arc::new(Mutex::new(Some(Visited { found, total }))),
        );
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the cookies of a site card");
        }
    }
}

wrap_cookie_visitor! {
    struct SiteCookieVisitor {
        visit: Arc<CookieVisit>,
    }

    impl CookieVisitor {
        // Never reads `cookie.value`: the card shows names and attributes only.
        fn visit(&self, cookie: Option<&Cookie>, _count: i32, _total: i32, delete_cookie: Option<&mut i32>) -> i32 {
            let Some(cookie) = cookie else { return 1 };
            let domain = cookie.domain.to_string();
            if !cookies::belongs_to(&domain, &self.visit.host) {
                return 1;
            }
            self.visit.total.fetch_add(1, Ordering::Relaxed);
            if self.visit.delete {
                let chosen = self.visit.only.as_ref().is_none_or(|only| {
                    only.domain == domain
                        && only.name == cookie.name.to_string()
                        && only.path == cookie.path.to_string()
                });
                if chosen && let Some(delete) = delete_cookie {
                    *delete = 1;
                }
                return 1;
            }
            if let Ok(mut found) = self.visit.found.lock()
                && found.len() < MAX_COOKIES_READ
            {
                found.push(CookieFields {
                    name: cookie.name.to_string(),
                    domain,
                    path: cookie.path.to_string(),
                    secure: cookie.secure == 1,
                    http_only: cookie.httponly == 1,
                    expires: (cookie.has_expires == 1)
                        .then(|| certificate::basetime_to_unix(cookie.expires.val))
                        .flatten(),
                    same_site: *cookie.same_site.as_ref() as i32,
                });
            }
            1
        }
    }
}

wrap_task! {
    struct CookiesVisitedTask {
        token: u32,
        delete: bool,
        one: bool,
        result: Arc<Mutex<Option<Visited>>>,
    }

    impl Task {
        fn execute(&self) {
            let Some(Visited { found, total }) = self.result.lock().ok().and_then(|mut r| r.take()) else {
                return;
            };
            if self.delete && self.one {
                // One cookie deleted: the card reads the jar again.
                gather_site_data(self.token);
            } else if self.delete {
                cookies_cleared(self.token);
            } else {
                let mut found = found;
                let mut list = cookies::list(&mut found);
                list.total = u32::try_from(total).unwrap_or(u32::MAX);
                with_shell(|s| {
                    if let Some(card) = s.card.as_mut().filter(|c| c.token == self.token) {
                        card.listed_cookies = found;
                    }
                });
                set_cookies(self.token, Pending::Ready(list));
            }
        }
    }
}

fn set_cookies(token: u32, cookies: Pending<CookieList>) {
    with_shell(|s| {
        if let Some(lock) = s
            .card
            .as_mut()
            .filter(|c| c.token == token)
            .and_then(|c| c.lock.as_mut())
        {
            lock.cookies = cookies;
        }
    });
    card_data_changed(token);
}

fn set_storage(token: u32, storage: Pending<StorageUse>) {
    with_shell(|s| {
        if let Some(lock) = s
            .card
            .as_mut()
            .filter(|c| c.token == token)
            .and_then(|c| c.lock.as_mut())
        {
            lock.storage = storage;
        }
    });
    card_data_changed(token);
}

/// Sends the card once everything it waits for has arrived (or its deadline passed),
/// so that it opens at its full size, and again whenever it changes after that.
fn card_data_changed(token: u32) {
    let ready = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        let waiting = card.lock.as_ref().is_some_and(|l| {
            matches!(l.cookies, Pending::Loading) || matches!(l.storage, Pending::Loading)
        });
        Some(card.shown || !waiting)
    });
    if ready == Some(true) {
        send_card(token);
    }
}

wrap_task! {
    struct CardDeadlineTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let late = with_shell(|s| {
                s.card.as_ref().is_some_and(|c| c.token == self.token && c.open && !c.shown)
            });
            if late {
                send_card(self.token);
            }
        }
    }
}

/// Sends site card `token` to the UI page.
fn send_card(token: u32) {
    let message = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.token == token && c.open)?;
        card.shown = true;
        let card = s.card.as_ref()?;
        let site = if card.address.host.is_empty() {
            card.address.scheme.as_str()
        } else {
            card.address.host.as_str()
        };
        Some(serde_json::to_string(&UiSiteCard {
            kind: "site_card",
            token,
            card: card.kind,
            site,
            session: &card.session,
            anchor: (
                card.anchor.x,
                card.anchor.y,
                card.anchor.width,
                card.anchor.height,
            ),
            max_height: card.max_height,
            shield: card.shield.as_ref(),
            lock: card.lock.as_ref(),
        }))
    });
    match message {
        Some(Ok(json)) => match with_shell(|s| s.subscriber.clone()) {
            Some(subscriber) => send(&subscriber, &json),
            None => eprintln!("error: the UI page is not listening"),
        },
        Some(Err(e)) => eprintln!("error: cannot serialize a site card: {e}"),
        None => {}
    }
}

/// Fills the open shield card from what was blocked in its tab, and sends it.
fn refresh_shield_card() {
    let token = with_shell(|s| {
        let filters = s.filters.clone();
        let enabled = s.ad_blocking;
        let card = s
            .card
            .as_mut()
            .filter(|c| c.open && c.kind == CardKind::Shield)?;
        let record = shield::page_record(card.browser.identifier());
        let host = &card.address.host;
        let state = sitecard::ShieldState {
            record: &record,
            enabled,
            allowed: !host.is_empty() && shield::is_site_allowed(host),
            hiding_off: !host.is_empty() && shield::is_hiding_off(host),
            lists: shield::active_lists(&filters),
        };
        let shield = Some(sitecard::shield_card(
            &state,
            host,
            &sitecard::shield_sections(),
        ));
        // Counts of other tabs change too; only a change of this card is sent.
        if card.shield == shield {
            return None;
        }
        card.shield = shield;
        Some(card.token)
    });
    if let Some(token) = token {
        send_card(token);
    }
}

/// Places site card `token` from the size the UI page measured.
fn layout_site_card(token: u32, (width, height): (i32, i32)) -> Result<(), String> {
    const MAX: i32 = 100_000;
    if !(0..MAX).contains(&width) || !(0..MAX).contains(&height) {
        return Err("card size out of range".to_string());
    }
    let (field, icon, window) = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        Some((card.field, card.anchor, window_size(s)?))
    })
    .ok_or_else(|| format!("site card {token} is not open"))?;
    // The card's own icon, recorded with it when it opened: never another card's.
    let placed = surface::place_card(field, icon, (width, height), window);
    let cover = surface::cover(&[placed.area], CARD_SHADOW, window).ok_or("the card is empty")?;
    let panel = UiPanel {
        path: Vec::new(),
        x: placed.area.x - cover.x,
        y: placed.area.y - cover.y,
        from_right: placed.from_right,
        from_bottom: placed.from_bottom,
    };
    place_surface(token, cover, vec![panel]);
    Ok(())
}

/// Marks site card `token` closed; the UI page plays its closing animation and releases
/// the surface (or the browser does after `SURFACE_RELEASE_MS`). With `refocus` the
/// keyboard focus goes back to where the card was opened. Everything the card held is
/// dropped.
fn close_site_card(token: u32, refocus: bool) {
    let opener = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.token == token && c.open)?;
        card.open = false;
        card.observer = None;
        card.shield = None;
        card.lock = None;
        card.listed_cookies.clear();
        card.pems.clear();
        Some(card.opener)
    });
    let Some(opener) = opener else {
        return;
    };
    if refocus {
        focus_opener(opener);
    }
    schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
    push_state();
}

/// Closes the open site card, if any: what it describes changed.
fn dismiss_card() {
    let token = with_shell(|s| s.card.as_ref().filter(|c| c.open).map(|c| c.token));
    if let Some(token) = token {
        close_site_card(token, false);
    }
}

/// Clears the cookies and storage of the site in lock card `token`: the site the card
/// was opened for, in the tab's own session, and only while the tab still shows it.
/// The UI page names only the card, never a site.
fn clear_site_data(token: u32) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let current = s.entries.get(&card.tab)?.url.clone();
        Some((card.browser.clone(), card.address.clone(), current))
    });
    let (browser, address, current) =
        found.ok_or_else(|| format!("lock card {token} is not open"))?;
    let origin = address
        .origin
        .clone()
        .ok_or("this page has no site data to clear")?;
    if sitecard::site_address(&current)
        .and_then(|a| a.origin)
        .as_deref()
        != Some(origin.as_str())
    {
        return Err("the tab no longer shows the site the card was opened for".to_string());
    }
    // The cookies first: if they cannot be cleared, nothing is.
    visit_cookies(&browser, token, &address.host, true, None)
        .map_err(|e| format!("cannot clear the site's cookies: {e}"))?;
    let message = browser.host().map_or(0, |h| {
        let mut params = dictionary_value_create();
        if let Some(p) = params.as_mut() {
            p.set_string(
                Some(&CefString::from("origin")),
                Some(&CefString::from(origin.as_str())),
            );
            p.set_string(
                Some(&CefString::from("storageTypes")),
                Some(&CefString::from("all")),
            );
        }
        h.execute_dev_tools_method(
            0,
            Some(&CefString::from("Storage.clearDataForOrigin")),
            params.as_mut(),
        )
    });
    with_shell(|s| {
        if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
            card.clearing_cookies = true;
            if message == 0 {
                card.clear_failed = Some("DevTools refused the request".to_string());
            } else {
                card.clear_request = Some(message);
            }
        }
    });
    Ok(())
}

/// Runs switch `key` of section `section` of shield card `token`, if the card last drew
/// it. The switches are the per-site exceptions; both reload the page, which closes the
/// card.
fn card_action(token: u32, section: &str, key: &str, on: Option<bool>) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Shield)?;
        let check = card
            .shield
            .as_ref()
            .map(|shield| sitecard::card_action_allowed(shield, section, key));
        Some((check, card.address.host.clone(), card.browser.clone()))
    });
    let (check, host, browser) = found.ok_or_else(|| format!("shield card {token} is not open"))?;
    check
        .ok_or("the card shows no sections yet")?
        .map_err(|e| format!("cannot use the card: {e}"))?;
    let on = on.ok_or("a switch needs its new state")?;
    if host.is_empty() {
        return Err("the page has no site to make an exception for".to_string());
    }
    match (section, key) {
        (sitecard::SECTION_SITE, sitecard::KEY_BLOCK) => shield::set_site_allowed(&host, !on),
        (sitecard::SECTION_SITE, sitecard::KEY_HIDE) => shield::set_hiding_off(&host, !on),
        _ => return Err(format!("no action for {section}/{key}")),
    }
    // Rules already applied to the page stay until it loads again.
    browser.reload();
    push_state();
    Ok(())
}

/// Deletes cookie `index` of the list lock card `token` shows, from the tab's jar.
fn delete_card_cookie(token: u32, index: u32) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let cookie = card.listed_cookies.get(index as usize)?.clone();
        Some((card.browser.clone(), card.address.host.clone(), cookie))
    });
    let (browser, host, cookie) =
        found.ok_or_else(|| format!("lock card {token} lists no cookie {index}"))?;
    visit_cookies(&browser, token, &host, true, Some(cookie))
        .map_err(|e| format!("cannot delete the cookie: {e}"))
}

/// Clears one storage type of the site of lock card `token`; the card reads the
/// site's storage again when DevTools answers.
fn clear_card_storage(token: u32, storage: sitecard::StorageType) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let current = s.entries.get(&card.tab)?.url.clone();
        Some((card.browser.clone(), card.address.origin.clone(), current))
    });
    let (browser, origin, current) =
        found.ok_or_else(|| format!("lock card {token} is not open"))?;
    let origin = origin.ok_or("this page has no site data to clear")?;
    if sitecard::site_address(&current)
        .and_then(|a| a.origin)
        .as_deref()
        != Some(origin.as_str())
    {
        return Err("the tab no longer shows the site the card was opened for".to_string());
    }
    let message = browser.host().map_or(0, |h| {
        let mut params = dictionary_value_create();
        if let Some(p) = params.as_mut() {
            p.set_string(
                Some(&CefString::from("origin")),
                Some(&CefString::from(origin.as_str())),
            );
            p.set_string(
                Some(&CefString::from("storageTypes")),
                Some(&CefString::from(storage.devtools_name())),
            );
        }
        h.execute_dev_tools_method(
            0,
            Some(&CefString::from("Storage.clearDataForOrigin")),
            params.as_mut(),
        )
    });
    if message == 0 {
        return Err("cannot clear the site's storage: DevTools refused the request".to_string());
    }
    with_shell(|s| {
        if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
            card.part_clear_request = Some(message);
        }
    });
    Ok(())
}

/// Copies certificate `index` of lock card `token`'s chain to the clipboard as PEM.
/// Certificates are public; nothing else is copied.
fn copy_card_certificate(token: u32, index: u32) -> Result<(), String> {
    let pem = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        card.pems
            .get(index as usize)
            .filter(|p| !p.is_empty())
            .cloned()
    })
    .ok_or_else(|| format!("lock card {token} has no certificate {index}"))?;
    copy_text(&pem);
    Ok(())
}

/// The site's cookies are deleted; the card reads the site again once its storage is
/// cleared too.
fn cookies_cleared(token: u32) {
    let done = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.token == token)?;
        card.clearing_cookies = false;
        Some(card.clear_request.is_none())
    });
    if done == Some(true) {
        site_data_cleared(token);
    }
}

/// The site's data is cleared (or its storage failed to clear): the card says so and
/// reads the site again (its lists stay as they were until the new ones arrive, so the
/// card does not jump).
fn site_data_cleared(token: u32) {
    with_shell(|s| {
        let Some(card) = s.card.as_mut().filter(|c| c.token == token) else {
            return;
        };
        let failed = card.clear_failed.take();
        if let Some(lock) = card.lock.as_mut() {
            lock.cleared = failed.is_none();
            lock.clear_error =
                failed.map(|e| format!("The site's storage could not be cleared: {e}"));
        }
    });
    card_data_changed(token);
    gather_site_data(token);
}

wrap_dev_tools_message_observer! {
    struct CardObserver {}

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            card_answer(message_id, success == 1, result.unwrap_or_default());
        }
    }
}

/// Takes in a DevTools answer for the open site card; others are ignored. Never logs
/// the answer: it describes the site's data.
fn card_answer(message: i32, success: bool, result: &[u8]) {
    let mut gather = None;
    let which = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.open)?;
        if card.storage_request == Some(message) {
            card.storage_request = None;
            Some((card.token, true))
        } else if card.clear_request == Some(message) {
            card.clear_request = None;
            Some((card.token, false))
        } else if card.part_clear_request == Some(message) {
            card.part_clear_request = None;
            // Read again whatever the answer: the card then shows what is left.
            if !success {
                eprintln!("error: cannot clear a storage type of a site");
            }
            gather = Some(card.token);
            None
        } else {
            None
        }
    });
    if let Some(token) = gather {
        gather_site_data(token);
        return;
    }
    let Some((token, storage)) = which else {
        return;
    };
    let parsed = serde_json::from_slice::<serde_json::Value>(result).ok();
    if storage {
        let usage = match parsed.filter(|_| success) {
            Some(v) => sitecard::storage_use(&v),
            None => Err("DevTools could not read the storage use".to_string()),
        };
        set_storage(token, usage.map_or_else(Pending::Failed, Pending::Ready));
        return;
    }
    if !success {
        let reason = parsed
            .as_ref()
            .and_then(|v| v["message"].as_str())
            .unwrap_or("no reason given")
            .to_string();
        eprintln!("error: cannot clear a site's storage: {reason}");
        with_shell(|s| {
            if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
                card.clear_failed = Some(reason);
            }
        });
    }
    let cookies_done = with_shell(|s| {
        s.card
            .as_ref()
            .filter(|c| c.token == token)
            .is_some_and(|c| !c.clearing_cookies)
    });
    if cookies_done {
        site_data_cleared(token);
    }
}

/// Whether tab `id` is on screen (the active tab or the other split page).
fn is_shown_tab(id: TabId) -> bool {
    with_shell(|s| s.tabs.active() == Some(id) || s.split == Some(id))
}

/// Gives the keyboard focus back to where a menu was opened.
fn focus_opener(opener: Opener) {
    let view = with_shell(|s| match opener {
        Opener::Ui => s.ui_view.as_ref().map(View::from),
        Opener::TopBar => s.top_bar.as_ref().map(View::from),
        Opener::Tab(id) => s.entries.get(&id)?.view.as_ref().map(View::from),
        Opener::Divider => None,
    });
    if let Some(view) = view {
        view.request_focus();
    }
}

/// Closes the open menu, if any, without a choice: what it was opened over changed
/// (another tab, a navigation, a new window size, the settings).
fn dismiss_menu() {
    let token = with_shell(|s| s.menu.as_ref().filter(|m| m.open).map(|m| m.token));
    if let Some(token) = token {
        close_menu(token, false);
    }
    // A site card covers the same views from the same snapshots, so it closes for the
    // same reasons.
    dismiss_card();
    passwords::page_changed();
}

/// Puts the top bar the UI page opened (`window.open`, allowed only for it by
/// `UiLifeSpanHandler::on_before_popup`) above the pages. As a popup of the UI page it
/// shares the UI's renderer process instead of starting one, and the UI page draws
/// into its document directly: one script and one state for both regions.
fn adopt_top_bar(popup: &BrowserView) -> Result<(), String> {
    let window = with_shell(|s| s.window.clone()).ok_or("the window is not ready")?;
    let mut view = View::from(popup);
    // Across the whole window above the sidebar and the pages, at its preferred height
    // (flex 0).
    window.add_child_view_at(Some(&mut view), 0);
    with_shell(|s| s.top_bar = Some(popup.clone()));
    apply_layout();
    Ok(())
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
        masks.push(CornerMask {
            page,
            corner,
            overlay: add_corner_mask(window, corner)?,
        });
    }
    // The bottom corners of the dock's DevTools.
    let mut dock_masks = Vec::new();
    if with_shell(|s| s.dock.panel.is_some()) {
        for corner in [Corner::BottomLeft, Corner::BottomRight] {
            let overlay = add_corner_mask(window, corner)?;
            overlay.set_visible(0);
            dock_masks.push((corner, overlay));
        }
    }
    let content = with_shell(|s| {
        s.corner_masks = masks;
        s.dock.masks = dock_masks;
        s.content.clone()
    });
    if content.is_some() {
        place_corner_masks();
    }
    Ok(())
}

/// Adds the overlay of one corner mask, a label button showing the corner's image.
fn add_corner_mask(window: &mut Window, corner: Corner) -> Result<OverlayController, String> {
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
    window
        .add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)
        .ok_or_else(|| "cannot add a corner overlay".to_string())
}

/// Moves the corner masks onto the corners of the page. Overlays are positioned in
/// window coordinates; the content panel's offset in the window is taken from screen
/// coordinates (`convert_point_to_window` reports (0, 0) for it in CEF 158).
fn place_corner_masks() {
    let (masks, window) = with_shell(|s| (s.corner_masks.clone(), s.window.clone()));
    let Some(window) = window else {
        return;
    };
    let origin = client_origin(&window);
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
        let area = corners::Area {
            x: page.x,
            y: page.y,
            width: page.width,
            height: page.height,
        };
        let (x, y) = corners::mask_origin(mask.corner, area, PAGE_RADIUS);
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

/// Puts the divider in the gap between split pages and the corner masks on the pages
/// and on the dock. Runs after every layout of the page area (see
/// `ContentPanelDelegate`).
fn place_overlays() {
    let (divider, window) =
        with_shell(|s| (s.divider.as_ref().map(|(_, o)| o.clone()), s.window.clone()));
    if let (Some(divider), Some(window), [left, right]) =
        (divider, window, visible_pages().as_slice())
    {
        let origin = client_origin(&window);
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
    place_dock_masks();
}

// ---------------------------------------------------------------------------
// The dock: developer tools beside or below the pages (see `dock`)
// ---------------------------------------------------------------------------

/// A box layout along `side`'s axis, stretched across it, inside `insets`.
fn dock_layout(side: DockSide, insets: Insets) -> BoxLayoutSettings {
    BoxLayoutSettings {
        horizontal: i32::from(side == DockSide::Right),
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: insets,
        ..Default::default()
    }
}

/// The dock's margins: the page area's own on every side but the one facing the
/// pages, where the splitter is.
fn dock_insets(s: &Shell) -> Insets {
    let m = base_margins(s);
    match s.dock.side {
        DockSide::Right => Insets {
            top: m.top,
            left: 0,
            bottom: m.bottom,
            right: m.right,
        },
        DockSide::Bottom => Insets {
            top: 0,
            left: m.left,
            bottom: m.bottom,
            right: m.right,
        },
    }
}

/// Builds the dock in the stage after the pages, hidden until DevTools open: a spacer,
/// then the dock with the splitter and the column for the header and the tools.
fn create_dock(stage: &Panel, stage_layout: &BoxLayout) -> Result<(), String> {
    let side = with_shell(|s| s.dock.side);
    let spacer =
        panel_create(Some(&mut DockSpacerDelegate::new())).ok_or("cannot create the dock")?;
    let panel =
        panel_create(Some(&mut DockPanelDelegate::new())).ok_or("cannot create the dock")?;
    let panel_layout = panel
        .set_to_box_layout(Some(&dock_layout(side, Insets::default())))
        .ok_or("cannot set the dock's layout")?;
    let column =
        panel_create(Some(&mut GroundPanelDelegate::new())).ok_or("cannot create the dock")?;
    let column_layout = column
        .set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 0,
            cross_axis_alignment: AxisAlignment::STRETCH,
            ..Default::default()
        }))
        .ok_or("cannot set the dock's layout")?;
    let mut column_view = View::from(&column);
    panel.add_child_view(Some(&mut column_view));
    panel_layout.set_flex_for_view(Some(&mut column_view), 1);
    for view in [View::from(&spacer), View::from(&panel)] {
        let mut view = view;
        view.set_visible(0);
        stage.add_child_view(Some(&mut view));
        stage_layout.set_flex_for_view(Some(&mut view), 0);
    }
    for view in [View::from(&spacer), View::from(&panel), column_view] {
        view.set_background_color(background());
    }
    with_shell(|s| {
        s.dock.spacer = Some(spacer);
        s.dock.panel = Some(panel);
        s.dock.panel_layout = Some(panel_layout);
        s.dock.column = Some(column);
        s.dock.column_layout = Some(column_layout);
    });
    Ok(())
}

/// Lays the stage out along the dock's side: `[pages][spacer][dock]` in a row for a
/// dock on the right, in a column for one at the bottom. A new box layout forgets the
/// flex weights of the old one, so they are set again.
fn set_stage_layout() {
    let (stage, content, spacer, panel, column, splitter, side, insets) = with_shell(|s| {
        (
            s.stage.clone(),
            s.content.clone(),
            s.dock.spacer.clone(),
            s.dock.panel.clone(),
            s.dock.column.clone(),
            s.dock.splitter.clone(),
            s.dock.side,
            dock_insets(s),
        )
    });
    let Some(stage) = stage else { return };
    let settings = BoxLayoutSettings {
        horizontal: i32::from(side == DockSide::Right),
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let Some(stage_layout) = stage.set_to_box_layout(Some(&settings)) else {
        return eprintln!("error: cannot lay out the page area; it stays as it was");
    };
    if let Some(content) = &content {
        stage_layout.set_flex_for_view(Some(&mut View::from(content)), 1);
    }
    for view in [
        spacer.as_ref().map(View::from),
        panel.as_ref().map(View::from),
    ]
    .into_iter()
    .flatten()
    {
        let mut view = view;
        stage_layout.set_flex_for_view(Some(&mut view), 0);
    }
    let panel_layout = panel
        .as_ref()
        .and_then(|p| p.set_to_box_layout(Some(&dock_layout(side, insets))));
    if let (Some(layout), Some(column)) = (&panel_layout, &column) {
        layout.set_flex_for_view(Some(&mut View::from(column)), 1);
        if let Some(splitter) = &splitter {
            layout.set_flex_for_view(Some(&mut View::from(splitter)), 0);
        }
    } else if panel.is_some() {
        eprintln!("error: cannot lay out the dock");
    }
    with_shell(|s| {
        s.stage_layout = Some(stage_layout);
        s.dock.panel_layout = panel_layout;
        // Measured again on the new axis.
        s.dock.rest = None;
    });
    measure_dock();
}

/// Measures the dock's size at rest in the stage, and lays the stage out again when it
/// changed (the window or the share changed). Its spacer and the dock take their
/// preferred sizes from it (`DockSpacerDelegate`, `DockPanelDelegate`).
fn measure_dock() {
    let found = with_shell(|s| {
        let stage = s.stage.as_ref()?;
        let size = View::from(stage).size();
        let area = surface::Area {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };
        let rest = dock::rest_size(
            area,
            base_margins(s),
            s.dock.side,
            s.dock.share(),
            PAGE_MARGIN,
        );
        let changed = s.dock.rest != Some(rest);
        s.dock.rest = Some(rest);
        changed.then(|| s.stage.clone()).flatten()
    });
    if let Some(stage) = found {
        relayout_dock(&stage);
    }
}

/// Lays the stage out after the spacer's or the dock's preferred size changed. Views
/// caches preferred sizes until the view's layout is invalidated. The spacer and the
/// dock show only while they have a length: CEF reads an empty preferred size as "use
/// the default", which is the view's current size.
fn relayout_dock(stage: &Panel) {
    let (spacer, panel, content, lengths, in_layout) = with_shell(|s| {
        (
            s.dock.spacer.clone(),
            s.dock.panel.clone(),
            s.content.clone(),
            dock_lengths(s),
            s.dock.open || s.dock.motion.is_some(),
        )
    });
    for (view, length) in [
        (spacer.as_ref().map(View::from), lengths.0),
        (panel.as_ref().map(View::from), lengths.1),
    ] {
        if let Some(view) = view {
            view.set_visible(i32::from(in_layout && length > 0));
            view.invalidate_layout();
        }
    }
    if let Some(content) = &content {
        View::from(content).invalidate_layout();
    }
    View::from(stage).invalidate_layout();
    stage.layout();
}

/// The spacer's and the dock's lengths along the stage's axis now, the dock's margin on
/// the outer edge included.
fn dock_lengths(s: &Shell) -> (i32, i32) {
    let (spacer, dock) = dock::split(s.dock.rest.unwrap_or(0), s.dock.shown);
    let insets = dock_insets(s);
    let outer = match s.dock.side {
        DockSide::Right => insets.right,
        DockSide::Bottom => insets.bottom,
    };
    (spacer, dock + outer)
}

/// A preferred size `length` long along the stage's axis. The other side is 1, never
/// 0: CEF reads an empty size as "use the default", which is the view's current size.
fn along_dock(s: &Shell, length: i32) -> Size {
    match s.dock.side {
        DockSide::Right => Size {
            width: length,
            height: 1,
        },
        DockSide::Bottom => Size {
            width: 1,
            height: length,
        },
    }
}

/// Shows or hides the spacer and the dock, gives the pages their margins, and sets
/// whether DevTools or the header fill the column: while the dock moves, DevTools are
/// hidden and the header draws the whole dock, so that nothing but the header is laid
/// out on a frame of the motion.
fn arrange_dock() {
    measure_dock();
    let (panel, header, devtools, column_layout, in_layout, moving) = with_shell(|s| {
        let in_layout = s.dock.open || s.dock.motion.is_some();
        let devtools = s
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.devtools.clone());
        (
            s.dock.panel.clone(),
            s.dock.header.clone(),
            devtools,
            s.dock.column_layout.clone(),
            in_layout,
            s.dock.motion.is_some(),
        )
    });
    if let (Some(layout), Some(header)) = (&column_layout, &header) {
        layout.set_flex_for_view(Some(&mut View::from(header)), i32::from(moving));
    }
    // DevTools show only while their tab is active and the dock is at rest.
    let all = with_shell(|s| {
        s.entries
            .values()
            .filter_map(|e| e.devtools.clone())
            .collect::<Vec<_>>()
    });
    for view in &all {
        let mut view = View::from(view);
        let active = devtools
            .as_ref()
            .is_some_and(|d| View::from(d).is_same(Some(&mut view)) == 1);
        view.set_visible(i32::from(!moving && in_layout && active));
    }
    if let Some(panel) = &panel {
        View::from(panel).invalidate_layout();
    }
    set_page_margins(false);
    if let Some(stage) = with_shell(|s| s.stage.clone()) {
        relayout_dock(&stage);
    }
    place_dock_masks();
}

/// Puts the masks on the bottom corners of DevTools at rest; hidden while the dock
/// moves, when the header draws the whole dock with its corners.
fn place_dock_masks() {
    let (masks, window, devtools) = with_shell(|s| {
        let devtools = s
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.devtools.clone())
            .filter(|_| s.dock.open && s.dock.motion.is_none() && !s.settings_open);
        (s.dock.masks.clone(), s.window.clone(), devtools)
    });
    let view = devtools
        .map(|d| View::from(&d))
        .filter(|v| v.is_drawn() == 1);
    let (Some(window), Some(view)) = (window, view) else {
        for (_, mask) in &masks {
            mask.set_visible(0);
        }
        return;
    };
    let origin = client_origin(&window);
    let b = view.bounds_in_screen();
    let area = corners::Area {
        x: b.x - origin.x,
        y: b.y - origin.y,
        width: b.width,
        height: b.height,
    };
    for (corner, mask) in &masks {
        let (x, y) = corners::mask_origin(*corner, area, PAGE_RADIUS);
        mask.set_bounds(Some(&Rect {
            x,
            y,
            width: PAGE_RADIUS,
            height: PAGE_RADIUS,
        }));
        mask.set_visible(1);
    }
}

/// Starts the dock sliding to `to` (1: in, 0: out) from where it is now. `close`: the
/// tab whose DevTools close once the dock is out.
fn move_dock(to: f64, close: Option<TabId>) {
    let start = with_shell(|s| {
        let from = s.dock.shown;
        let ms = if to > from {
            dock::OPEN_MS
        } else {
            dock::CLOSE_MS
        };
        let running = s.dock.motion.is_some();
        s.dock.motion = Some(Motion {
            from,
            to,
            started: Instant::now(),
            duration: Duration::from_millis(ms),
            close,
        });
        !running
    });
    if start {
        arrange_dock();
        step_dock();
    }
}

/// One step of the dock's motion, at the time elapsed since it started; the next one
/// is scheduled until the motion is over.
fn step_dock() {
    let (more, ended, close, stage) = with_shell(|s| {
        let stage = s.stage.clone();
        let Some(motion) = &s.dock.motion else {
            return (false, false, None, stage);
        };
        let time = motion.started.elapsed().as_secs_f64() / motion.duration.as_secs_f64();
        if time >= 1.0 {
            s.dock.shown = motion.to;
            let close = s.dock.motion.take().and_then(|m| m.close);
            return (false, true, close, stage);
        }
        s.dock.shown = motion.from + (motion.to - motion.from) * dock::spring(time);
        (true, false, None, stage)
    });
    if ended {
        // DevTools come back (or the dock goes) and the pages take any room back.
        arrange_dock();
    } else if let Some(stage) = stage {
        relayout_dock(&stage);
    }
    if let Some(tab) = close {
        close_devtools(tab);
    }
    if more {
        let mut task = DockStepTask::new();
        if post_delayed_task(ThreadId::UI, Some(&mut task), DOCK_STEP_MS) != 1 {
            eprintln!("error: cannot schedule the dock's motion; it stops where it is");
            with_shell(|s| s.dock.motion = None);
            arrange_dock();
        }
    }
}

wrap_task! {
    struct DockStepTask {}

    impl Task {
        fn execute(&self) {
            step_dock();
        }
    }
}

/// Shows the active tab's DevTools in the dock, or puts the dock away when the active
/// tab has none, when they are closing or while the settings cover the page area.
/// `slide`: the dock slides in or out (the user opened or closed it) instead of
/// appearing or going at once (another tab became active).
fn sync_dock(slide: bool) {
    let (open, was_open, closing) = with_shell(|s| {
        let active = s.tabs.active();
        let closing = s.dock.motion.as_ref().and_then(|m| m.close);
        let open = !s.settings_open
            && closing.is_none_or(|t| Some(t) != active)
            && active.is_some_and(|id| s.entries.get(&id).is_some_and(|e| e.devtools.is_some()));
        let was_open = s.dock.open;
        s.dock.open = open;
        (open, was_open, closing)
    });
    if open != was_open && slide {
        move_dock(if open { 1.0 } else { 0.0 }, None);
        return;
    }
    if open != was_open {
        with_shell(|s| {
            s.dock.motion = None;
            s.dock.shown = if open { 1.0 } else { 0.0 };
        });
        // DevTools that were sliding out close now.
        if let Some(tab) = closing {
            close_devtools(tab);
        }
    }
    arrange_dock();
}

/// Whether developer tools may be used: only on a throwaway profile. On the real
/// profile, anything able to drive DevTools would reach its cookies and storage.
fn devtools_allowed() -> Result<(), String> {
    let (throwaway, dock) = with_shell(|s| (s.throwaway, s.dock.panel.is_some()));
    let (notice, reason) = match (throwaway, dock) {
        (true, true) => return Ok(()),
        (true, false) => (
            "Developer tools are not available: their panel could not be built.",
            "developer tools are not available: the dock was not built",
        ),
        (false, _) => (
            "Developer tools are only available on a throwaway profile.",
            "developer tools are only available on a throwaway profile",
        ),
    };
    with_shell(|s| s.notice = Some(notice.into()));
    push_state();
    Err(reason.into())
}

/// Opens DevTools for `tab` in the dock, showing the element at `point` if given. When
/// they are open already, they show that element, and the dock comes back if it was
/// sliding out. Otherwise their connection to the page starts first (`Bridge`), and
/// their view follows once it listens (`devtools_listening`).
fn open_devtools(tab: TabId, point: Option<Point>) -> Result<(), String> {
    devtools_allowed()?;
    let state = with_shell(|s| {
        // These DevTools stay if they were about to close.
        if let Some(motion) = &mut s.dock.motion
            && motion.close == Some(tab)
        {
            motion.close = None;
        }
        let entry = s
            .entries
            .get_mut(&tab)
            .ok_or_else(|| format!("no tab {tab}"))?;
        if entry.browser.is_none() {
            return Err("the tab has no page to inspect".to_string());
        }
        Ok(match &mut entry.bridge {
            Some(bridge) => {
                bridge.inspect = point.clone().or(bridge.inspect.take());
                (true, entry.devtools.is_some())
            }
            None => (false, false),
        })
    })?;
    match state {
        // Shown: the element is revealed and the dock comes back.
        (true, true) => {
            reveal_inspected(tab);
            sync_dock(true);
            Ok(())
        }
        // Starting: the element is revealed once they are connected.
        (true, false) => Ok(()),
        (false, _) => {
            ensure_dock_parts();
            start_bridge(tab, point, 1)
        }
    }
}

/// Opens the active tab's DevTools, or closes them when they are on screen.
fn toggle_devtools() -> Result<(), String> {
    devtools_allowed()?;
    let (tab, shown) = with_shell(|s| {
        let tab = s.tabs.active();
        let has = tab.is_some_and(|t| s.entries.get(&t).is_some_and(|e| e.devtools.is_some()));
        (tab, has && s.dock.open)
    });
    let tab = tab.ok_or("there is no tab to inspect")?;
    if shown {
        slide_devtools_out();
        Ok(())
    } else {
        open_devtools(tab, None)
    }
}

/// Slides the dock out and closes the active tab's DevTools once it is out.
fn slide_devtools_out() {
    let tab = with_shell(|s| {
        let tab = s
            .tabs
            .active()
            .filter(|t| s.entries.get(t).is_some_and(|e| e.devtools.is_some()))?;
        s.dock.open = false;
        Some(tab)
    });
    if let Some(tab) = tab {
        move_dock(0.0, Some(tab));
    }
}

/// Closes `tab`'s DevTools: their connection to the page ends at once, and their view
/// leaves the dock once their browser has closed (`detach_devtools`).
fn close_devtools(tab: TabId) {
    let (browser, bridge) = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        Some((
            entry.devtools_browser.clone(),
            entry.bridge.take().map(Bridge::stop),
        ))
    })
    .unwrap_or_default();
    drop(bridge);
    if let Some(host) = browser.and_then(|b| b.host()) {
        host.close_browser(1);
    }
}

/// Takes DevTools whose browser closes out of the dock and their tab's entry.
/// Removing the view is what destroys the browser in CEF Views.
fn detach_devtools(browser_id: i32) {
    let is_it = |b: &Option<Browser>| b.as_ref().is_some_and(|b| b.identifier() == browser_id);
    // Applying their appearance ends with them.
    let style = with_shell(|s| s.devtools_styles.remove(&browser_id));
    drop(style);
    let found = with_shell(|s| {
        if let Some(at) = s.dock.closing.iter().position(|(b, _)| is_it(b)) {
            return Some((s.dock.closing.remove(at).1, None));
        }
        let entry = s
            .entries
            .values_mut()
            .find(|e| is_it(&e.devtools_browser))?;
        entry.devtools_browser = None;
        let bridge = entry.bridge.take().map(Bridge::stop);
        Some((entry.devtools.take()?, bridge))
    });
    if let Some((view, bridge)) = found {
        drop(bridge);
        let mut view = View::from(&view);
        if let Some(parent) = view.parent_view().and_then(|p| p.as_panel()) {
            parent.remove_child_view(Some(&mut view));
        }
    }
    if !with_shell(|s| s.closing) {
        sync_dock(false);
        push_state();
    }
}

// ---------------------------------------------------------------------------
// DevTools' connection to the page they inspect
// ---------------------------------------------------------------------------

/// The WebSocket server between one tab's DevTools and its page (see `devtools`).
#[derive(Default)]
struct Bridge {
    port: u16,
    token: String,
    server: Option<Server>,
    connection: Option<i32>,
    /// The inspected page, and the browser's watch on its DevTools session
    /// (`BridgeObserver`).
    page: Option<Browser>,
    observer: Option<Registration>,
    /// DevTools' own session in the page's (see `devtools`), once attached, and the
    /// requests on the way to it: the page's target, then the attachment.
    session: Option<String>,
    target_request: Option<i32>,
    attach_request: Option<i32>,
    /// The frontend's messages that arrived before DevTools' session existed.
    queue: Vec<Vec<u8>>,
    /// The next id of the browser's own requests in DevTools' session.
    next_id: i64,
    /// The element to show once DevTools are ready, in the page's coordinates.
    inspect: Option<Point>,
    /// The frontend's `DOM.enable`, once forwarded, until it is answered.
    dom_enable: Option<i64>,
    /// The frontend's DOM domain is on: DevTools can show an element.
    dom_ready: bool,
    /// The browser's `DOM.getNodeForLocation` for `inspect`, on its way.
    locate: Option<i64>,
    /// A message from the frontend was refused (and logged) already.
    refused: bool,
}

/// Most frontend messages kept while DevTools' session is being attached.
const BRIDGE_QUEUE: usize = 1000;

impl Bridge {
    /// Stops listening. DevTools' session is detached when the result is dropped, which
    /// the caller does outside the shell's borrow (it calls CEF).
    fn stop(mut self) -> StoppedBridge {
        if let Some(server) = self.server.take() {
            server.shutdown();
        }
        StoppedBridge {
            page: self.page.take(),
            session: self.session.take(),
            _observer: self.observer.take(),
        }
    }
}

/// A stopped bridge: dropping it detaches DevTools' session from the page, so that
/// Chromium ends what DevTools turned on there (breakpoints, a pause, the element
/// picker, enabled domains).
struct StoppedBridge {
    page: Option<Browser>,
    session: Option<String>,
    _observer: Option<Registration>,
}

impl Drop for StoppedBridge {
    fn drop(&mut self) {
        let (Some(host), Some(session)) =
            (self.page.as_ref().and_then(|p| p.host()), &self.session)
        else {
            return;
        };
        let Some(mut params) = dictionary_value_create() else {
            return eprintln!("error: cannot create DevTools parameters; DevTools' session stays");
        };
        params.set_string(
            Some(&CefString::from("sessionId")),
            Some(&CefString::from(session.as_str())),
        );
        let id = host.execute_dev_tools_method(
            0,
            Some(&CefString::from("Target.detachFromTarget")),
            Some(&mut params),
        );
        if id == 0 {
            eprintln!("error: cannot detach DevTools' session from the page");
        }
    }
}

/// Attempts at finding a free port for a bridge.
const BRIDGE_ATTEMPTS: u32 = 5;

/// `buf.len()` random bytes, in hex.
fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| format!("no randomness for DevTools: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Starts the bridge for `tab`'s DevTools on a random port (attempt `attempt`).
fn start_bridge(tab: TabId, point: Option<Point>, attempt: u32) -> Result<(), String> {
    let token = random_hex(16)?;
    let mut port_bytes = [0u8; 2];
    getrandom::fill(&mut port_bytes).map_err(|e| format!("no randomness for DevTools: {e}"))?;
    // Above the registered ports' usual range, below the ephemeral ones Linux hands out.
    let port = 20_000 + u16::from_le_bytes(port_bytes) % 12_000;
    with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        entry.bridge = Some(Bridge {
            port,
            token: token.clone(),
            page: entry.browser.clone(),
            next_id: devtools::ID_OFFSET,
            inspect: point,
            ..Bridge::default()
        });
        Some(())
    })
    .ok_or_else(|| format!("no tab {tab}"))?;
    let mut handler = BridgeServerHandler::new(tab, attempt, token, Arc::new(Mutex::new(None)));
    server_create(
        Some(&CefString::from("127.0.0.1")),
        port,
        1,
        Some(&mut handler),
    );
    Ok(())
}

/// The bridge's server started (`running`) or failed to: DevTools' view is created, or
/// another port is tried.
fn bridge_created(tab: TabId, attempt: u32, server: Option<Server>, running: bool) {
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        let bridge = entry.bridge.as_mut()?;
        Some((
            bridge.port,
            bridge.token.clone(),
            bridge.inspect.clone(),
            entry.session,
        ))
    });
    let Some((port, token, inspect, session)) = found else {
        // The tab or its DevTools went meanwhile.
        if let Some(server) = server {
            server.shutdown();
        }
        return;
    };
    if !running {
        with_shell(|s| s.entries.get_mut(&tab).map(|e| e.bridge = None));
        let next = if attempt < BRIDGE_ATTEMPTS {
            start_bridge(tab, inspect, attempt + 1)
        } else {
            Err(format!(
                "no free port for DevTools after {BRIDGE_ATTEMPTS} attempts"
            ))
        };
        if let Err(e) = next {
            eprintln!("error: cannot open DevTools: {e}");
            with_shell(|s| s.notice = Some(format!("Developer tools could not open: {e}.")));
            push_state();
        }
        return;
    }
    with_shell(|s| {
        if let Some(bridge) = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut()) {
            bridge.server = server;
        }
    });
    if let Err(e) = create_devtools(tab, &devtools::frontend_url(port, &token), session) {
        eprintln!("error: cannot open DevTools: {e}");
        let bridge = with_shell(|s| s.entries.get_mut(&tab).and_then(|e| e.bridge.take()));
        drop(bridge.map(Bridge::stop));
    }
}

/// Creates `tab`'s DevTools view in the dock's column, in the tab's session (so a
/// private tab's DevTools keep nothing on disk either), and watches the page's
/// DevTools session for the bridge.
fn create_devtools(tab: TabId, url: &str, session: Session) -> Result<(), String> {
    let (column, layout, page) = with_shell(|s| {
        (
            s.dock.column.clone(),
            s.dock.column_layout.clone(),
            s.entries.get(&tab).and_then(|e| e.browser.clone()),
        )
    });
    let (Some(column), Some(layout)) = (column, layout) else {
        return Err("the dock is not ready".into());
    };
    let host = page
        .and_then(|p| p.host())
        .ok_or("the tab has no page to inspect")?;
    let mut observer = BridgeObserver::new(tab);
    let registration = host
        .add_dev_tools_message_observer(Some(&mut observer))
        .ok_or("cannot watch the page's DevTools session")?;
    // DevTools get a session of their own in the page's: first its target id.
    let target_request =
        host.execute_dev_tools_method(0, Some(&CefString::from("Target.getTargetInfo")), None);
    if target_request == 0 {
        return Err("cannot ask the page for its DevTools target".into());
    }
    let mut context = request_context(session)?;
    let view = browser_view_create(
        Some(&mut DevToolsClient::new()),
        Some(&CefString::from(url)),
        Some(&BrowserSettings {
            background_color: background(),
            ..Default::default()
        }),
        None,
        context.as_mut(),
        Some(&mut DevToolsViewDelegate::new(tab)),
    )
    .ok_or("cannot create the DevTools view")?;
    // Registered before the view joins the window, where CEF creates its browser.
    with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        entry.devtools = Some(view.clone());
        let bridge = entry.bridge.as_mut()?;
        bridge.observer = Some(registration);
        bridge.target_request = Some(target_request);
        Some(())
    })
    .ok_or_else(|| format!("no tab {tab}"))?;
    let mut as_view = View::from(&view);
    as_view.set_visible(0);
    column.add_child_view(Some(&mut as_view));
    layout.set_flex_for_view(Some(&mut as_view), 1);
    sync_dock(true);
    push_state();
    Ok(())
}

/// A message from `tab`'s DevTools frontend, passed to their session in the page (see
/// `devtools::to_page`), or kept until that session exists.
fn bridge_to_page(tab: TabId, data: &[u8]) {
    let ready = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab)?.bridge.as_mut()?;
        if bridge.session.is_some() {
            return Some(true);
        }
        if bridge.queue.len() < BRIDGE_QUEUE {
            bridge.queue.push(data.to_vec());
        } else {
            eprintln!("warning: dropped a message from DevTools: their session is not ready");
        }
        Some(false)
    });
    if ready != Some(true) {
        return;
    }
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        let bridge = entry.bridge.as_mut()?;
        let message = devtools::to_page(data, bridge.session.as_deref()?);
        if let Ok(m) = &message
            && m.method == "DOM.enable"
        {
            bridge.dom_enable = Some(m.id);
        }
        Some((message, bridge.page.clone()))
    });
    let Some((message, page)) = found else { return };
    let message = match message {
        Ok(message) => message,
        Err(refusal) => {
            // Answered with an error; logged once per DevTools, as the frontend asks
            // for some of these every time it starts (`Target.setRemoteLocations`).
            let answer = refusal.answer();
            let target = with_shell(|s| {
                let b = s.entries.get_mut(&tab)?.bridge.as_mut()?;
                if !std::mem::replace(&mut b.refused, true) {
                    eprintln!(
                        "warning: refused a message from DevTools: {} (further refusals are not logged)",
                        refusal.reason
                    );
                }
                Some((b.server.clone()?, b.connection?))
            });
            if let (Some(answer), Some((server, connection))) = (answer, target) {
                server.send_web_socket_message(connection, Some(answer.as_bytes()));
            }
            return;
        }
    };
    let Some(host) = page.and_then(|p| p.host()) else {
        return;
    };
    if host.send_dev_tools_message(Some(message.message.as_bytes())) == 0 {
        eprintln!("warning: a message from DevTools did not reach the page");
    }
}

/// A message from the page, for `tab`'s DevTools or the browser (see
/// `devtools::from_page`). The browser's own answers attach DevTools' session and show
/// the element "Inspect" asked for.
fn bridge_to_frontend(tab: TabId, data: &[u8]) {
    let found = with_shell(|s| {
        let b = s.entries.get(&tab)?.bridge.as_ref()?;
        Some((
            b.session.clone().unwrap_or_default(),
            b.server.clone(),
            b.connection,
            (b.locate, b.dom_enable),
        ))
    });
    let Some((session, server, connection, (locate, dom_enable))) = found else {
        return;
    };
    let route = match devtools::from_page(data, &session) {
        Ok(route) => route,
        Err(e) => return eprintln!("warning: dropped a message for DevTools: {e}"),
    };
    match route {
        // CEF can answer inside `execute_dev_tools_method`, before its id is known here:
        // the answers to the bridge's own requests are looked at in a task of their own.
        devtools::FromPage::Browser(Some(id), answer) if session.is_empty() || locate.is_some() => {
            let mut task = BridgeAnswerTask::new(tab, id, answer.to_string());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule an answer for DevTools");
            }
        }
        devtools::FromPage::Browser(..) => {}
        devtools::FromPage::Frontend(out) => {
            if let (Some(server), Some(connection)) = (server, connection) {
                server.send_web_socket_message(connection, Some(&out));
            }
            // The frontend's DOM domain is on: DevTools can show an element now.
            let ready = dom_enable.is_some()
                && serde_json::from_slice::<serde_json::Value>(&out)
                    .is_ok_and(|v| v["id"].as_i64() == dom_enable && v.get("sessionId").is_none());
            if ready {
                with_shell(|s| {
                    if let Some(bridge) = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut()) {
                        bridge.dom_enable = None;
                        bridge.dom_ready = true;
                    }
                });
                reveal_inspected(tab);
            }
        }
    }
}

/// An answer to one of the bridge's own requests (see `bridge_to_frontend`).
fn bridge_answer(tab: TabId, id: i64, answer: &str) {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(answer) else {
        return;
    };
    let found = with_shell(|s| {
        let b = s.entries.get(&tab)?.bridge.as_ref()?;
        Some((b.target_request, b.attach_request, b.locate, b.page.clone()))
    });
    let Some((target, attach, locate, page)) = found else {
        return;
    };
    if Some(id) == target.map(i64::from) {
        attach_devtools(tab, page, &answer);
    } else if Some(id) == attach.map(i64::from) {
        devtools_attached(tab, &answer);
    } else if Some(id) == locate {
        show_located(tab, &answer);
    }
}

wrap_task! {
    struct BridgeAnswerTask {
        tab: TabId,
        id: i64,
        answer: String,
    }

    impl Task {
        fn execute(&self) {
            bridge_answer(self.tab, self.id, &self.answer);
        }
    }
}

/// The page told its target id: DevTools' own session is attached to it.
fn attach_devtools(tab: TabId, page: Option<Browser>, answer: &serde_json::Value) {
    let target = answer["result"]["targetInfo"]["targetId"].as_str();
    let (Some(target), Some(host)) = (target, page.and_then(|p| p.host())) else {
        return devtools_failed(tab, "the page did not tell its DevTools target");
    };
    let Some(mut params) = dictionary_value_create() else {
        return devtools_failed(tab, "cannot create DevTools parameters");
    };
    params.set_string(
        Some(&CefString::from("targetId")),
        Some(&CefString::from(target)),
    );
    params.set_bool(Some(&CefString::from("flatten")), 1);
    let id = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Target.attachToTarget")),
        Some(&mut params),
    );
    if id == 0 {
        return devtools_failed(tab, "cannot attach a DevTools session to the page");
    }
    with_shell(|s| {
        if let Some(bridge) = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut()) {
            bridge.target_request = None;
            bridge.attach_request = Some(id);
        }
    });
}

/// DevTools' session is attached: the frontend's waiting messages go to it.
fn devtools_attached(tab: TabId, answer: &serde_json::Value) {
    let Some(session) = answer["result"]["sessionId"].as_str() else {
        let error = answer["error"]["message"].as_str().unwrap_or("no session");
        return devtools_failed(
            tab,
            &format!("the page refused a DevTools session: {error}"),
        );
    };
    let queued = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab)?.bridge.as_mut()?;
        bridge.attach_request = None;
        bridge.session = Some(session.to_string());
        Some(std::mem::take(&mut bridge.queue))
    })
    .unwrap_or_default();
    for message in queued {
        bridge_to_page(tab, &message);
    }
}

/// DevTools cannot reach the page: they close, and the UI says why.
fn devtools_failed(tab: TabId, why: &str) {
    eprintln!("error: {why}; DevTools close");
    with_shell(|s| {
        s.notice = Some(format!(
            "Developer tools could not connect to the page: {why}."
        ))
    });
    close_devtools(tab);
    push_state();
}

/// Asks the page which element is at the point DevTools should show, once they can.
fn reveal_inspected(tab: TabId) {
    let found = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab)?.bridge.as_mut()?;
        // Only once the frontend has enabled the DOM domain in its session.
        if !bridge.dom_ready || bridge.connection.is_none() {
            return None;
        }
        let point = bridge.inspect.take()?;
        let session = bridge.session.clone()?;
        let id = bridge.next_id;
        bridge.next_id += 1;
        bridge.locate = Some(id);
        Some((point, session, id, bridge.page.clone()?))
    });
    let Some((point, session, id, page)) = found else {
        return;
    };
    let request = devtools::in_session(
        &session,
        id,
        "DOM.getNodeForLocation",
        serde_json::json!({ "x": point.x, "y": point.y }),
    );
    let sent = page
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(request.as_bytes())) == 1);
    if !sent {
        eprintln!("warning: DevTools cannot show the element under the pointer");
    }
}

/// The page answered which element is at the point: DevTools are told to show it, as
/// when the user picks it in the page.
fn show_located(tab: TabId, answer: &serde_json::Value) {
    let node = answer["result"]["backendNodeId"].as_i64();
    let (server, connection) = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut());
        bridge
            .map(|b| {
                b.locate = None;
                (b.server.clone(), b.connection)
            })
            .unwrap_or_default()
    });
    let Some(node) = node else {
        return eprintln!("warning: DevTools found no element under the pointer");
    };
    let event = devtools::inspect_event(node);
    if let (Some(server), Some(connection)) = (server, connection) {
        server.send_web_socket_message(connection, Some(event.as_bytes()));
    }
}

// The bridge's server, on its own thread: it checks connections and hands messages to
// the UI thread, where the shell's state lives. `connection` is the connection
// accepted, while it lasts.
wrap_server_handler! {
    struct BridgeServerHandler {
        tab: TabId,
        attempt: u32,
        token: String,
        connection: Arc<Mutex<Option<i32>>>,
    }

    impl ServerHandler {
        fn on_server_created(&self, server: Option<&mut Server>) {
            let running = server.as_deref().is_some_and(|s| s.is_running() == 1);
            let mut task = BridgeCreatedTask::new(self.tab, self.attempt, server.cloned(), running);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot report the DevTools server to the UI thread");
            }
        }

        fn on_http_request(
            &self,
            server: Option<&mut Server>,
            connection_id: i32,
            _client_address: Option<&CefString>,
            _request: Option<&mut Request>,
        ) {
            if let Some(server) = server {
                server.send_http404_response(connection_id);
            }
        }

        fn on_web_socket_request(
            &self,
            _server: Option<&mut Server>,
            connection_id: i32,
            _client_address: Option<&CefString>,
            request: Option<&mut Request>,
            callback: Option<&mut Callback>,
        ) {
            let Some(callback) = callback else { return };
            let allowed = request.is_some_and(|r| {
                let url = CefString::from(&r.url()).to_string();
                let origin = CefString::from(&r.header_by_name(Some(&CefString::from("Origin")))).to_string();
                devtools::request_allowed(&url, &origin, &self.token)
            });
            let accepted = allowed
                && self.connection.lock().is_ok_and(|mut c| {
                    let free = c.is_none();
                    if free {
                        *c = Some(connection_id);
                    }
                    free
                });
            if accepted {
                callback.cont();
            } else {
                eprintln!("warning: refused a connection to DevTools' server");
                callback.cancel();
            }
        }

        fn on_web_socket_connected(&self, _server: Option<&mut Server>, connection_id: i32) {
            let mut task = BridgeConnectionTask::new(self.tab, Some(connection_id));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot report the DevTools connection to the UI thread");
            }
        }

        fn on_web_socket_message(&self, _server: Option<&mut Server>, connection_id: i32, data: Option<&[u8]>) {
            let current = self.connection.lock().is_ok_and(|c| *c == Some(connection_id));
            if !current {
                return;
            }
            let mut task = BridgeMessageTask::new(self.tab, data.unwrap_or_default().to_vec());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot pass a message from DevTools to the UI thread");
            }
        }

        fn on_client_disconnected(&self, _server: Option<&mut Server>, connection_id: i32) {
            let was = self.connection.lock().is_ok_and(|mut c| {
                let was = *c == Some(connection_id);
                if was {
                    *c = None;
                }
                was
            });
            if was {
                let mut task = BridgeConnectionTask::new(self.tab, None);
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot report the DevTools connection to the UI thread");
                }
            }
        }
    }
}

wrap_task! {
    struct BridgeCreatedTask {
        tab: TabId,
        attempt: u32,
        server: Option<Server>,
        running: bool,
    }

    impl Task {
        fn execute(&self) {
            bridge_created(self.tab, self.attempt, self.server.clone(), self.running);
        }
    }
}

wrap_task! {
    struct BridgeConnectionTask {
        tab: TabId,
        connection: Option<i32>,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|s| {
                if let Some(bridge) = s.entries.get_mut(&self.tab).and_then(|e| e.bridge.as_mut()) {
                    bridge.connection = self.connection;
                }
            });
            reveal_inspected(self.tab);
        }
    }
}

wrap_task! {
    struct BridgeMessageTask {
        tab: TabId,
        data: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            bridge_to_page(self.tab, &self.data);
        }
    }
}

// The inspected page's DevTools session, for the bridge (on the UI thread).
wrap_dev_tools_message_observer! {
    struct BridgeObserver {
        tab: TabId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            bridge_to_frontend(self.tab, message.unwrap_or_default());
            // Not consumed: the browser's own observers see their answers too.
            0
        }
    }
}

/// DevTools' appearance (`ui/devtools-theme.css`, its fonts inlined by the UI build).
const DEVTOOLS_THEME: &str = include_str!("../ui/dist/devtools-theme.css");

/// Applying `DEVTOOLS_THEME` to one DevTools frontend: the protocol requests on their
/// way, in order (the frame, the stylesheet, its text).
struct StyleRun {
    browser: Browser,
    _registration: Registration,
    frame: Option<i32>,
    sheet: Option<i32>,
    text: Option<i32>,
}

/// Gives the DevTools frontend in `browser` the browser's appearance: a stylesheet of
/// its document, created and filled through the DevTools protocol (`CSS.createStyleSheet`,
/// `CSS.setStyleSheetText`), that overrides its design tokens (see
/// `ui/devtools-theme.css`). Only CSS: no script runs in the frontend. The stylesheet
/// stays when the protocol domains are turned off again, and follows the light and dark
/// switch by itself (DevTools switch a class on their root). Run each time the frontend
/// has loaded.
fn style_devtools(browser: &Browser) {
    let Some(host) = browser.host() else { return };
    let mut observer = DevToolsStyleObserver::new(browser.identifier());
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut observer)) else {
        return eprintln!(
            "warning: cannot watch DevTools' own session; they keep Chromium's appearance"
        );
    };
    with_shell(|s| {
        s.devtools_styles.insert(
            browser.identifier(),
            StyleRun {
                browser: browser.clone(),
                _registration: registration,
                frame: None,
                sheet: None,
                text: None,
            },
        )
    });
    for method in ["DOM.enable", "CSS.enable"] {
        host.execute_dev_tools_method(0, Some(&CefString::from(method)), None);
    }
    let id = host.execute_dev_tools_method(0, Some(&CefString::from("Page.getFrameTree")), None);
    if id == 0 {
        return style_failed(browser.identifier(), "the frame tree was not requested");
    }
    with_shell(|s| {
        if let Some(run) = s.devtools_styles.get_mut(&browser.identifier()) {
            run.frame = Some(id);
        }
    });
}

/// The next step of `style_devtools` once the previous one is answered.
fn style_answer(browser_id: i32, message_id: i32, success: bool, result: &str) {
    let Some((browser, frame, sheet, text)) = with_shell(|s| {
        let run = s.devtools_styles.get(&browser_id)?;
        Some((run.browser.clone(), run.frame, run.sheet, run.text))
    }) else {
        return;
    };
    let step = Some(message_id);
    if step != frame && step != sheet && step != text {
        return;
    }
    if !success {
        return style_failed(browser_id, result);
    }
    let Some(host) = browser.host() else { return };
    let value = serde_json::from_str::<serde_json::Value>(result).unwrap_or_default();
    let Some(mut params) = dictionary_value_create() else {
        return style_failed(browser_id, "cannot create DevTools parameters");
    };
    let (method, next) = if step == frame {
        let Some(frame_id) = value["frameTree"]["frame"]["id"].as_str() else {
            return style_failed(browser_id, "no frame in the frame tree");
        };
        params.set_string(
            Some(&CefString::from("frameId")),
            Some(&CefString::from(frame_id)),
        );
        ("CSS.createStyleSheet", 1)
    } else if step == sheet {
        let Some(sheet_id) = value["styleSheetId"].as_str() else {
            return style_failed(browser_id, "no stylesheet was created");
        };
        params.set_string(
            Some(&CefString::from("styleSheetId")),
            Some(&CefString::from(sheet_id)),
        );
        params.set_string(
            Some(&CefString::from("text")),
            Some(&CefString::from(DEVTOOLS_THEME)),
        );
        ("CSS.setStyleSheetText", 2)
    } else {
        // Applied: the domains go off again, the stylesheet stays.
        for method in ["CSS.disable", "DOM.disable"] {
            host.execute_dev_tools_method(0, Some(&CefString::from(method)), None);
        }
        let run = with_shell(|s| s.devtools_styles.remove(&browser_id));
        drop(run);
        return;
    };
    let id = host.execute_dev_tools_method(0, Some(&CefString::from(method)), Some(&mut params));
    if id == 0 {
        return style_failed(browser_id, &format!("{method} was not sent"));
    }
    with_shell(|s| {
        if let Some(run) = s.devtools_styles.get_mut(&browser_id) {
            if next == 1 {
                run.sheet = Some(id);
            } else {
                run.text = Some(id);
            }
        }
    });
}

/// DevTools keep Chromium's appearance; said once, with why.
fn style_failed(browser_id: i32, why: &str) {
    eprintln!("warning: DevTools keep Chromium's appearance: {why}");
    let run = with_shell(|s| s.devtools_styles.remove(&browser_id));
    drop(run);
}

/// Makes DevTools follow the browser's theme: their own theme setting follows the
/// `prefers-color-scheme` media feature, which is emulated in their browser through
/// the DevTools protocol (no script runs in them).
fn theme_devtools(browser: &Browser) {
    let Some(host) = browser.host() else {
        return;
    };
    let scheme = if LIGHT_THEME.load(Ordering::Relaxed) {
        "light"
    } else {
        "dark"
    };
    let message = serde_json::json!({
        "id": 1,
        "method": "Emulation.setEmulatedMedia",
        "params": { "features": [{ "name": "prefers-color-scheme", "value": scheme }] },
    })
    .to_string();
    if host.send_dev_tools_message(Some(message.as_bytes())) == 0 {
        eprintln!("warning: cannot give DevTools the browser's theme; they follow the system's");
    }
}

/// Moves the dock to `side`.
fn set_dock_side(side: DockSide) {
    with_shell(|s| s.dock.side = side);
    set_page_margins(false);
    set_stage_layout();
    arrange_dock();
}

/// Moves the splitter to the pointer's screen position, kept within the limits of
/// `dock`; `None` puts it back where it starts.
fn drag_dock(screen: Option<(i32, i32)>) -> Result<(), String> {
    with_shell(|s| {
        let side = s.dock.side;
        let share = match screen {
            None => dock::default_share(side),
            Some((x, y)) => {
                let stage = s.stage.as_ref().ok_or("the window is not ready")?;
                let b = View::from(stage).bounds_in_screen();
                let area = surface::Area {
                    x: b.x,
                    y: b.y,
                    width: b.width,
                    height: b.height,
                };
                dock::share_at((x, y), area, base_margins(s), side, PAGE_MARGIN)
            }
        };
        match side {
            DockSide::Right => s.dock.share_right = share,
            DockSide::Bottom => s.dock.share_bottom = share,
        }
        Ok::<(), String>(())
    })?;
    measure_dock();
    place_dock_masks();
    Ok(())
}

/// Saves the settings once the splitter has stopped moving for `DOCK_SAVE_MS`, rather
/// than on every step of a drag.
fn save_dock_later() {
    let generation = with_shell(|s| {
        s.dock.saves += 1;
        s.dock.saves
    });
    let mut task = SaveDockTask::new(generation);
    if post_delayed_task(ThreadId::UI, Some(&mut task), DOCK_SAVE_MS) != 1 {
        eprintln!("error: cannot schedule saving the developer tools' size; it is not kept");
    }
}

wrap_task! {
    struct SaveDockTask {
        generation: u64,
    }

    impl Task {
        fn execute(&self) {
            if with_shell(|s| s.dock.saves == self.generation) {
                save_settings();
            }
        }
    }
}

/// Asks the UI page to open the dock's header and splitter, once, the first time
/// DevTools open (as for the top bar, see `ensure_top_bar`). Until they arrive the
/// dock shows DevTools alone.
fn ensure_dock_parts() {
    let (ui, header, splitter) = with_shell(|s| {
        let d = &s.dock;
        (
            s.ui_browser.clone(),
            d.header.is_none() && d.header_browser.is_none() && d.header_request.is_none(),
            d.splitter.is_none() && d.splitter_browser.is_none() && d.splitter_request.is_none(),
        )
    });
    let Some(ui) = ui else {
        return;
    };
    if header {
        match evaluate_as_gesture(&ui, "openDockHeader()") {
            Ok(id) => with_shell(|s| s.dock.header_request = Some(id)),
            Err(e) => eprintln!("error: cannot ask the browser UI to open the dock's header: {e}"),
        }
    }
    if splitter {
        match evaluate_as_gesture(&ui, "openDockSplitter()") {
            Ok(id) => with_shell(|s| s.dock.splitter_request = Some(id)),
            Err(e) => {
                eprintln!("error: cannot ask the browser UI to open the dock's splitter: {e}")
            }
        }
    }
}

/// Puts the dock's header (above the tools) or splitter (on the edge facing the pages),
/// windows the UI page opened, in the dock. As popups of the UI page they share its
/// renderer and the UI page draws into them, like the top bar.
fn adopt_dock_part(popup: &BrowserView, part: Popup) -> Result<(), String> {
    let (parent, layout) = with_shell(|s| match part {
        Popup::DockHeader => (s.dock.column.clone(), s.dock.column_layout.clone()),
        _ => (s.dock.panel.clone(), s.dock.panel_layout.clone()),
    });
    let (Some(parent), Some(layout)) = (parent, layout) else {
        return Err("the dock is not ready".into());
    };
    let mut view = View::from(popup);
    if part == Popup::DockSplitter {
        // Dragged with the pointer only.
        view.set_focusable(0);
    }
    // First: the header above the tools, the splitter before the column.
    parent.add_child_view_at(Some(&mut view), 0);
    layout.set_flex_for_view(Some(&mut view), 0);
    with_shell(|s| match part {
        Popup::DockHeader => s.dock.header = Some(popup.clone()),
        _ => s.dock.splitter = Some(popup.clone()),
    });
    arrange_dock();
    Ok(())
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
    // Overlays added later are drawn above: menus go over the divider.
    restack_surface();
}

/// Moves the split to the pointer's screen position, kept within `MIN_SPLIT` of either
/// side; `None` puts it back in the middle.
fn drag_split(screen_x: Option<i32>) -> Result<(), String> {
    let (content, side) = with_shell(|s| (s.content.clone(), s.sidebar_side));
    let content = content.ok_or("the window is not ready")?;
    let area = View::from(&content).bounds_in_screen();
    let usable = (area.width - 2 * PAGE_MARGIN).max(1);
    // The page margin on the left: none next to a sidebar on the left.
    let inset = match side {
        SidebarSide::Left => 0,
        SidebarSide::Right => PAGE_MARGIN,
    };
    let ratio = screen_x.map(|x| {
        (f64::from(x - area.x - inset - PAGE_MARGIN) / f64::from(usable))
            .clamp(MIN_SPLIT, 1.0 - MIN_SPLIT)
    });
    with_shell(|s| s.split_ratio = ratio);
    layout_pages();
    Ok(())
}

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
            let (marks, pinned, sites) = if session == Session::Default {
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
                let marks = s
                    .bookmarks
                    .iter()
                    .take(NEW_TAB_SITES)
                    .map(|b| error_page::Pinned {
                        title: &b.title,
                        url: &b.url,
                        favicon: favicon_of(&b.url),
                    })
                    .collect();
                (marks, pinned, recent)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            Ok::<_, String>(error_page::new_tab(
                template,
                engine.name,
                &marks,
                &pinned,
                &sites,
                error_page::NewTabStats {
                    blocked: s
                        .entries
                        .values()
                        .filter_map(|e| e.browser.as_ref())
                        .map(|b| shield::blocked(b.identifier()))
                        .sum(),
                    asleep: s
                        .entries
                        .values()
                        .filter(|e| e.frozen || e.discarded())
                        .count(),
                    tabs: s.entries.len(),
                },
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
        Command::ToggleBookmark { id } => {
            let toggled = with_shell(|s| {
                let entry = s.entries.get(&id).ok_or_else(|| format!("no tab {id}"))?;
                let (url, title) = (entry.url.clone(), entry.title.clone());
                bookmarks::toggle(&mut s.bookmarks, &url, &title)
            });
            match toggled {
                Ok(_) => {
                    save_settings();
                    push_state();
                    Ok(())
                }
                Err(e) => Err(format!("cannot bookmark tab {id}: {e}")),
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
        Command::SetAppearance {
            accent,
            density,
            corners,
            glass,
        } => {
            with_shell(|s| {
                s.accent = accent;
                s.density = density;
                s.corners = corners;
                s.glass = glass;
            });
            settings_changed(Setting::Appearance)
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
        Command::OpenDownload { id } => {
            let found = with_shell(|s| {
                s.downloads
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| (d.state, d.path.clone()))
            });
            match found {
                Some((DownloadState::Done, path)) => match downloads::file_url(&path) {
                    Some(url) => new_tab(&url, Open::Normal, None),
                    None => Err(format!(
                        "cannot open download {id}: its path is not absolute"
                    )),
                },
                Some(_) => Err(format!("cannot open download {id}: it has not finished")),
                None => Err(format!("cannot open download {id}: no such download")),
            }
        }
        Command::DeleteDownload { id } => {
            let removed = with_shell(|s| {
                let index = s
                    .downloads
                    .iter()
                    .position(|d| d.id == id)
                    .ok_or_else(|| "no such download".to_string())?;
                if s.downloads[index].state == DownloadState::Running {
                    return Err("it is still running; cancel it first".to_string());
                }
                Ok(s.downloads.remove(index))
            });
            match removed {
                Ok(entry) => {
                    push_state();
                    // A canceled download left no file behind. The file is removed on a
                    // thread of its own: the UI thread does no file I/O.
                    if entry.state == DownloadState::Done {
                        let path = entry.path;
                        let spawned = std::thread::Builder::new()
                            .name("delete-download".into())
                            .spawn(move || {
                                if let Err(e) = std::fs::remove_file(&path) {
                                    eprintln!("error: cannot delete download {id}: {e}");
                                }
                            });
                        if let Err(e) = spawned {
                            eprintln!("error: cannot delete download {id}: no thread for it: {e}");
                        }
                    }
                    Ok(())
                }
                Err(e) => Err(format!("cannot delete download {id}: {e}")),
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
                        bookmarked: bookmarks::contains(&s.bookmarks, &e.url),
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
                accent: s.accent,
                density: s.density,
                corners: s.corners,
                glass: s.glass,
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
                all.extend(s.entries.values().filter_map(|e| e.devtools_browser.clone()));
                all.extend(s.ui_browser.clone());
                all.extend(s.divider_browser.clone());
                all.extend(s.dock.header_browser.clone());
                all.extend(s.dock.splitter_browser.clone());
                all.extend(s.top_bar_browser.clone());
                all.extend(s.surface_browser.clone());
                // Its DevTools observers are CEF objects: released here, not after CEF
                // shut down with the thread-local shell.
                s.surface_use = None;
                s.devtools_styles.clear();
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

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            i32::from(FRAMELESS)
        }

        fn on_window_activation_changed(&self, _window: Option<&mut Window>, active: i32) {
            if active == 1 {
                emit(EventKind::WindowFocused, || Event::WindowFocused {});
            } else {
                emit(EventKind::WindowBlurred, || Event::WindowBlurred {});
            }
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
            properties.wayland_app_id = string_for_cef(crate::system::profile::APP_DIR_NAME);
            properties.wm_class_class = string_for_cef(crate::system::profile::APP_DIR_NAME);
            properties.wm_class_name = string_for_cef(crate::system::profile::APP_DIR_NAME);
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
            // The pages moved or changed size under the surface's snapshots.
            dismiss_menu();
            refresh_dropdown();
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

// The page column: holds the top bar and the content panel, and paints nothing itself.
wrap_panel_delegate! {
    struct ColumnPanelDelegate {}

    impl ViewDelegate {}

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
    struct TopBarViewDelegate {}

    impl ViewDelegate {
        // Stretched across the page column. Address-bar suggestions do not fit in it;
        // they are drawn on the surface over the page (`place_dropdown`).
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: TOP_BAR_HEIGHT }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    struct SurfaceViewDelegate {}

    impl ViewDelegate {}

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

wrap_browser_view_delegate! {
    struct DevToolsViewDelegate {
        tab: TabId,
    }

    impl ViewDelegate {
        // As small as a tab's: the dock's column gives them its room by flex weight.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            let bound = with_shell(|s| {
                let entry = s.entries.get_mut(&self.tab)?;
                entry.devtools_browser = Some(browser.clone());
                Some(())
            });
            if bound.is_none() {
                eprintln!("error: DevTools created for unknown tab {}", self.tab);
            }
            theme_devtools(browser);
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// The dock's header or splitter: a popup of the UI page (see `adopt_dock_part`).
wrap_browser_view_delegate! {
    // `size`: its height (header) or its width and height (splitter), in DIP; the
    // dock's box layout uses the one along its axis.
    struct DockPartViewDelegate {
        size: i32,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: self.size, height: self.size }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// A panel painted in the window colour: the dock's column.
wrap_panel_delegate! {
    struct GroundPanelDelegate {}

    impl ViewDelegate {
        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

// The stage: the pages and the dock after them (see `create_dock`). When its size
// changes, so does the dock's at rest.
wrap_panel_delegate! {
    struct StagePanelDelegate {}

    impl ViewDelegate {
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            if with_shell(|s| s.dock.open || s.dock.motion.is_some()) {
                measure_dock();
            }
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

// The spacer before the dock: what the dock does not take of its room at rest while
// it moves (see `dock::split`).
wrap_panel_delegate! {
    struct DockSpacerDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            with_shell(|s| along_dock(s, dock_lengths(s).0))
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

// The dock: as long along the stage's axis as it is on screen (see `dock::split`).
wrap_panel_delegate! {
    struct DockPanelDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            with_shell(|s| along_dock(s, dock_lengths(s).1))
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

// ---------------------------------------------------------------------------
// Clients and handlers (browser process)
// ---------------------------------------------------------------------------

wrap_drag_handler! {
    struct TopBarDragHandler {}

    impl DragHandler {
        // The top bar marks its empty space `app-region: drag`; the window turns those
        // regions into its title bar. They are in the top bar's coordinates, which are the
        // window's: it sits at the window's top left across the whole width.
        fn on_draggable_regions_changed(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            regions: Option<&[DraggableRegion]>,
        ) {
            let window = with_shell(|s| {
                let bar = s.top_bar_browser.as_ref()?;
                let browser = browser.as_deref()?;
                (bar.identifier() == browser.identifier()).then(|| s.window.clone())?
            });
            if let Some(window) = window {
                window.set_draggable_regions(regions);
            }
        }
    }
}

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

// The top bar: a popup of the UI page that the UI page draws into. It runs no script
// of its own and has no bridge; it may show only its blank page and opens nothing.
wrap_client! {
    pub struct TopBarClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(TopBarLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        // Shortcuts work while the address bar there has the focus.
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        // The UI page opens the top bar's menus (`open_ui_menu`); Chromium's never shows.
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }

        // The top bar is the window's title bar (see `TopBarDragHandler`).
        fn drag_handler(&self) -> Option<DragHandler> {
            Some(TopBarDragHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct TopBarLifeSpanHandler;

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
            let browser = browser.cloned();
            with_shell(|s| s.top_bar_browser = browser);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let mut task = DetachTopBarTask::new();
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the top bar");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            with_shell(|s| s.top_bar_browser = None);
            browser_closed();
        }
    }
}

wrap_request_handler! {
    struct TopBarRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // Dropping a link on the bar would otherwise navigate it.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            if url != "about:blank" {
                eprintln!("warning: blocked navigation of the top bar");
                return 1;
            }
            0
        }
    }
}

// The surface menus and dropdowns are drawn on: a popup of the UI page that the UI
// page draws into, in an overlay over the window. Like the top bar it runs no script
// of its own, has no bridge, shows only its blank page and opens nothing.
wrap_client! {
    pub struct SurfaceClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SurfaceLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct SurfaceLifeSpanHandler;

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
            let browser = browser.cloned();
            with_shell(|s| s.surface_browser = browser);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // Its overlay goes, never the window (see the divider's `do_close`). The view
            // is held while the overlay lets go of it, so that releasing it here destroys
            // it, and with it the browser.
            // Its overlay goes, never the window, in a task of its own as for the top bar
            // (`DetachTopBarTask`): removing the view from inside `do_close` leaves the
            // browser open.
            let mut task = DetachSurfaceTask::new();
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the menu surface");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            with_shell(|s| s.surface_browser = None);
            browser_closed();
        }
    }
}

// DevTools of a tab, in the dock. Only DevTools' own pages load in them; addresses they
// open become tabs next to the inspected one; of the shortcuts, only the one that
// toggles them works there, so that DevTools keep their own keys (Ctrl+F, Ctrl+P,
// Ctrl+Shift+C).
wrap_client! {
    pub struct DevToolsClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DevToolsLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(DevToolsRequestHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(DevToolsKeyboardHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(DevToolsLoadHandler::new())
        }
    }
}

// The frontend has loaded: the browser's appearance is applied to it (`style_devtools`).
wrap_load_handler! {
    struct DevToolsLoadHandler;

    impl LoadHandler {
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            let (Some(browser), true) = (browser, frame.is_some_and(|f| f.is_main() == 1)) else {
                return;
            };
            let mut task = StyleDevToolsTask::new(browser.clone());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule DevTools' appearance; they keep Chromium's");
            }
        }
    }
}

wrap_task! {
    struct StyleDevToolsTask {
        browser: Browser,
    }

    impl Task {
        fn execute(&self) {
            style_devtools(&self.browser);
        }
    }
}

// Answers to the steps of `style_devtools`, handled in a task of their own: CEF can
// answer inside `execute_dev_tools_method`, before its id is known.
wrap_dev_tools_message_observer! {
    struct DevToolsStyleObserver {
        browser_id: i32,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let result = String::from_utf8_lossy(result.unwrap_or_default()).into_owned();
            let mut task = StyleAnswerTask::new(self.browser_id, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule DevTools' appearance; they keep Chromium's");
            }
        }
    }
}

wrap_task! {
    struct StyleAnswerTask {
        browser_id: i32,
        message_id: i32,
        success: bool,
        result: String,
    }

    impl Task {
        fn execute(&self) {
            style_answer(self.browser_id, self.message_id, self.success, &self.result);
        }
    }
}

wrap_life_span_handler! {
    struct DevToolsLifeSpanHandler;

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
            // A web address opened from DevTools (a resource, a link in the console)
            // opens as a tab in the inspected tab's session; nothing else opens.
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            let id = browser.map(|b| b.identifier());
            let inspected = with_shell(|s| {
                s.entries
                    .values()
                    .find(|e| e.devtools_browser.as_ref().is_some_and(|d| Some(d.identifier()) == id))
                    .and_then(|e| e.browser.clone())
            });
            match inspected {
                Some(inspected) if is_web(&url) => open_from(Some(&inspected), url),
                _ => eprintln!("warning: blocked a window opened by DevTools"),
            }
            1
        }

        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            // Their view leaves the dock, never closing the window (see the divider's
            // `do_close`), in a task of its own.
            if let Some(browser) = browser {
                let mut task = DetachDevToolsTask::new(browser.identifier());
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot schedule closing DevTools");
                }
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            browser_closed();
        }
    }
}

wrap_request_handler! {
    struct DevToolsRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // The DevTools frontend is built into CEF; it never navigates away.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            if frame.is_some_and(|f| f.is_main() == 1) && !url.starts_with("devtools://") {
                eprintln!("warning: blocked navigation of DevTools");
                return 1;
            }
            0
        }
    }
}

wrap_keyboard_handler! {
    struct DevToolsKeyboardHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(event) = event.filter(|e| e.type_ == KeyEventType::RAWKEYDOWN) else {
                return 0;
            };
            let chord = Chord::new(event.windows_key_code, event.modifiers);
            let toggle = with_shell(|s| {
                matches!(s.keymap.lookup(chord), Some(Target::Action(actions::Action::ToggleDevTools)))
            });
            if toggle {
                post_action(actions::Action::ToggleDevTools);
            }
            i32::from(toggle)
        }
    }
}

wrap_task! {
    struct DetachDevToolsTask {
        browser_id: i32,
    }

    impl Task {
        fn execute(&self) {
            detach_devtools(self.browser_id);
        }
    }
}

// The dock's header or splitter, popups of the UI page (see `adopt_dock_part`). Like
// the top bar they run no script of their own, have no bridge, show only their blank
// page and open nothing.
wrap_client! {
    pub struct DockPartClient {
        header: bool,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DockPartLifeSpanHandler::new(self.header))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        // Shortcuts work while the header has the focus.
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct DockPartLifeSpanHandler {
        header: bool,
    }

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
            let browser = browser.cloned();
            with_shell(|s| {
                if self.header {
                    s.dock.header_browser = browser;
                } else {
                    s.dock.splitter_browser = browser;
                }
            });
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // It leaves the dock, never closing the window, in a task of its own as for
            // the top bar (`DetachTopBarTask`).
            let mut task = DetachDockPartTask::new(self.header);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing a part of the dock");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            with_shell(|s| {
                if self.header {
                    s.dock.header_browser = None;
                } else {
                    s.dock.splitter_browser = None;
                }
            });
            browser_closed();
        }
    }
}

wrap_task! {
    struct DetachDockPartTask {
        header: bool,
    }

    impl Task {
        fn execute(&self) {
            let view = with_shell(|s| {
                if self.header {
                    s.dock.header.take()
                } else {
                    s.dock.splitter.take()
                }
            });
            let Some(view) = view else { return };
            let mut view = View::from(&view);
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: a part of the dock has no panel to leave"),
            }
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
            let full = std::path::PathBuf::from(&path);
            let name = full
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
                path: full,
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
                bookmarks: s.bookmarks.clone(),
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
                accent: s.accent,
                density: s.density,
                corners: s.corners,
                glass: s.glass,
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

/// The tab that owns `browser`.
/// Whether tab `id` belongs to a private session, whose pages events never describe.
fn is_private_tab(id: TabId) -> bool {
    with_shell(|s| {
        s.entries
            .get(&id)
            .is_some_and(|e| e.session.private_id().is_some())
    })
}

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

/// The menu on screen, or the last one shown: choices are matched against it by
/// `token`, so a choice can arrive after the menu reported that it closed.
struct OpenMenu {
    token: u32,
    target: MenuSubject,
    built: Built,
    /// Still on screen.
    open: bool,
    /// Shown by CEF as a native menu, because the surface is not available, rather
    /// than drawn by the UI page on the surface.
    native: bool,
    /// Where it opened, in window coordinates (DIP).
    x: i32,
    y: i32,
    opener: Opener,
    /// The first context, so tests can tell which menu is open.
    context: &'static str,
    /// It belongs to a text field, which keeps the keyboard focus.
    keep_focus: bool,
}

/// What a menu was opened for.
#[derive(Clone)]
enum MenuSubject {
    /// Something in the interface: the UI page's document, or the top bar's.
    Ui {
        target: MenuTarget,
        top_bar: bool,
    },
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
    /// Shown as a native menu (the surface is not available): the UI page draws
    /// nothing, but can mark the target.
    native: bool,
    /// The menu belongs to a text field, which keeps the keyboard focus.
    keep_focus: bool,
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

/// The containers a menu offers new tabs and links in.
fn container_choices(s: &Shell) -> Vec<ContainerChoice> {
    s.containers
        .list()
        .iter()
        .map(|c| ContainerChoice {
            id: c.id,
            name: c.name.clone(),
            color: c.color,
            locked: s
                .containers
                .unlock(c.id, &passwords::unlocked_keyrings(s))
                .is_err(),
        })
        .collect()
}

/// Facts and lists for a menu in the interface, from the UI page's target and the
/// browser's state.
fn ui_menu_parts(
    s: &Shell,
    target: &MenuTarget,
) -> Result<(Vec<Context>, Facts, MenuData), String> {
    let mut facts = Facts::default();
    let mut data = MenuData {
        containers: container_choices(s),
        keymap: s.keymap.clone(),
        ..MenuData::default()
    };
    let contexts = target.describe(&mut facts, &mut data);
    facts.set("containers", !data.containers.is_empty());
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
                .set("tab.private", entry.session.private_id().is_some())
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
            facts
                .set("group.collapsed", group.collapsed)
                .set("group.private", group.private.is_some());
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

/// Opens the menu for something in the interface, at `x`, `y` in the UI page's
/// document, or the top bar's.
fn open_ui_menu(target: MenuTarget, x: i32, y: i32, top_bar: bool) -> Result<(), String> {
    target.validate()?;
    let keep_focus = matches!(target, MenuTarget::Field { .. });
    let (built, contexts, view) = with_shell(|s| {
        let (contexts, facts, data) = ui_menu_parts(s, &target)?;
        let built = menus::build(&contexts, &facts, &data);
        let view = if top_bar {
            View::from(&s.top_bar.clone().ok_or("there is no top bar")?)
        } else {
            View::from(&s.ui_view.clone().ok_or("the window is not ready")?)
        };
        Ok::<_, String>((built, contexts, view))
    })
    .map_err(|e| format!("cannot open a menu: {e}"))?;
    let opener = if top_bar { Opener::TopBar } else { Opener::Ui };
    show_menu(
        MenuSubject::Ui { target, top_bar },
        built,
        contexts[0],
        Anchor {
            view,
            x,
            y,
            opener,
            keep_focus,
        },
    );
    Ok(())
}

/// Where a menu opens: at `x`, `y` (DIP) in `view`, which `opener` names.
struct Anchor {
    view: View,
    x: i32,
    y: i32,
    opener: Opener,
    keep_focus: bool,
}

/// Records a menu as the open one and shows it: drawn by the UI page on the surface,
/// or as a native menu when there is no surface (with a warning).
fn show_menu(target: MenuSubject, built: Built, context: Context, anchor: Anchor) {
    if built.items.is_empty() {
        return;
    }
    // Any suggestions or site card on the surface make way for the menu.
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface();
    }
    dismiss_card();
    let (token, opener_area) = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        (s.next_menu, area_in_window(s, &anchor.view))
    });
    let at = Point {
        x: opener_area.x + anchor.x,
        y: opener_area.y + anchor.y,
    };
    let has_submenus = built
        .items
        .iter()
        .any(|i| matches!(i, MenuItem::Submenu { .. }));
    let reach_x = if has_submenus {
        MENU_REACH_WITH_SUBMENUS
    } else {
        MENU_REACH
    };
    let reach = surface::Area {
        x: at.x - reach_x,
        y: 0,
        width: 2 * reach_x,
        height: i32::MAX / 2,
    };
    let on_surface = begin_surface(token, false, anchor.keep_focus, reach);
    if !on_surface {
        eprintln!("warning: the menu surface is not available; showing a native menu");
    }
    let window = with_shell(|s| {
        s.menu = Some(OpenMenu {
            token,
            target,
            built,
            open: true,
            native: !on_surface,
            x: at.x,
            y: at.y,
            opener: anchor.opener,
            context: context.name(),
            keep_focus: anchor.keep_focus,
        });
        s.window.clone()
    });
    push_state();
    if on_surface {
        return;
    }
    let origin = anchor.view.bounds_in_screen();
    let screen = Point {
        x: origin.x + anchor.x,
        y: origin.y + anchor.y,
    };
    let Some(window) = window else {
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
            post(Command::CloseMenu { menu: self.token, refocus: false });
        }
    }
}

/// Marks menu `token` closed. A native menu still on screen (when the UI page or a test
/// closes it) is taken down; after it closed by itself, that does nothing. A menu on
/// the surface plays its closing animation; the UI page then releases the surface (or
/// the browser does after `SURFACE_RELEASE_MS`). With `refocus`, the keyboard focus
/// goes back to where the menu was opened.
fn close_menu(token: u32, refocus: bool) {
    let changed = with_shell(|s| match s.menu.as_mut() {
        Some(m) if m.token == token && m.open => {
            m.open = false;
            let window = m.native.then(|| s.window.clone()).flatten();
            Some((window, m.native, m.opener, m.keep_focus))
        }
        _ => None,
    });
    let Some((window, native, opener, keep_focus)) = changed else {
        return;
    };
    if let Some(window) = window {
        window.cancel_menu();
    }
    if !native {
        if refocus && !keep_focus {
            focus_opener(opener);
        }
        schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
    }
    push_state();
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
        let surface = (!menu.native && menu.open).then_some(menu.opener);
        menu.open = false;
        Some((action, param, menu.target.clone(), cancel, surface))
    });
    let Some((action, param, target, cancel, surface)) = chosen else {
        return Err(format!("menu {token} has no item {item} to choose"));
    };
    if let Some(window) = cancel {
        window.cancel_menu();
    }
    // The focus goes back first: edits (cut, paste) act on the opener's focused frame.
    if let Some(opener) = surface {
        focus_opener(opener);
        schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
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
        MenuSubject::Ui { top_bar, .. } => with_shell(|s| {
            if *top_bar {
                s.top_bar_browser.clone()
            } else {
                s.ui_browser.clone()
            }
        })
        .and_then(|b| b.focused_frame()),
        MenuSubject::Divider => None,
    }
}

/// Carries out a menu action on what the menu was opened for.
fn perform(action: MenuAction, param: &Param, target: &MenuSubject) -> Result<(), String> {
    let ui = match target {
        MenuSubject::Ui { target, .. } => Some(target),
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
    // Pages opened from a tab or its page stay in its session and group, as popups do
    // (see `open_from`); a source that is gone opens nothing rather than guessing.
    let source = tab.or_else(|| page.and_then(|p| tab_of(&p.browser)));
    let open_from_source = |url: &str| {
        let (session, group) = source
            .and_then(|t| with_shell(|s| s.entries.get(&t).map(|e| (e.session, e.group))))
            .ok_or_else(|| need("the tab it was opened from"))?;
        let group = group.filter(|&g| with_shell(|s| s.spaces.group(g).is_some()));
        new_tab(url, Open::FromOpener(session), group)
    };
    let open_web = |url: &str| {
        if is_web(url) {
            open_from_source(url)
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
        MenuAction::TabNewPrivate => run(Command::NewPrivateTab),
        MenuAction::TabNewPrivateGroup => run(Command::NewPrivateGroup),
        MenuAction::TabNewInContainer => {
            let Param::Container(container) = param else {
                return Err(need("a container"));
            };
            run(Command::NewContainerTab {
                container: *container,
            });
        }
        MenuAction::WorkspaceNewForContainer => {
            let Param::Container(container) = param else {
                return Err(need("a container"));
            };
            run(Command::NewContainerWorkspace {
                container: *container,
            });
        }
        MenuAction::GroupNewTab => run(Command::NewTabInGroup {
            group: group.ok_or_else(|| need("a group"))?,
        }),
        MenuAction::LinkOpenInPrivateTab | MenuAction::LinkOpenInContainerTab => {
            let link = &page.ok_or_else(|| need("a link"))?.link;
            if !is_web(link) {
                return Err(format!("{link:?} is not a web address"));
            }
            let open = match (action, param) {
                (MenuAction::LinkOpenInPrivateTab, _) => Open::Private,
                (_, Param::Container(container)) => Open::InContainer(*container),
                _ => return Err(need("a container")),
            };
            return new_tab(link, open, None);
        }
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
        | MenuAction::ContainerPicker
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
        MenuAction::ContainerNew => run(Command::NewContainer),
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
            // Checked again here (`devtools_allowed`): developer tools on the real
            // profile would expose its cookies and storage to anything that can drive
            // them.
            let page = page.ok_or_else(|| need("a page"))?;
            let tab = tab_of(&page.browser).ok_or_else(|| need("a tab"))?;
            return open_devtools(tab, Some(page.point.clone()));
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
            let search_url = with_shell(|s| default_engine(s).search_url.to_string());
            let template = Template::parse(&search_url)
                .map_err(|e| format!("cannot search: the search URL {e}"))?;
            return open_from_source(&omnibox::search(text, template));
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
    let (engine, containers, keymap, throwaway, view, tab) = with_shell(|s| {
        let tab = s
            .entries
            .iter()
            .find(|(_, e)| e.browser.as_ref().is_some_and(|b| b.identifier() == id));
        (
            default_engine(s).name.to_string(),
            container_choices(s),
            s.keymap.clone(),
            s.throwaway,
            tab.and_then(|(id, e)| Some((*id, e.view.clone()?))),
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
        .set("search.engine", engine)
        .set("containers", !containers.is_empty());
    let data = MenuData {
        suggestions: suggestions
            .into_iter()
            .take(MAX_SPELLING_SUGGESTIONS)
            .collect(),
        containers,
        keymap,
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
    let Some((tab_id, view)) = view else {
        return eprintln!("error: context menu for a tab that has no view");
    };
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
        Anchor {
            view: View::from(&view),
            x,
            y,
            opener: Opener::Tab(tab_id),
            keep_focus: false,
        },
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
    struct DetachTopBarTask {}

    impl Task {
        fn execute(&self) {
            let Some(view) = with_shell(|s| s.top_bar.take()) else { return };
            let mut view = View::from(&view);
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: the top bar has no parent panel to leave"),
            }
            if !with_shell(|s| s.closing) {
                apply_layout();
            }
        }
    }
}

wrap_task! {
    struct DetachSurfaceTask {}

    impl Task {
        fn execute(&self) {
            let Some(overlay) = with_shell(|s| s.surface.take()) else { return };
            // Held while the overlay lets go of it, so that releasing it here destroys
            // the view, and with it the browser.
            let view = overlay.contents_view();
            overlay.destroy();
            drop(view);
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
        // Request contexts are CEF objects: released after CEF shut down (with the
        // thread-local shell), they would crash.
        let contexts = with_shell(|s| std::mem::take(&mut s.contexts));
        drop(contexts);
        quit_message_loop();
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
            let target = with_shell(|s| {
                s.keymap.lookup(chord).map(|t| match t {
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
            crate::system::heap::spawn_trimmer();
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
                    crate::passwords::logins::inject::install(frame, context);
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
                crate::passwords::logins::inject::forget(frame);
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
                    || crate::passwords::logins::inject::on_renderer_message(frame.as_deref(), message))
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
