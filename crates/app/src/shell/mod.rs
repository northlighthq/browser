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

mod context_menu;
mod dispatch;
mod dock_view;
mod handlers;
mod inspector;
mod lifecycle;
mod overlay;
mod page_handlers;
mod passwords;
mod permission_prompts;
mod renderer;
mod settings_view;
mod site_cards;
mod tab_views;
mod ui_bridge;
mod ui_state;
mod views;
mod window;

use context_menu::*;
use dispatch::*;
use dock_view::*;
use handlers::*;
use inspector::*;
use lifecycle::*;
use overlay::*;
use page_handlers::*;
use permission_prompts::*;
pub(crate) use renderer::AppRenderProcessHandler;
use settings_view::*;
use site_cards::*;
use tab_views::*;
use ui_bridge::*;
use ui_state::*;
use views::*;
use window::*;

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
const UI_HTML: &str = include_str!("../../ui/dist/index.html");

/// Key in the browser's `extra_info` that marks the UI browser for the renderer process.
const UI_BROWSER_KEY: &str = "browser_ui";
/// Extra-info key marking the split view's divider, which may only move the split.
const DIVIDER_KEY: &str = "browser_divider";
/// The divider between split pages: a tiny page built with the UI (`ui/divider.html`).
const DIVIDER_HTML: &str = include_str!("../../ui/dist/divider.html");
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
