//! Developer tools (DevTools) for tabs, shown in the dock beside or below the pages.
//! Throwaway profiles only: on the real profile every entry point refuses (see
//! `devtools_allowed`).
//!
//! Each tab's DevTools frontend is a browser of its own in the tab's session, connected to
//! its page through a local WebSocket bridge (see `bridge`) rather than Chromium's remote
//! debugging port, which stays off.

use super::*;

mod bridge;
mod dock_panel;
mod dock_parts;
mod theme;
pub(super) use bridge::*;
pub(super) use dock_panel::*;
pub(super) use dock_parts::*;
pub(super) use theme::*;

/// Whether developer tools may be used: only on a throwaway profile. On the real
/// profile, anything able to drive DevTools would reach its cookies and storage.
pub(super) fn devtools_allowed(w: WindowId) -> Result<(), String> {
    let (throwaway, dock) = with_shell(|s| (s.throwaway, s.win(w).dock.panel.is_some()));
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
    with_shell(|s| s.notices.push(Level::Info, Topic::DevTools, notice));
    push_state();
    Err(reason.into())
}

/// Opens DevTools for `tab` in the dock, showing the element at `point` if given. When
/// they are open already, they show that element, and the dock comes back if it was
/// sliding out. Otherwise their connection to the page starts first (`Bridge`), and
/// their view follows once it listens (`devtools_listening`).
pub(super) fn open_devtools(w: WindowId, tab: TabId, point: Option<Point>) -> Result<(), String> {
    devtools_allowed(w)?;
    let state = with_shell(|s| {
        // These DevTools stay if they were about to close.
        if let Some(motion) = &mut s.win_mut(w).dock.motion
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
            sync_dock(w, true);
            Ok(())
        }
        // Starting: the element is revealed once they are connected.
        (true, false) => Ok(()),
        (false, _) => {
            ensure_dock_parts(w);
            start_bridge(tab, point, 1)
        }
    }
}

/// Opens the active tab's DevTools, or closes them when they are on screen.
pub(super) fn toggle_devtools(w: WindowId) -> Result<(), String> {
    devtools_allowed(w)?;
    leave_fullscreen(w);
    let (tab, shown) = with_shell(|s| {
        let tab = s.win(w).tabs.active();
        let has = tab.is_some_and(|t| s.entries.get(&t).is_some_and(|e| e.devtools.is_some()));
        (tab, has && s.win(w).dock.open)
    });
    let tab = tab.ok_or("there is no tab to inspect")?;
    if shown {
        slide_devtools_out(w);
        Ok(())
    } else {
        open_devtools(w, tab, None)
    }
}

/// Slides the dock out and closes the active tab's DevTools once it is out.
pub(super) fn slide_devtools_out(w: WindowId) {
    let tab = with_shell(|s| {
        let tab = s
            .win(w)
            .tabs
            .active()
            .filter(|t| s.entries.get(t).is_some_and(|e| e.devtools.is_some()))?;
        s.win_mut(w).dock.open = false;
        Some(tab)
    });
    if let Some(tab) = tab {
        move_dock(w, 0.0, Some(tab));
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
fn detach_devtools(w: WindowId, browser_id: i32) {
    let is_it = |b: &Option<Browser>| b.as_ref().is_some_and(|b| b.identifier() == browser_id);
    // Applying their appearance ends with them.
    let style = with_shell(|s| {
        s.devtools_sheets.remove(&browser_id);
        s.devtools_styles.remove(&browser_id)
    });
    drop(style);
    let found = with_shell(|s| {
        if let Some(at) = s.win(w).dock.closing.iter().position(|(b, _)| is_it(b)) {
            return Some((s.win_mut(w).dock.closing.remove(at).1, None));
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
        sync_dock(w, false);
        push_state();
    }
}

/// Creates `tab`'s DevTools view in the dock's column, in the tab's session (so a
/// private tab's DevTools keep nothing on disk either), and watches the page's
/// DevTools session for the bridge.
pub(super) fn create_devtools(tab: TabId, url: &str, session: Session) -> Result<(), String> {
    let (w, column, layout, page) = with_shell(|s| {
        let w = s.window_of_tab(tab).unwrap_or_default();
        (
            w,
            s.win(w).dock.column.clone(),
            s.win(w).dock.column_layout.clone(),
            s.entries.get(&tab).and_then(|e| e.browser.clone()),
        )
    });
    let (Some(column), Some(layout)) = (column, layout) else {
        return Err("the dock is not ready".into());
    };
    let host = page
        .and_then(|p| p.host())
        .ok_or("the tab has no page to inspect")?;
    let mut observer = BridgeObserver::new(tab);
    let registration = host
        .add_dev_tools_message_observer(Some(&mut observer))
        .ok_or("cannot watch the page's DevTools session")?;
    // DevTools get a session of their own in the page's: first its target id.
    let target_request =
        host.execute_dev_tools_method(0, Some(&CefString::from("Target.getTargetInfo")), None);
    if target_request == 0 {
        return Err("cannot ask the page for its DevTools target".into());
    }
    let mut context = request_context(session)?;
    let view = browser_view_create(
        Some(&mut DevToolsClient::new()),
        Some(&CefString::from(url)),
        Some(&BrowserSettings {
            background_color: background(),
            ..Default::default()
        }),
        None,
        context.as_mut(),
        Some(&mut DevToolsViewDelegate::new(tab)),
    )
    .ok_or("cannot create the DevTools view")?;
    // Registered before the view joins the window, where CEF creates its browser.
    with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        entry.devtools = Some(view.clone());
        let bridge = entry.bridge.as_mut()?;
        bridge.observer = Some(registration);
        bridge.target_request = Some(target_request);
        Some(())
    })
    .ok_or_else(|| format!("no tab {tab}"))?;
    let mut as_view = View::from(&view);
    as_view.set_visible(0);
    column.add_child_view(Some(&mut as_view));
    layout.set_flex_for_view(Some(&mut as_view), 1);
    sync_dock(w, true);
    push_state();
    Ok(())
}

wrap_browser_view_delegate! {
    struct DevToolsViewDelegate {
        tab: TabId,
    }

    impl ViewDelegate {
        // As small as a tab's: the dock's column gives them its room by flex weight.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            let bound = with_shell(|s| {
                let entry = s.entries.get_mut(&self.tab)?;
                entry.devtools_browser = Some(browser.clone());
                Some(())
            });
            if bound.is_none() {
                eprintln!("error: DevTools created for unknown tab {}", self.tab);
            }
            theme_devtools(browser);
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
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
    struct DevToolsLoadHandler;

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

wrap_life_span_handler! {
    struct DevToolsLifeSpanHandler;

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
                Some(inspected) if is_web(&url) => open_from(Some(&inspected), url, true),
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
            if let Some(browser) = browser
                && let Some(w) = browser_window(browser)
            {
                let mut task = DetachDevToolsTask::new(w, browser.identifier());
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
    struct DevToolsRequestHandler;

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
    struct DevToolsKeyboardHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let (Some(event), Some(w)) = (event, browser.as_deref().and_then(browser_window)) else {
                return 0;
            };
            if escape_chord(w, event) || hint_key_event(w, event) {
                return 1;
            }
            if event.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            let chord = Chord::new(event.windows_key_code, event.modifiers);
            // DevTools keep their own keys, but for closing them and leaving them with
            // F6 (`focus_regions`).
            let action = with_shell(|s| match s.keymap.lookup(chord) {
                Some(Target::Action(
                    action @ (actions::Action::ToggleDevTools
                    | actions::Action::FocusNextRegion
                    | actions::Action::FocusPreviousRegion),
                )) => Some(action),
                _ => None,
            });
            if let Some(action) = action {
                post_action(w, action);
            }
            i32::from(action.is_some())
        }
    }
}

wrap_task! {
    struct DetachDevToolsTask {
        window: WindowId,
        browser_id: i32,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            detach_devtools(w, self.browser_id);
        }
    }
}
