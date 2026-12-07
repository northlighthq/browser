//! The UI page's own browser: its view (the sidebar, or the settings over the whole
//! window), its client and handlers, and its DevTools channel, through which the browser
//! runs the page's functions as user gestures and follows service workers.

use super::*;

/// Runs `expression` in the UI page through DevTools as a user gesture and returns the
/// message id its result arrives with (in `UiDevToolsObserver`).
pub(in crate::shell) fn evaluate_as_gesture(ui: &Browser, expression: &str) -> Result<i32, String> {
    let host = ui.host().ok_or("no host for the browser UI")?;
    let mut params = dictionary_value_create().ok_or("cannot create DevTools parameters")?;
    params.set_string(
        Some(&CefString::from("expression")),
        Some(&CefString::from(expression)),
    );
    params.set_bool(Some(&CefString::from("userGesture")), 1);
    params.set_bool(Some(&CefString::from("returnByValue")), 1);
    let id = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Runtime.evaluate")),
        Some(&mut params),
    );
    if id == 0 {
        return Err("DevTools refused the request".to_string());
    }
    Ok(id)
}

/// Observes window `w`'s UI page through DevTools: the answers to what the browser runs
/// there as user gestures (`evaluate_as_gesture`), and, on one UI page at a time, service
/// worker versions (see `follow_service_workers`).
fn observe_ui_devtools(w: WindowId, ui: &Browser) {
    let Some(host) = ui.host() else {
        eprintln!(
            "warning: no host for the browser UI; service workers of discarded tabs are left running"
        );
        return;
    };
    let mut observer = UiDevToolsObserver::new(w);
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut observer)) else {
        eprintln!(
            "warning: cannot observe DevTools events; service workers of discarded tabs are left running"
        );
        return;
    };
    with_window(w, |win| win.ui_observer = Some(registration));
    if with_shell(|s| s.worker_observer.is_none()) {
        follow_service_workers(w, ui);
    }
}

/// Follows service worker versions through the DevTools `ServiceWorker` domain on window
/// `w`'s UI browser, which reports the workers of every origin in the profile (see
/// `workers`). Without it, discarding a tab leaves its running worker to Chromium's
/// idle timeout. One UI page follows them; when its window closes, another takes over.
fn follow_service_workers(w: WindowId, ui: &Browser) {
    with_shell(|s| s.worker_observer = Some(w));
    devtools(ui, "ServiceWorker.enable", &[]);
}

/// Whether a `Runtime.evaluate` of one of the UI page's window-opening functions
/// (`openTopBar`, `openSurface`, `openDockHeader`, `openDockSplitter`) succeeded and the
/// function returned `true`: the window opened.
fn window_opened(success: i32, result: Option<&[u8]>) -> bool {
    success == 1
        && serde_json::from_slice::<serde_json::Value>(result.unwrap_or_default())
            .is_ok_and(|v| v["result"]["value"] == true)
}

wrap_dev_tools_message_observer! {
    struct UiDevToolsObserver {
        window: WindowId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let w = self.window;
            if is_lend_message(message_id) {
                let result = result.unwrap_or_default().to_vec();
                let mut task = LendAnswerTask::new(w, message_id, success == 1, result);
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot post the UI page's answer about its downloads' files");
                }
                return;
            }
            let (top_bar, surface, dock_part) = with_shell(|s| {
                let top_bar = s.win(w).top_bar_request == Some(message_id);
                if top_bar {
                    s.win_mut(w).top_bar_request = None;
                }
                let surface = s.win(w).surface_request == Some(message_id);
                if surface {
                    s.win_mut(w).surface_request = None;
                }
                let header = s.win(w).dock.header_request == Some(message_id);
                if header {
                    s.win_mut(w).dock.header_request = None;
                }
                let splitter = s.win(w).dock.splitter_request == Some(message_id);
                if splitter {
                    s.win_mut(w).dock.splitter_request = None;
                }
                let card = s.win(w).search_card_request == Some(message_id);
                if card {
                    s.win_mut(w).search_card_request = None;
                }
                let part = if header {
                    Some("dock's header")
                } else if splitter {
                    Some("dock's splitter")
                } else {
                    card.then_some("sources card")
                };
                (top_bar, surface, part)
            });
            if let Some(part) = dock_part {
                // `openDockHeader`, `openDockSplitter` and `openSearchCard` return whether
                // the window opened.
                if !window_opened(success, result) {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("error: the browser UI could not open the {part}: {detail}");
                }
                return;
            }
            if surface {
                if !window_opened(success, result) {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("warning: the browser UI could not open its menu surface: {detail}; menus are native");
                }
                return;
            }
            if top_bar {
                // `openTopBar` returns whether the window opened (see `ensure_top_bar`).
                if !window_opened(success, result) {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("error: the browser UI could not open the top bar: {detail}");
                }
                return;
            }
            if success == 0 {
                let detail = String::from_utf8_lossy(result.unwrap_or_default());
                eprintln!("error: DevTools command on the browser UI failed: {detail}");
            }
        }

        fn on_dev_tools_event(&self, _browser: Option<&mut Browser>, method: Option<&CefString>, params: Option<&[u8]>) {
            if method.is_some_and(|m| m.to_string() == "ServiceWorker.workerVersionUpdated")
                && with_shell(|s| s.worker_observer == Some(self.window))
                && let Err(e) = with_shell(|s| s.workers.update(params.unwrap_or_default()))
            {
                eprintln!("error: {e}");
            }
        }
    }
}

wrap_browser_view_delegate! {
    pub(in crate::shell) struct UiViewDelegate {
        window: WindowId,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let w = self.window;
            let (sidebar, open, window) = with_shell(|s| (sidebar_width(s, w), s.win(w).settings_open, s.win(w).window.clone()));
            let width = match window {
                // The settings cover the page area (see `show_settings`).
                Some(window) if open => View::from(&window).size().width,
                // The arrangement's sidebar, or on its way there (see `set_compact`). It
                // exists before the window (see `open`); without one, 0 asks for the
                // view's own size.
                _ => sidebar.unwrap_or(0),
            };
            Size { width, height: WINDOW_SIZE.height }
        }
    }

    impl BrowserViewDelegate {
        // The only popups the UI page may open are its top bar and its surface (see
        // `on_before_popup`).
        fn delegate_for_popup_browser_view(
            &self,
            _browser_view: Option<&mut BrowserView>,
            _settings: Option<&BrowserSettings>,
            _client: Option<&mut Client>,
            is_devtools: i32,
        ) -> Option<BrowserViewDelegate> {
            if is_devtools != 0 {
                return None;
            }
            let w = self.window;
            match with_shell(|s| s.win(w).opening.front().copied()) {
                Some(Popup::Surface) => Some(SurfaceViewDelegate::new()),
                Some(Popup::DockHeader) => Some(DockPartViewDelegate::new(DOCK_HEADER_HEIGHT)),
                Some(Popup::DockSplitter) => Some(DockPartViewDelegate::new(PAGE_MARGIN)),
                Some(Popup::SearchCard) => Some(SearchCardViewDelegate::new()),
                _ => Some(TopBarViewDelegate::new(w)),
            }
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: i32,
        ) -> i32 {
            // DevTools (remote debugging on a throwaway profile) get a window of their own.
            let Some(popup) = popup_browser_view.filter(|_| is_devtools == 0) else {
                return 0;
            };
            let w = self.window;
            let popup_kind = with_shell(|s| s.win_mut(w).opening.pop_front());
            if let Some(part @ (Popup::DockHeader | Popup::DockSplitter)) = popup_kind {
                if let Err(e) = adopt_dock_part(w, popup, part) {
                    eprintln!("error: cannot show a part of the dock: {e}");
                    // Closed rather than shown as a stray window.
                    if let Some(host) = popup.browser().and_then(|b| b.host()) {
                        host.close_browser(1);
                    }
                }
                return 1;
            }
            if popup_kind == Some(Popup::SearchCard) {
                if let Err(e) = search_card::adopt(w, popup) {
                    eprintln!("warning: {e}; Search shows no sources card");
                    // Closed rather than shown as a stray window.
                    if let Some(host) = popup.browser().and_then(|b| b.host()) {
                        host.close_browser(1);
                    }
                }
                return 1;
            }
            if popup_kind == Some(Popup::Surface) {
                return match adopt_surface(w, popup) {
                    Ok(()) => 1,
                    Err(e) => {
                        eprintln!("warning: {e}; menus are native");
                        // Closed rather than shown as a stray window.
                        if let Some(host) = popup.browser().and_then(|b| b.host()) {
                            host.close_browser(1);
                        }
                        1
                    }
                };
            }
            match adopt_top_bar(w, popup) {
                Ok(()) => 1,
                Err(e) => {
                    eprintln!("error: cannot show the top bar: {e}");
                    // CEF then shows it in a window of its own, which is visible and
                    // can be closed, rather than losing it.
                    0
                }
            }
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_client! {
    pub struct UiClient {
        window: WindowId,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(UiLifeSpanHandler::new(self.window))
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

        // The settings' choosers (`run_file_dialog`: a backup, a plugin package, the
        // sync folder) ask through it; without one CEF's Alloy style cancels them.
        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(PortalDialogHandler::new())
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
    struct UiLifeSpanHandler {
        window: WindowId,
    }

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
            let w = self.window;
            let from_ui = browser.as_deref().and_then(ui_window_of) == Some(w)
                && frame.is_some_and(|f| f.is_main() == 1);
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            let name = target_frame_name.map(|n| n.to_string()).unwrap_or_default();
            let blank = url.is_empty() || url == "about:blank";
            let popup = with_shell(|s| match name.as_str() {
                TOP_BAR_NAME if s.win(w).top_bar.is_none() => {
                    Some(Popup::TopBar)
                }
                SURFACE_NAME if s.win(w).surface.is_none() && s.win(w).surface_browser.is_none() => {
                    Some(Popup::Surface)
                }
                // The dock exists on throwaway profiles only (see `build_window`).
                DOCK_HEADER_NAME
                    if s.win(w).dock.panel.is_some()
                        && s.win(w).dock.header.is_none()
                        && s.win(w).dock.header_browser.is_none() =>
                {
                    Some(Popup::DockHeader)
                }
                DOCK_SPLITTER_NAME
                    if s.win(w).dock.panel.is_some()
                        && s.win(w).dock.splitter.is_none()
                        && s.win(w).dock.splitter_browser.is_none() =>
                {
                    Some(Popup::DockSplitter)
                }
                SEARCH_CARD_NAME
                    if s.win(w).search_card.is_none() && s.win(w).search_card_browser.is_none() =>
                {
                    Some(Popup::SearchCard)
                }
                _ => None,
            });
            let Some(popup) = popup.filter(|_| from_ui && blank) else {
                eprintln!("warning: blocked a window opened by the browser UI");
                return 1;
            };
            with_shell(|s| s.win_mut(w).opening.push_back(popup));
            if let Some(client) = client {
                *client = Some(match popup {
                    Popup::TopBar => TopBarClient::new(w),
                    Popup::Surface => SurfaceClient::new(w),
                    Popup::DockHeader => DockPartClient::new(w, true),
                    Popup::DockSplitter => DockPartClient::new(w, false),
                    Popup::SearchCard => SearchCardClient::new(w),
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
            let w = self.window;
            let browser = browser.cloned();
            with_window(w, |win| win.ui_browser = browser.clone());
            if let Some(browser) = &browser {
                observe_ui_devtools(w, browser);
            }
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            let mut task = DetachUiTask::new(self.window);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing the browser UI");
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            browser_router().on_before_close(browser.cloned());
            let w = self.window;
            let follower = with_shell(|s| {
                let win = s.win_mut(w);
                win.ui_browser = None;
                win.subscriber = None;
                // Its DevTools observer is a CEF object, released with its browser.
                win.ui_observer = None;
                if s.worker_observer != Some(w) {
                    return None;
                }
                s.worker_observer = None;
                // Another window's UI page follows the service workers from now on.
                s.windows
                    .iter()
                    .filter(|(other, _)| **other != w)
                    .find_map(|(other, win)| Some((*other, win.ui_browser.clone()?)))
            });
            if let Some((other, ui)) = follower {
                follow_service_workers(other, &ui);
            }
            browser_closed();
        }
    }
}

wrap_request_handler! {
    struct UiRequestHandler;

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

wrap_task! {
    struct DetachUiTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let (view, overlay) = with_window(self.window, |win| (win.ui_view.take(), win.sidebar_overlay.take())).unwrap_or((None, None));
            let Some(overlay) = overlay else {
                if view.is_some() {
                    eprintln!("error: the browser UI view has no overlay to leave");
                }
                return;
            };
            // The UI view is in an overlay (see `adopt_sidebar`). Held while the overlay
            // lets go of it, so that releasing it here destroys the view, and with it
            // the browser, as for the surface.
            let view = overlay.contents_view();
            overlay.destroy();
            drop(view);
        }
    }
}
