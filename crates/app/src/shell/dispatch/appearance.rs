//! Commands on the window and its layout: minimizing, maximizing and closing it, the
//! sidebar, the address bar's position and the theme.

use super::*;

/// Hides the notice the UI shows until it is dismissed.
pub(super) fn dismiss_notice() -> Result<(), String> {
    with_shell(|s| s.notice = None);
    push_state();
    Ok(())
}

/// Minimizes the window.
pub(super) fn minimize_window(w: WindowId) -> Result<(), String> {
    match with_shell(|s| s.win(w).window.clone()) {
        Some(window) => {
            window.minimize();
            Ok(())
        }
        None => Err("cannot minimize: the window is not ready".to_string()),
    }
}

/// Maximizes the window, or restores a maximized one.
pub(super) fn toggle_maximize_window(w: WindowId) -> Result<(), String> {
    match with_shell(|s| s.win(w).window.clone()) {
        Some(window) if window.is_maximized() == 1 => {
            window.restore();
            Ok(())
        }
        Some(window) => {
            window.maximize();
            Ok(())
        }
        None => Err("cannot maximize: the window is not ready".to_string()),
    }
}

/// Closes the window, which closes the browser.
pub(super) fn close_window(w: WindowId) -> Result<(), String> {
    match with_shell(|s| s.win(w).window.clone()) {
        Some(window) => {
            window.close();
            Ok(())
        }
        None => Err("cannot close: the window is not ready".to_string()),
    }
}

/// Ends the browser: every window closes through window `w`'s full exit, which keeps
/// the tabs of all of them (see `MainWindowDelegate::can_close`).
pub(super) fn quit(w: WindowId) -> Result<(), String> {
    with_shell(|s| s.quitting = true);
    close_window(w)
}

/// Shows the sidebar with icons only, or in full.
pub(super) fn set_compact(compact: bool) -> Result<(), String> {
    with_shell(|s| s.compact = compact);
    // The layout in use reads `compact` (the sidebar's width, at least).
    apply_layout_everywhere();
    push_state();
    save_settings();
    emit(EventKind::WindowCompactChanged, || {
        Event::WindowCompactChanged { compact }
    });
    Ok(())
}

/// Steps the sidebar to its next size: wide, compact, hidden, and wide again.
pub(in crate::shell) fn cycle_sidebar(w: WindowId) {
    let (compact, hidden) = with_shell(|s| (s.compact, s.win(w).sidebar_hidden));
    match (compact, hidden) {
        (false, false) => {
            let _ = set_compact(true);
        }
        (true, false) => set_sidebar_hidden(w, true),
        (_, true) => {
            set_sidebar_hidden(w, false);
            let _ = set_compact(false);
        }
    }
}

/// Hides or shows the sidebar, keeping its size for when it is shown again.
pub(in crate::shell) fn set_sidebar_hidden(w: WindowId, hidden: bool) {
    if with_shell(|s| std::mem::replace(&mut s.win_mut(w).sidebar_hidden, hidden)) == hidden {
        return;
    }
    apply_layout(w);
}

/// Moves the address bar to the sidebar or the top bar.
pub(super) fn set_address_bar(position: AddressBar) -> Result<(), String> {
    with_shell(|s| s.address_bar = position);
    for w in with_shell(|s| s.window_ids()) {
        ensure_top_bar(w);
    }
    apply_layout_everywhere();
    settings_changed(Setting::AddressBar)
}

/// Moves the sidebar to the left or right of the pages.
pub(super) fn set_sidebar_side(side: SidebarSide) -> Result<(), String> {
    with_shell(|s| s.sidebar_side = side);
    apply_layout_everywhere();
    settings_changed(Setting::SidebarSide)
}

/// Puts the sidebar's new tab row above the tabs or after the last one.
pub(super) fn set_new_tab_position(position: NewTabPosition) -> Result<(), String> {
    with_shell(|s| s.new_tab_position = position);
    settings_changed(Setting::NewTabPosition)
}

/// Makes the appearance controls' choices that are given as overrides of the chosen
/// theme, refused when the look would break a rule.
pub(super) fn set_appearance(
    accent: Option<Accent>,
    density: Option<Density>,
    corners: Option<Corners>,
    glass: Option<bool>,
) -> Result<(), String> {
    let choices = [
        accent.map(Choice::Accent),
        density.map(Choice::Density),
        corners.map(Choice::Corners),
        glass.map(Choice::Glass),
    ];
    with_shell(|s| {
        let mut overrides = s.theme_overrides.clone();
        for choice in choices.into_iter().flatten() {
            overrides = overrides.choose(choice, |v| looks::theme_look(&s.themes, &s.theme, v))?;
        }
        looks::check(&s.themes, &s.theme, &overrides).map_err(|e| e.to_string())?;
        s.theme_overrides = overrides;
        Ok::<(), String>(())
    })?;
    apply_look();
    settings_changed(Setting::Appearance)
}

/// The overrides with the theme editor's change: `token` (by name) in the light or
/// dark variant set to `value` (JSON text), or removed. An error names what is wrong:
/// a value that is not the token's, or the variant, token and rule the look would
/// break. Shared by the refusal the UI page gets at once and the command's run.
pub(in crate::shell) fn overridden(
    light: bool,
    token: &str,
    value: Option<&str>,
) -> Result<Overrides, String> {
    let (token, value) = looks::parse_override(token, value)?;
    let variant = if light {
        theme::Variant::Light
    } else {
        theme::Variant::Dark
    };
    with_shell(|s| {
        let mut overrides = s.theme_overrides.clone();
        overrides.set(variant, token, value)?;
        looks::check(&s.themes, &s.theme, &overrides).map_err(|e| e.to_string())?;
        Ok(overrides)
    })
}

/// Sets or removes one override from the theme editor.
pub(super) fn set_theme_override(
    light: bool,
    token: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let overrides = overridden(light, token, value)?;
    with_shell(|s| s.theme_overrides = overrides);
    apply_look();
    settings_changed(Setting::Appearance)
}

/// Removes every override: the chosen theme shows as it is.
pub(super) fn reset_theme_overrides() -> Result<(), String> {
    with_shell(|s| s.theme_overrides = Overrides::default());
    apply_look();
    settings_changed(Setting::Appearance)
}

/// The refusal of choosing the theme `id`, or `None` when it can be chosen: shared
/// by the UI page's answer and the command's run.
pub(in crate::shell) fn theme_refusal(id: &str) -> Option<String> {
    with_shell(|s| match looks::find(&s.themes, id) {
        None => Some(format!("the theme {id:?} is not installed")),
        Some(theme) => looks::check(&s.themes, &theme.id, &s.theme_overrides)
            .err()
            .map(|e| format!("your changes do not fit this theme: {e}")),
    })
}

/// Writes the theme as it looks to the download folder as `name`, on the downloads
/// thread; the settings show where it went, or why it was not written.
pub(super) fn export_theme(name: &str) -> Result<(), String> {
    let (file, text, dir) = with_shell(|s| {
        let (file, text) = looks::export(&s.themes, &s.theme, &s.theme_overrides, name)?;
        let dir = s
            .download_dir
            .clone()
            .ok_or_else(|| "cannot export the theme: the download folder is unknown".to_string())?;
        Ok::<_, String>((file, text, dir))
    })?;
    with_shell(|s| s.theme_exported = None);
    push_state();
    export_theme_file(dir, file, text)
}

/// Chooses the theme `id` among the installed ones; the user's overrides stay, unless
/// they break a rule over the new theme, which refuses the choice and says which.
pub(super) fn choose_theme(id: &str) -> Result<(), String> {
    if let Some(refusal) = theme_refusal(id) {
        return Err(refusal);
    }
    with_shell(|s| s.theme = id.to_string());
    apply_look();
    rearrange_everywhere();
    settings_changed(Setting::Appearance)
}

/// Records whether the system asks for reduced motion, as the UI page reports it: the
/// window's ground then switches with the theme at once instead of fading. It is saved
/// for the next start, whose startup cover shows before the UI page can report it.
pub(super) fn set_reduced_motion(reduced: bool) -> Result<(), String> {
    let before = REDUCED_MOTION.swap(reduced, Ordering::Relaxed);
    #[cfg(target_os = "linux")]
    super::plugin_hosts::appearance_changed();
    if before != reduced {
        save_settings();
    }
    Ok(())
}

/// Switches between the light and dark variant of the theme: the window, its panels,
/// the masks, the UI page and DevTools follow.
pub(super) fn set_theme(light: bool) -> Result<(), String> {
    LIGHT_THEME.store(light, Ordering::Relaxed);
    #[cfg(target_os = "linux")]
    super::plugin_hosts::appearance_changed();
    apply_look();
    push_state();
    save_settings();
    emit(EventKind::WindowThemeChanged, || {
        Event::WindowThemeChanged { light }
    });
    Ok(())
}
