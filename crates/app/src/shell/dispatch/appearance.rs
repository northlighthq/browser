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
pub(super) fn minimize_window() -> Result<(), String> {
    match with_shell(|s| s.window.clone()) {
        Some(window) => {
            window.minimize();
            Ok(())
        }
        None => Err("cannot minimize: the window is not ready".to_string()),
    }
}

/// Maximizes the window, or restores a maximized one.
pub(super) fn toggle_maximize_window() -> Result<(), String> {
    match with_shell(|s| s.window.clone()) {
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
pub(super) fn close_window() -> Result<(), String> {
    match with_shell(|s| s.window.clone()) {
        Some(window) => {
            window.close();
            Ok(())
        }
        None => Err("cannot close: the window is not ready".to_string()),
    }
}

/// Shows the sidebar with icons only, or in full.
pub(super) fn set_compact(compact: bool) -> Result<(), String> {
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

/// Moves the address bar to the sidebar or the top bar.
pub(super) fn set_address_bar(position: AddressBar) -> Result<(), String> {
    with_shell(|s| s.address_bar = position);
    ensure_top_bar();
    apply_layout();
    settings_changed(Setting::AddressBar)
}

/// Moves the sidebar to the left or right of the pages.
pub(super) fn set_sidebar_side(side: SidebarSide) -> Result<(), String> {
    with_shell(|s| s.sidebar_side = side);
    apply_layout();
    settings_changed(Setting::SidebarSide)
}

/// Sets the interface's look: accent colour, density, corners and glass.
pub(super) fn set_appearance(
    accent: Accent,
    density: Density,
    corners: Corners,
    glass: bool,
) -> Result<(), String> {
    with_shell(|s| {
        let overrides = s
            .theme_overrides
            .clone()
            .with_appearance(accent, density, corners, glass)?;
        looks::check(&s.themes, &s.theme, &overrides).map_err(|e| e.to_string())?;
        s.theme_overrides = overrides;
        Ok::<(), String>(())
    })?;
    apply_look();
    settings_changed(Setting::Appearance)
}

/// Chooses the theme `id` among the installed ones; the user's overrides stay, unless
/// they break a rule over the new theme, which refuses the choice and says which.
pub(super) fn choose_theme(id: &str) -> Result<(), String> {
    with_shell(|s| {
        let Some(theme) = looks::find(&s.themes, id) else {
            return Err(format!("the theme {id:?} is not installed"));
        };
        let id = theme.id.clone();
        looks::check(&s.themes, &id, &s.theme_overrides)
            .map_err(|e| format!("your overrides do not fit this theme: {e}"))?;
        s.theme = id;
        Ok(())
    })?;
    apply_look();
    settings_changed(Setting::Appearance)
}

/// Records whether the system asks for reduced motion, as the UI page reports it: the
/// window's ground then switches with the theme at once instead of fading.
pub(super) fn set_reduced_motion(reduced: bool) -> Result<(), String> {
    REDUCED_MOTION.store(reduced, Ordering::Relaxed);
    Ok(())
}

/// Switches between the light and dark variant of the theme: the window, its panels,
/// the masks, the UI page and DevTools follow.
pub(super) fn set_theme(light: bool) -> Result<(), String> {
    LIGHT_THEME.store(light, Ordering::Relaxed);
    apply_look();
    push_state();
    save_settings();
    emit(EventKind::WindowThemeChanged, || {
        Event::WindowThemeChanged { light }
    });
    Ok(())
}
