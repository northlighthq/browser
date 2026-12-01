//! Clients and handlers of the UI, top bar, surface and tab browsers.

use super::*;

// ---------------------------------------------------------------------------
// Clients and handlers (browser process)
// ---------------------------------------------------------------------------

wrap_drag_handler! {
    pub(super) struct TopBarDragHandler {}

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
                let bar = s.top_bar_browser.as_ref()?;
                let browser = browser.as_deref()?;
                (bar.identifier() == browser.identifier()).then(|| s.window.clone())?
            });
            if let Some(window) = window {
                window.set_draggable_regions(regions);
            }
        }
    }
}

wrap_client! {
    pub struct UiClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(UiLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(UiRequestHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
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

wrap_life_span_handler! {
    pub(super) struct UiLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            settings: Option<&mut BrowserSettings>,
            extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // The UI page opens two windows, both blank pages from its main frame: its
            // top bar (see `adopt_top_bar`) while the address bar is set to the top and
            // there is none yet, and its surface for menus (see `adopt_surface`) once.
            let from_ui = browser.as_deref().is_some_and(is_ui_browser)
                && frame.is_some_and(|f| f.is_main() == 1);
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            let name = target_frame_name.map(|n| n.to_string()).unwrap_or_default();
            let blank = url.is_empty() || url == "about:blank";
            let popup = with_shell(|s| match name.as_str() {
                TOP_BAR_NAME if s.top_bar.is_none() => {
                    Some(Popup::TopBar)
                }
                SURFACE_NAME if s.surface.is_none() && s.surface_browser.is_none() => {
                    Some(Popup::Surface)
                }
                // The dock exists on throwaway profiles only (see `build_window`).
                DOCK_HEADER_NAME
                    if s.dock.panel.is_some()
                        && s.dock.header.is_none()
                        && s.dock.header_browser.is_none() =>
                {
                    Some(Popup::DockHeader)
                }
                DOCK_SPLITTER_NAME
                    if s.dock.panel.is_some()
                        && s.dock.splitter.is_none()
                        && s.dock.splitter_browser.is_none() =>
                {
                    Some(Popup::DockSplitter)
                }
                _ => None,
            });
            let Some(popup) = popup.filter(|_| from_ui && blank) else {
                eprintln!("warning: blocked a window opened by the browser UI");
                return 1;
            };
            with_shell(|s| s.opening.push_back(popup));
            if let Some(client) = client {
                *client = Some(match popup {
                    Popup::TopBar => TopBarClient::new(),
                    Popup::Surface => SurfaceClient::new(),
                    Popup::DockHeader => DockPartClient::new(true),
                    Popup::DockSplitter => DockPartClient::new(false),
                });
            }
            // Not the UI's marker: the top bar's document gets no bridge of its own.
            if let Some(extra_info) = extra_info {
                *extra_info = None;
            }
            if let Some(settings) = settings {
                settings.background_color = background();
            }
            0
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
            let browser = browser.cloned();
            with_shell(|s| s.ui_browser = browser.clone());
            if let Some(browser) = &browser {
                follow_service_workers(browser);
            }
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let mut task = DetachUiTask::new();
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the browser UI");
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            browser_router().on_before_close(browser.cloned());
            with_shell(|s| {
                s.ui_browser = None;
                s.subscriber = None;
                s.worker_observer = None;
            });
            browser_closed();
        }
    }
}

wrap_request_handler! {
    pub(super) struct UiRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // The UI browser may only ever show the embedded UI page.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            let allowed = with_shell(|s| url == s.ui_url);
            if !allowed {
                eprintln!("warning: blocked navigation of the browser UI");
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
            eprintln!("error: the browser UI process terminated");
        }
    }
}

// The top bar: a popup of the UI page that the UI page draws into. It runs no script
// of its own and has no bridge; it may show only its blank page and opens nothing.
wrap_client! {
    pub struct TopBarClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(TopBarLifeSpanHandler::new())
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
            Some(TopBarDragHandler::new())
        }
    }
}

wrap_life_span_handler! {
    pub(super) struct TopBarLifeSpanHandler;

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
            with_shell(|s| s.top_bar_browser = browser);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let mut task = DetachTopBarTask::new();
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the top bar");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            with_shell(|s| s.top_bar_browser = None);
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

// The surface menus and dropdowns are drawn on: a popup of the UI page that the UI
// page draws into, in an overlay over the window. Like the top bar it runs no script
// of its own, has no bridge, shows only its blank page and opens nothing.
wrap_client! {
    pub struct SurfaceClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SurfaceLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }
    }
}

wrap_life_span_handler! {
    pub(super) struct SurfaceLifeSpanHandler;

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
            with_shell(|s| s.surface_browser = browser);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // Its overlay goes, never the window (see the divider's `do_close`). The view
            // is held while the overlay lets go of it, so that releasing it here destroys
            // it, and with it the browser.
            // Its overlay goes, never the window, in a task of its own as for the top bar
            // (`DetachTopBarTask`): removing the view from inside `do_close` leaves the
            // browser open.
            let mut task = DetachSurfaceTask::new();
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the menu surface");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            with_shell(|s| s.surface_browser = None);
            browser_closed();
        }
    }
}

// DevTools of a tab, in the dock. Only DevTools' own pages load in them; addresses they
// open become tabs next to the inspected one; of the shortcuts, only the one that
// toggles them works there, so that DevTools keep their own keys (Ctrl+F, Ctrl+P,
// Ctrl+Shift+C).
wrap_client! {
    pub struct DevToolsClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DevToolsLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(DevToolsRequestHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(DevToolsKeyboardHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(DevToolsLoadHandler::new())
        }
    }
}

// The frontend has loaded: the browser's appearance is applied to it (`style_devtools`).
wrap_load_handler! {
    pub(super) struct DevToolsLoadHandler;

    impl LoadHandler {
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            let (Some(browser), true) = (browser, frame.is_some_and(|f| f.is_main() == 1)) else {
                return;
            };
            let mut task = StyleDevToolsTask::new(browser.clone());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule DevTools' appearance; they keep Chromium's");
            }
        }
    }
}

wrap_task! {
    pub(super) struct StyleDevToolsTask {
        browser: Browser,
    }

    impl Task {
        fn execute(&self) {
            style_devtools(&self.browser);
        }
    }
}

// Answers to the steps of `style_devtools`, handled in a task of their own: CEF can
// answer inside `execute_dev_tools_method`, before its id is known.
wrap_dev_tools_message_observer! {
    pub(super) struct DevToolsStyleObserver {
        browser_id: i32,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let result = String::from_utf8_lossy(result.unwrap_or_default()).into_owned();
            let mut task = StyleAnswerTask::new(self.browser_id, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule DevTools' appearance; they keep Chromium's");
            }
        }
    }
}

wrap_task! {
    pub(super) struct StyleAnswerTask {
        browser_id: i32,
        message_id: i32,
        success: bool,
        result: String,
    }

    impl Task {
        fn execute(&self) {
            style_answer(self.browser_id, self.message_id, self.success, &self.result);
        }
    }
}

wrap_life_span_handler! {
    pub(super) struct DevToolsLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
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
            // A web address opened from DevTools (a resource, a link in the console)
            // opens as a tab in the inspected tab's session; nothing else opens.
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            let id = browser.map(|b| b.identifier());
            let inspected = with_shell(|s| {
                s.entries
                    .values()
                    .find(|e| e.devtools_browser.as_ref().is_some_and(|d| Some(d.identifier()) == id))
                    .and_then(|e| e.browser.clone())
            });
            match inspected {
                Some(inspected) if is_web(&url) => open_from(Some(&inspected), url),
                _ => eprintln!("warning: blocked a window opened by DevTools"),
            }
            1
        }

        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            // Their view leaves the dock, never closing the window (see the divider's
            // `do_close`), in a task of its own.
            if let Some(browser) = browser {
                let mut task = DetachDevToolsTask::new(browser.identifier());
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot schedule closing DevTools");
                }
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            browser_closed();
        }
    }
}

wrap_request_handler! {
    pub(super) struct DevToolsRequestHandler;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // The DevTools frontend is built into CEF; it never navigates away.
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            if frame.is_some_and(|f| f.is_main() == 1) && !url.starts_with("devtools://") {
                eprintln!("warning: blocked navigation of DevTools");
                return 1;
            }
            0
        }
    }
}

wrap_keyboard_handler! {
    pub(super) struct DevToolsKeyboardHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(event) = event.filter(|e| e.type_ == KeyEventType::RAWKEYDOWN) else {
                return 0;
            };
            let chord = Chord::new(event.windows_key_code, event.modifiers);
            let toggle = with_shell(|s| {
                matches!(s.keymap.lookup(chord), Some(Target::Action(actions::Action::ToggleDevTools)))
            });
            if toggle {
                post_action(actions::Action::ToggleDevTools);
            }
            i32::from(toggle)
        }
    }
}

wrap_task! {
    pub(super) struct DetachDevToolsTask {
        browser_id: i32,
    }

    impl Task {
        fn execute(&self) {
            detach_devtools(self.browser_id);
        }
    }
}

// The dock's header or splitter, popups of the UI page (see `adopt_dock_part`). Like
// the top bar they run no script of their own, have no bridge, show only their blank
// page and open nothing.
wrap_client! {
    pub struct DockPartClient {
        header: bool,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DockPartLifeSpanHandler::new(self.header))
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
    pub(super) struct DockPartLifeSpanHandler {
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
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
            let browser = browser.cloned();
            with_shell(|s| {
                if self.header {
                    s.dock.header_browser = browser;
                } else {
                    s.dock.splitter_browser = browser;
                }
            });
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // It leaves the dock, never closing the window, in a task of its own as for
            // the top bar (`DetachTopBarTask`).
            let mut task = DetachDockPartTask::new(self.header);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing a part of the dock");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            with_shell(|s| {
                if self.header {
                    s.dock.header_browser = None;
                } else {
                    s.dock.splitter_browser = None;
                }
            });
            browser_closed();
        }
    }
}

wrap_task! {
    pub(super) struct DetachDockPartTask {
        header: bool,
    }

    impl Task {
        fn execute(&self) {
            let view = with_shell(|s| {
                if self.header {
                    s.dock.header.take()
                } else {
                    s.dock.splitter.take()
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

// The split view divider: a page that may only report where it is dragged
// (`Command::DragSplit`, see `UiQueryHandler`) and opens nothing.
wrap_client! {
    pub struct DividerClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DividerLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(DividerRequestHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(DividerContextMenuHandler::new())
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
    pub(super) struct DividerRequestHandler;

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
    pub(super) struct DividerLifeSpanHandler;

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
            with_shell(|s| s.divider_browser = browser.cloned());
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // The overlay is destroyed (sync_divider, or with the window); never close the
            // window from here.
            if let Some((_, overlay)) = with_shell(|s| s.divider.take()) {
                overlay.destroy();
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            browser_router().on_before_close(browser.cloned());
            with_shell(|s| s.divider_browser = None);
            browser_closed();
        }
    }
}

wrap_browser_view_delegate! {
    pub(super) struct DividerViewDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_client! {
    pub struct TabClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(TabLifeSpanHandler::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(TabDisplayHandler::new())
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(TabFindHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(TabLoadHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(PromptPermissionHandler::new())
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(TabDialogHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(TabContextMenuHandler::new())
        }

        fn audio_handler(&self) -> Option<AudioHandler> {
            Some(AudioActivityHandler::new())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(SaveDownloadHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TabRequestHandler::new())
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            // Tabs have no UI bridge; their renderers only ask for cosmetic rules and
            // report login forms.
            match (browser, frame, message) {
                (Some(browser), Some(frame), Some(message)) => i32::from(
                    passwords::on_tab_message(browser, frame, message)
                        || inject::on_browser_message(browser, frame, message),
                ),
                _ => 0,
            }
        }
    }
}

wrap_request_handler! {
    pub(super) struct TabRequestHandler;

    impl RequestHandler {
        // Called on the IO thread for every request of a tab.
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            let initiator = request_initiator.map(|i| i.to_string()).unwrap_or_default();
            Some(BlockingResourceHandler::new(initiator))
        }
    }
}

wrap_resource_request_handler! {
    pub(super) struct BlockingResourceHandler {
        initiator: String,
    }

    impl ResourceRequestHandler {
        // Every path returns explicitly: the cef crate's default value means cancel.
        fn on_before_resource_load(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CONTINUE;
            };
            let browser_id = browser.as_deref().map(|b| b.identifier());
            let Some(kind) = shield::request_type(request.resource_type()) else {
                // A top-level navigation: the count starts again with the new page.
                if let Some(id) = browser_id {
                    shield::reset_blocked(id);
                }
                return ReturnValue::CONTINUE;
            };
            let url = CefString::from(&request.url()).to_string();
            let is_main = frame.as_deref().is_some_and(|f| f.is_main() == 1);
            let source = if self.initiator.is_empty() {
                frame.map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default()
            } else {
                self.initiator.clone()
            };
            // Per-site exceptions follow the tab's top-level page. A main-frame request comes
            // from that page (its initiator is current even while the browser's record of
            // the frame still shows the previous page); a subframe's is asked of the browser.
            let top = if is_main {
                source.clone()
            } else {
                browser
                    .as_deref()
                    .and_then(|b| b.main_frame())
                    .map(|f| CefString::from(&f.url()).to_string())
                    .unwrap_or_default()
            };
            let method = CefString::from(&request.method()).to_string();
            let Some(blocked) = shield::should_block(&url, &source, &top, kind, &method) else {
                return ReturnValue::CONTINUE;
            };
            if let Some(id) = browser_id
                && shield::record_blocked(id, &blocked)
            {
                let mut task = BlockedCountTask::new();
                post_delayed_task(ThreadId::UI, Some(&mut task), BLOCKED_REFRESH_MS);
            }
            ReturnValue::CANCEL
        }
    }
}

wrap_download_handler! {
    pub(super) struct SaveDownloadHandler;

    impl DownloadHandler {
        // The cef crate's default answer cancels every download.
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _request_method: Option<&CefString>) -> i32 {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            let (Some(callback), Some(dir)) = (callback, with_shell(|s| s.download_dir.clone())) else {
                eprintln!("error: download cancelled: no download directory");
                return 0;
            };
            if let Err(e) = std::fs::create_dir_all(&dir) {
                eprintln!("error: download cancelled: cannot create {}: {e}", dir.display());
                return 0;
            }
            let name = downloads::sanitize(&suggested_name.map(|n| n.to_string()).unwrap_or_default());
            let path = downloads::unique_path(&dir, &name, std::path::Path::exists);
            callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return };
            let path = CefString::from(&item.full_path()).to_string();
            // The path is empty until the destination is chosen in `on_before_download`.
            if path.is_empty() {
                return;
            }
            let full = std::path::PathBuf::from(&path);
            let name = full
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(path);
            let state = if item.is_complete() == 1 {
                DownloadState::Done
            } else if item.is_canceled() == 1 {
                DownloadState::Canceled
            } else {
                DownloadState::Running
            };
            let entry = DownloadEntry {
                id: item.id(),
                name,
                received: item.received_bytes(),
                total: item.total_bytes(),
                state,
                // Kept only while running: it is how the download is canceled.
                cancel: (state == DownloadState::Running).then(|| callback.cloned()).flatten(),
                path: full,
            };
            let (id, received, total) = (entry.id, entry.received, entry.total);
            let started = entry.name.clone();
            let previous = with_shell(|s| match s.downloads.iter_mut().find(|d| d.id == entry.id) {
                Some(existing) => Some(std::mem::replace(existing, entry).state),
                None => {
                    s.downloads.push(entry);
                    None
                }
            });
            push_state();
            if previous.is_none() {
                emit(EventKind::DownloadStarted, || Event::DownloadStarted { download: id, name: started });
            }
            match (previous, state) {
                (Some(DownloadState::Running) | None, DownloadState::Done) => {
                    emit(EventKind::DownloadCompleted, || Event::DownloadCompleted { download: id });
                }
                (Some(DownloadState::Running) | None, DownloadState::Canceled) => {
                    emit(EventKind::DownloadCanceled, || Event::DownloadCanceled { download: id });
                }
                (_, DownloadState::Running) => {
                    emit(EventKind::DownloadProgressed, || Event::DownloadProgressed { download: id, received, total });
                }
                _ => {}
            }
        }
    }
}

wrap_audio_handler! {
    pub(super) struct AudioActivityHandler;

    impl AudioHandler {
        // Called on the UI thread whenever the page starts an audio stream. Returning
        // false keeps normal playback (true would capture and mute it); the call itself
        // tells us the tab plays audio, which protects it from freezing and discarding.
        fn audio_parameters(&self, browser: Option<&mut Browser>, _params: Option<&mut AudioParameters>) -> i32 {
            mark_tab(browser, |e| e.played_audio = true);
            0
        }

        fn on_audio_stream_started(&self, browser: Option<&mut Browser>, _params: Option<&AudioParameters>, _channels: i32) {
            set_audible(browser, true);
        }

        fn on_audio_stream_stopped(&self, browser: Option<&mut Browser>) {
            set_audible(browser, false);
        }
    }
}

/// Records whether a tab plays audio and reports a change.
pub(super) fn set_audible(browser: Option<&mut Browser>, audible: bool) {
    let tab = browser.as_deref().and_then(tab_of);
    let mut changed = false;
    update_tab(browser, |e| {
        changed = e.audible != audible;
        e.audible = audible;
    });
    if let (Some(tab), true) = (tab, changed) {
        emit(EventKind::TabAudible, || Event::TabAudible { tab, audible });
    }
}

wrap_find_handler! {
    pub(super) struct TabFindHandler;

    impl FindHandler {
        fn on_find_result(
            &self,
            browser: Option<&mut Browser>,
            _identifier: i32,
            count: i32,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: i32,
            _final_update: i32,
        ) {
            let Some(browser_id) = browser.map(|b| b.identifier()) else { return };
            let is_active = with_shell(|s| {
                let active = s.tabs.active().and_then(|id| s.entries.get(&id))?;
                let matches = active.browser.as_ref()?.identifier() == browser_id;
                if matches {
                    s.find = Some(UiFind { current: active_match_ordinal.max(0), count: count.max(0) });
                }
                Some(matches)
            });
            if is_active == Some(true) {
                push_state();
            }
        }
    }
}

/// Updates a tab's entry without refreshing the UI.
pub(super) fn mark_tab(browser: Option<&mut Browser>, f: impl FnOnce(&mut TabEntry)) {
    let Some(browser_id) = browser.map(|b| b.identifier()) else {
        return;
    };
    with_shell(|s| {
        if let Some(entry) = s.entries.values_mut().find(|e| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        }) {
            f(entry);
        }
    });
}

wrap_permission_handler! {
    pub(super) struct PromptPermissionHandler;

    impl PermissionHandler {
        // Requests the UI can describe (`prompts`) are asked about; anything else, or a
        // request from a browser that is not a tab, is denied without asking.
        fn on_request_media_access_permission(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            match (browser.and_then(|b| tab_of(b)), prompts::media_words(requested_permissions)) {
                (Some(tab), Ok(words)) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    prompts::sentence(&words),
                    String::new(),
                    PromptReply::Media(callback.clone(), requested_permissions),
                ),
                (tab, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
                    if let Some(tab) = tab {
                        remember_permission(tab, &origin, UNDESCRIBED_PERMISSION, false, true);
                    }
                    callback.cancel();
                }
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            match (browser.and_then(|b| tab_of(b)), prompts::permission_words(requested_permissions)) {
                (Some(tab), Ok(words)) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    prompts::sentence(&words),
                    String::new(),
                    PromptReply::Permission(callback.clone()),
                ),
                (tab, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
                    if let Some(tab) = tab {
                        remember_permission(tab, &origin, UNDESCRIBED_PERMISSION, false, true);
                    }
                    callback.cont(PermissionRequestResult::DENY);
                }
            }
            1
        }
    }
}

/// What the lock card says a site asked for when the browser could not describe it.
pub(super) const UNDESCRIBED_PERMISSION: &str = "use something the browser cannot describe";

pub(super) fn log_denied(origin: &str, unknown: u32) {
    eprintln!(
        "warning: denied a permission request from {origin} for unsupported permissions {unknown:#x}"
    );
}
