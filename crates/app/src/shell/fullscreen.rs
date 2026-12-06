//! Page fullscreen (ADR 0047): a page that asks for fullscreen (`requestFullscreen`, a
//! video's fullscreen button, the PDF viewer's presentation mode) takes the whole window.
//!
//! With Alloy style CEF only reports the request (`on_fullscreen_mode_change`); the
//! browser makes the window fullscreen and hides its own interface (sidebar, top bar,
//! dock, the other page of split view), so the page's view fills the window. A page that
//! covers the address field could draw a fake one, so the browser shows its own hint
//! naming the site, Escape always leaves (it never reaches the page), and the page loses
//! the window whenever the browser needs its interface back: a question to ask, another
//! tab, the settings, a warning.
//!
//! Views are hidden with `set_visible(0)`, never sized to 0 (a box layout takes a zero
//! side as "the default size"), and every change runs in a task of its own: CEF can call
//! our handlers from inside the calls that change the window.

use super::*;
use crate::ui::fullscreen as hint;

/// A page that has the whole window, and what it hid, to put back when it leaves.
pub(super) struct PageFullscreen {
    pub(super) tab: TabId,
    /// The window was fullscreen before (the desktop's doing): leaving keeps it so.
    window_was_fullscreen: bool,
    /// The dock's panel and spacer were shown.
    dock_shown: (bool, bool),
    /// The other page of split view, hidden while this one has the window.
    partner: Option<(TabId, BrowserView)>,
    /// The hint, while it shows.
    hint: Option<OverlayController>,
    /// Tells this fullscreen from a later one, so an old hint timer hides nothing.
    generation: u64,
}

/// What the window says at start when this libcef lets pages lock the keyboard.
const KEYBOARD_LOCK_NOTICE: &str = "Pages in fullscreen can lock the keyboard and keep the browser's shortcuts and Ctrl+Shift+L: this build's engine (libcef) lacks the patch that refuses it. Escape still leaves fullscreen.";

/// Says once per start, on standard error and in the window, when this libcef lets
/// pages lock the keyboard: without the keyboard lock patch (ADR 0052), a page that was
/// fullscreen and called `navigator.keyboard.lock()` receives every key but Escape
/// before the browser. What is checked is the patch's marker in libcef
/// (`contents::refuses_keyboard_lock`), not the behaviour itself.
pub(super) fn report_keyboard_lock() {
    if !contents::refuses_keyboard_lock() {
        eprintln!(
            "warning: this libcef lets pages lock the keyboard; a page that was fullscreen can then keep the browser's shortcuts and Ctrl+Shift+L until it unlocks or is left"
        );
        protection_notice(KEYBOARD_LOCK_NOTICE);
    }
}

/// The tab whose page has the window, if any.
pub(super) fn fullscreen_tab(s: &Shell, w: WindowId) -> Option<TabId> {
    s.win(w).fullscreen.as_ref().map(|f| f.tab)
}

wrap_task! {
    struct FullscreenChangedTask {
        browser: Browser,
        fullscreen: bool,
    }

    impl Task {
        fn execute(&self) {
            let Some(tab) = tab_of(&self.browser) else {
                return;
            };
            let Some(w) = with_shell(|s| s.window_of_tab(tab)) else {
                return;
            };
            if self.fullscreen {
                enter(w, tab, &self.browser);
            } else if with_shell(|s| fullscreen_tab(s, w)) == Some(tab) {
                restore_window(w);
            }
        }
    }
}

/// CEF reports that the page in `browser` entered or left fullscreen; the window follows
/// in a task of its own.
pub(super) fn page_fullscreen_changed(browser: &Browser, fullscreen: bool) {
    let mut task = FullscreenChangedTask::new(browser.clone(), fullscreen);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post a page's fullscreen change; the window stays as it is");
        if fullscreen && let Some(host) = browser.host() {
            host.exit_fullscreen(0);
        }
    }
}

/// Gives the window to tab `tab`'s page. A page that is not on screen, or whose tab has a
/// question waiting, or while the settings cover the pages, is sent out of fullscreen
/// instead: it would otherwise hide what the user must see.
fn enter(w: WindowId, tab: TabId, browser: &Browser) {
    let (refused, already) = with_shell(|s| {
        let shown = s.win(w).tabs.active() == Some(tab) || s.win(w).split == Some(tab);
        let refused = !shown
            || s.win(w).settings_open
            || s.prompts.iter().any(|p| p.tab == tab)
            || fullscreen_tab(s, w).is_some_and(|t| t != tab);
        (refused, fullscreen_tab(s, w) == Some(tab))
    });
    if already {
        return;
    }
    if refused {
        if let Some(host) = browser.host() {
            host.exit_fullscreen(0);
        }
        return;
    }
    let (window, ui_view, room, top_bar, dock, partner, divider) = with_shell(|s| {
        let partner_tab = [s.win(w).tabs.active(), s.win(w).split]
            .into_iter()
            .flatten()
            .find(|&t| t != tab);
        let partner = partner_tab.and_then(|t| {
            s.entries
                .get(&t)
                .and_then(|e| e.view.clone())
                .map(|v| (t, v))
        });
        (
            s.win(w).window.clone(),
            s.win(w).ui_view.clone(),
            s.win(w).sidebar_room.clone(),
            s.win(w).top_bar.clone(),
            (s.win(w).dock.panel.clone(), s.win(w).dock.spacer.clone()),
            partner,
            s.win(w).divider.as_ref().map(|(_, o)| o.clone()),
        )
    });
    let Some(window) = window else {
        return;
    };
    let window_was_fullscreen = window.is_fullscreen() == 1;
    let hide = |view: View| {
        let shown = view.is_visible() == 1;
        view.set_visible(0);
        shown
    };
    if let Some(ui_view) = &ui_view {
        hide(View::from(ui_view));
    }
    // The UI view is drawn over the sidebar's room, which holds its width in the row.
    if let Some(room) = &room {
        hide(View::from(room));
    }
    if let Some(bar) = &top_bar {
        hide(View::from(bar));
    }
    let dock_shown = (
        dock.0.map(|p| hide(View::from(&p))).unwrap_or(false),
        dock.1.map(|p| hide(View::from(&p))).unwrap_or(false),
    );
    if let Some((_, view)) = &partner {
        View::from(view).set_visible(0);
        if let Some(frame) = page_frame(&View::from(view)) {
            frame.set_visible(0);
        }
    }
    if let Some(divider) = divider {
        divider.set_visible(0);
    }
    let generation = with_shell(|s| {
        s.fullscreen_generation = s.fullscreen_generation.wrapping_add(1);
        s.win_mut(w).fullscreen = Some(PageFullscreen {
            tab,
            window_was_fullscreen,
            dock_shown,
            partner,
            hint: None,
            generation: s.fullscreen_generation,
        });
        s.fullscreen_generation
    });
    dismiss_menu(w);
    // The page's frame takes no edge either: the page fills the window.
    let page = with_shell(|s| s.entries.get(&tab).and_then(|e| e.view.clone()));
    if let Some(view) = &page {
        set_frame_edge(view, 0);
    }
    if !window_was_fullscreen {
        window.set_fullscreen(1);
    }
    window.layout();
    // No margins and no corners: the page fills the window.
    set_page_margins(w, true);
    // The keys go to the page, not to a hidden view.
    if let Some(view) = &page {
        View::from(view).request_focus();
    }
    show_hint(w, tab, generation);
}

/// Puts back what the page's fullscreen hid and gives the window its size again. Does
/// nothing when no page has the window.
fn restore_window(w: WindowId) {
    let Some(was) = with_shell(|s| s.win_mut(w).fullscreen.take()) else {
        return;
    };
    if let Some(hint) = was.hint {
        hint.destroy();
    }
    let (window, ui_view, room, top_bar, dock, partner_shown) = with_shell(|s| {
        // The other page comes back only if it is still on screen: the user may have
        // switched tabs, which is what ended the fullscreen.
        let partner_shown = was
            .partner
            .as_ref()
            .is_some_and(|(t, _)| s.win(w).tabs.active() == Some(*t) || s.win(w).split == Some(*t));
        (
            s.win(w).window.clone(),
            s.win(w).ui_view.clone(),
            s.win(w).sidebar_room.clone(),
            s.win(w).top_bar.clone(),
            (s.win(w).dock.panel.clone(), s.win(w).dock.spacer.clone()),
            partner_shown,
        )
    });
    if let Some(ui_view) = &ui_view {
        View::from(ui_view).set_visible(1);
    }
    if let Some(room) = &room {
        View::from(room).set_visible(1);
    }
    if let Some(bar) = &top_bar {
        View::from(bar).set_visible(1);
    }
    if let (Some(panel), true) = (&dock.0, was.dock_shown.0) {
        View::from(panel).set_visible(1);
    }
    if let (Some(spacer), true) = (&dock.1, was.dock_shown.1) {
        View::from(spacer).set_visible(1);
    }
    if let Some((_, view)) = &was.partner
        && partner_shown
    {
        View::from(view).set_visible(1);
        if let Some(frame) = page_frame(&View::from(view)) {
            frame.set_visible(1);
        }
    }
    // Its tab may be closing, then there is no page.
    if let Some(view) = with_shell(|s| s.entries.get(&was.tab).and_then(|e| e.view.clone())) {
        set_frame_edge(&view, PAGE_EDGE);
    }
    let Some(window) = window else {
        return;
    };
    if !was.window_was_fullscreen {
        window.set_fullscreen(0);
    }
    window.layout();
    set_page_margins(w, true);
    push_state();
}

wrap_task! {
    struct LeaveFullscreenTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let Some(tab) = with_shell(|s| fullscreen_tab(s, w)) else {
                return;
            };
            // The page learns it left before its view grows back; its tab may be
            // closing, then there is no page.
            let browser = with_shell(|s| s.entries.get(&tab).and_then(|e| e.browser.clone()));
            if let Some(host) = browser.and_then(|b| b.host()) {
                host.exit_fullscreen(1);
            }
            restore_window(w);
        }
    }
}

/// Takes the window back from a page in fullscreen, in a task of its own, because the
/// browser needs its interface: a question, a warning, another tab, the settings. Does
/// nothing when no page has the window.
pub(super) fn leave_fullscreen(w: WindowId) {
    if with_shell(|s| fullscreen_tab(s, w)).is_none() {
        return;
    }
    let mut task = LeaveFullscreenTask::new(w);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post leaving fullscreen; press Escape to leave it");
    }
}

/// Escape pressed in any of the browser's views: leaves fullscreen when a page has the
/// window (the key is then the browser's, never the page's). The hidden views count too:
/// the keyboard focus may stay in one of them. Returns whether it did.
/// Leaves the fullscreen of tab `tab`'s page, if it has its window's. Returns whether
/// it had.
pub(super) fn leave_tab_fullscreen(tab: TabId) -> bool {
    let Some(w) = with_shell(|s| {
        s.window_of_tab(tab)
            .filter(|&w| fullscreen_tab(s, w) == Some(tab))
    }) else {
        return false;
    };
    leave_fullscreen(w);
    true
}

pub(super) fn escape_leaves_fullscreen(w: WindowId) -> bool {
    let leaves = with_shell(|s| fullscreen_tab(s, w)).is_some();
    if leaves {
        leave_fullscreen(w);
    }
    leaves
}

/// The window's own fullscreen ended (the desktop or the user took it back) while a page
/// had it: the page leaves too.
pub(super) fn window_fullscreen_settled(w: WindowId, window: &Window) {
    if window.is_fullscreen() == 0 {
        leave_fullscreen(w);
    }
}

/// Shows the hint over tab `tab`'s page for `hint::HINT_SHOWN_FOR`: a label button in an
/// overlay that cannot take the focus, in the look's surface and text colours.
fn show_hint(w: WindowId, tab: TabId, generation: u64) {
    let (window, url, look) = with_shell(|s| {
        (
            s.win(w).window.clone(),
            s.entries
                .get(&tab)
                .map(|e| e.url.clone())
                .unwrap_or_default(),
            look_of(s),
        )
    });
    let Some(window) = window else {
        return;
    };
    let (background, text) = looks::fullscreen_hint_colours(&look);
    let shown = (|| {
        let mut delegate = HintButtonDelegate::new(background, text);
        let button = label_button_create(
            Some(&mut delegate),
            Some(&CefString::from(hint::hint_text(&url).as_str())),
        )?;
        button.set_ink_drop_enabled(0);
        button.set_font_list(Some(&CefString::from("sans-serif, 14px")));
        button.set_horizontal_alignment(HorizontalAlignment::CENTER);
        paint_hint(&button, background, text);
        let mut view = View::from(&button);
        view.set_insets(Some(&Insets {
            top: 10,
            left: 18,
            bottom: 10,
            right: 18,
        }));
        view.set_focusable(0);
        let wanted = view.preferred_size();
        let overlay = window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)?;
        let client = window.client_area_bounds_in_screen();
        let (x, y, width, height) =
            hint::hint_bounds((client.width, client.height), (wanted.width, wanted.height));
        overlay.set_bounds(Some(&Rect {
            x,
            y,
            width,
            height,
        }));
        overlay.set_visible(1);
        Some(overlay)
    })();
    let Some(overlay) = shown else {
        eprintln!("warning: cannot show the fullscreen hint; Escape still leaves fullscreen");
        return;
    };
    let kept = with_shell(|s| match s.win_mut(w).fullscreen.as_mut() {
        Some(f) if f.generation == generation => {
            f.hint = Some(overlay.clone());
            true
        }
        _ => false,
    });
    if !kept {
        overlay.destroy();
        return;
    }
    let delay = i64::try_from(hint::HINT_SHOWN_FOR.as_millis()).unwrap_or(i64::MAX);
    schedule(HideHintTask::new(w, generation), delay);
}

wrap_task! {
    struct HideHintTask {
        window: WindowId,
        generation: u64,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let hint = with_shell(|s| match s.win_mut(w).fullscreen.as_mut() {
                Some(f) if f.generation == self.generation => f.hint.take(),
                _ => None,
            });
            // Destroyed, not hidden: Chromium hit-tests every overlay on each pointer
            // motion.
            if let Some(hint) = hint {
                hint.destroy();
            }
        }
    }
}

/// Gives the hint its colours in every state, so hovering it changes nothing.
fn paint_hint(button: &LabelButton, background: u32, text: u32) {
    for state in [
        ButtonState::NORMAL,
        ButtonState::HOVERED,
        ButtonState::PRESSED,
        ButtonState::DISABLED,
    ] {
        button.set_text_color(state, text);
    }
    View::from(button).set_background_color(background);
}

// The hint's button; CEF resets view colours when its theme changes.
wrap_button_delegate! {
    struct HintButtonDelegate {
        background: u32,
        text: u32,
    }

    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(button) = view.and_then(|v| v.as_button()).and_then(|b| b.as_label_button()) {
                paint_hint(&button, self.background, self.text);
            }
        }
    }

    impl ButtonDelegate {}
}
