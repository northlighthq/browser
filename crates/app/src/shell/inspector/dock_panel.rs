//! The dock's views in the stage after the pages: a spacer, the splitter, the header and
//! the tools, laid out along the dock's side, and the dock's motion as it slides in and out.
//!
//! The pages keep their size while the dock moves: the spacer takes the room the dock does
//! not take yet. Each motion step is placed by the time elapsed, so a late step skips ahead
//! instead of slowing the motion down.

use super::*;

/// Height of the dock's header (its name, tools and buttons), in DIP: the height of
/// `.dock-header` in `ui/src/styles/dock.css`.
pub(in crate::shell) const DOCK_HEADER_HEIGHT: i32 = 36;

/// Interval of the dock's motion steps, in ms. Each step is placed by the time elapsed,
/// so a late step skips ahead instead of slowing the motion down.
const DOCK_STEP_MS: i64 = 8;

/// How long the splitter rests before its new position is saved, in ms.
const DOCK_SAVE_MS: i64 = 400;

/// The dock (see `dock`): built after the pages in the stage on throwaway profiles,
/// hidden until DevTools open. It holds the splitter, the header and the DevTools of
/// one tab.
#[derive(Default)]
pub(in crate::shell) struct Dock {
    /// Before the dock: it takes the room the dock does not take yet (or any more)
    /// while it moves, so the pages keep their size.
    pub(in crate::shell) spacer: Option<Panel>,
    /// The splitter beside (or above) the column; its layout follows the side.
    pub(in crate::shell) panel: Option<Panel>,
    pub(super) panel_layout: Option<BoxLayout>,
    /// The header above the tools.
    pub(in crate::shell) column: Option<Panel>,
    pub(super) column_layout: Option<BoxLayout>,
    /// The header and the splitter: windows the UI page opens and draws into, like the
    /// top bar (see `adopt_dock_part`).
    pub(in crate::shell) header: Option<BrowserView>,
    pub(in crate::shell) header_browser: Option<Browser>,
    pub(in crate::shell) header_request: Option<i32>,
    pub(in crate::shell) splitter: Option<BrowserView>,
    pub(in crate::shell) splitter_browser: Option<Browser>,
    pub(in crate::shell) splitter_request: Option<i32>,
    /// Where the dock is shown: the `dock_side` setting as the layout in use places it
    /// (see `arrange`).
    pub(in crate::shell) side: DockSide,
    /// The `dock_side` setting.
    pub(in crate::shell) setting: DockSide,
    /// The share of the room the dock takes on each side, in permille (see `dock`).
    pub(in crate::shell) share_right: u32,
    pub(in crate::shell) share_bottom: u32,
    /// The pages keep room for the dock: the active tab's DevTools are on screen.
    pub(in crate::shell) open: bool,
    /// How much of the dock is on screen, from 0 to 1.
    shown: f64,
    pub(in crate::shell) motion: Option<Motion>,
    /// The page margins in use, with the room for the dock while it is open.
    pub(in crate::shell) margins: Option<surface::Margins>,
    /// The dock's length at rest along the stage's axis, without its outer margin
    /// (see `measure_dock`).
    rest: Option<i32>,
    /// Masks for the bottom corners of the tools; the header rounds its own top ones.
    /// Like the page masks, only their overlay controllers are kept.
    pub(in crate::shell) masks: Vec<(Corner, OverlayController)>,
    /// Counts drags of the splitter, so that only the last one is saved.
    saves: u64,
    /// DevTools of closed tabs, until their browser has closed.
    pub(in crate::shell) closing: Vec<(Option<Browser>, BrowserView)>,
}

impl Dock {
    fn share(&self) -> u32 {
        match self.side {
            DockSide::Right => self.share_right,
            DockSide::Bottom => self.share_bottom,
        }
    }
}

/// The dock sliding in or out.
pub(in crate::shell) struct Motion {
    from: f64,
    to: f64,
    started: Instant,
    duration: Duration,
    /// The tab whose DevTools close once the dock has slid out.
    pub(super) close: Option<TabId>,
}

/// A box layout along `side`'s axis, stretched across it, inside `insets`.
fn dock_layout(side: DockSide, insets: Insets) -> BoxLayoutSettings {
    BoxLayoutSettings {
        horizontal: i32::from(side == DockSide::Right),
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: insets,
        ..Default::default()
    }
}

/// The dock's margins: the page area's own on every side but the one facing the
/// pages, where the splitter is.
fn dock_insets(s: &Shell, w: WindowId) -> Insets {
    let m = base_margins(s, w);
    match s.win(w).dock.side {
        DockSide::Right => Insets {
            top: m.top,
            left: 0,
            bottom: m.bottom,
            right: m.right,
        },
        DockSide::Bottom => Insets {
            top: 0,
            left: m.left,
            bottom: m.bottom,
            right: m.right,
        },
    }
}

/// Builds the dock in the stage after the pages, hidden until DevTools open: a spacer,
/// then the dock with the splitter and the column for the header and the tools.
pub(in crate::shell) fn create_dock(
    w: WindowId,
    stage: &Panel,
    stage_layout: &BoxLayout,
) -> Result<(), String> {
    let side = with_shell(|s| s.win(w).dock.side);
    let spacer =
        panel_create(Some(&mut DockSpacerDelegate::new(w))).ok_or("cannot create the dock")?;
    let panel =
        panel_create(Some(&mut DockPanelDelegate::new(w))).ok_or("cannot create the dock")?;
    let panel_layout = panel
        .set_to_box_layout(Some(&dock_layout(side, Insets::default())))
        .ok_or("cannot set the dock's layout")?;
    let column =
        panel_create(Some(&mut GroundPanelDelegate::new())).ok_or("cannot create the dock")?;
    let column_layout = column
        .set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 0,
            cross_axis_alignment: AxisAlignment::STRETCH,
            ..Default::default()
        }))
        .ok_or("cannot set the dock's layout")?;
    let mut column_view = View::from(&column);
    panel.add_child_view(Some(&mut column_view));
    panel_layout.set_flex_for_view(Some(&mut column_view), 1);
    for view in [View::from(&spacer), View::from(&panel)] {
        let mut view = view;
        view.set_visible(0);
        stage.add_child_view(Some(&mut view));
        stage_layout.set_flex_for_view(Some(&mut view), 0);
    }
    for view in [View::from(&spacer), View::from(&panel), column_view] {
        view.set_background_color(background());
    }
    with_shell(|s| {
        s.win_mut(w).dock.spacer = Some(spacer);
        s.win_mut(w).dock.panel = Some(panel);
        s.win_mut(w).dock.panel_layout = Some(panel_layout);
        s.win_mut(w).dock.column = Some(column);
        s.win_mut(w).dock.column_layout = Some(column_layout);
    });
    Ok(())
}

/// Lays the stage out along the dock's side: `[pages][spacer][dock]` in a row for a
/// dock on the right, in a column for one at the bottom. A new box layout forgets the
/// flex weights of the old one, so they are set again.
pub(in crate::shell) fn set_stage_layout(w: WindowId) {
    let (stage, content, spacer, panel, column, splitter, side, insets) = with_shell(|s| {
        (
            s.win(w).stage.clone(),
            s.win(w).content.clone(),
            s.win(w).dock.spacer.clone(),
            s.win(w).dock.panel.clone(),
            s.win(w).dock.column.clone(),
            s.win(w).dock.splitter.clone(),
            s.win(w).dock.side,
            dock_insets(s, w),
        )
    });
    let Some(stage) = stage else { return };
    let settings = BoxLayoutSettings {
        horizontal: i32::from(side == DockSide::Right),
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let Some(stage_layout) = stage.set_to_box_layout(Some(&settings)) else {
        return eprintln!("error: cannot lay out the page area; it stays as it was");
    };
    if let Some(content) = &content {
        stage_layout.set_flex_for_view(Some(&mut View::from(content)), 1);
    }
    for view in [
        spacer.as_ref().map(View::from),
        panel.as_ref().map(View::from),
    ]
    .into_iter()
    .flatten()
    {
        let mut view = view;
        stage_layout.set_flex_for_view(Some(&mut view), 0);
    }
    let panel_layout = panel
        .as_ref()
        .and_then(|p| p.set_to_box_layout(Some(&dock_layout(side, insets))));
    if let (Some(layout), Some(column)) = (&panel_layout, &column) {
        layout.set_flex_for_view(Some(&mut View::from(column)), 1);
        if let Some(splitter) = &splitter {
            layout.set_flex_for_view(Some(&mut View::from(splitter)), 0);
        }
    } else if panel.is_some() {
        eprintln!("error: cannot lay out the dock");
    }
    with_shell(|s| {
        s.win_mut(w).stage_layout = Some(stage_layout);
        s.win_mut(w).dock.panel_layout = panel_layout;
        // Measured again on the new axis.
        s.win_mut(w).dock.rest = None;
    });
    measure_dock(w);
}

/// Measures the dock's size at rest in the stage, and lays the stage out again when it
/// changed (the window or the share changed). Its spacer and the dock take their
/// preferred sizes from it (`DockSpacerDelegate`, `DockPanelDelegate`).
fn measure_dock(w: WindowId) {
    let found = with_shell(|s| {
        let stage = s.win(w).stage.as_ref()?;
        let size = View::from(stage).size();
        let area = surface::Area {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };
        let rest = dock::rest_size(
            area,
            base_margins(s, w),
            s.win(w).dock.side,
            s.win(w).dock.share(),
            PAGE_MARGIN,
        );
        let changed = s.win(w).dock.rest != Some(rest);
        s.win_mut(w).dock.rest = Some(rest);
        changed.then(|| s.win(w).stage.clone()).flatten()
    });
    if let Some(stage) = found {
        relayout_dock(w, &stage);
    }
}

/// Lays the stage out after the spacer's or the dock's preferred size changed. Views
/// caches preferred sizes until the view's layout is invalidated. The spacer and the
/// dock show only while they have a length: CEF reads an empty preferred size as "use
/// the default", which is the view's current size.
fn relayout_dock(w: WindowId, stage: &Panel) {
    let (spacer, panel, content, lengths, in_layout) = with_shell(|s| {
        (
            s.win(w).dock.spacer.clone(),
            s.win(w).dock.panel.clone(),
            s.win(w).content.clone(),
            dock_lengths(s, w),
            s.win(w).dock.open || s.win(w).dock.motion.is_some(),
        )
    });
    for (view, length) in [
        (spacer.as_ref().map(View::from), lengths.0),
        (panel.as_ref().map(View::from), lengths.1),
    ] {
        if let Some(view) = view {
            view.set_visible(i32::from(in_layout && length > 0));
            view.invalidate_layout();
        }
    }
    if let Some(content) = &content {
        View::from(content).invalidate_layout();
    }
    View::from(stage).invalidate_layout();
    stage.layout();
}

/// The spacer's and the dock's lengths along the stage's axis now, the dock's margin on
/// the outer edge included.
fn dock_lengths(s: &Shell, w: WindowId) -> (i32, i32) {
    let (spacer, dock) = dock::split(s.win(w).dock.rest.unwrap_or(0), s.win(w).dock.shown);
    let insets = dock_insets(s, w);
    let outer = match s.win(w).dock.side {
        DockSide::Right => insets.right,
        DockSide::Bottom => insets.bottom,
    };
    (spacer, dock + outer)
}

/// A preferred size `length` long along the stage's axis. The other side is 1, never
/// 0: CEF reads an empty size as "use the default", which is the view's current size.
fn along_dock(s: &Shell, w: WindowId, length: i32) -> Size {
    match s.win(w).dock.side {
        DockSide::Right => Size {
            width: length,
            height: 1,
        },
        DockSide::Bottom => Size {
            width: 1,
            height: length,
        },
    }
}

/// Shows or hides the spacer and the dock, gives the pages their margins, and sets
/// whether DevTools or the header fill the column: while the dock moves, DevTools are
/// hidden and the header draws the whole dock, so that nothing but the header is laid
/// out on a frame of the motion.
pub(in crate::shell) fn arrange_dock(w: WindowId) {
    measure_dock(w);
    let (panel, header, devtools, column_layout, in_layout, moving) = with_shell(|s| {
        let in_layout = s.win(w).dock.open || s.win(w).dock.motion.is_some();
        let devtools = s
            .win(w)
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.devtools.clone());
        (
            s.win(w).dock.panel.clone(),
            s.win(w).dock.header.clone(),
            devtools,
            s.win(w).dock.column_layout.clone(),
            in_layout,
            s.win(w).dock.motion.is_some(),
        )
    });
    if let (Some(layout), Some(header)) = (&column_layout, &header) {
        layout.set_flex_for_view(Some(&mut View::from(header)), i32::from(moving));
    }
    // DevTools show only while their tab is active and the dock is at rest.
    let all = with_shell(|s| {
        s.entries
            .values()
            .filter_map(|e| e.devtools.clone())
            .collect::<Vec<_>>()
    });
    for view in &all {
        let mut view = View::from(view);
        let active = devtools
            .as_ref()
            .is_some_and(|d| View::from(d).is_same(Some(&mut view)) == 1);
        view.set_visible(i32::from(!moving && in_layout && active));
    }
    if let Some(panel) = &panel {
        View::from(panel).invalidate_layout();
    }
    set_page_margins(w, false);
    if let Some(stage) = with_shell(|s| s.win(w).stage.clone()) {
        relayout_dock(w, &stage);
    }
    place_dock_masks(w);
}

/// Puts the masks on the bottom corners of DevTools at rest; hidden while the dock
/// moves, when the header draws the whole dock with its corners.
pub(in crate::shell) fn place_dock_masks(w: WindowId) {
    let (masks, window, devtools) = with_shell(|s| {
        let devtools = s
            .win(w)
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.devtools.clone())
            .filter(|_| {
                s.win(w).dock.open && s.win(w).dock.motion.is_none() && !s.win(w).settings_open
            });
        (
            s.win(w).dock.masks.clone(),
            s.win(w).window.clone(),
            devtools,
        )
    });
    let view = devtools
        .map(|d| View::from(&d))
        .filter(|v| v.is_drawn() == 1);
    let (Some(window), Some(view)) = (window, view) else {
        for (_, mask) in &masks {
            mask.set_visible(0);
        }
        return;
    };
    let origin = client_origin(&window);
    let b = view.bounds_in_screen();
    let area = corners::Area {
        x: b.x - origin.x,
        y: b.y - origin.y,
        width: b.width,
        height: b.height,
    };
    for (corner, mask) in &masks {
        let (x, y) = corners::mask_origin(*corner, area, PAGE_RADIUS);
        mask.set_bounds(Some(&Rect {
            x,
            y,
            width: PAGE_RADIUS,
            height: PAGE_RADIUS,
        }));
        mask.set_visible(1);
    }
}

/// Starts the dock sliding to `to` (1: in, 0: out) from where it is now. `close`: the
/// tab whose DevTools close once the dock is out.
pub(super) fn move_dock(w: WindowId, to: f64, close: Option<TabId>) {
    let start = with_shell(|s| {
        let from = s.win(w).dock.shown;
        let ms = if to > from {
            dock::OPEN_MS
        } else {
            dock::CLOSE_MS
        };
        let running = s.win(w).dock.motion.is_some();
        s.win_mut(w).dock.motion = Some(Motion {
            from,
            to,
            started: Instant::now(),
            duration: Duration::from_millis(ms),
            close,
        });
        !running
    });
    if start {
        arrange_dock(w);
        step_dock(w);
    }
}

/// One step of the dock's motion, at the time elapsed since it started; the next one
/// is scheduled until the motion is over.
fn step_dock(w: WindowId) {
    let (more, ended, close, stage) = with_shell(|s| {
        let stage = s.win(w).stage.clone();
        let Some(motion) = &s.win(w).dock.motion else {
            return (false, false, None, stage);
        };
        let time = motion.started.elapsed().as_secs_f64() / motion.duration.as_secs_f64();
        if time >= 1.0 {
            s.win_mut(w).dock.shown = motion.to;
            let close = s.win_mut(w).dock.motion.take().and_then(|m| m.close);
            return (false, true, close, stage);
        }
        s.win_mut(w).dock.shown = motion.from + (motion.to - motion.from) * dock::spring(time);
        (true, false, None, stage)
    });
    if ended {
        // DevTools come back (or the dock goes) and the pages take any room back.
        arrange_dock(w);
    } else if let Some(stage) = stage {
        relayout_dock(w, &stage);
    }
    if let Some(tab) = close {
        close_devtools(tab);
    }
    if more {
        let mut task = DockStepTask::new(w);
        if post_delayed_task(ThreadId::UI, Some(&mut task), DOCK_STEP_MS) != 1 {
            eprintln!("error: cannot schedule the dock's motion; it stops where it is");
            with_shell(|s| s.win_mut(w).dock.motion = None);
            arrange_dock(w);
        }
    }
}

wrap_task! {
    struct DockStepTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            step_dock(w);
        }
    }
}

/// Shows the active tab's DevTools in the dock, or puts the dock away when the active
/// tab has none, when they are closing or while the settings cover the page area.
/// `slide`: the dock slides in or out (the user opened or closed it) instead of
/// appearing or going at once (another tab became active).
pub(in crate::shell) fn sync_dock(w: WindowId, slide: bool) {
    let (open, was_open, closing) = with_shell(|s| {
        let active = s.win(w).tabs.active();
        let closing = s.win(w).dock.motion.as_ref().and_then(|m| m.close);
        let open = !s.win(w).settings_open
            && closing.is_none_or(|t| Some(t) != active)
            && active.is_some_and(|id| s.entries.get(&id).is_some_and(|e| e.devtools.is_some()));
        let was_open = s.win(w).dock.open;
        s.win_mut(w).dock.open = open;
        (open, was_open, closing)
    });
    if open != was_open && slide {
        move_dock(w, if open { 1.0 } else { 0.0 }, None);
        return;
    }
    if open != was_open {
        with_shell(|s| {
            s.win_mut(w).dock.motion = None;
            s.win_mut(w).dock.shown = if open { 1.0 } else { 0.0 };
        });
        // DevTools that were sliding out close now.
        if let Some(tab) = closing {
            close_devtools(tab);
        }
    }
    arrange_dock(w);
}

/// Moves the dock to where the layout in use places `side`.
pub(in crate::shell) fn set_dock_side(w: WindowId, side: DockSide) {
    with_shell(|s| s.win_mut(w).dock.setting = side);
    apply_layout(w);
}

/// Moves the splitter to the pointer's screen position, kept within the limits of
/// `dock`; `None` puts it back where it starts.
pub(in crate::shell) fn drag_dock(w: WindowId, screen: Option<(i32, i32)>) -> Result<(), String> {
    with_shell(|s| {
        let side = s.win(w).dock.side;
        let share = match screen {
            None => dock::default_share(side),
            Some((x, y)) => {
                let stage = s.win(w).stage.as_ref().ok_or("the window is not ready")?;
                let b = View::from(stage).bounds_in_screen();
                let area = surface::Area {
                    x: b.x,
                    y: b.y,
                    width: b.width,
                    height: b.height,
                };
                dock::share_at((x, y), area, base_margins(s, w), side, PAGE_MARGIN)
            }
        };
        match side {
            DockSide::Right => s.win_mut(w).dock.share_right = share,
            DockSide::Bottom => s.win_mut(w).dock.share_bottom = share,
        }
        Ok::<(), String>(())
    })?;
    measure_dock(w);
    place_dock_masks(w);
    Ok(())
}

/// Saves the settings once the splitter has stopped moving for `DOCK_SAVE_MS`, rather
/// than on every step of a drag.
pub(in crate::shell) fn save_dock_later(w: WindowId) {
    let generation = with_shell(|s| {
        s.win_mut(w).dock.saves += 1;
        s.win(w).dock.saves
    });
    let mut task = SaveDockTask::new(w, generation);
    if post_delayed_task(ThreadId::UI, Some(&mut task), DOCK_SAVE_MS) != 1 {
        eprintln!("error: cannot schedule saving the developer tools' size; it is not kept");
    }
}

wrap_task! {
    struct SaveDockTask {
        window: WindowId,
        generation: u64,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            if with_shell(|s| s.win(w).dock.saves == self.generation) {
                save_settings();
            }
        }
    }
}

// A panel painted in the window colour: the dock's column.
wrap_panel_delegate! {
    struct GroundPanelDelegate {}

    impl ViewDelegate {
        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

// The stage: the pages and the dock after them (see `create_dock`). When its size
// changes, so does the dock's at rest.
wrap_panel_delegate! {
    pub(in crate::shell) struct StagePanelDelegate {
        window: WindowId,
    }

    impl ViewDelegate {
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            let w = self.window;
            if with_shell(|s| s.win(w).dock.open || s.win(w).dock.motion.is_some()) {
                measure_dock(w);
            }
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

// The spacer before the dock: what the dock does not take of its room at rest while
// it moves (see `dock::split`).
wrap_panel_delegate! {
    struct DockSpacerDelegate {
        window: WindowId,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let w = self.window;
            with_shell(|s| along_dock(s, w, dock_lengths(s, w).0))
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

// The dock: as long along the stage's axis as it is on screen (see `dock::split`).
wrap_panel_delegate! {
    struct DockPanelDelegate {
        window: WindowId,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let w = self.window;
            with_shell(|s| along_dock(s, w, dock_lengths(s, w).1))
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
