//! Commands on the window and its layout: minimizing, maximizing and closing it, the
//! sidebar, the address bar's position and the theme.

use super::*;

/// Removes the browser's message `id`, or the one shown first without an id. A message
/// already gone (dismissed in another window, or twice in a row) is not an error.
pub(super) fn dismiss_notice(id: Option<u32>) -> Result<(), String> {
    if !with_shell(|s| s.notices.dismiss(id)) {
        return Ok(());
    }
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
pub(in crate::shell) fn quit(w: WindowId) -> Result<(), String> {
    with_shell(|s| s.quitting = true);
    close_window(w)
}

/// Shows the sidebar with icons only, or in full.
pub(in crate::shell) fn set_compact(compact: bool) -> Result<(), String> {
    // In every window, the sidebar moves from the width it has now, also when it was
    // already moving.
    let start = with_shell(|s| {
        let changed = s.compact != compact;
        s.compact = compact;
        let mut start = Vec::new();
        for w in s.window_ids() {
            let from = sidebar_width(s, w).filter(|_| {
                let win = s.win(w);
                changed && win.window.is_some() && !win.settings_open
            });
            let win = s.win_mut(w);
            // A peek ends with the sidebar's change of width.
            win.sidebar_peek = false;
            win.peek_motion = None;
            win.peek_shown = 0.0;
            let running = win.sidebar_motion.is_some();
            if let Some(from) = from {
                win.sidebar_motion = Some(SidebarMotion {
                    from: f64::from(from),
                    started: Instant::now(),
                });
                if !running {
                    start.push(w);
                }
            }
        }
        start
    });
    // The layout in use reads `compact` (the sidebar's width, at least).
    apply_layout_everywhere();
    for w in start {
        step_sidebar(w);
    }
    push_state();
    save_settings();
    emit(EventKind::WindowCompactChanged, || {
        Event::WindowCompactChanged { compact }
    });
    Ok(())
}

/// Moves the address bar to the sidebar or the top bar.
pub(in crate::shell) fn set_address_bar(position: AddressBar) -> Result<(), String> {
    with_shell(|s| s.address_bar = position);
    for w in with_shell(|s| s.window_ids()) {
        ensure_top_bar(w);
    }
    apply_layout_everywhere();
    settings_changed(Setting::AddressBar)
}

/// Moves the sidebar to the left or right of the pages.
pub(in crate::shell) fn set_sidebar_side(side: SidebarSide) -> Result<(), String> {
    with_shell(|s| s.sidebar_side = side);
    apply_layout_everywhere();
    settings_changed(Setting::SidebarSide)
}

/// Puts the sidebar's new tab row above the tabs or after the last one.
pub(in crate::shell) fn set_new_tab_position(position: NewTabPosition) -> Result<(), String> {
    with_shell(|s| s.new_tab_position = position);
    settings_changed(Setting::NewTabPosition)
}

/// Chooses what a page's request for files shows.
pub(super) fn set_file_chooser(chooser: settings::FileChooser) -> Result<(), String> {
    with_shell(|s| s.file_chooser = chooser);
    settings_changed(Setting::FileChooser)
}

/// Chooses where links opened from a tab go.
pub(in crate::shell) fn set_link_tabs(links: LinkTabs) -> Result<(), String> {
    with_shell(|s| s.link_tabs = links);
    settings_changed(Setting::LinkTabs)
}

/// Shows window `w`'s compact sidebar wide over the pages, or compact again: only its
/// overlay changes, so the pages keep their place and size.
pub(super) fn peek_sidebar(w: WindowId, peek: bool) {
    let start = with_shell(|s| {
        let compact = s.compact;
        let win = s.win_mut(w);
        let peek = peek && compact && !win.settings_open;
        if std::mem::replace(&mut win.sidebar_peek, peek) == peek {
            return false;
        }
        let running = win.peek_motion.is_some();
        win.peek_motion = Some(PeekMotion {
            from: win.peek_shown,
            started: Instant::now(),
        });
        !running
    });
    if start {
        // The page corners under the wide sidebar would be drawn over it.
        place_corner_masks(w);
        push_state();
        step_peek(w);
    }
}

/// The compact sidebar widening over the pages or narrowing back (see `peek_sidebar`).
pub(in crate::shell) struct PeekMotion {
    /// How much of the wide sidebar was shown when the motion started, 0 to 1.
    from: f64,
    started: Instant,
}

/// One step of the peek's motion in window `w`: the overlay takes the width it has now,
/// and the next step is scheduled until the motion is over. Narrowing back, the UI page
/// draws the sidebar wide until it is compact again.
fn step_peek(w: WindowId) {
    let (more, ended) = with_shell(|s| {
        let win = s.win_mut(w);
        let Some(motion) = &win.peek_motion else {
            return (false, false);
        };
        let to = if win.sidebar_peek { 1.0 } else { 0.0 };
        let duration = Duration::from_millis(if win.sidebar_peek {
            dock::OPEN_MS
        } else {
            dock::CLOSE_MS
        });
        let time = motion.started.elapsed().as_secs_f64() / duration.as_secs_f64();
        if time >= 1.0 {
            win.peek_shown = to;
            win.peek_motion = None;
            return (false, true);
        }
        win.peek_shown = motion.from + (to - motion.from) * dock::spring(time);
        (true, false)
    });
    place_sidebar(w);
    if ended {
        place_corner_masks(w);
        push_state();
    }
    if more {
        let mut task = PeekStepTask::new(w);
        if post_delayed_task(ThreadId::UI, Some(&mut task), SIDEBAR_STEP_MS) != 1 {
            eprintln!("error: cannot schedule the sidebar's peek; it takes its width at once");
            with_shell(|s| {
                let win = s.win_mut(w);
                win.peek_motion = None;
                win.peek_shown = if win.sidebar_peek { 1.0 } else { 0.0 };
            });
            place_sidebar(w);
            place_corner_masks(w);
            push_state();
        }
    }
}

wrap_task! {
    struct PeekStepTask {
        w: WindowId,
    }

    impl Task {
        fn execute(&self) {
            step_peek(self.w);
        }
    }
}

/// How long the sidebar takes to widen or narrow, bouncing at the end (`dock::bounce`).
const SIDEBAR_MOTION: Duration = Duration::from_millis(dock::BOUNCE_MS);

/// Time between two steps of the sidebar's motion, in ms.
const SIDEBAR_STEP_MS: i64 = 8;

/// The sidebar widening or narrowing to the arrangement's width after `compact` changed.
pub(in crate::shell) struct SidebarMotion {
    /// Its width when the motion started, in DIP.
    from: f64,
    started: Instant,
}

/// The width of window `w`'s sidebar now, in DIP: the arrangement's, or on its way
/// there while it moves. `None` before the window is arranged.
pub(in crate::shell) fn sidebar_width(s: &Shell, w: WindowId) -> Option<i32> {
    let win = s.win(w);
    let target = f64::from(win.arrangement.as_ref()?.sidebar.size);
    let Some(motion) = &win.sidebar_motion else {
        return Some(target as i32);
    };
    let time = motion.started.elapsed().as_secs_f64() / SIDEBAR_MOTION.as_secs_f64();
    // It passes the new width a little and comes back (`dock::bounce`): the pages follow
    // it in the same layout, so they have room to. The overshoot stays within 10 % of
    // the distance between two widths that fit in u16, so the cast cannot overflow.
    Some(
        (motion.from + (target - motion.from) * dock::bounce(time))
            .round()
            .max(0.0) as i32,
    )
}

/// One step of the sidebar's motion in window `w`: the window is laid out with the
/// width it has now, and the next step is scheduled until the motion is over.
fn step_sidebar(w: WindowId) {
    let (more, room, window) = with_shell(|s| {
        let win = s.win_mut(w);
        let over = win
            .sidebar_motion
            .as_ref()
            .is_none_or(|m| m.started.elapsed() >= SIDEBAR_MOTION);
        if over {
            win.sidebar_motion = None;
        }
        (!over, win.sidebar_room.clone(), win.window.clone())
    });
    if let (Some(room), Some(window)) = (room, window) {
        // Its preferred width is `sidebar_width` (see `SidebarRoomDelegate`); the
        // pages and the UI view's overlay follow in the same layout.
        View::from(&room).invalidate_layout();
        window.layout();
    }
    if more {
        let mut task = SidebarStepTask::new(w);
        if post_delayed_task(ThreadId::UI, Some(&mut task), SIDEBAR_STEP_MS) != 1 {
            eprintln!("error: cannot schedule the sidebar's motion; it takes its width at once");
            with_shell(|s| s.win_mut(w).sidebar_motion = None);
            apply_layout(w);
        }
    }
}

wrap_task! {
    struct SidebarStepTask {
        w: WindowId,
    }

    impl Task {
        fn execute(&self) {
            step_sidebar(self.w);
        }
    }
}

/// Turns the address's tints under the pointer on or off.
pub(in crate::shell) fn set_address_colours(on: bool) -> Result<(), String> {
    with_shell(|s| s.address_colours = on);
    settings_changed(Setting::Appearance)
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

/// Records whether the system asks for more contrast, as the UI page reports it, and
/// redraws with the high contrast theme or the chosen one. Saved for the next start.
pub(super) fn set_system_contrast(more: bool) -> Result<(), String> {
    let before = SYSTEM_CONTRAST.swap(more, Ordering::Relaxed);
    if before == more {
        return Ok(());
    }
    redraw_contrast();
    save_settings();
    Ok(())
}

/// Lets the high contrast theme replace the chosen one while the system asks, or not.
pub(in crate::shell) fn set_follow_system_contrast(follow: bool) -> Result<(), String> {
    with_shell(|s| s.follow_system_contrast = follow);
    if SYSTEM_CONTRAST.load(Ordering::Relaxed) {
        redraw_contrast();
    }
    settings_changed(Setting::Appearance)
}

/// Draws everything with the look the contrast preference now gives.
fn redraw_contrast() {
    #[cfg(target_os = "linux")]
    super::plugin_hosts::appearance_changed();
    apply_look();
    push_state();
}

/// Switches between the light and dark variant of the theme: the window, its panels,
/// the masks, the UI page and DevTools follow.
pub(in crate::shell) fn set_theme(light: bool) -> Result<(), String> {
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
