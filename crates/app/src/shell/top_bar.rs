//! The top bar: a window the UI page opens (`window.open`) and draws the address bar and
//! navigation buttons into, adopted as a view above the pages.
//!
//! Created the first time the address bar moves to the top and only hidden, never closed,
//! when it moves back, so moving it again is instant. With a frameless window it is also
//! the title bar: its draggable regions move the window.

use super::*;

/// Window name the UI page gives its top bar (`window.open`); see `on_before_popup`.
pub(super) const TOP_BAR_NAME: &str = "browser-top-bar";

/// Asks the UI page to open its top bar when the address bar is set to the top and
/// there is none yet. Chromium lets a page open a window only during a user gesture
/// (the popup blocker; lifting it would lift it for web pages too), and the bar must
/// also open at startup, when the user did nothing. The request therefore runs as a
/// gesture through DevTools, which here only the browser process can use; the answer
/// is checked in `UiDevToolsObserver`.
pub(super) fn ensure_top_bar(w: WindowId) {
    let (ui, needed) = with_shell(|s| {
        let win = s.win(w);
        let needed = win.top_bar.is_none() && win.top_bar_request.is_none();
        (win.ui_browser.clone(), needed)
    });
    let Some(ui) = ui.filter(|_| needed) else {
        return;
    };
    match evaluate_as_gesture(&ui, "openTopBar()") {
        Ok(id) => {
            with_window(w, |win| win.top_bar_request = Some(id));
        }
        Err(e) => eprintln!("error: cannot ask the browser UI to open the top bar: {e}"),
    }
}

/// Puts the top bar the UI page opened (`window.open`, allowed only for it by
/// `UiLifeSpanHandler::on_before_popup`) above the pages. As a popup of the UI page it
/// shares the UI's renderer process instead of starting one, and the UI page draws
/// into its document directly: one script and one state for both regions.
pub(super) fn adopt_top_bar(w: WindowId, popup: &BrowserView) -> Result<(), String> {
    let window = with_shell(|s| s.win(w).window.clone()).ok_or("the window is not ready")?;
    let mut view = View::from(popup);
    // Across the whole window above the sidebar and the pages, at its preferred height
    // (flex 0).
    window.add_child_view_at(Some(&mut view), 0);
    with_window(w, |win| win.top_bar = Some(popup.clone()));
    apply_layout(w);
    Ok(())
}

wrap_browser_view_delegate! {
    pub(super) struct TopBarViewDelegate {
        window: WindowId,
    }

    impl ViewDelegate {
        // Stretched across the window, as high as the arrangement's top bar, including
        // the gap above the page. Address-bar suggestions do not fit in it; they are
        // drawn on the surface over the page (`place_dropdown`). The arrangement exists
        // before the window (see `open`); without one, 0 asks for the view's own size.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let height = with_shell(|s| s.win(self.window).arrangement.as_ref().map_or(0, |a| i32::from(a.top_bar.size)));
            Size { width: 1, height }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_drag_handler! {
    struct TopBarDragHandler {
        window: WindowId,
    }

    impl DragHandler {
        // The top bar marks its empty space `app-region: drag`; the window turns those
        // regions into its title bar. They are in the top bar's coordinates, which are the
        // window's: it sits at the window's top left across the whole width.
        fn on_draggable_regions_changed(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            regions: Option<&[DraggableRegion]>,
        ) {
            let window = with_shell(|s| {
                let win = s.win(self.window);
                let bar = win.top_bar_browser.as_ref()?;
                let browser = browser.as_deref()?;
                (bar.identifier() == browser.identifier()).then(|| win.window.clone())?
            });
            if let Some(window) = window {
                window.set_draggable_regions(regions);
            }
        }
    }
}

// The top bar: a popup of the UI page that the UI page draws into. It runs no script
// of its own and has no bridge; it may show only its blank page and opens nothing.
wrap_client! {
    pub struct TopBarClient {
        window: WindowId,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(TopBarLifeSpanHandler::new(self.window))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        // Shortcuts work while the address bar there has the focus.
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        // The UI page opens the top bar's menus (`open_ui_menu`); Chromium's never shows.
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }

        // The top bar is the window's title bar (see `TopBarDragHandler`).
        fn drag_handler(&self) -> Option<DragHandler> {
            Some(TopBarDragHandler::new(self.window))
        }
    }
}

wrap_life_span_handler! {
    struct TopBarLifeSpanHandler {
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
            let browser = browser.cloned();
            with_window(self.window, |win| win.top_bar_browser = browser);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let mut task = DetachTopBarTask::new(self.window);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the top bar");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            with_window(self.window, |win| win.top_bar_browser = None);
            browser_closed();
        }
    }
}

wrap_request_handler! {
    pub(super) struct TopBarRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // Dropping a link on the bar would otherwise navigate it.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            if url != "about:blank" {
                eprintln!("warning: blocked navigation of the top bar");
                return 1;
            }
            0
        }
    }
}

wrap_task! {
    struct DetachTopBarTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let Some(view) = with_window(self.window, |win| win.top_bar.take()).flatten() else { return };
            let mut view = View::from(&view);
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: the top bar has no parent panel to leave"),
            }
            if !with_shell(|s| s.closing || s.win(self.window).closing) {
                apply_layout(self.window);
            }
        }
    }
}
