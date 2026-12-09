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
/// hidden. While the first-run flow is pending the UI page shows it in their place,
/// and whatever closes them (the flow's own buttons, the escape chord, a menu) ends it
/// for good: it is recorded as done, finished and skipped alike.
pub(super) fn show_settings(w: WindowId, open: bool) {
    dismiss_menu(w);
    if open {
        leave_fullscreen(w);
    }
    let (view, column, window, masks, divider, changed, onboarded_now) = with_shell(|s| {
        let changed = s.win(w).settings_open != open;
        s.win_mut(w).settings_open = open;
        // Only closing settings that were open ends the flow, never a close before
        // the window first showed it.
        let onboarded_now = changed && !open && !s.onboarded;
        if onboarded_now {
            s.onboarded = true;
        }
        if !open {
            s.theme_exported = None;
        }
        (
            s.win(w).sidebar_room.clone(),
            s.win(w).column.clone(),
            s.win(w).window.clone(),
            s.win(w).corner_masks.clone(),
            s.win(w).divider.as_ref().map(|(_, o)| o.clone()),
            changed,
            onboarded_now,
        )
    });
    if onboarded_now {
        save_settings();
    }
    if !open {
        backups::settings_closed(w);
    }
    if let Some(column) = column {
        View::from(&column).set_visible(i32::from(!open));
    }
    for mask in &masks {
        mask.overlay.set_visible(i32::from(!open));
    }
    if let Some(divider) = divider {
        divider.set_visible(i32::from(!open));
    }
    if let Some(room) = &view {
        View::from(room).invalidate_layout();
    }
    if let Some(window) = window {
        window.layout();
    }
    let view = with_shell(|s| s.win(w).ui_view.clone());
    sync_dock(w, false);
    if !open {
        layout_pages(w);
    }
    // The keyboard focus follows what is shown: a page that had it is hidden with the
    // page column, which would leave it on no view until a click.
    match (changed, open, view) {
        (true, true, Some(view)) => View::from(&view).request_focus(),
        (true, false, _) => focus_active_tab(w),
        _ => {}
    }
    push_state();
    match (changed, open) {
        (false, _) => {}
        (true, true) => emit(EventKind::SettingsOpened, || Event::SettingsOpened {}),
        (true, false) => emit(EventKind::SettingsClosed, || Event::SettingsClosed {}),
    }
}

/// The settings as the shell holds them now: what `save_settings` writes.
pub(super) fn current_settings(s: &Shell) -> Settings {
    // The dock's side and size as the window the user last activated has them.
    let dock = &s.win(s.focused_window().unwrap_or_default()).dock;
    Settings {
        light: LIGHT_THEME.load(Ordering::Relaxed),
        reduced_motion: REDUCED_MOTION.load(Ordering::Relaxed),
        system_contrast: SYSTEM_CONTRAST.load(Ordering::Relaxed),
        follow_system_contrast: s.follow_system_contrast,
        follow_system: s.follow_system,
        compact: s.compact,
        search: s.search,
        custom_engines: s.custom_engines.clone(),
        bookmarks: s.bookmarks.clone(),
        bookmark_folders: s.bookmark_folders.clone(),
        read_later: s.read_later.clone(),
        remote_suggestions: s.remote_suggestions,
        ad_blocking: s.ad_blocking,
        privacy: s.privacy,
        scam: s.scam,
        sponsorblock: s.sponsorblock.choices,
        sponsorblock_stats: s.sponsorblock.stats,
        update_check: s.updates.enabled,
        blocked_permissions: crate::security::site_data::blocked_names(&s.sites.blocked),
        chromium: s.chromium.clone(),
        external_schemes: s.external_schemes.clone(),
        filter_lists: s.filter_lists.clone(),
        scriptlets: s.scriptlets,
        download_dir: s.custom_download_dir.clone(),
        memory_budget_mb: s.memory_budget_mb,
        workspaces: s.spaces.saved(),
        containers: s.containers.saved(),
        deleted_containers: s.deleted_containers.clone(),
        address_bar: s.address_bar,
        sidebar_side: s.sidebar_side,
        new_tab_position: s.new_tab_position,
        link_tabs: s.link_tabs,
        file_chooser: s.file_chooser,
        address_colours: s.address_colours,
        theme: s.theme.clone(),
        theme_overrides: s.theme_overrides.clone(),
        dock_side: dock.setting,
        dock_width: dock.share_right,
        dock_height: dock.share_bottom,
        rejected: Vec::new(),
        shortcuts: s.keymap.saved(),
        gestures: s.gestures.saved(),
        caret_browsing: s.caret_browsing,
        caret_browsing_ask: s.caret_browsing_ask,
        vim_mode: s.vim_mode,
        vim_keys: s.vim.saved(),
        sync: s.sync.choices,
        replacements: s.consent.enabled(),
        replaced_pieces: s.consent.saved(),
        plugin_widgets: plugin_widgets::saved_placements(),
        plugin_lists: s.plugin_lists.clone(),
        plugin_paused: s.paused.saved(),
        plugin_hotkeys: s.plugin_hotkeys.clone(),
        auto_lock_minutes: s.passwords.auto_lock_minutes(),
        restore_session: s.session_restore.mode,
        program_links: s.program_links.mode,
        program_links_per_minute: s.program_links.per_minute,
        onboarded: s.onboarded,
        landing: s.landing.clone(),
    }
}

/// The thread that writes `settings.json`, started by the first save.
static SETTINGS_WRITER: Mutex<Option<settings::Writer>> = Mutex::new(None);

/// Saves the interface preferences on the settings thread: the UI thread never touches
/// the disk, and saves reach the file in the order they were made.
pub(super) fn save_settings() {
    syncing::settings_saved();
    with_shell(|s| s.bookmarks_rev += 1);
    let (file, prefs) = with_shell(|s| (s.settings_file.clone(), current_settings(s)));
    let Some(file) = file else { return };
    let Ok(mut writer) = SETTINGS_WRITER.lock() else {
        return eprintln!(
            "error: the settings thread's lock is poisoned; interface settings are not kept"
        );
    };
    if writer.is_none() {
        match settings::Writer::start(file) {
            Ok(started) => *writer = Some(started),
            Err(e) => return eprintln!("warning: {e}; interface settings are not kept"),
        }
    }
    if let Some(Err(e)) = writer.as_ref().map(|w| w.save(prefs)) {
        eprintln!("warning: {e}; interface settings are not kept");
    }
}

/// Waits for the settings thread to write the last change. Called once the message loop
/// has ended, so the last change is not lost when the process exits.
pub fn finish_settings() {
    let writer = match SETTINGS_WRITER.lock() {
        Ok(mut writer) => writer.take(),
        Err(_) => {
            return eprintln!(
                "error: the settings thread's lock is poisoned; the last change may be lost"
            );
        }
    };
    if let Some(writer) = writer {
        writer.finish();
    }
}

wrap_task! {
    pub(super) struct FilterStatusTask {
        status: shield::FilterStatus,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|s| s.filters = self.status.clone());
            // The worker may have taken the scriptlet index away (the code was refused).
            send_scriptlet_gate();
            push_state();
        }
    }
}

/// The scriptlet gate last sent to the renderers.
static SENT_SCRIPTLET_GATE: AtomicU32 = AtomicU32::new(0);

/// Sends the scriptlet gate to the renderers of every tab and pop-up if it changed since
/// it was last sent, so none of them keeps using an index the change made stale (see
/// `shield::inject`). Call after anything that may raise it.
pub(super) fn send_scriptlet_gate() {
    let gate = shield::scriptlet_gate();
    if SENT_SCRIPTLET_GATE.swap(gate, Ordering::AcqRel) == gate {
        return;
    }
    let mut browsers: Vec<Browser> = with_shell(|s| {
        s.entries
            .values()
            .filter_map(|e| e.browser.clone())
            .collect()
    });
    browsers.extend(popup_browsers());
    inject::send_gate(&browsers, gate);
}
