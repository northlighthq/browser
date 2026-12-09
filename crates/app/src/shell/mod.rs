//! The browser window: our own HTML UI beside (and optionally above) the pages, one page
//! view per tab.
//!
//! The window is built with CEF Views. The UI is a CEF browser view that loads an
//! embedded HTML page and talks to the browser through CEF's message router. Every
//! view uses CEF's Alloy style: CEF allows only one Chrome-style browser view per
//! window, and Alloy carries none of Chrome's UI, so dialogs, permission prompts, menus
//! and error pages are ours.
//!
//! All state lives on the CEF UI thread (see `state`). CEF calls that can re-enter our
//! handlers are never made while the state is borrowed: handlers either update plain
//! data or post a [`Command`] to run as a separate UI-thread task (see `dispatch`).
//!
//! The submodules share one namespace: each starts with `use super::*`, and this module
//! imports their shared items, so a function moves between them without changing its
//! callers. Each submodule's own docs say what it is for and what it must not do.

use crate::developer::devtools;
use crate::developer::dock::{self, DockSide};
use crate::input::actions;
use crate::input::keymap::{self, BindError, Chord, Gesture, Gestures, Keymap, Target};
use crate::input::menu_actions::MenuAction;
use crate::input::menus::{
    self, Built, ContainerChoice, Context, Facts, MenuData, MenuItem, MenuTarget, Param,
    WorkspaceChoice,
};
use crate::input::regions::{self, Region};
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
use crate::security::permissions::{self, Permission, Verdict};
use crate::security::prompts;
use crate::security::shield::{self, inject, lists::FilterList};
use crate::security::sitecard::{
    self, CardKind, CardSession, CertFacts, LockCard, Pending, PermissionAnswer, ShieldCard,
    SiteAddress, SslFacts, StorageUse,
};
use crate::security::web_store;
use crate::settings::{self, AddressBar, NewTabPosition, Settings, SidebarSide};
use crate::system::contents;
#[cfg(target_os = "linux")]
use crate::system::portal;
#[cfg(target_os = "linux")]
use crate::system::scope;
use crate::ui::commands::{self, Command};
use crate::ui::corners::{self, Corner};
use crate::ui::icon;
use crate::ui::notices::{self, Level, Topic};
use crate::ui::surface;
use crate::ui::theme::{self as looks, Accent, Choice, Corners, Density, Overrides};
use crate::workspace::session::{
    self, Container, ContainerId, Containers, Open, PrivateId, Session,
};
use crate::workspace::spaces::{
    self, Group, GroupId, LinkLanding, LinkTabs, Spaces, Workspace, WorkspaceId,
};
use crate::workspace::tabs::{self, SelectMode, Selection, TabId, TabList};
use crate::workspace::zoom;
use cef::wrapper::message_router::{
    BrowserSideCallback, BrowserSideHandler, BrowserSideRouter, MessageRouterBrowserSide,
    MessageRouterBrowserSideHandlerCallbacks, MessageRouterConfig, MessageRouterRendererSide,
    MessageRouterRendererSideHandlerCallbacks, RendererSideRouter,
};
use cef::*;
use ipc::text::Text;
use plugins::bus::{self, Bus, Subscription};
use plugins::capabilities::Capability;
use plugins::events::{Event, EventKind, Location, Setting};
use plugins::scope::{Reach, Scope};
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// State and plumbing shared by everything below.
mod dispatch;
mod event_bus;
mod state;
use dispatch::*;
use event_bus::*;
use state::*;

// The window and the views in it.
mod corner_masks;
mod layout;
mod split_view;
mod startup_cover;
mod top_bar;
mod window;
mod windows;
use corner_masks::*;
use layout::*;
use split_view::*;
use startup_cover::*;
use top_bar::*;
use window::*;
use windows::*;

// The UI page: its bridge, its browser, the state pushed to it, and the renderer's side.
mod renderer;
mod ui_page;
mod ui_state;
pub(crate) use renderer::AppRenderProcessHandler;
use ui_page::*;
use ui_state::*;

// Tabs: their views, their CEF handlers, workspaces, and what keeps them small.
mod devtools_ids;
mod download_drag;
mod fullscreen;
mod handlers;
mod image_copy;
mod landing_page;
mod lock_probe;
mod page_save;
mod pdf_viewer;
mod popup_blocker;
mod popup_windows;
mod tab_governor;
mod tab_views;
mod webauthn;
mod workspaces;
use download_drag::*;
use fullscreen::*;
use handlers::*;
use image_copy::*;
use landing_page::*;
use lock_probe::*;
use page_save::*;
use pdf_viewer::*;
use popup_blocker::*;
use popup_windows::*;
use tab_governor::*;
use tab_views::*;
use webauthn::*;
use workspaces::*;

// What the UI page draws over the window, and what it asks the user.
mod external_links;
mod menu;
mod overlay;
mod passwords;
mod program_links;
mod prompt_queue;
mod site_cards;
mod site_permissions;
mod sites;
mod upload_menu;
mod upload_remote;
mod warnings;
use external_links::*;
use menu::*;
use overlay::*;
pub use program_links::handed_over;
use program_links::*;
use prompt_queue::*;
use site_cards::*;
use site_permissions::*;
pub use site_permissions::{finish_site_permissions, load_site_permissions};
use sites::*;
use upload_menu::*;
use upload_remote::*;
use warnings::*;

// Features behind the address bar, the settings and the hotkeys.
mod caret;
mod chromium;
mod components;
mod diagnostics;
mod focus_regions;
#[cfg(target_os = "linux")]
mod importer;
mod inspector;
mod installation;
mod link_hints;
#[cfg(target_os = "linux")]
mod page_scripts;
mod page_zoom;
#[cfg(target_os = "linux")]
mod plugin_hosts;
#[cfg(target_os = "linux")]
mod plugin_hotkeys;
#[cfg(target_os = "linux")]
mod plugin_install;
#[cfg(target_os = "linux")]
mod plugin_omnibox;
mod plugin_ui;
mod plugin_widgets;
mod preferences;
mod privacy;
mod search_card;
use search_card::{SEARCH_CARD_NAME, SearchCardClient, SearchCardViewDelegate};
mod search_skin;
mod session_restore;
mod shortcuts;
mod sponsorblock;
mod vim_mode;
pub(crate) use sponsorblock::renderer_switch as sponsorblock_renderer_switch;
mod suggestions;
mod update_check;
use caret::*;
use chromium::*;
use focus_regions::*;
pub use installation::InstallLaunch;
use link_hints::*;
use vim_mode::*;
// Snapshots, export and import of the profile's state.
mod backups;
// Bookmark files: import and export.
mod bookmark_files;
pub use backups::finish_backups;
// Settings, Sync and the sync rounds.
mod syncing;
pub use components::{ComponentsLaunch, restart_args};
use inspector::*;
use page_zoom::*;
#[cfg(target_os = "linux")]
pub use plugin_hosts::stop_plugins;
use plugin_ui::*;
pub use preferences::finish_settings;
use preferences::*;
use privacy::*;
pub use session_restore::{LastRun, finish as finish_session};
use shortcuts::*;
use suggestions::*;
pub use syncing::finish_sync;

/// How the browser was started, from its switches.
#[derive(Debug, Clone)]
pub struct Launch {
    /// Print events to stderr (`--log-events`, throwaway profiles only; see
    /// `log_subscription`).
    pub log_events: bool,
    /// The profile is a throwaway one (`guard::is_throwaway`).
    pub throwaway: bool,
    /// No plugin replaces a piece of the interface and no theme's layout is used
    /// (`guard::safe_mode`).
    pub safe_mode: bool,
    /// Absolute directories of unpacked plugins to load (`guard::plugin_dirs`, throwaway
    /// profiles only).
    pub plugin_dirs: Vec<std::path::PathBuf>,
    /// The home the importer looks for other browsers' profiles in, in place of the
    /// user's (`guard::import_sources_home`, throwaway profiles only).
    pub import_home: Option<std::path::PathBuf>,
    /// Where SponsorBlock lookups go and which host counts as YouTube: the public API
    /// unless the throwaway-only test switches name a fake server
    /// (`media::sponsorblock::test_endpoint`).
    pub sponsorblock: crate::media::sponsorblock::Endpoint,
    /// How this copy was installed (`updates::install_kind`), which decides what an
    /// update notice says and whether the update check runs at all.
    pub install_kind: crate::updates::InstallKind,
    /// What the start found about installing this copy (`installation`).
    pub install: InstallLaunch,
    /// How the last runs ended and which of their sessions wait (`session_restore`).
    pub last_run: LastRun,
    /// What the check of the profile's state found before CEF started, and the import
    /// it applied (`backup`): shown in the window and in Settings, Backups.
    pub profile_notices: Vec<String>,
    /// On the real profile, why another program may be injecting code into the
    /// browser (`LD_PRELOAD`, a library directory it can write), for the window.
    pub injection: Option<String>,
    /// On the real profile, that the default session's cookies get only Chromium's
    /// fixed key because no system keyring is available (`security::cookie_key`).
    pub cookie_key: Option<String>,
    /// Sync may use WebDAV over plain http to a loopback address
    /// (`--sync-allow-http-loopback`, throwaway profiles only).
    pub sync_allow_http_loopback: bool,
    /// The addresses this start named, as links from another program
    /// (`relaunch::first_start`), considered once the first window is ready.
    pub first_links: crate::security::relaunch::Handed,
    /// The desktop session is Wayland as Chromium's screen capture tells it
    /// (`permissions::wayland_session`): pages cannot be given the screen.
    pub wayland_session: bool,
    /// The Chromium components this start chose, and what the check of the profile's
    /// Widevine module found before CEF started (`components`).
    pub components: ComponentsLaunch,
}

/// Says at start, in the window's tray, something that leaves the browser less
/// protected than the user expects; it stays until dismissed (see `ui::notices`).
fn protection_notice(text: &str) {
    with_shell(|s| s.notices.push(Level::Security, Topic::Protection, text));
}

/// Creates the main window with one tab. Must run on the UI thread.
pub fn open(
    start_url: &str,
    policy: Policy,
    data_dir: &std::path::Path,
    prefs: Settings,
    reserved_containers: &[ContainerId],
    launch: Launch,
) {
    debug_assert_ne!(currently_on(ThreadId::UI), 0);
    let Launch {
        log_events,
        throwaway,
        safe_mode,
        plugin_dirs,
        import_home,
        sponsorblock: sponsorblock_endpoint,
        install_kind,
        install,
        last_run,
        profile_notices,
        injection,
        cookie_key,
        sync_allow_http_loopback,
        first_links,
        wayland_session,
        components: components_launch,
    } = launch;
    if !first_links.links.is_empty() || !first_links.refused.is_empty() {
        with_shell(|s| s.program_links.first_start = Some(first_links));
    }
    if let Some(host) = &sponsorblock_endpoint.test_host {
        eprintln!(
            "warning: --sponsorblock-api: SponsorBlock lookups go to {} and watch pages of {host} count as YouTube's",
            sponsorblock_endpoint.api
        );
    }
    if log_events {
        BUS.with(|bus| bus.borrow_mut().subscribe(log_subscription()));
    }
    LIGHT_THEME.store(prefs.light, Ordering::Relaxed);
    // Until the UI page reports it again, for the startup cover (see `startup_cover`).
    REDUCED_MOTION.store(prefs.reduced_motion, Ordering::Relaxed);
    SYSTEM_CONTRAST.store(prefs.system_contrast, Ordering::Relaxed);
    browser_router();
    report_blocked_popups();
    report_webauthn();
    passwords::start(
        data_dir,
        prefs.auto_lock_minutes,
        crate::security::guard::apply_ptrace_plan().clone(),
        throwaway,
    );
    shield::start(
        data_dir.join("filter-lists"),
        prefs.filter_lists.clone(),
        prefs.scriptlets,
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
    let (themes, theme_warnings) = looks::installed();
    for warning in theme_warnings {
        eprintln!("warning: {warning}");
    }
    // Checked by the theme crate's tests; a broken one leaves no way to draw the window.
    let own_layout = match theme::builtin::default_layout() {
        Ok(layout) => layout,
        Err(e) => {
            eprintln!("error: the browser's own layout is refused: {e}");
            quit_message_loop();
            return;
        }
    };
    with_shell(|s| {
        s.themes = themes;
        s.ui_url = ui_url;
        s.policy = policy;
        s.memory = memory;
        s.download_dir = prefs.download_dir.clone();
        s.compact = prefs.compact;
        s.address_bar = prefs.address_bar;
        s.sidebar_side = prefs.sidebar_side;
        s.new_tab_position = prefs.new_tab_position;
        s.link_tabs = prefs.link_tabs;
        s.program_links.mode = prefs.program_links;
        s.program_links.per_minute = prefs.program_links_per_minute;
        s.file_chooser = prefs.file_chooser;
        s.address_colours = prefs.address_colours;
        s.theme = prefs.theme.clone();
        s.theme_overrides = prefs.theme_overrides.clone();
        s.own_layout = Some(own_layout);
        s.search = prefs.search;
        s.custom_engines = prefs.custom_engines.clone();
        s.bookmarks = prefs.bookmarks.clone();
        s.bookmark_folders = prefs.bookmark_folders.clone();
        s.read_later = prefs.read_later.clone();
        s.remote_suggestions = prefs.remote_suggestions;
        s.follow_system = prefs.follow_system;
        s.follow_system_contrast = prefs.follow_system_contrast;
        s.ad_blocking = prefs.ad_blocking;
        s.privacy = prefs.privacy;
        s.scam = prefs.scam;
        s.sponsorblock = sponsorblock::SponsorBlock::new(
            prefs.sponsorblock,
            prefs.sponsorblock_stats,
            sponsorblock_endpoint.clone(),
        );
        // Before anything could save the settings; `update_check::start` sets up the rest.
        s.updates.enabled = prefs.update_check;
        s.sites.blocked =
            crate::security::site_data::blocked_from_names(&prefs.blocked_permissions).0;
        s.filters = shield::FilterStatus::starting(&prefs.filter_lists, prefs.scriptlets);
        s.filter_lists = prefs.filter_lists.clone();
        s.scriptlets = prefs.scriptlets;
        s.custom_download_dir = prefs.download_dir.clone();
        s.memory_budget_mb = prefs.memory_budget_mb;
        s.spaces = Spaces::restore(&prefs.workspaces);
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
        s.consent = plugins::pieces::Consent::restore(prefs.replacements, &prefs.replaced_pieces).0;
        s.gestures = Gestures::restore(&prefs.gestures).0;
        s.caret_browsing = prefs.caret_browsing;
        s.caret_browsing_ask = prefs.caret_browsing_ask;
        restore_vim(s, &prefs);
        s.sync.choices = prefs.sync;
        plugin_widgets::restore_placements(&prefs.plugin_widgets);
        // Validated by `Settings::sanitized`.
        s.plugin_lists = prefs.plugin_lists.clone();
        // Validated by `Settings::sanitized`, which reported what it dropped.
        s.paused = plugins::pause::Paused::restore(&prefs.plugin_paused).0;
        s.plugin_hotkeys = prefs.plugin_hotkeys.clone();
        s.throwaway = throwaway;
        s.wayland_session = wayland_session;
        s.safe_mode = safe_mode;
        // Validated by `Settings::sanitized`; the startup code applied the same features,
        // except in safe mode.
        s.chromium = prefs.chromium.clone();
        // Validated by `Settings::sanitized`.
        s.external_schemes = prefs.external_schemes.clone();
        if !safe_mode {
            s.chromium_started = prefs.chromium.clone();
        }
        s.site_permissions = take_loaded_site_permissions();
        s.onboarded = prefs.onboarded;
        s.landing = prefs.landing.clone();
    });
    landing_page::load_notes(data_dir);
    sweep_uploads();
    // The first window, showing the first workspace. The dock's side and sizes are
    // validated by `Settings::sanitized`.
    let w = with_shell(|s| {
        let mut win = WindowState::default();
        win.dock.setting = prefs.dock_side;
        win.dock.share_right = prefs.dock_width;
        win.dock.share_bottom = prefs.dock_height;
        win.active_workspace = s.spaces.first();
        s.add_window_state(win)
    });
    session_restore::start(data_dir, prefs.restore_session, last_run);
    backups::start(data_dir.to_path_buf(), profile_notices);
    syncing::start(sync_allow_http_loopback);
    if let Some(injection) = injection {
        protection_notice(&format!("{injection}."));
    }
    if let Some(text) = cookie_key {
        protection_notice(&text);
    }
    report_keyboard_lock();
    components::start(components_launch);
    update_check::start(data_dir.to_path_buf(), prefs.update_check, install_kind);
    installation::start(data_dir.to_path_buf(), install_kind, install);
    // Before any unlock can be asked for: whether saved logins get tags.
    passwords::reuse_tags_changed();
    refresh_look();
    snap_ground();
    with_shell(|s| arrange(s, w));
    if prefs.download_dir.is_none() {
        find_default_download_dir();
    }
    // Before the first tab: its browser takes the default session's preferences.
    apply_privacy_everywhere(&prefs.privacy);
    apply_chromium_everywhere();
    if prefs.caret_browsing
        && let Err(e) = apply_caret_browsing_everywhere()
    {
        eprintln!("warning: caret browsing is off: {e}");
        with_shell(|s| {
            s.caret_browsing = false;
            s.notices.push(
                Level::Error,
                Topic::Accessibility,
                format!("Caret browsing is off: {e}."),
            );
        });
    }
    match request_context_get_global_context() {
        Some(global) => {
            apply_site_permissions(&global, Session::Default);
            watch_zoom(&global, Session::Default);
        }
        None => eprintln!(
            "warning: no global request context; remembered site permissions of the default session are not set"
        ),
    }
    schedule_governor();
    // Refused before CEF starts on other platforms (`lib.rs`).
    #[cfg(target_os = "linux")]
    {
        plugin_hosts::start(plugin_dirs);
        plugin_install::start();
        importer::start(import_home);
    }
    #[cfg(not(target_os = "linux"))]
    drop((plugin_dirs, import_home));
    // Before the window, whose first tab reports itself.
    emit(EventKind::BrowserStarted, || Event::BrowserStarted {});
    let mut delegate = MainWindowDelegate::new(w, Start::Url(start_url.to_string()), None);
    if window_create_top_level(Some(&mut delegate)).is_none() {
        eprintln!("error: CEF failed to create the main window");
        quit_message_loop();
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

// ---------------------------------------------------------------------------
// UI <-> browser bridge
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Window and views
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Clients and handlers (browser process)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Renderer process: expose the query function to the UI page only
// ---------------------------------------------------------------------------
