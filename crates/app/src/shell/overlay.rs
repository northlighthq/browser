//! The surface over the window: menus, dropdowns and the snapshots behind them.

use super::*;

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
pub(super) const RESTING: Rect = Rect {
    x: 0,
    y: 0,
    width: 1,
    height: 1,
};
/// Longest the veil may cover the surface if the UI page does not say it has drawn it.
pub(super) const VEIL_DEADLINE_MS: i64 = 300;
/// Largest veil image the UI page may send, base64-encoded.
pub(super) const VEIL_MAX_LEN: usize = 16 << 20;
/// Longest wait for the snapshots behind the surface; whatever has not arrived by then
/// stays drawn as the window background, with a warning. Nothing waits for them: they
/// fill only a panel's rounded corners and the room an open submenu leaves beside its
/// menu, which shows the window background until they arrive.
pub(super) const SNAPSHOT_DEADLINE_MS: i64 = 400;
/// JPEG quality of the snapshots under menus: their pixels show beside a page's live
/// view.
pub(super) const SNAPSHOT_QUALITY: i32 = 85;
/// Longest wait for the UI page's closing animation before the surface is put away.
pub(super) const SURFACE_RELEASE_MS: i64 = 400;
/// Interval of the repaints that keep the window drawing while snapshots are pending
/// (see `PokeTask`), in ms.
pub(super) const SNAPSHOT_POKE_MS: i64 = 7;
/// How far from a menu's anchor views are captured, in DIP: a menu is at most 320 DIP
/// wide (`max-width` in menus.css) and may be moved left by its width to fit; a submenu
/// on either side doubles that.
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
    pub(super) keep_focus: bool,
    /// Where it goes in the window, once known (menus: once the UI page measured them).
    pub(super) cover: Option<surface::Area>,
    pub(super) panels: Vec<UiPanel>,
    /// A menu's panels where the browser placed them in the window, the root first; the
    /// cover holds the root and the submenus open now (`open_menu_panels`).
    pub(super) menu_panels: Vec<(Vec<u32>, surface::Placed)>,
    /// Snapshots of the views below, in the order they are painted.
    pub(super) pieces: Vec<Piece>,
    pub(super) captures: Vec<Capture>,
    /// Observers of finished captures, released with the use (not from inside their
    /// own callback).
    pub(super) finished: Vec<Registration>,
    /// Scroll positions of the pages a menu covers, watched while it is open.
    pub(super) probes: Vec<ScrollProbe>,
    /// The surface's contents were sent and have not changed since.
    pub(super) sent: bool,
    /// The finished snapshots were sent too (the contents go first, without them).
    pub(super) backdrop_sent: bool,
    /// On the window (moved in by `show_surface`); it then changes size in place.
    pub(super) on_window: bool,
    pub(super) started: Instant,
}

/// A snapshot of one view behind the surface.
pub(super) struct Piece {
    pub(super) area: surface::Area,
    /// A page: drawn with the page's rounded corners.
    pub(super) rounded: bool,
    /// The JPEG, base64-encoded as DevTools returns it; `None` until it arrives, or when
    /// it failed (the window background is drawn there instead).
    pub(super) image: Option<String>,
    pub(super) failed: bool,
    /// Device pixels per DIP, to check the image's size.
    pub(super) scale: f32,
}

/// Watches a page's scroll position (`Page.getLayoutMetrics`) while a menu covers it:
/// the snapshots under the menu show the page where it was, so the menu closes when
/// the page scrolls (wheel, keyboard, script or pinch).
pub(super) struct ScrollProbe {
    pub(super) browser: Browser,
    pub(super) _registration: Registration,
    /// The request on its way.
    pub(super) pending: Option<i32>,
    /// The position when the menu opened: page offset and visual viewport scale.
    pub(super) at: Option<(f64, f64, f64)>,
}

/// How often the pages under an open menu are asked where they are scrolled, in ms.
pub(super) const SCROLL_PROBE_MS: i64 = 120;

/// A pending `Page.captureScreenshot`.
pub(super) struct Capture {
    pub(super) browser_id: i32,
    pub(super) message: i32,
    pub(super) piece: usize,
    pub(super) registration: Registration,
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
    pub(super) from_right: bool,
    pub(super) from_bottom: bool,
}

/// One snapshot under the surface, in window coordinates (DIP).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPiece<'a> {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) rounded: bool,
    /// Base64 JPEG; `None`: draw the window background.
    pub(super) image: Option<&'a str>,
}

/// What the UI page draws on the surface: its place in the window, the panels on it,
/// and the snapshots of what it covers. Pixels of pages reach the UI page this way, in
/// memory only: they are never logged or written anywhere, and the UI page drops them
/// when the surface is put away.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSurface<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"surface\""))]
    pub(super) kind: &'static str,
    pub(super) token: u32,
    pub(super) dropdown: bool,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) panels: &'a [UiPanel],
    /// Empty when the snapshots sent before still apply (the suggestions changed size).
    pub(super) pieces: Vec<UiPiece<'a>>,
    /// The window's size, in DIP.
    pub(super) window_width: i32,
    pub(super) window_height: i32,
}

/// Size of the window's contents that the screen shows, in DIP: what menus and cards
/// must fit in (see `surface::visible_size`). Without a display, the whole client area.
pub(super) fn window_size(s: &Shell) -> Option<(i32, i32)> {
    let window = s.window.as_ref()?;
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
pub(super) fn area_in_window(s: &Shell, view: &View) -> surface::Area {
    let origin = s.window.as_ref().map(client_origin).unwrap_or_default();
    let b = view.bounds_in_screen();
    surface::Area {
        x: b.x - origin.x,
        y: b.y - origin.y,
        width: b.width,
        height: b.height,
    }
}

/// The views a surface can cover, with their browsers, in the order they are painted:
/// the UI, the top bar, the pages (rounded) and the split view divider over them.
pub(super) fn covered_views(s: &Shell) -> Vec<(surface::Area, Browser, bool)> {
    let mut views = Vec::new();
    let mut add = |view: Option<View>, browser: Option<Browser>, rounded: bool| {
        if let (Some(view), Some(browser)) = (view, browser)
            && view.is_drawn() == 1
        {
            let area = area_in_window(s, &view);
            if area.width > 0 && area.height > 0 {
                views.push((area, browser, rounded));
            }
        }
    };
    add(
        s.ui_view.as_ref().map(View::from),
        s.ui_browser.clone(),
        false,
    );
    add(
        s.top_bar.as_ref().map(View::from),
        s.top_bar_browser.clone(),
        false,
    );
    for id in [s.tabs.active(), s.split].into_iter().flatten() {
        if let Some(entry) = s.entries.get(&id) {
            add(
                entry.view.as_ref().map(View::from),
                entry.browser.clone(),
                true,
            );
        }
    }
    add(
        s.divider.as_ref().map(|(v, _)| View::from(v)),
        s.divider_browser.clone(),
        false,
    );
    // The dock, over the pages: its splitter, header and the active tab's DevTools.
    add(
        s.dock.splitter.as_ref().map(View::from),
        s.dock.splitter_browser.clone(),
        false,
    );
    add(
        s.dock.header.as_ref().map(View::from),
        s.dock.header_browser.clone(),
        false,
    );
    if let Some(entry) = s.tabs.active().and_then(|id| s.entries.get(&id)) {
        add(
            entry.devtools.as_ref().map(View::from),
            entry.devtools_browser.clone(),
            false,
        );
    }
    views
}

/// Starts using the surface for a menu or the suggestions: snapshots of the views
/// within `reach` are requested at once, so they are on their way while the UI page
/// measures what it draws. `false` when there is no surface.
pub(super) fn begin_surface(
    token: u32,
    dropdown: bool,
    keep_focus: bool,
    reach: surface::Area,
) -> bool {
    let views = with_shell(|s| {
        if s.surface.is_none() || s.surface_browser.is_none() {
            return None;
        }
        Some(covered_views(s))
    });
    let Some(views) = views else {
        return false;
    };
    // The same use takes new snapshots in place (the suggestions, while they show).
    let renew = with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.token == token));
    if !renew {
        end_surface();
    }
    let scale = with_shell(|s| s.window.as_ref().and_then(|w| w.display()))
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
        match capture(&browser) {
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
    with_shell(
        |s| match s.surface_use.as_mut().filter(|u| u.token == token) {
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
                s.surface_use = Some(SurfaceUse {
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
                });
            }
        },
    );
    if pending {
        schedule(PokeTask::new(token), SNAPSHOT_POKE_MS);
        schedule(SnapshotDeadlineTask::new(token), SNAPSHOT_DEADLINE_MS);
    }
    true
}

/// Posts `task` to run on the UI thread after `delay_ms`.
pub(super) fn schedule(mut task: Task, delay_ms: i64) {
    if post_delayed_task(ThreadId::UI, Some(&mut task), delay_ms) != 1 {
        eprintln!("error: cannot schedule a task for the menu surface");
    }
}

/// Asks `browser` for a snapshot of its whole view. A clip would be cheaper to encode,
/// but Chromium applies one by resizing the page's view and emulating the clip's
/// viewport, which the page can notice and which redraws it on screen.
pub(super) fn capture(browser: &Browser) -> Result<(i32, Registration), String> {
    let host = browser.host().ok_or("the page has no host")?;
    let registration = host
        .add_dev_tools_message_observer(Some(&mut CaptureObserver::new()))
        .ok_or("cannot observe DevTools results")?;
    let mut params = dictionary_value_create().ok_or("cannot create DevTools parameters")?;
    // JPEG: a page with a photo took 147 ms as PNG, even at its fastest compression
    // (1.6 MB), and 62 ms as JPEG at quality 85 (200 KB); the menu waits for it. Pages are
    // opaque, so nothing is lost without an alpha channel.
    params.set_string(
        Some(&CefString::from("format")),
        Some(&CefString::from("jpeg")),
    );
    params.set_int(Some(&CefString::from("quality")), SNAPSHOT_QUALITY);
    params.set_bool(Some(&CefString::from("fromSurface")), 1);
    params.set_bool(Some(&CefString::from("captureBeyondViewport")), 0);
    let message = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Page.captureScreenshot")),
        Some(&mut params),
    );
    if message == 0 {
        return Err("DevTools refused the request".to_string());
    }
    Ok((message, registration))
}

wrap_dev_tools_message_observer! {
    pub(super) struct CaptureObserver {}

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let Some(browser) = browser else { return };
            let result = result.unwrap_or_default();
            if !probed(browser.identifier(), message_id, success == 1, result) {
                captured(browser.identifier(), message_id, success == 1, result);
            }
        }
    }
}

/// Starts watching the scroll position of the pages under menu `token`.
pub(super) fn watch_scroll(token: u32) {
    let browsers = with_shell(|s| {
        if !s
            .surface_use
            .as_ref()
            .is_some_and(|u| u.token == token && !u.dropdown)
        {
            return Vec::new();
        }
        [s.tabs.active(), s.split]
            .into_iter()
            .flatten()
            .filter_map(|id| s.entries.get(&id)?.browser.clone())
            .collect()
    });
    let mut probes = Vec::new();
    for browser in browsers {
        let registration = browser
            .host()
            .and_then(|h| h.add_dev_tools_message_observer(Some(&mut CaptureObserver::new())));
        match registration {
            Some(registration) => probes.push(ScrollProbe {
                browser,
                _registration: registration,
                pending: None,
                at: None,
            }),
            None => eprintln!(
                "warning: cannot watch a page under the menu; the menu stays open if it scrolls"
            ),
        }
    }
    if probes.is_empty() {
        return;
    }
    with_shell(|s| {
        if let Some(usage) = s.surface_use.as_mut().filter(|u| u.token == token) {
            usage.probes = probes;
        }
    });
    schedule(ScrollProbeTask::new(token), 0);
}

wrap_task! {
    pub(super) struct ScrollProbeTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let open = with_shell(|s| {
                (s.menu.as_ref().is_some_and(|m| m.token == self.token && m.open)
                    || s.card.as_ref().is_some_and(|c| c.token == self.token && c.open))
                    && s.surface_use.as_ref().is_some_and(|u| u.token == self.token)
            });
            if !open {
                return;
            }
            let idle: Vec<Browser> = with_shell(|s| {
                let usage = s.surface_use.as_ref()?;
                Some(usage.probes.iter().filter(|p| p.pending.is_none()).map(|p| p.browser.clone()).collect())
            })
            .unwrap_or_default();
            for browser in idle {
                let message = browser.host().map_or(0, |h| {
                    h.execute_dev_tools_method(0, Some(&CefString::from("Page.getLayoutMetrics")), None)
                });
                if message != 0 {
                    let id = browser.identifier();
                    with_shell(|s| {
                        let probe = s.surface_use.as_mut()?.probes.iter_mut().find(|p| p.browser.identifier() == id)?;
                        probe.pending = Some(message);
                        Some(())
                    });
                }
            }
            schedule(ScrollProbeTask::new(self.token), SCROLL_PROBE_MS);
        }
    }
}

/// Takes in a scroll probe's answer; `false` if `message` is not one. A page that moved
/// since the menu opened closes the menu.
pub(super) fn probed(browser_id: i32, message: i32, success: bool, result: &[u8]) -> bool {
    let moved = with_shell(|s| {
        let probe = s
            .surface_use
            .as_mut()?
            .probes
            .iter_mut()
            .find(|p| p.browser.identifier() == browser_id && p.pending == Some(message))?;
        probe.pending = None;
        let position = serde_json::from_slice::<serde_json::Value>(result)
            .ok()
            .filter(|_| success)
            .and_then(|v| {
                let viewport = &v["cssVisualViewport"];
                Some((
                    viewport["pageX"].as_f64()?,
                    viewport["pageY"].as_f64()?,
                    viewport["scale"].as_f64()?,
                ))
            });
        let Some(now) = position else {
            return Some(false);
        };
        let at = *probe.at.get_or_insert(now);
        // Half a CSS pixel absorbs rounding; a scroll moves whole pixels.
        Some(
            (at.0 - now.0).abs() > 0.5
                || (at.1 - now.1).abs() > 0.5
                || (at.2 - now.2).abs() > 0.001,
        )
    });
    if moved == Some(true) {
        dismiss_menu();
    }
    moved.is_some()
}

/// Takes in the result of a capture. Never logs the image: it shows a page.
pub(super) fn captured(browser_id: i32, message: i32, success: bool, result: &[u8]) {
    let done = with_shell(|s| {
        let usage = s.surface_use.as_mut()?;
        let at = usage
            .captures
            .iter()
            .position(|c| c.browser_id == browser_id && c.message == message)?;
        let capture = usage.captures.remove(at);
        usage.finished.push(capture.registration);
        let piece = usage.pieces.get_mut(capture.piece)?;
        let parsed = serde_json::from_slice::<serde_json::Value>(result).ok();
        let image = parsed
            .as_ref()
            .filter(|_| success)
            .and_then(|v| v["data"].as_str());
        let checked = image.ok_or_else(|| {
            // An error result holds only DevTools' message, never pixels.
            parsed
                .as_ref()
                .and_then(|v| v["message"].as_str())
                .unwrap_or("no image")
                .to_string()
        });
        let checked = checked.and_then(|image| {
            // A JPEG's frame header follows its other header segments, so the whole image
            // is decoded to find it; it is a few hundred kilobytes.
            let bytes = base64_decode(Some(&CefString::from(image)))
                .map(|b| {
                    let mut bytes = vec![0; b.size()];
                    b.data(Some(&mut bytes), 0);
                    bytes
                })
                .unwrap_or_default();
            match surface::jpeg_size(&bytes) {
                Some(size) if surface::snapshot_fits(size, &piece.area, piece.scale) => Ok(image),
                Some((w, h)) => Err(format!(
                    "the image is {w}x{h} pixels for a view of {}x{} DIP at scale {}",
                    piece.area.width, piece.area.height, piece.scale
                )),
                None => Err("the image is not a JPEG".to_string()),
            }
        });
        match checked {
            Ok(image) => piece.image = Some(image.to_string()),
            Err(e) => {
                piece.failed = true;
                eprintln!(
                    "warning: snapshot under the menu failed: {e}; its edge there is drawn plain"
                );
            }
        }
        Some(usage.captures.is_empty())
    });
    if done == Some(true) {
        send_surface();
    }
}

/// Sends the surface's contents to the UI page once both its place and its snapshots
/// are known.
pub(super) fn send_surface() {
    let message = with_shell(|s| {
        let (window_width, window_height) = window_size(s).unwrap_or_default();
        let usage = s.surface_use.as_mut()?;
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
        Some((json, s.subscriber.clone()))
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
pub(super) fn place_surface(token: u32, cover: surface::Area, panels: Vec<UiPanel>) {
    let placed = with_shell(|s| {
        let usage = s.surface_use.as_mut().filter(|u| u.token == token)?;
        usage.cover = Some(cover);
        usage.panels = panels;
        Some((s.surface.clone()?, usage.on_window))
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
    send_surface();
}

/// Places menu `token`'s panels from the sizes the UI page measured.
pub(super) fn layout_menu(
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
            .menu
            .as_ref()
            .filter(|m| m.token == token && m.open && !m.native)?;
        Some(((menu.x, menu.y), window_size(s)?))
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
        if let Some(usage) = s.surface_use.as_mut().filter(|u| u.token == token) {
            usage.menu_panels = panels;
        }
    });
    open_menu_panels(token, &[])
}

/// Sizes menu `token`'s surface to its root and the submenus open now (`open`, by
/// path): the room a submenu takes is covered only while it is open, so the menu shows
/// no empty box beside it. On the window, the surface changes size in place.
pub(super) fn open_menu_panels(token: u32, open: &[Vec<u32>]) -> Result<(), String> {
    if open.len() > 8 {
        return Err("too many open submenus".to_string());
    }
    let found = with_shell(|s| {
        let usage = s.surface_use.as_ref().filter(|u| u.token == token)?;
        Some((usage.menu_panels.clone(), window_size(s)?))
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
            from_right: p.from_right,
            from_bottom: p.from_bottom,
        })
        .collect();
    place_surface(token, cover, panels);
    Ok(())
}

/// Moves surface use `token` onto the window, once the UI page drew it.
pub(super) fn show_surface(token: u32, veil: Option<&str>) {
    let shown = with_shell(|s| {
        // A menu or card closed meanwhile (a navigation, a tab switch) is not shown at all.
        let menu_open = s.menu.as_ref().is_some_and(|m| m.token == token && m.open)
            || s.card.as_ref().is_some_and(|c| c.token == token && c.open)
            || passwords::owns_surface(s, token);
        let usage = s
            .surface_use
            .as_mut()
            .filter(|u| u.token == token && u.sent && (u.dropdown || menu_open))?;
        usage.on_window = true;
        let cover = usage.cover?;
        let watch = !usage.dropdown && usage.probes.is_empty();
        let keep_focus = usage.keep_focus;
        // A login dropdown arms from the moment it is on screen.
        passwords::surface_shown(s, token);
        Some((s.surface.clone()?, cover, keep_focus, watch))
    });
    let Some((overlay, cover, keep_focus, watch)) = shown else {
        return;
    };
    if watch {
        watch_scroll(token);
    }
    // Already on the window (the suggestions changing size) it needs no veil.
    let at = overlay.bounds();
    let moving =
        (at.x, at.y, at.width, at.height) == (RESTING.x, RESTING.y, RESTING.width, RESTING.height);
    if moving && let Some(image) = veil {
        let scale = with_shell(|s| s.window.as_ref().and_then(|w| w.display()))
            .map(|d| d.device_scale_factor())
            .unwrap_or(1.0);
        show_veil(token, &cover, image, scale);
    }
    overlay.set_bounds(Some(&Rect {
        x: cover.x,
        y: cover.y,
        width: cover.width,
        height: cover.height,
    }));
    if !keep_focus && let Some(view) = overlay.contents_view() {
        view.set_focusable(1);
        view.request_focus();
    }
}

/// Puts the surface above the overlays added since it was (the split view divider):
/// its view moves to a new overlay, which is drawn above all others. The view is held
/// only for the move; afterwards the view tree owns it again.
pub(super) fn restack_surface() {
    let (overlay, window) = with_shell(|s| (s.surface.take(), s.window.clone()));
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
            with_shell(|s| s.surface = Some(overlay));
            // The veil stays above the surface.
            add_veil(&window);
        }
        None => {
            eprintln!(
                "warning: cannot put the menu surface back over the window; menus are native"
            );
            if let Some(host) = with_shell(|s| s.surface_browser.clone()).and_then(|b| b.host()) {
                host.close_browser(1);
            }
        }
    }
}

/// Ends the current use of the surface and puts it away: off the window, its snapshots
/// released. The UI page drops its copy when it sees the use end.
pub(super) fn end_surface() {
    let (usage, overlay) = with_shell(|s| (s.surface_use.take(), s.surface.clone()));
    let (Some(usage), Some(overlay)) = (usage, overlay) else {
        return;
    };
    // At rest in the window's corner (see `RESTING`).
    overlay.set_bounds(Some(&RESTING));
    hide_veil(None);
    // Out of the focus order while put away. Its document may still have the focus;
    // it goes back to the window's focused view.
    if let Some(view) = overlay.contents_view() {
        view.set_focusable(0);
    }
    drop(usage);
}

/// Puts the surface away after its closing animation (`ReleaseSurface`), or after
/// `SURFACE_RELEASE_MS` if the UI page does not say so.
pub(super) fn release_surface(token: u32) {
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.token == token)) {
        end_surface();
    }
}

wrap_task! {
    pub(super) struct ReleaseSurfaceTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            release_surface(self.token);
        }
    }
}

// Chromium completes a snapshot with the window's next frame, and on Wayland an idle
// window draws none for a long time: measured on Hyprland (CEF 158), a snapshot of a
// still page took 170-200 ms, and 35-45 ms while a panel was repainted every few ms;
// on X11 (Xvfb) it took 17-31 ms either way. Repainting the content panel's background
// (behind the pages, in the same colour) makes the window draw at once.
wrap_task! {
    pub(super) struct PokeTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let pending = with_shell(|s| {
                let usage = s.surface_use.as_ref().filter(|u| u.token == self.token)?;
                let late = usage.started.elapsed() > Duration::from_millis(SNAPSHOT_DEADLINE_MS as u64);
                (!usage.captures.is_empty() && !late).then(|| s.content.clone()).flatten()
            });
            let Some(content) = pending else { return };
            let view = View::from(&content);
            let color = view.background_color();
            view.set_background_color(color ^ 1);
            view.set_background_color(color);
            schedule(PokeTask::new(self.token), SNAPSHOT_POKE_MS);
        }
    }
}

wrap_task! {
    pub(super) struct SnapshotDeadlineTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let late = with_shell(|s| {
                let usage = s.surface_use.as_mut().filter(|u| u.token == self.token)?;
                if usage.captures.is_empty() {
                    return None;
                }
                for capture in std::mem::take(&mut usage.captures) {
                    if let Some(piece) = usage.pieces.get_mut(capture.piece) {
                        piece.failed = true;
                    }
                    usage.finished.push(capture.registration);
                }
                Some(())
            });
            if late.is_some() {
                eprintln!(
                    "warning: snapshots under the menu took longer than {SNAPSHOT_DEADLINE_MS} ms; its edge is drawn plain there"
                );
                send_surface();
            }
        }
    }
}

/// Shows, resizes or hides the address-bar suggestions over the page, below the top
/// bar's address field (`area` in the top bar's document).
pub(super) fn place_dropdown(area: Option<(i32, i32, i32, i32)>) -> Result<(), String> {
    let Some((x, y, width, height)) = area else {
        if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
            end_surface();
        }
        return Ok(());
    };
    const MAX: i32 = 100_000;
    if !(0..MAX).contains(&width) || !(0..MAX).contains(&height) || x.abs() > MAX || y.abs() > MAX {
        return Err("dropdown area out of range".to_string());
    }
    let found = with_shell(|s| {
        let bar = area_in_window(s, &View::from(s.top_bar.as_ref()?));
        Some((
            bar,
            window_size(s)?,
            s.surface_use
                .as_ref()
                .filter(|u| u.dropdown)
                .map(|u| u.token),
        ))
    });
    let Some((bar, window, current)) = found else {
        return Err("there is no top bar".to_string());
    };
    let list = surface::Area {
        x: bar.x + x,
        y: bar.y + y,
        width,
        height,
    };
    let cover = surface::cover(&[list], window).ok_or("the dropdown is empty")?;
    let token = match current {
        Some(token) => token,
        None => {
            if with_shell(|s| {
                s.menu.as_ref().is_some_and(|m| m.open) || s.card.as_ref().is_some_and(|c| c.open)
            }) {
                // A menu or card is on the surface; the suggestions wait for it to close.
                return Ok(());
            }
            let token = with_shell(|s| {
                s.next_menu = s.next_menu.wrapping_add(1);
                s.next_menu
            });
            // Everything below the address field down to the window's bottom: the
            // suggestions grow and shrink as the user types, and are drawn again from
            // these snapshots.
            let reach = surface::Area {
                x: cover.x,
                y: cover.y,
                width: cover.width,
                height: window.1 - cover.y,
            };
            if !begin_surface(token, true, true, reach) {
                return Err("the menu surface is not available".to_string());
            }
            token
        }
    };
    let panel = UiPanel {
        path: Vec::new(),
        x: list.x - cover.x,
        y: list.y - cover.y,
        from_right: false,
        from_bottom: false,
    };
    place_surface(token, cover, vec![panel]);
    Ok(())
}

/// Takes new snapshots under the suggestions, when what they cover may have changed (a
/// page loaded, another tab, a new window size).
pub(super) fn refresh_dropdown() {
    let current = with_shell(|s| {
        let usage = s.surface_use.as_ref().filter(|u| u.dropdown)?;
        Some((
            usage.token,
            usage.cover?,
            usage.panels.clone(),
            window_size(s)?,
        ))
    });
    let Some((token, cover, panels, window)) = current else {
        return;
    };
    let reach = surface::Area {
        height: window.1 - cover.y,
        ..cover
    };
    // The suggestions stay on screen while the new snapshots come.
    if begin_surface(token, true, true, reach) {
        place_surface(token, cover, panels);
    }
}
