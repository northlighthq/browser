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
mod tab_views;
use tab_views::*;
mod workspaces;
use workspaces::*;
mod prompt_queue;
use prompt_queue::*;
mod handlers;
use handlers::*;
mod tab_governor;
use tab_governor::*;
mod ui_page;
use ui_page::*;
mod renderer;
pub(crate) use renderer::AppRenderProcessHandler;
mod ui_state;
use ui_state::*;
mod suggestions;
use suggestions::*;
mod shortcuts;
use shortcuts::*;
mod preferences;
use preferences::*;
mod dispatch;
use dispatch::*;

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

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
