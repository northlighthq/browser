//! Snapshots of the views under the surface, taken through DevTools
//! (`Page.captureScreenshot`), and the scroll probes that dismiss a menu whose page moved.
//!
//! Snapshots arrive asynchronously; the surface is shown without them and they are sent
//! when they are in or their deadline passed, and the window is kept repainting
//! meanwhile, because Chromium completes a snapshot only with the next frame.

use super::*;

/// Longest wait for the snapshots behind the surface; whatever has not arrived by then
/// stays drawn as the window background, with a warning. Nothing waits for them: they
/// fill only a panel's rounded corners and the room an open submenu leaves beside its
/// menu, which shows the window background until they arrive.
pub(super) const SNAPSHOT_DEADLINE_MS: i64 = 400;

/// JPEG quality of the snapshots under menus: their pixels show beside a page's live
/// view.
pub(super) const SNAPSHOT_QUALITY: i32 = 85;

/// Interval of the repaints that keep the window drawing while snapshots are pending
/// (see `PokeTask`), in ms.
pub(super) const SNAPSHOT_POKE_MS: i64 = 7;

/// A snapshot of one view behind the surface.
pub(super) struct Piece {
    pub(in crate::shell) area: surface::Area,
    /// A page: drawn with the page's rounded corners.
    pub(in crate::shell) rounded: bool,
    /// The JPEG, base64-encoded as DevTools returns it; `None` until it arrives, or when
    /// it failed (the window background is drawn there instead).
    pub(in crate::shell) image: Option<String>,
    pub(in crate::shell) failed: bool,
    /// Device pixels per DIP, to check the image's size.
    pub(in crate::shell) scale: f32,
}

/// Watches a page's scroll position (`Page.getLayoutMetrics`) while a menu covers it:
/// the snapshots under the menu show the page where it was, so the menu closes when
/// the page scrolls (wheel, keyboard, script or pinch).
pub(super) struct ScrollProbe {
    browser: Browser,
    _registration: Registration,
    /// The request on its way.
    pending: Option<i32>,
    /// The position when the menu opened: page offset and visual viewport scale.
    at: Option<(f64, f64, f64)>,
}

/// How often the pages under an open menu are asked where they are scrolled, in ms.
const SCROLL_PROBE_MS: i64 = 120;

/// A pending `Page.captureScreenshot`.
pub(super) struct Capture {
    pub(super) browser_id: i32,
    pub(super) message: i32,
    pub(super) piece: usize,
    pub(in crate::shell) registration: Registration,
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

/// The views a surface can cover, with their browsers, in the order they are painted:
/// the UI, the top bar, the pages (rounded) and the split view divider over them.
pub(super) fn covered_views(s: &Shell, w: WindowId) -> Vec<(surface::Area, Browser, bool)> {
    let mut views = Vec::new();
    let mut add = |view: Option<View>, browser: Option<Browser>, rounded: bool| {
        if let (Some(view), Some(browser)) = (view, browser)
            && view.is_drawn() == 1
        {
            let area = area_in_window(s, w, &view);
            if area.width > 0 && area.height > 0 {
                views.push((area, browser, rounded));
            }
        }
    };
    add(
        s.win(w).ui_view.as_ref().map(View::from),
        s.win(w).ui_browser.clone(),
        false,
    );
    add(
        s.win(w).top_bar.as_ref().map(View::from),
        s.win(w).top_bar_browser.clone(),
        false,
    );
    for id in [s.win(w).tabs.active(), s.win(w).split]
        .into_iter()
        .flatten()
    {
        if let Some(entry) = s.entries.get(&id) {
            add(
                entry.view.as_ref().map(View::from),
                entry.browser.clone(),
                true,
            );
        }
    }
    add(
        s.win(w).divider.as_ref().map(|(v, _)| View::from(v)),
        s.win(w).divider_browser.clone(),
        false,
    );
    // The dock, over the pages: its splitter, header and the active tab's DevTools.
    add(
        s.win(w).dock.splitter.as_ref().map(View::from),
        s.win(w).dock.splitter_browser.clone(),
        false,
    );
    add(
        s.win(w).dock.header.as_ref().map(View::from),
        s.win(w).dock.header_browser.clone(),
        false,
    );
    if let Some(entry) = s.win(w).tabs.active().and_then(|id| s.entries.get(&id)) {
        add(
            entry.devtools.as_ref().map(View::from),
            entry.devtools_browser.clone(),
            false,
        );
    }
    views
}

/// Asks `browser` for a snapshot of its whole view. A clip would be cheaper to encode,
/// but Chromium applies one by resizing the page's view and emulating the clip's
/// viewport, which the page can notice and which redraws it on screen.
pub(in crate::shell) fn capture(
    w: WindowId,
    browser: &Browser,
) -> Result<(i32, Registration), String> {
    let host = browser.host().ok_or("the page has no host")?;
    let registration = host
        .add_dev_tools_message_observer(Some(&mut CaptureObserver::new(w)))
        .ok_or("cannot observe DevTools results")?;
    let mut params = dictionary_value_create().ok_or("cannot create DevTools parameters")?;
    // JPEG: a page with a photo took 147 ms as PNG, even at its fastest compression
    // (1.6 MB), and 62 ms as JPEG at quality 85 (200 KB). Pages are opaque, so nothing
    // is lost without an alpha channel.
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
    struct CaptureObserver {
        window: WindowId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let w = self.window;
            let Some(browser) = browser else { return };
            let result = result.unwrap_or_default();
            if !probed(w, browser.identifier(), message_id, success == 1, result) {
                captured(w, browser.identifier(), message_id, success == 1, result);
            }
        }
    }
}

/// Starts watching the scroll position of the pages under menu `token`.
pub(super) fn watch_scroll(w: WindowId, token: u32) {
    let browsers = with_shell(|s| {
        if !s
            .win(w)
            .surface_use
            .as_ref()
            .is_some_and(|u| u.token == token && !u.dropdown)
        {
            return Vec::new();
        }
        [s.win(w).tabs.active(), s.win(w).split]
            .into_iter()
            .flatten()
            .filter_map(|id| s.entries.get(&id)?.browser.clone())
            .collect()
    });
    let mut probes = Vec::new();
    for browser in browsers {
        let registration = browser
            .host()
            .and_then(|h| h.add_dev_tools_message_observer(Some(&mut CaptureObserver::new(w))));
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
        if let Some(usage) = s
            .win_mut(w)
            .surface_use
            .as_mut()
            .filter(|u| u.token == token)
        {
            usage.probes = probes;
        }
    });
    schedule(ScrollProbeTask::new(w, token), 0);
}

wrap_task! {
    struct ScrollProbeTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let open = with_shell(|s| {
                (s.win(w).menu.as_ref().is_some_and(|m| m.token == self.token && m.open)
                    || s.win(w).card.as_ref().is_some_and(|c| c.token == self.token && c.open))
                    && s.win(w).surface_use.as_ref().is_some_and(|u| u.token == self.token)
            });
            if !open {
                return;
            }
            let idle: Vec<Browser> = with_shell(|s| {
                let usage = s.win(w).surface_use.as_ref()?;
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
                        let probe = s.win_mut(w).surface_use.as_mut()?.probes.iter_mut().find(|p| p.browser.identifier() == id)?;
                        probe.pending = Some(message);
                        Some(())
                    });
                }
            }
            schedule(ScrollProbeTask::new(w, self.token), SCROLL_PROBE_MS);
        }
    }
}

/// Takes in a scroll probe's answer; `false` if `message` is not one. A page that moved
/// since the menu opened closes the menu.
fn probed(w: WindowId, browser_id: i32, message: i32, success: bool, result: &[u8]) -> bool {
    let moved = with_shell(|s| {
        let probe = s
            .win_mut(w)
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
        dismiss_menu(w);
    }
    moved.is_some()
}

/// Takes in the result of a capture. Never logs the image: it shows a page.
fn captured(w: WindowId, browser_id: i32, message: i32, success: bool, result: &[u8]) {
    let done = with_shell(|s| {
        let usage = s.win_mut(w).surface_use.as_mut()?;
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
        send_surface(w);
    }
}

// Chromium completes a snapshot with the window's next frame, and on Wayland an idle
// window draws none for a long time: measured on Hyprland (CEF 158), a snapshot of a
// still page took 170-200 ms, and 35-45 ms while a panel was repainted every few ms;
// on X11 (Xvfb) it took 17-31 ms either way. Repainting the content panel's background
// (behind the pages, in the same colour) makes the window draw at once.
wrap_task! {
    pub(super) struct PokeTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let pending = with_shell(|s| {
                let usage = s.win(w).surface_use.as_ref().filter(|u| u.token == self.token)?;
                let late = usage.started.elapsed() > Duration::from_millis(SNAPSHOT_DEADLINE_MS as u64);
                (!usage.captures.is_empty() && !late).then(|| s.win(w).content.clone()).flatten()
            });
            let Some(content) = pending else { return };
            let view = View::from(&content);
            let color = view.background_color();
            view.set_background_color(color ^ 1);
            view.set_background_color(color);
            schedule(PokeTask::new(w, self.token), SNAPSHOT_POKE_MS);
        }
    }
}

wrap_task! {
    pub(super) struct SnapshotDeadlineTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let late = with_shell(|s| {
                let usage = s.win_mut(w).surface_use.as_mut().filter(|u| u.token == self.token)?;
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
                send_surface(w);
            }
        }
    }
}
