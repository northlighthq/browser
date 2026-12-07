//! The window's arrangement and the page area: which region holds each piece by the
//! layout in use, the pages shown (one, or two in split view), their margins, and
//! where views are in the window.
//!
//! The layout in use (a theme's or the browser's own, ADR 0031) was checked when it was
//! read, so it arranges every combination of the settings into one of the shapes the
//! views draw (`theme::layout::Arrangement`); `apply_layout` (window.rs) applies it.
//!
//! Overlays (corner masks, the divider, the surface) are positioned in window coordinates
//! and do not follow the views under them, so they are placed again whenever the page
//! area's layout changes.

use super::*;
use theme::layout as rules;

/// The values the layout in use reads now: the layout settings and the window's width
/// class (before the window exists, that of the size it is created with).
fn layout_settings(s: &Shell, win: &WindowState) -> rules::Settings {
    let width = win.window.as_ref().map_or(WINDOW_SIZE.width, |w| {
        w.client_area_bounds_in_screen().width
    });
    rules::Settings {
        address_bar: match s.address_bar {
            AddressBar::Sidebar => rules::AddressBar::Sidebar,
            AddressBar::Top => rules::AddressBar::Top,
        },
        sidebar_side: match s.sidebar_side {
            SidebarSide::Left => rules::SidebarSide::Left,
            SidebarSide::Right => rules::SidebarSide::Right,
        },
        compact: s.compact,
        dock_side: match win.dock.setting {
            DockSide::Right => rules::DockSide::Right,
            DockSide::Bottom => rules::DockSide::Bottom,
        },
        width: rules::WidthClass::of(width),
    }
}

/// Arranges the window by the layout in use for the settings and the window's width
/// now, and puts the dock on the side the arrangement gives it. Returns whether the
/// arrangement changed. Nothing is arranged before `open` read the browser's own layout.
pub(super) fn arrange(s: &mut Shell, w: WindowId) -> bool {
    let Some(own) = s.own_layout.as_ref() else {
        return false;
    };
    let Some(win) = s.windows.get(&w) else {
        return false;
    };
    let layout = looks::layout_in_use(&s.themes, &s.theme, own, s.safe_mode);
    let arrangement = match layout.arrange(&layout_settings(s, win)) {
        Ok(arrangement) => arrangement,
        Err(e) => {
            // Not expected: every combination passed the layout's checks when it was read.
            eprintln!("error: the layout cannot arrange the window ({e}); it stays as it was");
            return false;
        }
    };
    let Some(win) = s.windows.get_mut(&w) else {
        return false;
    };
    win.dock.side = match arrangement.dock_side {
        rules::DockSide::Right => DockSide::Right,
        rules::DockSide::Bottom => DockSide::Bottom,
    };
    let changed = win.arrangement.as_ref() != Some(&arrangement);
    win.arrangement = Some(arrangement);
    changed
}

/// The side the sidebar is shown on: the arrangement's, or before the window is
/// arranged, the setting.
pub(super) fn sidebar_side_shown(s: &Shell, w: WindowId) -> SidebarSide {
    match s.win(w).arrangement.as_ref().map(|a| a.sidebar_side) {
        Some(rules::SidebarSide::Left) => SidebarSide::Left,
        Some(rules::SidebarSide::Right) => SidebarSide::Right,
        None => s.sidebar_side,
    }
}

/// How wide the sidebar is when it is not compact, by the layout in use for the other
/// settings now: the width the compact sidebar takes while it peeks.
pub(super) fn wide_sidebar_width(s: &Shell, w: WindowId) -> Option<i32> {
    let own = s.own_layout.as_ref()?;
    let layout = looks::layout_in_use(&s.themes, &s.theme, own, s.safe_mode);
    let settings = rules::Settings {
        compact: false,
        ..layout_settings(s, s.win(w))
    };
    layout
        .arrange(&settings)
        .ok()
        .map(|a| i32::from(a.sidebar.size))
}

/// The address field is in the top bar.
pub(super) fn omnibox_in_top_bar(s: &Shell, w: WindowId) -> bool {
    s.win(w)
        .arrangement
        .as_ref()
        .is_some_and(|a| a.holds(rules::Region::TopBar, rules::Piece::Omnibox))
}

/// Gap between the page and the window edges, so the page sits on the window background.
pub(super) const PAGE_MARGIN: i32 = 8;

/// The margins of the page area: on the side away from the sidebar, at the bottom and,
/// without the top bar, at the top. The sidebar and the top bar bring their own gap.
pub(super) fn page_margins(side: SidebarSide, top_bar: bool) -> surface::Margins {
    let (left, right) = match side {
        SidebarSide::Left => (0, PAGE_MARGIN),
        SidebarSide::Right => (PAGE_MARGIN, 0),
    };
    surface::Margins {
        top: if top_bar { 0 } else { PAGE_MARGIN },
        left,
        bottom: PAGE_MARGIN,
        right,
    }
}

/// The layout of the page area: pages side by side (one at a time, or two in split view
/// with a gap between), inside `margins`.
pub(super) fn page_layout(margins: surface::Margins) -> BoxLayoutSettings {
    BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: PAGE_MARGIN,
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: Insets {
            top: margins.top,
            left: margins.left,
            bottom: margins.bottom,
            right: margins.right,
        },
        ..Default::default()
    }
}

/// The page area's margins without the dock.
pub(super) fn base_margins(s: &Shell, w: WindowId) -> surface::Margins {
    page_margins(sidebar_side_shown(s, w), s.win(w).top_bar.is_some())
}

/// The page area's margins now: none on the side of the dock while it is in the
/// layout, where its splitter makes the gap.
fn margins_now(s: &Shell, w: WindowId) -> surface::Margins {
    let win = s.win(w);
    // A page in fullscreen has the whole window (see `fullscreen`).
    if win.fullscreen.is_some() {
        return surface::Margins {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
    }
    let base = base_margins(s, w);
    if !(win.dock.open || win.dock.motion.is_some()) {
        return base;
    }
    match win.dock.side {
        DockSide::Right => surface::Margins { right: 0, ..base },
        DockSide::Bottom => surface::Margins { bottom: 0, ..base },
    }
}

/// Lays out the pages inside the page area's margins (see `margins_now`): `always`, or
/// only when the margins changed. A box layout's margins are fixed when it is made, so
/// a new one replaces it; flex weights belong to the layout, and `layout_pages` sets
/// them again for the pages on screen.
pub(super) fn set_page_margins(w: WindowId, always: bool) {
    let (content, margins, changed) = with_shell(|s| {
        let margins = margins_now(s, w);
        let win = s.win(w);
        (
            win.content.clone(),
            margins,
            win.dock.margins != Some(margins),
        )
    });
    let Some(content) = content.filter(|_| changed || always) else {
        return;
    };
    if changed {
        match content.set_to_box_layout(Some(&page_layout(margins))) {
            Some(layout) => {
                with_window(w, |win| {
                    win.content_layout = Some(layout);
                    win.dock.margins = Some(margins);
                });
            }
            None => {
                eprintln!("error: cannot set the page layout; the margins stay as they were")
            }
        }
    }
    layout_pages(w);
}

/// Size of the window's contents that the screen shows, in DIP: what menus and cards
/// must fit in (see `surface::visible_size`). Without a display, the whole client area.
pub(super) fn window_size(s: &Shell, w: WindowId) -> Option<(i32, i32)> {
    let window = s.win(w).window.as_ref()?;
    let c = window.client_area_bounds_in_screen();
    let client = surface::Area {
        x: c.x,
        y: c.y,
        width: c.width,
        height: c.height,
    };
    Some(match window.display() {
        Some(display) => {
            let w = display.work_area();
            let work = surface::Area {
                x: w.x,
                y: w.y,
                width: w.width,
                height: w.height,
            };
            surface::visible_size(client, work)
        }
        None => (client.width, client.height),
    })
}

/// Where the window's client area starts on screen, in DIP: the origin of every view
/// and overlay placed in the window. The window's own bounds include the native frame
/// on Windows (title bar and borders), which would shift everything placed from them by
/// the frame's size.
pub(super) fn client_origin(window: &Window) -> Rect {
    window.client_area_bounds_in_screen()
}

/// Where `view` is in the window, in DIP. Taken from screen coordinates, as for the
/// corner masks: `convert_point_to_window` reports (0, 0) for views in CEF 158.
pub(super) fn area_in_window(s: &Shell, w: WindowId, view: &View) -> surface::Area {
    let origin = s
        .win(w)
        .window
        .as_ref()
        .map(client_origin)
        .unwrap_or_default();
    let b = view.bounds_in_screen();
    surface::Area {
        x: b.x - origin.x,
        y: b.y - origin.y,
        width: b.width,
        height: b.height,
    }
}

/// The page views shown now (the active tab, and the split tab in split view), left to
/// right; none while the settings cover the page area.
pub(super) fn visible_pages(w: WindowId) -> Vec<View> {
    let views = with_shell(|s| {
        let win = s.win(w);
        if win.settings_open {
            return Vec::new();
        }
        let shown = [win.tabs.active(), win.split];
        s.entries
            .iter()
            .filter(|(id, _)| shown.contains(&Some(**id)))
            .filter_map(|(_, e)| e.view.clone())
            .collect::<Vec<BrowserView>>()
    });
    let mut pages: Vec<View> = views
        .iter()
        .map(View::from)
        .filter(|v| v.is_visible() == 1)
        .collect();
    pages.sort_by_key(|v| v.bounds_in_screen().x);
    pages
}

/// Lays out the pages: in split view the left one takes the split ratio, the divider
/// sits in the gap between them; then the corner masks follow the pages.
pub(super) fn layout_pages(w: WindowId) {
    let (content, layout, ratio) = with_shell(|s| {
        let win = s.win(w);
        (
            win.content.clone(),
            win.content_layout.clone(),
            win.split_ratio.unwrap_or(0.5),
        )
    });
    let (Some(content), Some(layout)) = (content, layout) else {
        return;
    };
    // Search's sources card, after the pages, hides in split view and fullscreen.
    search_card::fit(w);
    // The pages' frames are the page area's children.
    let mut pages: Vec<View> = visible_pages(w)
        .iter()
        .map(|p| page_frame(p).unwrap_or(p.clone()))
        .collect();
    if let [left, right] = pages.as_mut_slice() {
        // Flex weights out of 1000 split the free width in the ratio.
        let share = (ratio * 1000.0).round() as i32;
        layout.set_flex_for_view(Some(left), share);
        layout.set_flex_for_view(Some(right), 1000 - share);
    } else {
        for page in &mut pages {
            layout.set_flex_for_view(Some(page), 1);
        }
    }
    // Changing a flex weight does not mark the panel for layout; without this the
    // pages keep their widths.
    View::from(&content).invalidate_layout();
    content.layout();
    place_overlays(w);
}

/// Puts the divider in the gap between split pages and the corner masks on the pages
/// and on the dock. Runs after every layout of the page area (see
/// `ContentPanelDelegate`).
fn place_overlays(w: WindowId) {
    let (divider, window) = with_shell(|s| {
        let win = s.win(w);
        (
            win.divider.as_ref().map(|(_, o)| o.clone()),
            win.window.clone(),
        )
    });
    if let (Some(divider), Some(window), [left, right]) =
        (divider, window, visible_pages(w).as_slice())
    {
        let origin = client_origin(&window);
        let (l, r) = (left.bounds_in_screen(), right.bounds_in_screen());
        // Inside the pages' frames (`PAGE_EDGE` around each page): over them, the
        // divider hid the inner edges of both pages.
        divider.set_bounds(Some(&Rect {
            x: l.x + l.width + PAGE_EDGE - origin.x,
            y: l.y - origin.y,
            width: (r.x - (l.x + l.width) - 2 * PAGE_EDGE).max(1),
            height: l.height,
        }));
        divider.set_visible(1);
    }
    place_corner_masks(w);
    place_dock_masks(w);
}

wrap_panel_delegate! {
    pub(super) struct ContentPanelDelegate {
        window: WindowId,
    }

    impl ViewDelegate {
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            place_overlays(self.window);
            // The pages moved or changed size under the surface's snapshots.
            dismiss_menu(self.window);
            refresh_dropdown(self.window);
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
