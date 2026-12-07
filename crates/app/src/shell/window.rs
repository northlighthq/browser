//! The main window: its views, its delegate, and what the desktop sees of it (title, icon,
//! background).
//!
//! The window is a column: the top bar above a row of the sidebar (the UI page's view)
//! and the page column. The layout in use decides the regions' sizes, the sidebar's and
//! the dock's sides and which region holds each piece (`arrange`); applying it only
//! reorders and resizes these views, and the UI page's view is never recreated.

use super::*;

/// The window draws its own title bar (the top bar, with the window buttons) instead of
/// the system's frame. Windows only: there CEF turns the top bar's draggable regions into
/// the title bar's (moving, snapping, double-click to maximize). On Linux the frame stays
/// the compositor's, which also keeps Wayland's server-side decorations.
pub(super) const FRAMELESS: bool = cfg!(windows);

pub(super) const WINDOW_SIZE: Size = Size {
    width: 1280,
    height: 800,
};

/// The smallest a window may be made, in DIP: room for the page's minimum beside the
/// narrowest sidebar and under the lowest top bar a layout may have, with the page's
/// gaps (468 by 348). Small enough for two windows side by side on a 1280 DIP display.
/// Layouts are only checked to leave the page its minimum from 720 by 540
/// (`theme::layout::WidthClass::reference_width`, `REFERENCE_HEIGHT`); below that a
/// wider sidebar or top bar takes room from the page.
pub(super) const MIN_WINDOW_SIZE: Size = Size {
    width: *theme::layout::SIDEBAR_WIDTH.start() as i32
        + theme::layout::PAGE_MIN.0 as i32
        + theme::layout::PAGE_GAPS as i32,
    height: *theme::layout::TOP_BAR_HEIGHT.start() as i32
        + theme::layout::PAGE_MIN.1 as i32
        + theme::layout::PAGE_GAPS as i32,
};

/// The light variant of the theme is shown (see `refresh_look`).
pub(super) static LIGHT_THEME: AtomicBool = AtomicBool::new(false);

/// The window's background behind the pages, as ARGB: the look's `ground`, or a step
/// of the fade towards it (see `fade_ground`). Until the settings are read, the
/// built-in dark theme's.
static GROUND: AtomicU32 = AtomicU32::new(0xFF1C_1C1E);

/// The window background now.
pub(super) fn background() -> u32 {
    GROUND.load(Ordering::Relaxed)
}

/// The theme's hairline, translucent (ARGB), drawn over the ground as the pages' frame.
static HAIRLINE: AtomicU32 = AtomicU32::new(0x12FF_FFFF);

/// The colour of the frame around each page (see `tab_views::frame_page`): the theme's
/// hairline over the current ground, opaque.
pub(super) fn page_edge() -> u32 {
    // Each channel is a mean of two u8 values weighted by the alpha, so it fits in u8.
    let [r, g, b] = argb_colour(HAIRLINE.load(Ordering::Relaxed))
        .over(argb_colour(background()))
        .map(|c| c.round() as u8);
    theme::Rgba { r, g, b, a: 255 }.argb()
}

/// Takes the look's hairline for the pages' frame.
fn store_hairline() {
    if let Some(hairline) =
        with_shell(|s| s.look.as_ref().map(|l| l.colour(theme::Colour::Hairline)))
    {
        HAIRLINE.store(hairline.argb(), Ordering::Relaxed);
    }
}

/// How long a theme switch cross-fades, and its curve: the UI page's (`body.fade` and
/// `--ease` in `ui/src/styles/tokens.css`), so the window's ground and the page corners
/// move with the page.
const THEME_FADE: Duration = Duration::from_millis(240);
const THEME_FADE_CURVE: theme::Curve = theme::Curve([0.2, 0.8, 0.2, 1.0]);
/// One step of the fade: about a frame at 60 Hz.
const FADE_STEP: Duration = Duration::from_millis(16);

/// The fade under way: its start, its two colours, and a number that a newer fade
/// changes, so the steps of an older one stop.
static FADE: Mutex<Option<(Instant, theme::Rgba, theme::Rgba, u64)>> = Mutex::new(None);
static FADE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// The system asks for reduced motion (reported by the UI page): the ground switches
/// at once.
pub(super) static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

/// The system asks for more contrast (reported by the UI page): with
/// `Shell::follow_system_contrast`, the high contrast theme replaces the chosen one.
pub(super) static SYSTEM_CONTRAST: AtomicBool = AtomicBool::new(false);

pub(super) fn argb_colour(argb: u32) -> theme::Rgba {
    let [a, r, g, b] = argb.to_be_bytes();
    theme::Rgba { r, g, b, a }
}

/// Moves the window's ground to `to`: over `THEME_FADE`, or at once with reduced motion.
/// Every native surface that shows the ground is repainted at each step.
pub(super) fn fade_ground(to: theme::Rgba) {
    let from = argb_colour(background());
    let generation = FADE_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    if from == to || REDUCED_MOTION.load(Ordering::Relaxed) {
        GROUND.store(to.argb(), Ordering::Relaxed);
        return repaint_ground();
    }
    match FADE.lock() {
        Ok(mut fade) => *fade = Some((Instant::now(), from, to, generation)),
        Err(_) => {
            eprintln!("warning: the theme fade's state is poisoned; switching at once");
            GROUND.store(to.argb(), Ordering::Relaxed);
            return repaint_ground();
        }
    }
    fade_step(generation);
}

/// Gives the ground the look's colour at once, stopping any fade: at startup, before
/// the window exists.
pub(super) fn snap_ground() {
    store_hairline();
    if let Some(ground) = with_shell(|s| s.look.as_ref().map(|l| l.colour(theme::Colour::Ground))) {
        FADE_GENERATION.fetch_add(1, Ordering::Relaxed);
        GROUND.store(ground.argb(), Ordering::Relaxed);
    }
}

/// One step of the fade `generation`; posts the next until the fade is done.
fn fade_step(generation: u64) {
    let Some((start, from, to)) = FADE.lock().ok().and_then(|fade| match *fade {
        Some((start, from, to, g)) if g == generation => Some((start, from, to)),
        _ => None,
    }) else {
        return;
    };
    let t = start.elapsed().as_secs_f64() / THEME_FADE.as_secs_f64();
    GROUND.store(
        from.mix(to, THEME_FADE_CURVE.y_at(t)).argb(),
        Ordering::Relaxed,
    );
    repaint_ground();
    if t < 1.0 {
        schedule(FadeStepTask::new(generation), FADE_STEP.as_millis() as i64);
    }
}

wrap_task! {
    struct FadeStepTask {
        generation: u64,
    }

    impl Task {
        fn execute(&self) {
            fade_step(self.generation);
        }
    }
}

/// Fills the native surfaces that show the ground with `background`: the window, the
/// page panels, the page corners and the dock's.
fn repaint_ground() {
    for w in with_shell(|s| s.window_ids()) {
        repaint_window_ground(w);
    }
}

/// Fills window `w`'s native surfaces that show the ground (see `repaint_ground`).
fn repaint_window_ground(w: WindowId) {
    let (window, content, masks) = with_shell(|s| {
        let win = s.win(w);
        (
            win.window.clone(),
            win.content.clone(),
            win.corner_masks.clone(),
        )
    });
    if let Some(window) = window {
        View::from(&window).set_background_color(background());
    }
    if let Some(content) = content {
        View::from(&content).set_background_color(background());
    }
    for mask in masks {
        repaint_mask(&mask.overlay, mask.corner, true);
    }
    repaint_startup_cover(w);
    repaint_divider(w);
    let (panels, dock_masks) = with_shell(|s| {
        let win = s.win(w);
        let d = &win.dock;
        let panels: Vec<View> = [&win.stage, &d.spacer, &d.panel, &d.column]
            .into_iter()
            .filter_map(|p| p.as_ref().map(View::from))
            .collect();
        (panels, d.masks.clone())
    });
    for panel in panels {
        panel.set_background_color(background());
    }
    for (corner, mask) in dock_masks {
        repaint_mask(&mask, corner, false);
    }
    for frame in page_frames() {
        frame.set_background_color(page_edge());
    }
}

/// Resolves the look again after the theme, the overrides or the variant changed, and
/// moves every surface to it: the UI page (pushed state), the native ground with its
/// fade, DevTools' sheet and the PDF viewers'. The caller pushes the state and saves
/// the settings.
pub(super) fn apply_look() {
    refresh_look();
    store_hairline();
    if let Some(ground) = with_shell(|s| s.look.as_ref().map(|l| l.colour(theme::Colour::Ground))) {
        fade_ground(ground);
    }
    let devtools: Vec<Browser> = with_shell(|s| {
        s.entries
            .values()
            .filter_map(|e| e.devtools_browser.clone())
            .collect()
    });
    for browser in &devtools {
        theme_devtools(browser);
        restyle_devtools(browser);
    }
    restyle_pdf_viewers();
}

/// The variant shown now.
pub(super) fn variant() -> theme::Variant {
    if LIGHT_THEME.load(Ordering::Relaxed) {
        theme::Variant::Light
    } else {
        theme::Variant::Dark
    }
}

/// The look the browser draws with now; before the settings are read, the built-in
/// theme's.
pub(super) fn look_of(s: &Shell) -> theme::Look {
    s.look
        .clone()
        .unwrap_or_else(|| theme::builtin::default_look(variant()))
}

/// Resolves the look of the current variant from the chosen theme and the overrides,
/// keeps it in the shell state and reports what could not be used.
pub(super) fn refresh_look() {
    let variant = variant();
    let warnings = with_shell(|s| {
        // The high contrast theme as it is, without the user's overrides, which could
        // take contrast away again; the chosen theme stays chosen.
        let (look, warnings) =
            if SYSTEM_CONTRAST.load(Ordering::Relaxed) && s.follow_system_contrast {
                looks::resolve(
                    &s.themes,
                    theme::builtin::CONTRAST_ID,
                    &Overrides::default(),
                    variant,
                )
            } else {
                looks::resolve(&s.themes, &s.theme, &s.theme_overrides, variant)
            };
        s.look = Some(look);
        warnings
    });
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
}

/// Lays out the window: the sidebar UI view on one side, and the page column (the top
/// bar when shown, above the content panel with the pages) filling the rest. The top
/// bar spans the page column rather than the whole window: the sidebar keeps its full
/// height, moving the sidebar to the other side only reorders the window's two
/// children, and the sidebar view is untouched when the top bar comes or goes.
fn build_window(w: WindowId, window: &mut Window, start: &Start) -> Result<(), String> {
    let horizontal = BoxLayoutSettings {
        horizontal: 1,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let vertical = BoxLayoutSettings {
        horizontal: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    View::from(&*window).set_background_color(background());
    // A column: the top bar (added when the UI page opens it, see `adopt_top_bar`) across
    // the whole width, and below it a row with the sidebar and the pages.
    let window_layout = window
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the window layout")?;
    let row = panel_create(Some(&mut ColumnPanelDelegate::new()))
        .ok_or("cannot create the sidebar and page row")?;
    let layout = row
        .set_to_box_layout(Some(&horizontal))
        .ok_or("cannot set the sidebar and page row's layout")?;
    let mut row_as_view = View::from(&row);
    window.add_child_view(Some(&mut row_as_view));
    window_layout.set_flex_for_view(Some(&mut row_as_view), 1);

    let ui_url = with_shell(|s| s.ui_url.clone());
    let mut extra = dictionary_value_create().ok_or("cannot create the UI marker")?;
    extra.set_bool(Some(&CefString::from(UI_BROWSER_KEY)), 1);
    let mut ui_client = UiClient::new(w);
    let mut ui_delegate = UiViewDelegate::new(w);
    let ui_view = browser_view_create(
        Some(&mut ui_client),
        Some(&CefString::from(ui_url.as_str())),
        Some(&BrowserSettings {
            // Paint the window background until the UI page renders, instead of white.
            background_color: background(),
            // The UI page may write the clipboard without a click of its own, so menu
            // entries such as "Copy link address" work from native menus too, and read it
            // with `execCommand("paste")` for the sidebar's clipboard gesture. The page is
            // a data: URL, not a secure context, so the asynchronous Clipboard API does
            // not exist there, and Chromium hands it the clipboard's contents only while
            // it handles the user's own input. Tabs keep the defaults, which refuse both.
            javascript_access_clipboard: State::ENABLED,
            javascript_dom_paste: State::ENABLED,
            ..Default::default()
        }),
        Some(&mut extra),
        None,
        Some(&mut ui_delegate),
    )
    .ok_or("cannot create the UI view")?;
    // The sidebar's room in the row. The UI view is drawn over it in an overlay (see
    // `adopt_sidebar`): browser views draw above the views around them, so only an
    // overlay can widen over the pages without moving them when the compact sidebar
    // peeks.
    let room = panel_create(Some(&mut SidebarRoomDelegate::new(w)))
        .ok_or("cannot create the sidebar's room")?;
    let mut room_as_view = View::from(&room);
    room_as_view.set_background_color(background());
    row.add_child_view(Some(&mut room_as_view));
    layout.set_flex_for_view(Some(&mut room_as_view), 0);

    let column = panel_create(Some(&mut ColumnPanelDelegate::new()))
        .ok_or("cannot create the page column")?;
    let column_layout = column
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the page column layout")?;
    let mut column_as_view = View::from(&column);
    row.add_child_view(Some(&mut column_as_view));
    layout.set_flex_for_view(Some(&mut column_as_view), 1);

    let mut panel_delegate = ContentPanelDelegate::new(w);
    let content =
        panel_create(Some(&mut panel_delegate)).ok_or("cannot create the content panel")?;
    let side = with_shell(|s| sidebar_side_shown(s, w));
    let margins = page_margins(side, false);
    let content_layout = content
        .set_to_box_layout(Some(&page_layout(margins)))
        .ok_or("cannot set the content layout")?;
    let stage =
        panel_create(Some(&mut StagePanelDelegate::new(w))).ok_or("cannot create the page area")?;
    let stage_layout = stage
        .set_to_box_layout(Some(&horizontal))
        .ok_or("cannot set the page area's layout")?;
    let mut stage_as_view = View::from(&stage);
    stage_as_view.set_background_color(background());
    column.add_child_view(Some(&mut stage_as_view));
    column_layout.set_flex_for_view(Some(&mut stage_as_view), 1);
    let mut content_as_view = View::from(&content);
    content_as_view.set_background_color(background());
    stage.add_child_view(Some(&mut content_as_view));
    stage_layout.set_flex_for_view(Some(&mut content_as_view), 1);
    with_window(w, |win| {
        win.stage = Some(stage.clone());
        win.stage_layout = Some(stage_layout.clone());
    });
    if with_shell(|s| s.throwaway)
        && let Err(e) = create_dock(w, &stage, &stage_layout)
    {
        eprintln!("error: {e}; developer tools are not available");
    }

    with_window(w, |win| {
        win.window = Some(window.clone());
        win.row = Some(row.clone());
        win.sidebar_room = Some(room.clone());
        win.column = Some(column);
        win.content = Some(content);
        win.content_layout = Some(content_layout);
        win.dock.margins = Some(margins);
        win.ui_view = Some(ui_view);
    });
    if side == SidebarSide::Right {
        // -1: the last place.
        row.reorder_child_view(Some(&mut room_as_view), -1);
    }

    if with_shell(|s| s.win(w).dock.panel.is_some()) {
        // The dock's margins follow the page area's.
        set_stage_layout(w);
    }
    match start {
        Start::Url(url) => new_tab(w, url, Open::Normal, None),
        Start::Tabs(ids) => move_tabs_to_window(w, ids, None),
        Start::Restored { plan, .. } => {
            if session_restore::insert(w, plan.clone()) == 0 {
                new_tab(w, NEW_TAB_URL, Open::Normal, None)
            } else {
                Ok(())
            }
        }
    }
}

/// Arranges the window again by the layout in use (see `arrange`) and applies it.
pub(super) fn apply_layout(w: WindowId) {
    let dock_before = with_shell(|s| {
        let before = s.win(w).dock.side;
        arrange(s, w);
        before
    });
    lay_out_window(w, dock_before);
}

/// Arranges every window again (see `apply_layout`): after a setting or the theme that
/// decides the layout changed.
pub(super) fn apply_layout_everywhere() {
    for w in with_shell(|s| s.window_ids()) {
        apply_layout(w);
    }
}

/// Applies the arrangement: the sidebar's side and width, the top bar's height, the
/// dock's side, and the page margins that go with them. `dock_before` is the side the
/// dock was on. The pages and their corners follow in the next layout (see
/// `ContentPanelDelegate`).
fn lay_out_window(w: WindowId, dock_before: DockSide) {
    let (window, row, room, content, top_bar, side) = with_shell(|s| {
        let win = s.win(w);
        (
            win.window.clone(),
            win.row.clone(),
            win.sidebar_room.clone(),
            win.content.clone(),
            win.top_bar.clone(),
            sidebar_side_shown(s, w),
        )
    });
    let (Some(window), Some(row), Some(_)) = (window, row, content) else {
        return;
    };
    if let Some(room) = room {
        let index = match side {
            SidebarSide::Left => 0,
            // -1: the last place.
            SidebarSide::Right => -1,
        };
        let mut view = View::from(&room);
        row.reorder_child_view(Some(&mut view), index);
        // Its preferred width is the arrangement's (see `SidebarRoomDelegate`).
        view.invalidate_layout();
    }
    // The top bar is the window's title bar: always shown (except while a page has the
    // window, see `fullscreen`), with the address field in it or in the sidebar as the
    // arrangement has it. Its preferred height is the arrangement's (see
    // `TopBarViewDelegate`).
    if let Some(bar) = &top_bar {
        let bar = View::from(bar);
        bar.set_visible(i32::from(with_shell(|s| fullscreen_tab(s, w)).is_none()));
        bar.invalidate_layout();
    }
    window.layout();
    set_page_margins(w, true);
    let (dock, dock_now) = with_shell(|s| (s.win(w).dock.panel.is_some(), s.win(w).dock.side));
    if dock {
        // The dock's margins follow the page area's.
        set_stage_layout(w);
        if dock_now != dock_before {
            arrange_dock(w);
        }
    }
}

/// Arranges the window again and applies the arrangement only when it changed: after
/// the window's size changed (a layout that reads the window's width class) or another
/// theme was chosen (a theme's own layout).
pub(super) fn rearrange(w: WindowId) {
    let (changed, dock_before) = with_shell(|s| {
        let before = s.win(w).dock.side;
        (arrange(s, w), before)
    });
    if changed {
        lay_out_window(w, dock_before);
        push_state();
    }
}

/// Arranges every window again where its arrangement changed (see `rearrange`).
pub(super) fn rearrange_everywhere() {
    for w in with_shell(|s| s.window_ids()) {
        rearrange(w);
    }
}

wrap_task! {
    struct RearrangeTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            fit_startup_cover(self.window);
            rearrange(self.window);
            refresh_sidebar_screen(self.window);
        }
    }
}

/// Gives the window the placeholder icon (see `icon`). Without it the desktop shows a
/// generic one, so a failure is only a warning.
pub(super) fn set_app_icon(window: &Window) {
    let Some(mut image) = image_create() else {
        eprintln!("warning: cannot create the window icon");
        return;
    };
    let pixels = icon::empty_square(4, 6, 12);
    // SIZE is a small constant, so it fits in i32.
    let size = icon::SIZE as i32;
    if image.add_bitmap(
        1.0,
        size,
        size,
        ColorType::RGBA_8888,
        AlphaType::POSTMULTIPLIED,
        Some(&pixels),
    ) == 0
    {
        eprintln!("warning: cannot build the window icon");
        return;
    }
    window.set_window_icon(Some(&mut image));
    window.set_window_app_icon(Some(&mut image));
}

fn window_title(page_title: &str) -> String {
    if page_title.is_empty() {
        "Browser".to_string()
    } else {
        page_title.to_string()
    }
}

pub(super) fn set_window_title(w: WindowId, page_title: &str) {
    if let Some(window) = with_shell(|s| s.win(w).window.clone()) {
        window.set_title(Some(&CefString::from(window_title(page_title).as_str())));
    }
}

wrap_window_delegate! {
    pub(super) struct MainWindowDelegate {
        window: WindowId,
        start: Start,
        // Where to place the window (DIP: x, y, width, height); `None`: where the
        // desktop puts it.
        bounds: Option<(i32, i32, i32, i32)>,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            WINDOW_SIZE
        }

        fn minimum_size(&self, _view: Option<&mut View>) -> Size {
            MIN_WINDOW_SIZE
        }

        // CEF resets view colours to the theme whenever the theme changes, including
        // once at startup, so the background is applied here rather than at creation.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else {
                return;
            };
            let first = with_shell(|s| s.windows.len() == 1);
            if let Err(e) = build_window(self.window, window, &self.start) {
                eprintln!("error: {e}");
                if first {
                    quit_message_loop();
                } else {
                    window.close();
                }
                return;
            }
            set_app_icon(window);
            add_startup_cover(self.window, window);
            window.show();
            // Below the overlays added after it (corner masks, surface, divider).
            if let Err(e) = adopt_sidebar(self.window, window) {
                eprintln!("error: {e}");
                if first {
                    quit_message_loop();
                } else {
                    window.close();
                }
                return;
            }
            if let Err(e) = add_corner_masks(self.window, window) {
                eprintln!("warning: {e}; the page keeps square corners");
            }
            // The first-run flow takes the settings' place over the first window. After
            // the corner masks, which the settings hide.
            if first && !with_shell(|s| s.onboarded) {
                show_settings(self.window, true);
            }
            // The addresses the browser's start named, once there is a window to ask in.
            if first {
                first_window_ready();
            }
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            let w = self.window;
            remove_startup_cover(w);
            // Another window stays open: this one closes alone, with its tabs. Windows
            // already closing do not count, so that two windows closing together still
            // end the browser through the last one.
            let others = with_shell(|s| {
                !s.closing
                    && !s.quitting
                    && s.windows
                        .iter()
                        .any(|(&other, win)| other != w && !win.closing)
            });
            if others {
                return i32::from(close_one_window(w));
            }
            // Protected containers' cookies and tabs are sealed first, while their
            // browsers and contexts still exist; the window is closed again then.
            if passwords::seal_before_exit(w) {
                return 0;
            }
            // The open tabs' last session, while every tab still exists.
            session_restore::window_closing();
            // Close every browser first; the window goes away with the message loop
            // once the last browser reports `on_before_close`.
            let browsers = with_shell(|s| {
                s.closing = true;
                let mut all: Vec<Browser> = s.entries.values().filter_map(|e| e.browser.clone()).collect();
                all.extend(s.entries.values().filter_map(|e| e.devtools_browser.clone()));
                for win in s.windows.values_mut() {
                    win.closing = true;
                    all.extend(win.ui_browser.clone());
                    all.extend(win.divider_browser.clone());
                    all.extend(win.dock.header_browser.clone());
                    all.extend(win.dock.splitter_browser.clone());
                    all.extend(win.top_bar_browser.clone());
                    all.extend(win.surface_browser.clone());
                    all.extend(win.search_card_browser.clone());
                    // Its DevTools observers are CEF objects: released here, not after
                    // CEF shut down with the thread-local shell.
                    win.surface_use = None;
                }
                s.devtools_styles.clear();
                all
            });
            let mut browsers = browsers;
            browsers.extend(popup_browsers());
            if browsers.is_empty() {
                return 1;
            }
            for browser in browsers {
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
            }
            0
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            window_destroyed(self.window);
        }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            // An empty rectangle: the preferred size, placed by the desktop.
            self.bounds
                .map(|(x, y, width, height)| Rect { x, y, width, height })
                .unwrap_or_default()
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            i32::from(FRAMELESS)
        }

        // Posted: the layout it may cause changes the window's views, which is not done
        // from inside CEF's own bounds notification.
        fn on_window_bounds_changed(&self, _window: Option<&mut Window>, _new_bounds: Option<&Rect>) {
            let mut task = RearrangeTask::new(self.window);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule arranging the window for its new size");
            }
        }

        // The desktop may end the window's fullscreen while a page has it.
        fn on_window_fullscreen_transition(&self, window: Option<&mut Window>, is_completed: i32) {
            if let Some(window) = window.filter(|_| is_completed == 1) {
                window_fullscreen_settled(self.window, window);
            }
        }

        fn on_window_activation_changed(&self, _window: Option<&mut Window>, active: i32) {
            if active == 1 {
                with_shell(|s| s.focused = self.window);
                emit(EventKind::WindowFocused, || Event::WindowFocused {});
            } else {
                emit(EventKind::WindowBlurred, || Event::WindowBlurred {});
            }
        }

        // The cef crate's defaults return 0 for these, which made the window fixed-size:
        // no resizing, no maximize, and tiling compositors floated it.
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        // The Wayland app id and X11 class, which compositors use for window rules,
        // icons and .desktop file matching; without them the window has none.
        fn linux_window_properties(
            &self,
            _window: Option<&mut Window>,
            properties: Option<&mut LinuxWindowProperties>,
        ) -> i32 {
            let Some(properties) = properties else {
                return 0;
            };
            properties.wayland_app_id = string_for_cef(crate::system::profile::APP_DIR_NAME);
            properties.wm_class_class = string_for_cef(crate::system::profile::APP_DIR_NAME);
            properties.wm_class_name = string_for_cef(crate::system::profile::APP_DIR_NAME);
            1
        }
    }
}

/// A string to write into a structure CEF owns (an out parameter), which CEF frees.
///
/// The cef crate copies only borrowed strings back into such structures: a string made
/// with `CefString::from(&str)` arrives empty, and a clone of it is freed twice. This one
/// is allocated by CEF's string functions with a destructor CEF calls itself.
fn string_for_cef(value: &str) -> CefString {
    // SAFETY: an all-zero `cef_string_t` is the empty string with no buffer.
    let mut raw: sys::cef_string_t = unsafe { std::mem::zeroed() };
    // SAFETY: `value` is valid UTF-8 of the given length and `raw` an empty string; on
    // failure `raw` stays empty, which CEF treats as unset.
    unsafe { sys::cef_string_utf8_to_utf16(value.as_ptr().cast(), value.len(), &mut raw) };
    CefString::from(raw)
}

// The page column: holds the top bar and the content panel, and paints nothing itself.
wrap_panel_delegate! {
    struct ColumnPanelDelegate {}

    impl ViewDelegate {}

    impl PanelDelegate {}
}

wrap_panel_delegate! {
    struct SidebarRoomDelegate {
        window: WindowId,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let w = self.window;
            let (sidebar, open, window) = with_shell(|s| (sidebar_width(s, w), s.win(w).settings_open, s.win(w).window.clone()));
            let width = match window {
                // The settings cover the page area (see `show_settings`).
                Some(window) if open => View::from(&window).size().width,
                // The arrangement's sidebar, or on its way there (see `set_compact`). It
                // exists before the window (see `open`); without one, 0 asks for the
                // view's own size.
                _ => sidebar.unwrap_or(0),
            };
            Size { width, height: WINDOW_SIZE.height }
        }

        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            place_sidebar(self.window);
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

/// Puts the UI view in its overlay over the sidebar's room. Done once the window is
/// shown, before the other overlays, which are drawn above it.
fn adopt_sidebar(w: WindowId, window: &Window) -> Result<(), String> {
    let ui_view = with_shell(|s| s.win(w).ui_view.clone()).ok_or("the UI view is missing")?;
    let overlay = window
        .add_overlay_view(Some(&mut View::from(&ui_view)), DockingMode::CUSTOM, 1)
        .ok_or("cannot put the browser UI over the window")?;
    with_window(w, |win| win.sidebar_overlay = Some(overlay.clone()));
    place_sidebar(w);
    overlay.set_visible(1);
    Ok(())
}

/// Tells window `w`'s UI page the window's new place and size on the screen (its
/// `screenX` and `outerWidth`, which the sidebar's tab drags compare with where they
/// were let go). A page in an overlay learns them only when the overlay's own bounds
/// change, which a window that changed only its width does not do: the overlay is
/// sized one DIP narrower and back.
fn refresh_sidebar_screen(w: WindowId) {
    let Some(overlay) = with_shell(|s| s.win(w).sidebar_overlay.clone()) else {
        return;
    };
    let bounds = overlay.bounds();
    if bounds.width < 2 {
        return;
    }
    overlay.set_bounds(Some(&Rect {
        width: bounds.width - 1,
        ..bounds
    }));
    overlay.set_bounds(Some(&bounds));
}

/// Puts window `w`'s UI view's overlay over the sidebar's room, as wide as a wide
/// sidebar while the compact one peeks, on the side of the room that faces the pages.
pub(super) fn place_sidebar(w: WindowId) {
    let Some((overlay, room, window, peek, side)) = with_shell(|s| {
        let win = s.win(w);
        Some((
            win.sidebar_overlay.clone()?,
            win.sidebar_room.clone()?,
            win.window.clone()?,
            (win.peek_shown > 0.0)
                .then(|| wide_sidebar_width(s, w).map(|wide| (wide, win.peek_shown)))
                .flatten(),
            sidebar_side_shown(s, w),
        ))
    }) else {
        return;
    };
    let origin = client_origin(&window);
    let b = View::from(&room).bounds_in_screen();
    // Between two widths that fit in u16, so the cast cannot overflow.
    let width = peek.map_or(b.width, |(wide, shown)| {
        b.width + (f64::from((wide - b.width).max(0)) * shown).round() as i32
    });
    let x = match side {
        SidebarSide::Left => b.x - origin.x,
        SidebarSide::Right => b.x - origin.x + b.width - width,
    };
    overlay.set_bounds(Some(&Rect {
        x,
        y: b.y - origin.y,
        width,
        height: b.height,
    }));
}
