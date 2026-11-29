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
use crate::corners;
use crate::downloads;
use crate::error_page;
use crate::governor::{self, Action, Policy, TabFacts};
use crate::memstat::{self, Monitor};
use crate::omnibox;
use crate::scope;
use crate::shield;
use crate::tabs::{self, TabId, TabList};
use cef::wrapper::message_router::{
    BrowserSideCallback, BrowserSideHandler, BrowserSideRouter, MessageRouterBrowserSide,
    MessageRouterBrowserSideHandlerCallbacks, MessageRouterConfig, MessageRouterRendererSide,
    MessageRouterRendererSideHandlerCallbacks, RendererSideRouter,
};
use cef::*;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Width of the sidebar UI view (navigation, address bar and tabs), in DIP.
const SIDEBAR_WIDTH: i32 = 248;
/// Gap between the page and the window edges, so the page sits on the window background.
const PAGE_MARGIN: i32 = 8;
/// Window background behind the page, as ARGB. Matches `--ground` in `ui/index.html`.
const WINDOW_BACKGROUND: u32 = 0xFF1C_1C1E;
/// Corner radius of the page area, in DIP.
const PAGE_RADIUS: i32 = 10;
/// Largest favicon edge requested from a page, in pixels (16 DIP at 2x scale).
const FAVICON_SIZE: u32 = 32;
const WINDOW_SIZE: Size = Size {
    width: 1280,
    height: 800,
};
const NEW_TAB_URL: &str = "about:blank";
const UI_HTML: &str = include_str!("../ui/dist/index.html");

/// Key in the browser's `extra_info` that marks the UI browser for the renderer process.
const UI_BROWSER_KEY: &str = "browser_ui";

/// How often the governor re-evaluates background tabs.
const GOVERNOR_INTERVAL_MS: i64 = 2000;
/// How often the memory thread measures the browser's processes.
const MEMORY_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
/// Time for a compression request to show up in the measurement before judging it.
const COMPRESS_COOLDOWN: Duration = Duration::from_secs(6);
/// After a compression frees too little, discarding is used for this long instead.
const COMPRESS_BACKOFF: Duration = Duration::from_secs(60);

/// Live browsers (UI + tabs). The message loop quits when the count reaches zero.
static OPEN_BROWSERS: AtomicUsize = AtomicUsize::new(0);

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
    /// Corner mask strips: corner, position inside the corner square, overlay.
    corner_masks: Vec<(Corner, Rect, OverlayController)>,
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
}

#[derive(Serialize, Clone, Copy)]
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
pub fn open(start_url: &str, policy: Policy, data_dir: &std::path::Path) {
    debug_assert_ne!(currently_on(ThreadId::UI), 0);
    browser_router();
    shield::start(data_dir.join("filter-lists"));
    let ui_url = data_url(UI_HTML);
    if let Some(scope) = scope::current()
        && let Err(e) = scope::spawn_placement(scope)
    {
        eprintln!("warning: {e}; renderers stay in the browser's cgroup");
    }
    let memory = match memstat::spawn(MEMORY_SAMPLE_INTERVAL) {
        Ok(monitor) => Some(monitor),
        Err(e) => {
            eprintln!("warning: {e}; the memory budget is disabled");
            None
        }
    };
    let download_dir = download_directory();
    if download_dir.is_none() {
        eprintln!("warning: no download directory (HOME is not set); downloads are disabled");
    }
    with_shell(|s| {
        s.ui_url = ui_url;
        s.policy = policy;
        s.memory = memory;
        s.download_dir = download_dir;
    });
    schedule_governor();
    let mut delegate = MainWindowDelegate::new(start_url.to_string());
    if window_create_top_level(Some(&mut delegate)).is_none() {
        eprintln!("error: CEF failed to create the main window");
        quit_message_loop();
    }
}

/// The XDG download directory, reading the xdg-user-dirs configuration if present.
fn download_directory() -> Option<std::path::PathBuf> {
    let env = |k: &str| std::env::var(k).ok();
    let config_home = env("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let user_dirs =
        config_home.and_then(|c| std::fs::read_to_string(c.join("user-dirs.dirs")).ok());
    downloads::directory(env, user_dirs.as_deref())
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
    let vertical = BoxLayoutSettings {
        horizontal: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: Insets {
            top: PAGE_MARGIN,
            left: 0,
            bottom: PAGE_MARGIN,
            right: PAGE_MARGIN,
        },
        ..Default::default()
    };
    View::from(&*window).set_background_color(WINDOW_BACKGROUND);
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
            background_color: WINDOW_BACKGROUND,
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
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the content layout")?;
    let mut content_as_view = View::from(&content);
    content_as_view.set_background_color(WINDOW_BACKGROUND);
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

/// One corner of the page area.
#[derive(Clone, Copy)]
enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Covers the page corners with overlay strips in the window colour (see `corners`).
/// Each strip is its own overlay: CEF overlays cannot be partly transparent, and a
/// panel's children do not keep manually set bounds.
fn add_corner_masks(window: &mut Window) -> Result<(), String> {
    let rows = corners::mask_rows(PAGE_RADIUS);
    let mut masks = Vec::new();
    for corner in [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ] {
        for (i, mask_row) in rows.iter().enumerate() {
            // `rows` has PAGE_RADIUS entries, so the index fits in i32.
            let row = i as i32;
            let y = match corner {
                Corner::TopLeft | Corner::TopRight => row,
                Corner::BottomLeft | Corner::BottomRight => PAGE_RADIUS - 1 - row,
            };
            let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
            // The opaque strip from the outer edge, then the anti-aliasing pixel.
            let pieces = [
                (mask_row.solid, WINDOW_BACKGROUND),
                (
                    i32::from(mask_row.edge_alpha > 0),
                    corners::with_alpha(WINDOW_BACKGROUND, mask_row.edge_alpha),
                ),
            ];
            let mut start = 0;
            for (width, color) in pieces {
                if width == 0 {
                    continue;
                }
                let x = if left {
                    start
                } else {
                    PAGE_RADIUS - start - width
                };
                start += width;
                let mut delegate = ColorPanelDelegate::new(color);
                let strip =
                    panel_create(Some(&mut delegate)).ok_or("cannot create a corner mask")?;
                let mut strip_view = View::from(&strip);
                strip_view.set_background_color(color);
                let overlay = window
                    .add_overlay_view(Some(&mut strip_view), DockingMode::CUSTOM, 0)
                    .ok_or("cannot add a corner overlay")?;
                let offset = Rect {
                    x,
                    y,
                    width,
                    height: 1,
                };
                masks.push((corner, offset, overlay));
            }
        }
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
    let (masks, content, window) =
        with_shell(|s| (s.corner_masks.clone(), s.content.clone(), s.window.clone()));
    let (Some(content), Some(window)) = (content, window) else {
        return;
    };
    let view = View::from(&content);
    let size = view.size();
    let screen = view.bounds_in_screen();
    let window_screen = View::from(&window).bounds_in_screen();
    let origin = Point {
        x: screen.x - window_screen.x,
        y: screen.y - window_screen.y,
    };
    let left = origin.x;
    let top = origin.y + PAGE_MARGIN;
    let right = origin.x + size.width - PAGE_MARGIN - PAGE_RADIUS;
    let bottom = origin.y + size.height - PAGE_MARGIN - PAGE_RADIUS;
    for (corner, offset, overlay) in masks {
        let (x, y) = match corner {
            Corner::TopLeft => (left, top),
            Corner::TopRight => (right, top),
            Corner::BottomLeft => (left, bottom),
            Corner::BottomRight => (right, bottom),
        };
        overlay.set_bounds(Some(&Rect {
            x: x + offset.x,
            y: y + offset.y,
            ..offset
        }));
        overlay.set_visible(1);
    }
}

/// Opens a tab next to the active one and activates it.
fn new_tab(url: &str) -> Result<(), String> {
    let id = with_shell(|s| {
        s.next_id += 1;
        let id = s.next_id;
        s.entries.insert(id, TabEntry::new(url));
        s.tabs.add(id);
        id
    });
    if let Err(e) = create_view(id, url) {
        remove_tab(id);
        return Err(e);
    }
    activate(id);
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
    let view = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(url)),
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

/// Shows the given tab, hides the others and focuses its content. A discarded tab is
/// recreated; a frozen tab is resumed.
fn activate(id: TabId) {
    let now = Instant::now();
    let found = with_shell(|s| {
        let previous = s.tabs.active();
        if !s.tabs.activate(id) {
            return None;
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
            .filter_map(|(&tab, e)| e.view.clone().map(|v| (v, tab == id)))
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
    if let Some(content) = content {
        content.layout();
    }
    if let Some((view, _)) = views.iter().find(|(_, visible)| *visible) {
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
    let removed = with_shell(|s| {
        let entry = s.entries.remove(&id)?;
        s.tabs.remove(id);
        Some((
            entry.view,
            s.content.clone(),
            s.tabs.active(),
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
        activate(next);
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

/// Renderer client ids of every frame of a browser (see `scope::frame_client_id`).
fn frame_renderers(browser: &Browser) -> Vec<u32> {
    let mut ids = CefStringList::new();
    browser.frame_identifiers(Some(&mut ids));
    ids.into_iter()
        .filter_map(|id| scope::frame_client_id(&id))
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
                active: active == Some(id),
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
                }
                Action::Compress(_) => {}
            }
            work.push((action, browser));
        }
        Some(work)
    });

    if let Some(work) = decided {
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
        Command::Activate { id } => {
            activate(id);
            Ok(())
        }
        Command::SetPinned { id, pinned } => {
            // Pinned tabs stay at the start of the list: a newly pinned tab joins the
            // end of that block, an unpinned one leads the rest.
            let found = with_shell(|s| {
                s.entries.get_mut(&id)?.pinned = pinned;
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
        Command::MoveTab { id, before } => {
            let moved = with_shell(|s| {
                let previous = s.tabs.clone();
                if !s.tabs.move_before(id, before) {
                    return Err(format!(
                        "cannot move tab {id} before {before:?}: no such tab"
                    ));
                }
                let pinned: Vec<bool> = s
                    .tabs
                    .ids()
                    .iter()
                    .map(|t| s.entries.get(t).is_some_and(|e| e.pinned))
                    .collect();
                if !tabs::pinned_first(&pinned) {
                    s.tabs = previous;
                    return Err(format!("cannot move tab {id}: pinned tabs stay first"));
                }
                Ok(())
            });
            push_state();
            moved
        }
        Command::NextTab | Command::PreviousTab => {
            let step = if command == Command::NextTab { 1 } else { -1 };
            if let Some(id) = with_shell(|s| s.tabs.cycle(step)) {
                activate(id);
            }
            Ok(())
        }
        Command::Navigate { input } => {
            if let Some(url) = omnibox::resolve(&input) {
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
        Command::Home => {
            with_active_browser(|b| {
                if let Some(frame) = b.main_frame() {
                    frame.load_url(Some(&CefString::from(omnibox::HOME_URL)));
                }
            });
            focus_active_tab();
            Ok(())
        }
        Command::FocusAddressBar => {
            focus_address_bar();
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
                    })
                })
                .collect(),
            active,
            url: current.map_or("", |e| e.url.as_str()),
            loading: current.is_some_and(|e| e.loading),
            can_go_back: current.is_some_and(|e| e.can_go_back),
            can_go_forward: current.is_some_and(|e| e.can_go_forward),
            downloads: &s.downloads,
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
        // Only the main frame of the UI browser may drive the browser.
        let trusted = browser.as_ref().is_some_and(is_ui_browser)
            && frame.as_ref().is_some_and(|f| f.is_main() == 1);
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
                view.set_background_color(WINDOW_BACKGROUND);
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
    }
}

wrap_panel_delegate! {
    struct ContentPanelDelegate {}

    impl ViewDelegate {
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            place_corner_masks();
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(WINDOW_BACKGROUND);
            }
        }
    }

    impl PanelDelegate {}
}

// A panel that keeps a fixed background colour across theme changes.
wrap_panel_delegate! {
    struct ColorPanelDelegate {
        color: u32,
    }

    impl ViewDelegate {
        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(self.color);
            }
        }
    }

    impl PanelDelegate {}
}

wrap_browser_view_delegate! {
    struct UiViewDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: SIDEBAR_WIDTH, height: WINDOW_SIZE.height }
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

    impl ViewDelegate {}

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
            with_shell(|s| s.ui_browser = browser.cloned());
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

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(TabLoadHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(DenyPermissionHandler::new())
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
            _callback: Option<&mut DownloadItemCallback>,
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
            let entry = DownloadEntry {
                id: item.id(),
                name,
                received: item.received_bytes(),
                total: item.total_bytes(),
                state: if item.is_complete() == 1 {
                    DownloadState::Done
                } else if item.is_canceled() == 1 {
                    DownloadState::Canceled
                } else {
                    DownloadState::Running
                },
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
    struct DenyPermissionHandler;

    impl PermissionHandler {
        // Fail closed: there is no permission prompt yet, so nothing is granted.
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            log_denied(requesting_origin);
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            log_denied(requesting_origin);
            if let Some(callback) = callback {
                callback.cont(PermissionRequestResult::DENY);
            }
            1
        }
    }
}

fn log_denied(origin: Option<&CefString>) {
    let origin = origin.map(|o| o.to_string()).unwrap_or_default();
    eprintln!(
        "warning: denied a permission request from {origin} (permission prompts are not implemented)"
    );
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
            if update_tab(browser, |e| e.title = title.clone()) == Some(true) {
                set_window_title(&title);
            }
        }

        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                let url = url.map(|u| u.to_string()).unwrap_or_default();
                // Error pages are data: URLs; keep showing the address that failed.
                if !url.starts_with("data:") {
                    update_tab(browser, |e| e.url = url);
                }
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
            let page = data_url(&error_page::render(&url, &text, code as i32));
            frame.load_url(Some(&CefString::from(page.as_str())));
        }
    }
}

wrap_keyboard_handler! {
    struct ShortcutHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut sys::XEvent>,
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
            let is_ui = extra_info.is_some_and(|d| d.bool(Some(&CefString::from(UI_BROWSER_KEY))) == 1);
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
