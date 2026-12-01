//! The settings view and saving preferences.

use super::*;

/// Pushes and saves the state after a settings change, and reports it.
pub(super) fn settings_changed(setting: Setting) -> Result<(), String> {
    push_state();
    save_settings();
    emit(EventKind::SettingsChanged, || Event::SettingsChanged {
        setting,
    });
    Ok(())
}

/// Ends the search reported by `find.started`, if one is going on.
pub(super) fn end_search() {
    if let Some(tab) = with_shell(|s| s.searching.take()) {
        emit(EventKind::FindEnded, || Event::FindEnded { tab });
    }
}

/// Sets the memory budget from the settings and applies it at the next governor tick.
#[cfg(target_os = "linux")]
pub(super) fn set_memory_budget(mib: Option<u64>) -> Result<(), String> {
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
pub(super) fn set_memory_budget(_mib: Option<u64>) -> Result<(), String> {
    Err(format!(
        "there is no memory budget on {}",
        std::env::consts::OS
    ))
}

/// Shows the settings over the page area, or the pages again: the UI view takes the
/// whole window while the page column (top bar and pages) and the corner masks are
/// hidden.
pub(super) fn show_settings(open: bool) {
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
pub(super) fn save_settings() {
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
pub(super) fn is_private_tab(id: TabId) -> bool {
    with_shell(|s| {
        s.entries
            .get(&id)
            .is_some_and(|e| e.session.private_id().is_some())
    })
}

pub(super) fn tab_of(browser: &Browser) -> Option<TabId> {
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
pub(super) fn open_from(opener: Option<&Browser>, url: String) {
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
