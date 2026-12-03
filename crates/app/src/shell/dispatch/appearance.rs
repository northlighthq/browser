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

/// Puts the sidebar's new tab row above the tabs or after the last one.
pub(super) fn set_new_tab_position(position: NewTabPosition) -> Result<(), String> {
    with_shell(|s| s.new_tab_position = position);
    settings_changed(Setting::NewTabPosition)
}

/// Sets the interface's look: accent colour, density, corners and glass.
pub(super) fn set_appearance(
    accent: Accent,
    density: Density,
    corners: Corners,
    glass: bool,
) -> Result<(), String> {
    with_shell(|s| {
        s.accent = accent;
        s.density = density;
        s.corners = corners;
        s.glass = glass;
    });
    settings_changed(Setting::Appearance)
}

/// Switches between the light and dark theme: the window, its panels, the masks and
/// DevTools follow.
pub(super) fn set_theme(light: bool) -> Result<(), String> {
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
        repaint_mask(&mask.overlay, mask.corner);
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
        repaint_mask(&mask, corner);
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
