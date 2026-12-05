//! Split view's divider: a tiny page of its own (`ui/divider.html`) in an overlay between
//! the two pages, which may only move the split.
//!
//! The divider is not part of the UI page, so its browser is trusted with one command
//! (`DragSplit`) and nothing else.

use super::*;

/// Extra-info key marking the split view's divider, which may only move the split.
pub(super) const DIVIDER_KEY: &str = "browser_divider";

/// The divider between split pages: a tiny page built with the UI (`ui/divider.html`).
const DIVIDER_HTML: &str = include_str!("../../ui/dist/divider.html");

/// Narrowest share of the page area either split page keeps.
const MIN_SPLIT: f64 = 0.2;

/// Creates the divider when split view starts and removes it when it ends. It is a
/// browser (only Views overlays with web content receive mouse input), so it costs a
/// small renderer while split view is on and nothing otherwise.
pub(super) fn sync_divider(w: WindowId) {
    let (split, divider, window) = with_shell(|s| {
        let win = s.win(w);
        (
            win.split.is_some(),
            win.divider.is_some(),
            win.window.clone(),
        )
    });
    if split == divider {
        return;
    }
    if !split {
        if let Some((_, overlay)) = with_window(w, |win| win.divider.take()).flatten() {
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
    let mut client = DividerClient::new(w);
    let Some(view) = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(data_url(DIVIDER_HTML).as_str())),
        // A browser view cannot be transparent: CEF fills what the page leaves
        // transparent with this colour, white unless set, which showed as a white strip
        // between the pages. The window's ground makes the divider look like the gap.
        Some(&BrowserSettings {
            background_color: background(),
            ..Default::default()
        }),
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
    with_window(w, |win| win.divider = Some((view, overlay)));
    // Overlays added later are drawn above: menus go over the divider.
    restack_surface(w);
}

/// Gives window `w`'s divider page the window's ground (`background`), which changes
/// with the theme after the divider's browser took its colour.
pub(super) fn repaint_divider(w: WindowId) {
    let Some(frame) = with_shell(|s| s.win(w).divider_browser.clone()).and_then(|b| b.main_frame())
    else {
        return;
    };
    // Opaque ARGB; the page gets the RGB part.
    let rgb = background() & 0x00FF_FFFF;
    let code = format!("document.documentElement.style.background = '#{rgb:06x}';");
    frame.execute_java_script(Some(&CefString::from(code.as_str())), None, 0);
}

/// Moves the split to the pointer's screen position, kept within `MIN_SPLIT` of either
/// side; `None` puts it back in the middle.
pub(super) fn drag_split(w: WindowId, screen_x: Option<i32>) -> Result<(), String> {
    let (content, side) = with_shell(|s| (s.win(w).content.clone(), sidebar_side_shown(s, w)));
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
    with_window(w, |win| win.split_ratio = ratio);
    layout_pages(w);
    Ok(())
}

// The split view divider: a page that may only report where it is dragged
// (`Command::DragSplit`, see `UiQueryHandler`) and opens nothing.
wrap_client! {
    pub struct DividerClient {
        window: WindowId,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DividerLifeSpanHandler::new(self.window))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(DividerRequestHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(DividerContextMenuHandler::new(self.window))
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            i32::from(browser_router().on_process_message_received(
                browser.cloned(),
                frame.cloned(),
                source_process,
                message.cloned(),
            ))
        }
    }
}

wrap_request_handler! {
    struct DividerRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // The divider may only ever show its embedded page.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            if url != data_url(DIVIDER_HTML) {
                eprintln!("warning: blocked navigation of the split view divider");
                return 1;
            }
            browser_router().on_before_browse(browser.cloned(), frame.cloned());
            0
        }

        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: i32,
            _error_string: Option<&CefString>,
        ) {
            browser_router().on_render_process_terminated(browser.cloned());
        }
    }
}

wrap_life_span_handler! {
    struct DividerLifeSpanHandler {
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
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
            with_window(self.window, |win| win.divider_browser = browser.cloned());
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // The overlay is destroyed (sync_divider, or with the window); never close the
            // window from here.
            if let Some((_, overlay)) = with_window(self.window, |win| win.divider.take()).flatten() {
                overlay.destroy();
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            browser_router().on_before_close(browser.cloned());
            with_window(self.window, |win| win.divider_browser = None);
            browser_closed();
        }
    }
}

wrap_browser_view_delegate! {
    struct DividerViewDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}
