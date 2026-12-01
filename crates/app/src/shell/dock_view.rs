//! The dock of developer tools: its layout, motion, side and splitter.

use super::*;

// ---------------------------------------------------------------------------
// The dock: developer tools beside or below the pages (see `dock`)
// ---------------------------------------------------------------------------

/// A box layout along `side`'s axis, stretched across it, inside `insets`.
pub(super) fn dock_layout(side: DockSide, insets: Insets) -> BoxLayoutSettings {
    BoxLayoutSettings {
        horizontal: i32::from(side == DockSide::Right),
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: insets,
        ..Default::default()
    }
}

/// The dock's margins: the page area's own on every side but the one facing the
/// pages, where the splitter is.
pub(super) fn dock_insets(s: &Shell) -> Insets {
    let m = base_margins(s);
    match s.dock.side {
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
pub(super) fn create_dock(stage: &Panel, stage_layout: &BoxLayout) -> Result<(), String> {
    let side = with_shell(|s| s.dock.side);
    let spacer =
        panel_create(Some(&mut DockSpacerDelegate::new())).ok_or("cannot create the dock")?;
    let panel =
        panel_create(Some(&mut DockPanelDelegate::new())).ok_or("cannot create the dock")?;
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
        s.dock.spacer = Some(spacer);
        s.dock.panel = Some(panel);
        s.dock.panel_layout = Some(panel_layout);
        s.dock.column = Some(column);
        s.dock.column_layout = Some(column_layout);
    });
    Ok(())
}

/// Lays the stage out along the dock's side: `[pages][spacer][dock]` in a row for a
/// dock on the right, in a column for one at the bottom. A new box layout forgets the
/// flex weights of the old one, so they are set again.
pub(super) fn set_stage_layout() {
    let (stage, content, spacer, panel, column, splitter, side, insets) = with_shell(|s| {
        (
            s.stage.clone(),
            s.content.clone(),
            s.dock.spacer.clone(),
            s.dock.panel.clone(),
            s.dock.column.clone(),
            s.dock.splitter.clone(),
            s.dock.side,
            dock_insets(s),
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
        s.stage_layout = Some(stage_layout);
        s.dock.panel_layout = panel_layout;
        // Measured again on the new axis.
        s.dock.rest = None;
    });
    measure_dock();
}

/// Measures the dock's size at rest in the stage, and lays the stage out again when it
/// changed (the window or the share changed). Its spacer and the dock take their
/// preferred sizes from it (`DockSpacerDelegate`, `DockPanelDelegate`).
pub(super) fn measure_dock() {
    let found = with_shell(|s| {
        let stage = s.stage.as_ref()?;
        let size = View::from(stage).size();
        let area = surface::Area {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };
        let rest = dock::rest_size(
            area,
            base_margins(s),
            s.dock.side,
            s.dock.share(),
            PAGE_MARGIN,
        );
        let changed = s.dock.rest != Some(rest);
        s.dock.rest = Some(rest);
        changed.then(|| s.stage.clone()).flatten()
    });
    if let Some(stage) = found {
        relayout_dock(&stage);
    }
}

/// Lays the stage out after the spacer's or the dock's preferred size changed. Views
/// caches preferred sizes until the view's layout is invalidated. The spacer and the
/// dock show only while they have a length: CEF reads an empty preferred size as "use
/// the default", which is the view's current size.
pub(super) fn relayout_dock(stage: &Panel) {
    let (spacer, panel, content, lengths, in_layout) = with_shell(|s| {
        (
            s.dock.spacer.clone(),
            s.dock.panel.clone(),
            s.content.clone(),
            dock_lengths(s),
            s.dock.open || s.dock.motion.is_some(),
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
pub(super) fn dock_lengths(s: &Shell) -> (i32, i32) {
    let (spacer, dock) = dock::split(s.dock.rest.unwrap_or(0), s.dock.shown);
    let insets = dock_insets(s);
    let outer = match s.dock.side {
        DockSide::Right => insets.right,
        DockSide::Bottom => insets.bottom,
    };
    (spacer, dock + outer)
}

/// A preferred size `length` long along the stage's axis. The other side is 1, never
/// 0: CEF reads an empty size as "use the default", which is the view's current size.
pub(super) fn along_dock(s: &Shell, length: i32) -> Size {
    match s.dock.side {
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
pub(super) fn arrange_dock() {
    measure_dock();
    let (panel, header, devtools, column_layout, in_layout, moving) = with_shell(|s| {
        let in_layout = s.dock.open || s.dock.motion.is_some();
        let devtools = s
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.devtools.clone());
        (
            s.dock.panel.clone(),
            s.dock.header.clone(),
            devtools,
            s.dock.column_layout.clone(),
            in_layout,
            s.dock.motion.is_some(),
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
    set_page_margins(false);
    if let Some(stage) = with_shell(|s| s.stage.clone()) {
        relayout_dock(&stage);
    }
    place_dock_masks();
}

/// Puts the masks on the bottom corners of DevTools at rest; hidden while the dock
/// moves, when the header draws the whole dock with its corners.
pub(super) fn place_dock_masks() {
    let (masks, window, devtools) = with_shell(|s| {
        let devtools = s
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.devtools.clone())
            .filter(|_| s.dock.open && s.dock.motion.is_none() && !s.settings_open);
        (s.dock.masks.clone(), s.window.clone(), devtools)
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
pub(super) fn move_dock(to: f64, close: Option<TabId>) {
    let start = with_shell(|s| {
        let from = s.dock.shown;
        let ms = if to > from {
            dock::OPEN_MS
        } else {
            dock::CLOSE_MS
        };
        let running = s.dock.motion.is_some();
        s.dock.motion = Some(Motion {
            from,
            to,
            started: Instant::now(),
            duration: Duration::from_millis(ms),
            close,
        });
        !running
    });
    if start {
        arrange_dock();
        step_dock();
    }
}

/// One step of the dock's motion, at the time elapsed since it started; the next one
/// is scheduled until the motion is over.
pub(super) fn step_dock() {
    let (more, ended, close, stage) = with_shell(|s| {
        let stage = s.stage.clone();
        let Some(motion) = &s.dock.motion else {
            return (false, false, None, stage);
        };
        let time = motion.started.elapsed().as_secs_f64() / motion.duration.as_secs_f64();
        if time >= 1.0 {
            s.dock.shown = motion.to;
            let close = s.dock.motion.take().and_then(|m| m.close);
            return (false, true, close, stage);
        }
        s.dock.shown = motion.from + (motion.to - motion.from) * dock::spring(time);
        (true, false, None, stage)
    });
    if ended {
        // DevTools come back (or the dock goes) and the pages take any room back.
        arrange_dock();
    } else if let Some(stage) = stage {
        relayout_dock(&stage);
    }
    if let Some(tab) = close {
        close_devtools(tab);
    }
    if more {
        let mut task = DockStepTask::new();
        if post_delayed_task(ThreadId::UI, Some(&mut task), DOCK_STEP_MS) != 1 {
            eprintln!("error: cannot schedule the dock's motion; it stops where it is");
            with_shell(|s| s.dock.motion = None);
            arrange_dock();
        }
    }
}

wrap_task! {
    pub(super) struct DockStepTask {}

    impl Task {
        fn execute(&self) {
            step_dock();
        }
    }
}

/// Shows the active tab's DevTools in the dock, or puts the dock away when the active
/// tab has none, when they are closing or while the settings cover the page area.
/// `slide`: the dock slides in or out (the user opened or closed it) instead of
/// appearing or going at once (another tab became active).
pub(super) fn sync_dock(slide: bool) {
    let (open, was_open, closing) = with_shell(|s| {
        let active = s.tabs.active();
        let closing = s.dock.motion.as_ref().and_then(|m| m.close);
        let open = !s.settings_open
            && closing.is_none_or(|t| Some(t) != active)
            && active.is_some_and(|id| s.entries.get(&id).is_some_and(|e| e.devtools.is_some()));
        let was_open = s.dock.open;
        s.dock.open = open;
        (open, was_open, closing)
    });
    if open != was_open && slide {
        move_dock(if open { 1.0 } else { 0.0 }, None);
        return;
    }
    if open != was_open {
        with_shell(|s| {
            s.dock.motion = None;
            s.dock.shown = if open { 1.0 } else { 0.0 };
        });
        // DevTools that were sliding out close now.
        if let Some(tab) = closing {
            close_devtools(tab);
        }
    }
    arrange_dock();
}

/// Whether developer tools may be used: only on a throwaway profile. On the real
/// profile, anything able to drive DevTools would reach its cookies and storage.
pub(super) fn devtools_allowed() -> Result<(), String> {
    let (throwaway, dock) = with_shell(|s| (s.throwaway, s.dock.panel.is_some()));
    let (notice, reason) = match (throwaway, dock) {
        (true, true) => return Ok(()),
        (true, false) => (
            "Developer tools are not available: their panel could not be built.",
            "developer tools are not available: the dock was not built",
        ),
        (false, _) => (
            "Developer tools are only available on a throwaway profile.",
            "developer tools are only available on a throwaway profile",
        ),
    };
    with_shell(|s| s.notice = Some(notice.into()));
    push_state();
    Err(reason.into())
}

/// Opens DevTools for `tab` in the dock, showing the element at `point` if given. When
/// they are open already, they show that element, and the dock comes back if it was
/// sliding out. Otherwise their connection to the page starts first (`Bridge`), and
/// their view follows once it listens (`devtools_listening`).
pub(super) fn open_devtools(tab: TabId, point: Option<Point>) -> Result<(), String> {
    devtools_allowed()?;
    let state = with_shell(|s| {
        // These DevTools stay if they were about to close.
        if let Some(motion) = &mut s.dock.motion
            && motion.close == Some(tab)
        {
            motion.close = None;
        }
        let entry = s
            .entries
            .get_mut(&tab)
            .ok_or_else(|| format!("no tab {tab}"))?;
        if entry.browser.is_none() {
            return Err("the tab has no page to inspect".to_string());
        }
        Ok(match &mut entry.bridge {
            Some(bridge) => {
                bridge.inspect = point.clone().or(bridge.inspect.take());
                (true, entry.devtools.is_some())
            }
            None => (false, false),
        })
    })?;
    match state {
        // Shown: the element is revealed and the dock comes back.
        (true, true) => {
            reveal_inspected(tab);
            sync_dock(true);
            Ok(())
        }
        // Starting: the element is revealed once they are connected.
        (true, false) => Ok(()),
        (false, _) => {
            ensure_dock_parts();
            start_bridge(tab, point, 1)
        }
    }
}

/// Opens the active tab's DevTools, or closes them when they are on screen.
pub(super) fn toggle_devtools() -> Result<(), String> {
    devtools_allowed()?;
    let (tab, shown) = with_shell(|s| {
        let tab = s.tabs.active();
        let has = tab.is_some_and(|t| s.entries.get(&t).is_some_and(|e| e.devtools.is_some()));
        (tab, has && s.dock.open)
    });
    let tab = tab.ok_or("there is no tab to inspect")?;
    if shown {
        slide_devtools_out();
        Ok(())
    } else {
        open_devtools(tab, None)
    }
}

/// Slides the dock out and closes the active tab's DevTools once it is out.
pub(super) fn slide_devtools_out() {
    let tab = with_shell(|s| {
        let tab = s
            .tabs
            .active()
            .filter(|t| s.entries.get(t).is_some_and(|e| e.devtools.is_some()))?;
        s.dock.open = false;
        Some(tab)
    });
    if let Some(tab) = tab {
        move_dock(0.0, Some(tab));
    }
}

/// Closes `tab`'s DevTools: their connection to the page ends at once, and their view
/// leaves the dock once their browser has closed (`detach_devtools`).
pub(super) fn close_devtools(tab: TabId) {
    let (browser, bridge) = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        Some((
            entry.devtools_browser.clone(),
            entry.bridge.take().map(Bridge::stop),
        ))
    })
    .unwrap_or_default();
    drop(bridge);
    if let Some(host) = browser.and_then(|b| b.host()) {
        host.close_browser(1);
    }
}

/// Takes DevTools whose browser closes out of the dock and their tab's entry.
/// Removing the view is what destroys the browser in CEF Views.
pub(super) fn detach_devtools(browser_id: i32) {
    let is_it = |b: &Option<Browser>| b.as_ref().is_some_and(|b| b.identifier() == browser_id);
    // Applying their appearance ends with them.
    let style = with_shell(|s| s.devtools_styles.remove(&browser_id));
    drop(style);
    let found = with_shell(|s| {
        if let Some(at) = s.dock.closing.iter().position(|(b, _)| is_it(b)) {
            return Some((s.dock.closing.remove(at).1, None));
        }
        let entry = s
            .entries
            .values_mut()
            .find(|e| is_it(&e.devtools_browser))?;
        entry.devtools_browser = None;
        let bridge = entry.bridge.take().map(Bridge::stop);
        Some((entry.devtools.take()?, bridge))
    });
    if let Some((view, bridge)) = found {
        drop(bridge);
        let mut view = View::from(&view);
        if let Some(parent) = view.parent_view().and_then(|p| p.as_panel()) {
            parent.remove_child_view(Some(&mut view));
        }
    }
    if !with_shell(|s| s.closing) {
        sync_dock(false);
        push_state();
    }
}

/// Moves the dock to `side`.
pub(super) fn set_dock_side(side: DockSide) {
    with_shell(|s| s.dock.side = side);
    set_page_margins(false);
    set_stage_layout();
    arrange_dock();
}

/// Moves the splitter to the pointer's screen position, kept within the limits of
/// `dock`; `None` puts it back where it starts.
pub(super) fn drag_dock(screen: Option<(i32, i32)>) -> Result<(), String> {
    with_shell(|s| {
        let side = s.dock.side;
        let share = match screen {
            None => dock::default_share(side),
            Some((x, y)) => {
                let stage = s.stage.as_ref().ok_or("the window is not ready")?;
                let b = View::from(stage).bounds_in_screen();
                let area = surface::Area {
                    x: b.x,
                    y: b.y,
                    width: b.width,
                    height: b.height,
                };
                dock::share_at((x, y), area, base_margins(s), side, PAGE_MARGIN)
            }
        };
        match side {
            DockSide::Right => s.dock.share_right = share,
            DockSide::Bottom => s.dock.share_bottom = share,
        }
        Ok::<(), String>(())
    })?;
    measure_dock();
    place_dock_masks();
    Ok(())
}

/// Saves the settings once the splitter has stopped moving for `DOCK_SAVE_MS`, rather
/// than on every step of a drag.
pub(super) fn save_dock_later() {
    let generation = with_shell(|s| {
        s.dock.saves += 1;
        s.dock.saves
    });
    let mut task = SaveDockTask::new(generation);
    if post_delayed_task(ThreadId::UI, Some(&mut task), DOCK_SAVE_MS) != 1 {
        eprintln!("error: cannot schedule saving the developer tools' size; it is not kept");
    }
}

wrap_task! {
    pub(super) struct SaveDockTask {
        generation: u64,
    }

    impl Task {
        fn execute(&self) {
            if with_shell(|s| s.dock.saves == self.generation) {
                save_settings();
            }
        }
    }
}

/// Asks the UI page to open the dock's header and splitter, once, the first time
/// DevTools open (as for the top bar, see `ensure_top_bar`). Until they arrive the
/// dock shows DevTools alone.
pub(super) fn ensure_dock_parts() {
    let (ui, header, splitter) = with_shell(|s| {
        let d = &s.dock;
        (
            s.ui_browser.clone(),
            d.header.is_none() && d.header_browser.is_none() && d.header_request.is_none(),
            d.splitter.is_none() && d.splitter_browser.is_none() && d.splitter_request.is_none(),
        )
    });
    let Some(ui) = ui else {
        return;
    };
    if header {
        match evaluate_as_gesture(&ui, "openDockHeader()") {
            Ok(id) => with_shell(|s| s.dock.header_request = Some(id)),
            Err(e) => eprintln!("error: cannot ask the browser UI to open the dock's header: {e}"),
        }
    }
    if splitter {
        match evaluate_as_gesture(&ui, "openDockSplitter()") {
            Ok(id) => with_shell(|s| s.dock.splitter_request = Some(id)),
            Err(e) => {
                eprintln!("error: cannot ask the browser UI to open the dock's splitter: {e}")
            }
        }
    }
}

/// Puts the dock's header (above the tools) or splitter (on the edge facing the pages),
/// windows the UI page opened, in the dock. As popups of the UI page they share its
/// renderer and the UI page draws into them, like the top bar.
pub(super) fn adopt_dock_part(popup: &BrowserView, part: Popup) -> Result<(), String> {
    let (parent, layout) = with_shell(|s| match part {
        Popup::DockHeader => (s.dock.column.clone(), s.dock.column_layout.clone()),
        _ => (s.dock.panel.clone(), s.dock.panel_layout.clone()),
    });
    let (Some(parent), Some(layout)) = (parent, layout) else {
        return Err("the dock is not ready".into());
    };
    let mut view = View::from(popup);
    if part == Popup::DockSplitter {
        // Dragged with the pointer only.
        view.set_focusable(0);
    }
    // First: the header above the tools, the splitter before the column.
    parent.add_child_view_at(Some(&mut view), 0);
    layout.set_flex_for_view(Some(&mut view), 0);
    with_shell(|s| match part {
        Popup::DockHeader => s.dock.header = Some(popup.clone()),
        _ => s.dock.splitter = Some(popup.clone()),
    });
    arrange_dock();
    Ok(())
}

/// Creates the divider when split view starts and removes it when it ends. It is a
/// browser (only Views overlays with web content receive mouse input), so it costs a
/// small renderer while split view is on and nothing otherwise.
pub(super) fn sync_divider() {
    let (split, divider, window) =
        with_shell(|s| (s.split.is_some(), s.divider.is_some(), s.window.clone()));
    if split == divider {
        return;
    }
    if !split {
        if let Some((_, overlay)) = with_shell(|s| s.divider.take()) {
            // Destroying the overlay destroys the view and so closes its browser.
            overlay.destroy();
        }
        return;
    }
    let Some(window) = window else {
        return;
    };
    let mut extra = match dictionary_value_create() {
        Some(extra) => extra,
        None => return eprintln!("error: cannot create the divider marker"),
    };
    extra.set_bool(Some(&CefString::from(DIVIDER_KEY)), 1);
    let mut client = DividerClient::new();
    let Some(view) = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(data_url(DIVIDER_HTML).as_str())),
        Some(&BrowserSettings::default()),
        Some(&mut extra),
        None,
        Some(&mut DividerViewDelegate::new()),
    ) else {
        return eprintln!("error: cannot create the split view divider");
    };
    let Some(overlay) =
        window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 0)
    else {
        return eprintln!("error: cannot add the split view divider");
    };
    with_shell(|s| s.divider = Some((view, overlay)));
    // Overlays added later are drawn above: menus go over the divider.
    restack_surface();
}

/// Moves the split to the pointer's screen position, kept within `MIN_SPLIT` of either
/// side; `None` puts it back in the middle.
pub(super) fn drag_split(screen_x: Option<i32>) -> Result<(), String> {
    let (content, side) = with_shell(|s| (s.content.clone(), s.sidebar_side));
    let content = content.ok_or("the window is not ready")?;
    let area = View::from(&content).bounds_in_screen();
    let usable = (area.width - 2 * PAGE_MARGIN).max(1);
    // The page margin on the left: none next to a sidebar on the left.
    let inset = match side {
        SidebarSide::Left => 0,
        SidebarSide::Right => PAGE_MARGIN,
    };
    let ratio = screen_x.map(|x| {
        (f64::from(x - area.x - inset - PAGE_MARGIN) / f64::from(usable))
            .clamp(MIN_SPLIT, 1.0 - MIN_SPLIT)
    });
    with_shell(|s| s.split_ratio = ratio);
    layout_pages();
    Ok(())
}
