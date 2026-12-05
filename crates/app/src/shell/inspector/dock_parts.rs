//! The dock's header and splitter: windows the UI page opens and draws into, adopted as
//! views of the dock, like the top bar.

use super::*;

/// Window names the UI page gives the dock's header and splitter (`window.open`); see
/// `on_before_popup`.
pub(in crate::shell) const DOCK_HEADER_NAME: &str = "browser-dock-header";

pub(in crate::shell) const DOCK_SPLITTER_NAME: &str = "browser-dock-splitter";

/// Asks the UI page to open the dock's header and splitter, once, the first time
/// DevTools open (as for the top bar, see `ensure_top_bar`). Until they arrive the
/// dock shows DevTools alone.
pub(super) fn ensure_dock_parts(w: WindowId) {
    let (ui, header, splitter) = with_shell(|s| {
        let d = &s.win(w).dock;
        (
            s.win(w).ui_browser.clone(),
            d.header.is_none() && d.header_browser.is_none() && d.header_request.is_none(),
            d.splitter.is_none() && d.splitter_browser.is_none() && d.splitter_request.is_none(),
        )
    });
    let Some(ui) = ui else {
        return;
    };
    if header {
        match evaluate_as_gesture(&ui, "openDockHeader()") {
            Ok(id) => with_shell(|s| s.win_mut(w).dock.header_request = Some(id)),
            Err(e) => eprintln!("error: cannot ask the browser UI to open the dock's header: {e}"),
        }
    }
    if splitter {
        match evaluate_as_gesture(&ui, "openDockSplitter()") {
            Ok(id) => with_shell(|s| s.win_mut(w).dock.splitter_request = Some(id)),
            Err(e) => {
                eprintln!("error: cannot ask the browser UI to open the dock's splitter: {e}")
            }
        }
    }
}

/// Puts the dock's header (above the tools) or splitter (on the edge facing the pages),
/// windows the UI page opened, in the dock. As popups of the UI page they share its
/// renderer and the UI page draws into them, like the top bar.
pub(in crate::shell) fn adopt_dock_part(
    w: WindowId,
    popup: &BrowserView,
    part: Popup,
) -> Result<(), String> {
    let (parent, layout) = with_shell(|s| match part {
        Popup::DockHeader => (
            s.win(w).dock.column.clone(),
            s.win(w).dock.column_layout.clone(),
        ),
        _ => (
            s.win(w).dock.panel.clone(),
            s.win(w).dock.panel_layout.clone(),
        ),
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
        Popup::DockHeader => s.win_mut(w).dock.header = Some(popup.clone()),
        _ => s.win_mut(w).dock.splitter = Some(popup.clone()),
    });
    arrange_dock(w);
    Ok(())
}

// The dock's header or splitter: a popup of the UI page (see `adopt_dock_part`).
wrap_browser_view_delegate! {
    // `size`: its height (header) or its width and height (splitter), in DIP; the
    // dock's box layout uses the one along its axis.
    pub(in crate::shell) struct DockPartViewDelegate {
        size: i32,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: self.size, height: self.size }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// The dock's header or splitter, popups of the UI page (see `adopt_dock_part`). Like
// the top bar they run no script of their own, have no bridge, show only their blank
// page and open nothing.
wrap_client! {
    pub struct DockPartClient {
        window: WindowId,
        header: bool,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DockPartLifeSpanHandler::new(self.window, self.header))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        // Shortcuts work while the header has the focus.
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct DockPartLifeSpanHandler {
        window: WindowId,
        header: bool,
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
            with_shell(|s| {
                if self.header {
                    s.win_mut(w).dock.header_browser = browser;
                } else {
                    s.win_mut(w).dock.splitter_browser = browser;
                }
            });
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let w = self.window;
            // It leaves the dock, never closing the window, in a task of its own as for
            // the top bar (`DetachTopBarTask`).
            let mut task = DetachDockPartTask::new(w, self.header);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing a part of the dock");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            let w = self.window;
            with_shell(|s| {
                if self.header {
                    s.win_mut(w).dock.header_browser = None;
                } else {
                    s.win_mut(w).dock.splitter_browser = None;
                }
            });
            browser_closed();
        }
    }
}

wrap_task! {
    struct DetachDockPartTask {
        window: WindowId,
        header: bool,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let view = with_shell(|s| {
                if self.header {
                    s.win_mut(w).dock.header.take()
                } else {
                    s.win_mut(w).dock.splitter.take()
                }
            });
            let Some(view) = view else { return };
            let mut view = View::from(&view);
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: a part of the dock has no panel to leave"),
            }
        }
    }
}
