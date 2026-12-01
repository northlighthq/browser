//! The settings: shown over the page area, and saved to `settings.json` on a worker thread
//! after each change, so the UI thread never writes files.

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
                remote_suggestions: s.remote_suggestions,
                ad_blocking: s.ad_blocking,
                privacy: s.privacy,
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

wrap_task! {
    pub(super) struct FilterStatusTask {
        status: shield::FilterStatus,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|s| s.filters = self.status.clone());
            push_state();
        }
    }
}
