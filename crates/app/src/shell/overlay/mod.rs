//! The surface: a browser view the UI page opens over the whole window and draws menus,
//! address-bar suggestions and site cards on, so they can reach over the pages.
//!
//! A page view cannot be drawn over by another view's contents, so while the surface is in
//! use it shows snapshots of the views it covers (see `snapshots`), and between uses it
//! rests, one pixel large, in the window's corner. Each use has a token; answers from the
//! UI page for an older use are dropped.

use super::*;

mod dropdown;
mod snapshots;
mod veil;
pub(super) use dropdown::*;
pub(super) use snapshots::*;
pub(super) use veil::*;

/// Window name of the surface the UI page draws menus and dropdowns into over the
/// window (see `adopt_surface`).
pub(super) const SURFACE_NAME: &str = "browser-surface";

/// Asks the UI page to open the surface it draws menus and dropdowns on, once, as soon
/// as it is ready, so that no menu waits for a window to open (see `adopt_surface`).
pub(super) fn ensure_surface(w: WindowId) {
    let (ui, needed) = with_shell(|s| {
        let needed = s.win(w).surface_browser.is_none()
            && s.win(w).surface.is_none()
            && s.win(w).surface_request.is_none();
        (s.win(w).ui_browser.clone(), needed)
    });
    let Some(ui) = ui.filter(|_| needed) else {
        return;
    };
    match evaluate_as_gesture(&ui, "openSurface()") {
        Ok(id) => with_shell(|s| s.win_mut(w).surface_request = Some(id)),
        Err(e) => eprintln!(
            "warning: cannot ask the browser UI to open its menu surface: {e}; menus are native"
        ),
    }
}

/// Puts the surface the UI page opened (`window.open`, allowed only for it by
/// `UiLifeSpanHandler::on_before_popup`) in an overlay over the window, hidden until a
/// menu or dropdown is shown. As a popup of the UI page it shares the UI's renderer
/// process, and the UI page draws into its document directly. Browser views cannot be
/// transparent, so what the surface covers is painted under the menu from snapshots.
pub(super) fn adopt_surface(w: WindowId, popup: &BrowserView) -> Result<(), String> {
    let window = with_shell(|s| s.win(w).window.clone()).ok_or("the window is not ready")?;
    let overlay = window
        .add_overlay_view(Some(&mut View::from(popup)), DockingMode::CUSTOM, 1)
        .ok_or("cannot add the surface overlay")?;
    overlay.set_bounds(Some(&RESTING));
    overlay.set_visible(1);
    // Out of the focus order until a menu takes the focus (`show_surface`).
    if let Some(view) = overlay.contents_view() {
        view.set_focusable(0);
    }
    with_shell(|s| s.win_mut(w).surface = Some(overlay));
    add_veil(w, &window);
    Ok(())
}

/// Where the surface rests between uses: one pixel in the window's top left corner, on
/// the sidebar's or the top bar's margin, in the window background colour that its
/// empty page has too. It stays there while the UI page draws the next use into it and
/// moves only to be shown (`show_surface`).
///
/// It is never outside the window: CEF 158 hit-tests a visible overlay there as if it
/// sat at the window's top left, at the size its page last had, so the sidebar under
/// that rectangle took no clicks. Nor is it hidden: showing an overlay that can take the
/// focus takes it. And CEF clips an overlay to the window, so its page has its size only
/// once it is on the window; the veil (`show_veil`) covers the frames until then.
const RESTING: Rect = Rect {
    x: 0,
    y: 0,
    width: 1,
    height: 1,
};

/// Longest wait for the UI page's closing animation before the surface is put away.
pub(super) const SURFACE_RELEASE_MS: i64 = 400;

/// How far from a menu's anchor views are captured, in DIP: a menu is at most 320 DIP
/// wide (`max-width` in `ui/src/styles/surface.css`) and may be moved left by its width
/// to fit; a submenu on either side doubles that.
pub(super) const MENU_REACH: i32 = 320;

pub(super) const MENU_REACH_WITH_SUBMENUS: i32 = 2 * 320;

/// Where a menu was opened from, to give the keyboard focus back to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Opener {
    Ui,
    TopBar,
    Tab(TabId),
    Divider,
}

/// What the surface shows now: one menu or the address-bar suggestions.
pub(super) struct SurfaceUse {
    pub(super) token: u32,
    /// The address-bar suggestions rather than a menu.
    pub(super) dropdown: bool,
    /// The keyboard focus stays where it is (a text field's menu, the suggestions):
    /// the surface refuses it (`SurfaceFocusHandler`).
    keep_focus: bool,
    /// Where it goes in the window, once known (menus: once the UI page measured them).
    pub(super) cover: Option<surface::Area>,
    pub(super) panels: Vec<UiPanel>,
    /// A menu's panels where the browser placed them in the window, the root first; the
    /// cover holds the root and the submenus open now (`open_menu_panels`).
    pub(super) menu_panels: Vec<(Vec<u32>, surface::Placed)>,
    /// Snapshots of the views below, in the order they are painted.
    pieces: Vec<Piece>,
    captures: Vec<Capture>,
    /// Observers of finished captures, released with the use (not from inside their
    /// own callback).
    finished: Vec<Registration>,
    /// Scroll positions of the pages a menu covers, watched while it is open.
    probes: Vec<ScrollProbe>,
    /// The surface's contents were sent and have not changed since.
    sent: bool,
    /// The finished snapshots were sent too (the contents go first, without them).
    backdrop_sent: bool,
    /// On the window (moved in by `show_surface`); it then changes size in place.
    on_window: bool,
    started: Instant,
    /// The view that had the keyboard focus when this use took it, which gets it back
    /// when the use ends (`end_surface`).
    focus_back: Option<Opener>,
}

/// A panel's place on the surface, relative to the surface (DIP).
#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPanel {
    /// Submenu rows from the root down; empty for the root (or the suggestions).
    pub(super) path: Vec<u32>,
    pub(super) x: i32,
    pub(super) y: i32,
    /// The size the browser placed the panel for (the UI page's last measure of it).
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) from_right: bool,
    pub(super) from_bottom: bool,
}

/// What the UI page draws on the surface: its place in the window, the panels on it,
/// and the snapshots of what it covers. Pixels of pages reach the UI page this way, in
/// memory only: they are never logged or written anywhere, and the UI page drops them
/// when the surface is put away.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiSurface<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"surface\""))]
    kind: &'static str,
    token: u32,
    dropdown: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    panels: &'a [UiPanel],
    /// Empty when the snapshots sent before still apply (the suggestions changed size).
    pieces: Vec<UiPiece<'a>>,
    /// The window's size, in DIP.
    window_width: i32,
    window_height: i32,
}

/// Starts using the surface for a menu or the suggestions: snapshots of the views
/// within `reach` are requested at once, so they are on their way while the UI page
/// measures what it draws. `false` when there is no surface.
pub(super) fn begin_surface(
    w: WindowId,
    token: u32,
    dropdown: bool,
    keep_focus: bool,
    reach: surface::Area,
) -> bool {
    let views = with_shell(|s| {
        if s.win(w).surface.is_none() || s.win(w).surface_browser.is_none() {
            return None;
        }
        Some(covered_views(s, w))
    });
    let Some(views) = views else {
        return false;
    };
    // The same use takes new snapshots in place (the suggestions, while they show).
    let renew = with_shell(|s| {
        s.win(w)
            .surface_use
            .as_ref()
            .is_some_and(|u| u.token == token)
    });
    if !renew {
        // A plugin modal on the surface is closed, and its plugin told.
        plugin_widgets::dismiss_modal(w);
        // An upload menu on the surface is closed, and its page's request cancelled.
        surface_taken(w, token);
        end_surface(w);
    }
    let scale = with_shell(|s| s.win(w).window.as_ref().and_then(|w| w.display()))
        .map(|d| d.device_scale_factor())
        .unwrap_or(1.0);
    let mut pieces = Vec::new();
    let mut captures = Vec::new();
    for (area, browser, rounded) in views {
        if area.intersect(&reach).is_none() {
            continue;
        }
        let index = pieces.len();
        pieces.push(Piece {
            area,
            rounded,
            image: None,
            failed: false,
            scale,
        });
        match capture(w, &browser) {
            Ok((message, registration)) => captures.push(Capture {
                browser_id: browser.identifier(),
                message,
                piece: index,
                registration,
            }),
            Err(e) => {
                eprintln!(
                    "warning: cannot take a snapshot under the menu: {e}; its edge there is drawn plain"
                );
                pieces[index].failed = true;
            }
        }
    }
    let pending = !captures.is_empty();
    with_shell(|s| {
        match s
            .win_mut(w)
            .surface_use
            .as_mut()
            .filter(|u| u.token == token)
        {
            Some(usage) => {
                usage.pieces = pieces;
                let old = std::mem::replace(&mut usage.captures, captures);
                usage
                    .finished
                    .extend(old.into_iter().map(|c| c.registration));
                usage.sent = false;
                usage.backdrop_sent = false;
                usage.started = Instant::now();
            }
            None => {
                s.win_mut(w).surface_use = Some(SurfaceUse {
                    token,
                    dropdown,
                    keep_focus,
                    cover: None,
                    panels: Vec::new(),
                    menu_panels: Vec::new(),
                    pieces,
                    captures,
                    finished: Vec::new(),
                    probes: Vec::new(),
                    sent: false,
                    backdrop_sent: false,
                    on_window: false,
                    started: Instant::now(),
                    focus_back: None,
                });
            }
        }
    });
    if pending {
        schedule(PokeTask::new(w, token), SNAPSHOT_POKE_MS);
        schedule(SnapshotDeadlineTask::new(w, token), SNAPSHOT_DEADLINE_MS);
    }
    true
}

/// Sends the surface's contents to the UI page once its place is known, and again with
/// the snapshots once they are in.
pub(super) fn send_surface(w: WindowId) {
    let message = with_shell(|s| {
        let (window_width, window_height) = window_size(s, w).unwrap_or_default();
        let usage = s.win_mut(w).surface_use.as_mut()?;
        let cover = usage.cover?;
        // The surface is shown at once: the panels cover it, but for their corners and
        // an open submenu's neighbourhood, and the snapshots follow when they arrive.
        let complete = usage.captures.is_empty();
        let include = !usage.sent || (complete && !usage.backdrop_sent);
        if include && complete {
            usage.backdrop_sent = true;
        }
        let pieces = if !include {
            Vec::new()
        } else {
            usage
                .pieces
                .iter()
                .map(|p| UiPiece {
                    x: p.area.x,
                    y: p.area.y,
                    width: p.area.width,
                    height: p.area.height,
                    rounded: p.rounded,
                    image: p.image.as_deref(),
                })
                .collect()
        };
        let json = serde_json::to_string(&UiSurface {
            kind: "surface",
            token: usage.token,
            dropdown: usage.dropdown,
            x: cover.x,
            y: cover.y,
            width: cover.width,
            height: cover.height,
            panels: &usage.panels,
            pieces,
            window_width,
            window_height,
        });
        usage.sent = true;
        Some((json, s.win(w).subscriber.clone()))
    });
    match message {
        Some((Ok(json), Some(subscriber))) => send(&subscriber, &json),
        Some((Err(e), _)) => eprintln!("error: cannot serialize the menu surface: {e}"),
        Some((_, None)) => eprintln!("error: the UI page is not listening"),
        None => {}
    }
}

/// Gives the surface its place in the window (still put away) and sends what the UI
/// page needs to draw it.
pub(super) fn place_surface(w: WindowId, token: u32, cover: surface::Area, panels: Vec<UiPanel>) {
    let placed = with_shell(|s| {
        let win = s.win_mut(w);
        let usage = win.surface_use.as_mut().filter(|u| u.token == token)?;
        usage.cover = Some(cover);
        usage.panels = panels;
        let on_window = usage.on_window;
        Some((win.surface.clone()?, on_window))
    });
    let Some((overlay, on_window)) = placed else {
        return;
    };
    if on_window {
        // The suggestions changed size: they stay where they are, and the UI page draws
        // them again from the snapshots it has.
        overlay.set_bounds(Some(&Rect {
            x: cover.x,
            y: cover.y,
            width: cover.width,
            height: cover.height,
        }));
    }
    send_surface(w);
}

/// Places menu `token`'s panels from the sizes the UI page measured.
pub(super) fn layout_menu(
    w: WindowId,
    token: u32,
    root: (i32, i32),
    subs: &[commands::MenuMeasure],
) -> Result<(), String> {
    const MAX: i32 = 100_000;
    let valid = |(w, h): (i32, i32)| (0..MAX).contains(&w) && (0..MAX).contains(&h);
    if !valid(root)
        || subs.len() > 256
        || !subs
            .iter()
            .all(|m| valid(m.size) && valid(m.row) && m.path.len() <= 8)
    {
        return Err("menu sizes out of range".to_string());
    }
    let (anchor, window) = with_shell(|s| {
        let menu = s
            .win(w)
            .menu
            .as_ref()
            .filter(|m| m.token == token && m.open && !m.native)?;
        Some(((menu.x, menu.y), window_size(s, w)?))
    })
    .ok_or_else(|| format!("menu {token} is not open on the surface"))?;
    let root_place = surface::place_root(anchor, root, window);
    let mut placed: HashMap<Vec<u32>, surface::Area> = HashMap::new();
    placed.insert(Vec::new(), root_place.area);
    let mut panels = vec![(Vec::new(), root_place)];
    let mut ordered: Vec<&commands::MenuMeasure> = subs.iter().collect();
    ordered.sort_by_key(|m| m.path.len());
    for sub in ordered {
        let Some((_, parent_path)) = sub.path.split_last() else {
            continue;
        };
        let Some(parent) = placed.get(parent_path).copied() else {
            continue;
        };
        let row = (parent.y + sub.row.0, parent.y + sub.row.1);
        let place = surface::place_sub(parent, row, sub.size, window);
        placed.insert(sub.path.clone(), place.area);
        panels.push((sub.path.clone(), place));
    }
    with_shell(|s| {
        if let Some(usage) = s
            .win_mut(w)
            .surface_use
            .as_mut()
            .filter(|u| u.token == token)
        {
            usage.menu_panels = panels;
        }
    });
    open_menu_panels(w, token, &[])
}

/// Sizes menu `token`'s surface to its root and the submenus open now (`open`, by
/// path): the room a submenu takes is covered only while it is open, so the menu shows
/// no empty box beside it. On the window, the surface changes size in place.
pub(super) fn open_menu_panels(w: WindowId, token: u32, open: &[Vec<u32>]) -> Result<(), String> {
    if open.len() > 8 {
        return Err("too many open submenus".to_string());
    }
    let found = with_shell(|s| {
        let usage = s.win(w).surface_use.as_ref().filter(|u| u.token == token)?;
        Some((usage.menu_panels.clone(), window_size(s, w)?))
    });
    let Some((panels, window)) = found.filter(|(p, _)| !p.is_empty()) else {
        return Err(format!("menu {token} is not laid out on the surface"));
    };
    let areas: Vec<surface::Area> = panels
        .iter()
        .filter(|(path, _)| path.is_empty() || open.contains(path))
        .map(|(_, p)| p.area)
        .collect();
    let cover = surface::cover(&areas, window).ok_or("the menu has no panels")?;
    let panels = panels
        .into_iter()
        .map(|(path, p)| UiPanel {
            path,
            x: p.area.x - cover.x,
            y: p.area.y - cover.y,
            width: p.area.width,
            height: p.area.height,
            from_right: p.from_right,
            from_bottom: p.from_bottom,
        })
        .collect();
    place_surface(w, token, cover, panels);
    Ok(())
}

/// Moves surface use `token` onto the window, once the UI page drew it.
pub(super) fn show_surface(w: WindowId, token: u32, veil: Option<&str>) {
    // Drawn for a size the surface had before its current one: the UI page draws the
    // current size next and shows it with its own veil, so this changes nothing. Moved
    // now, the surface would show its first frames without a veil.
    let stale = veil.is_some_and(|jpeg| {
        let found = with_shell(|s| {
            let cover = s
                .win(w)
                .surface_use
                .as_ref()
                .filter(|u| u.token == token)?
                .cover?;
            let scale = s.win(w).window.as_ref().and_then(|w| w.display());
            Some((cover, scale.map_or(1.0, |d| d.device_scale_factor())))
        });
        found.is_some_and(|(cover, scale)| veil_is_stale(&cover, jpeg, scale))
    });
    if stale {
        return;
    }
    let shown = with_shell(|s| {
        // A menu or card closed meanwhile (a navigation, a tab switch) is not shown at all.
        let menu_open = s
            .win(w)
            .menu
            .as_ref()
            .is_some_and(|m| m.token == token && m.open)
            || s.win(w)
                .card
                .as_ref()
                .is_some_and(|c| c.token == token && c.open)
            || passwords::owns_surface(s, token)
            || plugin_widgets::owns_surface(token)
            || owns_upload_surface(s, w, token);
        let usage = s
            .win_mut(w)
            .surface_use
            .as_mut()
            .filter(|u| u.token == token && u.sent && (u.dropdown || menu_open))?;
        usage.on_window = true;
        let cover = usage.cover?;
        let watch = !usage.dropdown && usage.probes.is_empty();
        let keep_focus = usage.keep_focus;
        // A login dropdown arms from the moment it is on screen.
        passwords::surface_shown(s, w, token);
        upload_surface_shown(s, w, token);
        Some((s.win(w).surface.clone()?, cover, keep_focus, watch))
    });
    let Some((overlay, cover, keep_focus, watch)) = shown else {
        return;
    };
    if watch {
        watch_scroll(w, token);
    }
    // Already on the window (the suggestions changing size) it needs no veil.
    let at = overlay.bounds();
    let moving =
        (at.x, at.y, at.width, at.height) == (RESTING.x, RESTING.y, RESTING.width, RESTING.height);
    if moving && let Some(image) = veil {
        let scale = with_shell(|s| s.win(w).window.as_ref().and_then(|w| w.display()))
            .map(|d| d.device_scale_factor())
            .unwrap_or(1.0);
        show_veil(w, token, &cover, image, scale);
    }
    overlay.set_bounds(Some(&Rect {
        x: cover.x,
        y: cover.y,
        width: cover.width,
        height: cover.height,
    }));
    if !keep_focus && let Some(view) = overlay.contents_view() {
        // Shown again in place (a new size), the surface may have the focus already.
        if let Some(before) = focused_opener(w) {
            with_shell(|s| {
                if let Some(usage) = s
                    .win_mut(w)
                    .surface_use
                    .as_mut()
                    .filter(|u| u.token == token)
                {
                    usage.focus_back = Some(before);
                }
            });
        }
        view.set_focusable(1);
        view.request_focus();
    }
}

/// The browser's own view (the UI page, the top bar or a tab) that has the keyboard
/// focus, if one has.
fn focused_opener(w: WindowId) -> Option<Opener> {
    let views =
        with_shell(|s| {
            let mut views: Vec<(Opener, View)> = Vec::new();
            views.extend(
                s.win(w)
                    .ui_view
                    .as_ref()
                    .map(|v| (Opener::Ui, View::from(v))),
            );
            views.extend(
                s.win(w)
                    .top_bar
                    .as_ref()
                    .map(|v| (Opener::TopBar, View::from(v))),
            );
            views.extend(s.entries.iter().filter_map(|(id, entry)| {
                Some((Opener::Tab(*id), View::from(entry.view.as_ref()?)))
            }));
            views
        });
    views
        .into_iter()
        .find(|(_, view)| view.has_focus() != 0)
        .map(|(opener, _)| opener)
}

/// The view of `opener`, if it still exists.
pub(super) fn opener_view(s: &Shell, w: WindowId, opener: Opener) -> Option<View> {
    match opener {
        Opener::Ui => s.win(w).ui_view.as_ref().map(View::from),
        Opener::TopBar => s.win(w).top_bar.as_ref().map(View::from),
        Opener::Tab(id) => s.entries.get(&id)?.view.as_ref().map(View::from),
        Opener::Divider => None,
    }
}

/// Where the keyboard focus goes when a surface use that had it ends: back to
/// `recorded`, the view that had it before, while that view is shown; else the active
/// tab's page; else the UI page. The divider takes no keys, so it never gets it.
fn focus_return(
    recorded: Option<Opener>,
    active: Option<TabId>,
    shown: impl Fn(Opener) -> bool,
) -> Opener {
    recorded
        .filter(|&o| o != Opener::Divider && shown(o))
        .or_else(|| active.map(Opener::Tab).filter(|&o| shown(o)))
        .unwrap_or(Opener::Ui)
}

/// Surface use `token` is closing: if the surface has the keyboard focus, it goes back
/// now (see `focus_return`) rather than when the surface is put away after the closing
/// animation, so that keys pressed meanwhile are not lost on the closing card or menu.
pub(super) fn surface_closing(w: WindowId, token: u32) {
    let recorded = with_shell(|s| {
        let usage = s.win(w).surface_use.as_ref().filter(|u| u.token == token)?;
        Some((usage.focus_back, s.win(w).surface.clone()?))
    });
    if let Some((recorded, overlay)) = recorded
        && overlay.contents_view().is_some_and(|v| v.has_focus() != 0)
    {
        give_focus_back(w, recorded);
    }
}

/// Surface use `token` changes in place between something that takes the keyboard (a
/// card with fields and buttons) and something that leaves it where it was (a login
/// dropdown, a confirmation). With `keep_focus` the keyboard goes back to the view that
/// had it before (see `focus_return`) and the surface leaves the focus order; without,
/// the surface takes the keyboard now if it is on the window, else when it is shown.
pub(super) fn set_surface_keeps_focus(w: WindowId, token: u32, keep_focus: bool) {
    let found = with_shell(|s| {
        let usage = s
            .win_mut(w)
            .surface_use
            .as_mut()
            .filter(|u| u.token == token)?;
        let changed = usage.keep_focus != keep_focus;
        usage.keep_focus = keep_focus;
        Some((
            changed,
            usage.on_window,
            usage.focus_back,
            s.win(w).surface.clone()?,
        ))
    });
    let Some((true, on_window, recorded, overlay)) = found else {
        return;
    };
    let Some(view) = overlay.contents_view() else {
        return;
    };
    if keep_focus {
        if view.has_focus() != 0 {
            give_focus_back(w, recorded);
        }
        view.set_focusable(0);
    } else if on_window {
        if let Some(before) = focused_opener(w) {
            with_shell(|s| {
                if let Some(usage) = s
                    .win_mut(w)
                    .surface_use
                    .as_mut()
                    .filter(|u| u.token == token)
                {
                    usage.focus_back = Some(before);
                }
            });
        }
        view.set_focusable(1);
        view.request_focus();
    }
}

/// Gives the keyboard focus back after a surface use that had it (see `focus_return`).
/// Without this it would go to no view at all when the surface becomes unfocusable, and
/// keys would be lost until something was clicked.
fn give_focus_back(w: WindowId, recorded: Option<Opener>) {
    let (views, active) = with_shell(|s| {
        let active = s.win(w).tabs.active();
        let candidates = [recorded, active.map(Opener::Tab), Some(Opener::Ui)];
        let views: Vec<(Opener, View)> = candidates
            .into_iter()
            .flatten()
            .filter_map(|o| Some((o, opener_view(s, w, o)?)))
            .collect();
        (views, active)
    });
    let shown = |o: Opener| {
        views
            .iter()
            .any(|(candidate, view)| *candidate == o && view.is_drawn() != 0)
    };
    let target = focus_return(recorded, active, shown);
    if let Some((_, view)) = views.iter().find(|(o, _)| *o == target) {
        view.request_focus();
    }
}

/// Puts the surface above the overlays added since it was (the split view divider):
/// its view moves to a new overlay, which is drawn above all others. The view is held
/// only for the move; afterwards the view tree owns it again.
pub(super) fn restack_surface(w: WindowId) {
    let (overlay, window) = with_shell(|s| (s.win_mut(w).surface.take(), s.win(w).window.clone()));
    let (Some(overlay), Some(window)) = (overlay, window) else {
        return;
    };
    let Some(mut view) = overlay.contents_view() else {
        return eprintln!("warning: the menu surface has no view; menus are native");
    };
    let bounds = overlay.bounds();
    let visible = overlay.is_visible();
    overlay.destroy();
    match window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 1) {
        Some(overlay) => {
            overlay.set_bounds(Some(&bounds));
            overlay.set_visible(visible);
            with_shell(|s| s.win_mut(w).surface = Some(overlay));
            // The veil stays above the surface.
            add_veil(w, &window);
        }
        None => {
            eprintln!(
                "warning: cannot put the menu surface back over the window; menus are native"
            );
            if let Some(host) =
                with_shell(|s| s.win(w).surface_browser.clone()).and_then(|b| b.host())
            {
                host.close_browser(1);
            }
        }
    }
}

/// Ends the current use of the surface and puts it away: off the window, its snapshots
/// released. The UI page drops its copy when it sees the use end.
pub(super) fn end_surface(w: WindowId) {
    let (usage, overlay) =
        with_shell(|s| (s.win_mut(w).surface_use.take(), s.win(w).surface.clone()));
    let (Some(usage), Some(overlay)) = (usage, overlay) else {
        return;
    };
    // At rest in the window's corner (see `RESTING`).
    overlay.set_bounds(Some(&RESTING));
    hide_veil(w, None);
    // Out of the focus order while put away. If it still has the keyboard focus (a card
    // closed with a button or a key, not with a click elsewhere), the focus goes back
    // first: an unfocusable view hands it to no other view.
    if let Some(view) = overlay.contents_view() {
        if view.has_focus() != 0 {
            give_focus_back(w, usage.focus_back);
        }
        view.set_focusable(0);
    }
    drop(usage);
}

/// Puts the surface away after its closing animation (`ReleaseSurface`), or after
/// `SURFACE_RELEASE_MS` if the UI page does not say so.
pub(super) fn release_surface(w: WindowId, token: u32) {
    if with_shell(|s| {
        s.win(w)
            .surface_use
            .as_ref()
            .is_some_and(|u| u.token == token)
    }) {
        end_surface(w);
    }
}

wrap_task! {
    pub(super) struct ReleaseSurfaceTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            release_surface(w, self.token);
        }
    }
}

wrap_browser_view_delegate! {
    pub(super) struct SurfaceViewDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// The surface menus and dropdowns are drawn on: a popup of the UI page that the UI
// page draws into, in an overlay over the window. Like the top bar it runs no script
// of its own, has no bridge, shows only its blank page and opens nothing.
wrap_client! {
    pub struct SurfaceClient {
        window: WindowId,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SurfaceLifeSpanHandler::new(self.window))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(EscapeKeyHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct SurfaceLifeSpanHandler {
        window: WindowId,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let w = self.window;
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
            let browser = browser.cloned();
            with_shell(|s| s.win_mut(w).surface_browser = browser);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let w = self.window;
            // Its overlay goes, never the window (see the divider's `do_close`). The view
            // is held while the overlay lets go of it, so that releasing it here destroys
            // it, and with it the browser.
            // Its overlay goes, never the window, in a task of its own as for the top bar
            // (`DetachTopBarTask`): removing the view from inside `do_close` leaves the
            // browser open.
            let mut task = DetachSurfaceTask::new(w);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the menu surface");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            let w = self.window;
            with_shell(|s| s.win_mut(w).surface_browser = None);
            browser_closed();
        }
    }
}

wrap_task! {
    struct DetachSurfaceTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let Some(overlay) = with_shell(|s| s.win_mut(w).surface.take()) else { return };
            // Held while the overlay lets go of it, so that releasing it here destroys
            // the view, and with it the browser.
            let view = overlay.contents_view();
            overlay.destroy();
            drop(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focus_goes_back_to_the_view_that_had_it() {
        let shown = |_| true;
        assert_eq!(
            focus_return(Some(Opener::Tab(3)), Some(7), shown),
            Opener::Tab(3)
        );
        assert_eq!(
            focus_return(Some(Opener::TopBar), Some(7), shown),
            Opener::TopBar
        );
        assert_eq!(focus_return(Some(Opener::Ui), Some(7), shown), Opener::Ui);
    }

    #[test]
    fn a_hidden_view_gives_way_to_the_active_page() {
        // The tab the card was opened over was switched away from meanwhile.
        let shown = |o| o != Opener::Tab(3);
        assert_eq!(
            focus_return(Some(Opener::Tab(3)), Some(7), shown),
            Opener::Tab(7)
        );
    }

    #[test]
    fn without_a_shown_page_the_ui_gets_the_focus() {
        assert_eq!(
            focus_return(Some(Opener::Tab(3)), None, |o| o == Opener::Ui),
            Opener::Ui
        );
        assert_eq!(focus_return(None, Some(7), |o| o == Opener::Ui), Opener::Ui);
        assert_eq!(focus_return(None, None, |_| true), Opener::Ui);
    }

    #[test]
    fn nothing_recorded_means_the_active_page() {
        assert_eq!(focus_return(None, Some(7), |_| true), Opener::Tab(7));
    }

    #[test]
    fn the_divider_never_gets_the_focus() {
        assert_eq!(
            focus_return(Some(Opener::Divider), Some(7), |_| true),
            Opener::Tab(7)
        );
        assert_eq!(
            focus_return(Some(Opener::Divider), None, |_| true),
            Opener::Ui
        );
    }
}
