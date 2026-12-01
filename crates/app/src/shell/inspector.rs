//! DevTools' connection to the page they inspect, and their appearance.

use super::*;

// ---------------------------------------------------------------------------
// DevTools' connection to the page they inspect
// ---------------------------------------------------------------------------

/// The WebSocket server between one tab's DevTools and its page (see `devtools`).
#[derive(Default)]
pub(super) struct Bridge {
    pub(super) port: u16,
    pub(super) token: String,
    pub(super) server: Option<Server>,
    pub(super) connection: Option<i32>,
    /// The inspected page, and the browser's watch on its DevTools session
    /// (`BridgeObserver`).
    pub(super) page: Option<Browser>,
    pub(super) observer: Option<Registration>,
    /// DevTools' own session in the page's (see `devtools`), once attached, and the
    /// requests on the way to it: the page's target, then the attachment.
    pub(super) session: Option<String>,
    pub(super) target_request: Option<i32>,
    pub(super) attach_request: Option<i32>,
    /// The frontend's messages that arrived before DevTools' session existed.
    pub(super) queue: Vec<Vec<u8>>,
    /// The next id of the browser's own requests in DevTools' session.
    pub(super) next_id: i64,
    /// The element to show once DevTools are ready, in the page's coordinates.
    pub(super) inspect: Option<Point>,
    /// The frontend's `DOM.enable`, once forwarded, until it is answered.
    pub(super) dom_enable: Option<i64>,
    /// The frontend's DOM domain is on: DevTools can show an element.
    pub(super) dom_ready: bool,
    /// The browser's `DOM.getNodeForLocation` for `inspect`, on its way.
    pub(super) locate: Option<i64>,
    /// A message from the frontend was refused (and logged) already.
    pub(super) refused: bool,
}

/// Most frontend messages kept while DevTools' session is being attached.
pub(super) const BRIDGE_QUEUE: usize = 1000;

impl Bridge {
    /// Stops listening. DevTools' session is detached when the result is dropped, which
    /// the caller does outside the shell's borrow (it calls CEF).
    pub(super) fn stop(mut self) -> StoppedBridge {
        if let Some(server) = self.server.take() {
            server.shutdown();
        }
        StoppedBridge {
            page: self.page.take(),
            session: self.session.take(),
            _observer: self.observer.take(),
        }
    }
}

/// A stopped bridge: dropping it detaches DevTools' session from the page, so that
/// Chromium ends what DevTools turned on there (breakpoints, a pause, the element
/// picker, enabled domains).
pub(super) struct StoppedBridge {
    pub(super) page: Option<Browser>,
    pub(super) session: Option<String>,
    pub(super) _observer: Option<Registration>,
}

impl Drop for StoppedBridge {
    fn drop(&mut self) {
        let (Some(host), Some(session)) =
            (self.page.as_ref().and_then(|p| p.host()), &self.session)
        else {
            return;
        };
        let Some(mut params) = dictionary_value_create() else {
            return eprintln!("error: cannot create DevTools parameters; DevTools' session stays");
        };
        params.set_string(
            Some(&CefString::from("sessionId")),
            Some(&CefString::from(session.as_str())),
        );
        let id = host.execute_dev_tools_method(
            0,
            Some(&CefString::from("Target.detachFromTarget")),
            Some(&mut params),
        );
        if id == 0 {
            eprintln!("error: cannot detach DevTools' session from the page");
        }
    }
}

/// Attempts at finding a free port for a bridge.
pub(super) const BRIDGE_ATTEMPTS: u32 = 5;

/// `buf.len()` random bytes, in hex.
pub(super) fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| format!("no randomness for DevTools: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Starts the bridge for `tab`'s DevTools on a random port (attempt `attempt`).
pub(super) fn start_bridge(tab: TabId, point: Option<Point>, attempt: u32) -> Result<(), String> {
    let token = random_hex(16)?;
    let mut port_bytes = [0u8; 2];
    getrandom::fill(&mut port_bytes).map_err(|e| format!("no randomness for DevTools: {e}"))?;
    // Above the registered ports' usual range, below the ephemeral ones Linux hands out.
    let port = 20_000 + u16::from_le_bytes(port_bytes) % 12_000;
    with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        entry.bridge = Some(Bridge {
            port,
            token: token.clone(),
            page: entry.browser.clone(),
            next_id: devtools::ID_OFFSET,
            inspect: point,
            ..Bridge::default()
        });
        Some(())
    })
    .ok_or_else(|| format!("no tab {tab}"))?;
    let mut handler = BridgeServerHandler::new(tab, attempt, token, Arc::new(Mutex::new(None)));
    server_create(
        Some(&CefString::from("127.0.0.1")),
        port,
        1,
        Some(&mut handler),
    );
    Ok(())
}

/// The bridge's server started (`running`) or failed to: DevTools' view is created, or
/// another port is tried.
pub(super) fn bridge_created(tab: TabId, attempt: u32, server: Option<Server>, running: bool) {
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        let bridge = entry.bridge.as_mut()?;
        Some((
            bridge.port,
            bridge.token.clone(),
            bridge.inspect.clone(),
            entry.session,
        ))
    });
    let Some((port, token, inspect, session)) = found else {
        // The tab or its DevTools went meanwhile.
        if let Some(server) = server {
            server.shutdown();
        }
        return;
    };
    if !running {
        with_shell(|s| s.entries.get_mut(&tab).map(|e| e.bridge = None));
        let next = if attempt < BRIDGE_ATTEMPTS {
            start_bridge(tab, inspect, attempt + 1)
        } else {
            Err(format!(
                "no free port for DevTools after {BRIDGE_ATTEMPTS} attempts"
            ))
        };
        if let Err(e) = next {
            eprintln!("error: cannot open DevTools: {e}");
            with_shell(|s| s.notice = Some(format!("Developer tools could not open: {e}.")));
            push_state();
        }
        return;
    }
    with_shell(|s| {
        if let Some(bridge) = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut()) {
            bridge.server = server;
        }
    });
    if let Err(e) = create_devtools(tab, &devtools::frontend_url(port, &token), session) {
        eprintln!("error: cannot open DevTools: {e}");
        let bridge = with_shell(|s| s.entries.get_mut(&tab).and_then(|e| e.bridge.take()));
        drop(bridge.map(Bridge::stop));
    }
}

/// Creates `tab`'s DevTools view in the dock's column, in the tab's session (so a
/// private tab's DevTools keep nothing on disk either), and watches the page's
/// DevTools session for the bridge.
pub(super) fn create_devtools(tab: TabId, url: &str, session: Session) -> Result<(), String> {
    let (column, layout, page) = with_shell(|s| {
        (
            s.dock.column.clone(),
            s.dock.column_layout.clone(),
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
    sync_dock(true);
    push_state();
    Ok(())
}

/// A message from `tab`'s DevTools frontend, passed to their session in the page (see
/// `devtools::to_page`), or kept until that session exists.
pub(super) fn bridge_to_page(tab: TabId, data: &[u8]) {
    let ready = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab)?.bridge.as_mut()?;
        if bridge.session.is_some() {
            return Some(true);
        }
        if bridge.queue.len() < BRIDGE_QUEUE {
            bridge.queue.push(data.to_vec());
        } else {
            eprintln!("warning: dropped a message from DevTools: their session is not ready");
        }
        Some(false)
    });
    if ready != Some(true) {
        return;
    }
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        let bridge = entry.bridge.as_mut()?;
        let message = devtools::to_page(data, bridge.session.as_deref()?);
        if let Ok(m) = &message
            && m.method == "DOM.enable"
        {
            bridge.dom_enable = Some(m.id);
        }
        Some((message, bridge.page.clone()))
    });
    let Some((message, page)) = found else { return };
    let message = match message {
        Ok(message) => message,
        Err(refusal) => {
            // Answered with an error; logged once per DevTools, as the frontend asks
            // for some of these every time it starts (`Target.setRemoteLocations`).
            let answer = refusal.answer();
            let target = with_shell(|s| {
                let b = s.entries.get_mut(&tab)?.bridge.as_mut()?;
                if !std::mem::replace(&mut b.refused, true) {
                    eprintln!(
                        "warning: refused a message from DevTools: {} (further refusals are not logged)",
                        refusal.reason
                    );
                }
                Some((b.server.clone()?, b.connection?))
            });
            if let (Some(answer), Some((server, connection))) = (answer, target) {
                server.send_web_socket_message(connection, Some(answer.as_bytes()));
            }
            return;
        }
    };
    let Some(host) = page.and_then(|p| p.host()) else {
        return;
    };
    if host.send_dev_tools_message(Some(message.message.as_bytes())) == 0 {
        eprintln!("warning: a message from DevTools did not reach the page");
    }
}

/// A message from the page, for `tab`'s DevTools or the browser (see
/// `devtools::from_page`). The browser's own answers attach DevTools' session and show
/// the element "Inspect" asked for.
pub(super) fn bridge_to_frontend(tab: TabId, data: &[u8]) {
    let found = with_shell(|s| {
        let b = s.entries.get(&tab)?.bridge.as_ref()?;
        Some((
            b.session.clone().unwrap_or_default(),
            b.server.clone(),
            b.connection,
            (b.locate, b.dom_enable),
        ))
    });
    let Some((session, server, connection, (locate, dom_enable))) = found else {
        return;
    };
    let route = match devtools::from_page(data, &session) {
        Ok(route) => route,
        Err(e) => return eprintln!("warning: dropped a message for DevTools: {e}"),
    };
    match route {
        // CEF can answer inside `execute_dev_tools_method`, before its id is known here:
        // the answers to the bridge's own requests are looked at in a task of their own.
        devtools::FromPage::Browser(Some(id), answer) if session.is_empty() || locate.is_some() => {
            let mut task = BridgeAnswerTask::new(tab, id, answer.to_string());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule an answer for DevTools");
            }
        }
        devtools::FromPage::Browser(..) => {}
        devtools::FromPage::Frontend(out) => {
            if let (Some(server), Some(connection)) = (server, connection) {
                server.send_web_socket_message(connection, Some(&out));
            }
            // The frontend's DOM domain is on: DevTools can show an element now.
            let ready = dom_enable.is_some()
                && serde_json::from_slice::<serde_json::Value>(&out)
                    .is_ok_and(|v| v["id"].as_i64() == dom_enable && v.get("sessionId").is_none());
            if ready {
                with_shell(|s| {
                    if let Some(bridge) = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut()) {
                        bridge.dom_enable = None;
                        bridge.dom_ready = true;
                    }
                });
                reveal_inspected(tab);
            }
        }
    }
}

/// An answer to one of the bridge's own requests (see `bridge_to_frontend`).
pub(super) fn bridge_answer(tab: TabId, id: i64, answer: &str) {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(answer) else {
        return;
    };
    let found = with_shell(|s| {
        let b = s.entries.get(&tab)?.bridge.as_ref()?;
        Some((b.target_request, b.attach_request, b.locate, b.page.clone()))
    });
    let Some((target, attach, locate, page)) = found else {
        return;
    };
    if Some(id) == target.map(i64::from) {
        attach_devtools(tab, page, &answer);
    } else if Some(id) == attach.map(i64::from) {
        devtools_attached(tab, &answer);
    } else if Some(id) == locate {
        show_located(tab, &answer);
    }
}

wrap_task! {
    pub(super) struct BridgeAnswerTask {
        tab: TabId,
        id: i64,
        answer: String,
    }

    impl Task {
        fn execute(&self) {
            bridge_answer(self.tab, self.id, &self.answer);
        }
    }
}

/// The page told its target id: DevTools' own session is attached to it.
pub(super) fn attach_devtools(tab: TabId, page: Option<Browser>, answer: &serde_json::Value) {
    let target = answer["result"]["targetInfo"]["targetId"].as_str();
    let (Some(target), Some(host)) = (target, page.and_then(|p| p.host())) else {
        return devtools_failed(tab, "the page did not tell its DevTools target");
    };
    let Some(mut params) = dictionary_value_create() else {
        return devtools_failed(tab, "cannot create DevTools parameters");
    };
    params.set_string(
        Some(&CefString::from("targetId")),
        Some(&CefString::from(target)),
    );
    params.set_bool(Some(&CefString::from("flatten")), 1);
    let id = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Target.attachToTarget")),
        Some(&mut params),
    );
    if id == 0 {
        return devtools_failed(tab, "cannot attach a DevTools session to the page");
    }
    with_shell(|s| {
        if let Some(bridge) = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut()) {
            bridge.target_request = None;
            bridge.attach_request = Some(id);
        }
    });
}

/// DevTools' session is attached: the frontend's waiting messages go to it.
pub(super) fn devtools_attached(tab: TabId, answer: &serde_json::Value) {
    let Some(session) = answer["result"]["sessionId"].as_str() else {
        let error = answer["error"]["message"].as_str().unwrap_or("no session");
        return devtools_failed(
            tab,
            &format!("the page refused a DevTools session: {error}"),
        );
    };
    let queued = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab)?.bridge.as_mut()?;
        bridge.attach_request = None;
        bridge.session = Some(session.to_string());
        Some(std::mem::take(&mut bridge.queue))
    })
    .unwrap_or_default();
    for message in queued {
        bridge_to_page(tab, &message);
    }
}

/// DevTools cannot reach the page: they close, and the UI says why.
pub(super) fn devtools_failed(tab: TabId, why: &str) {
    eprintln!("error: {why}; DevTools close");
    with_shell(|s| {
        s.notice = Some(format!(
            "Developer tools could not connect to the page: {why}."
        ))
    });
    close_devtools(tab);
    push_state();
}

/// Asks the page which element is at the point DevTools should show, once they can.
pub(super) fn reveal_inspected(tab: TabId) {
    let found = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab)?.bridge.as_mut()?;
        // Only once the frontend has enabled the DOM domain in its session.
        if !bridge.dom_ready || bridge.connection.is_none() {
            return None;
        }
        let point = bridge.inspect.take()?;
        let session = bridge.session.clone()?;
        let id = bridge.next_id;
        bridge.next_id += 1;
        bridge.locate = Some(id);
        Some((point, session, id, bridge.page.clone()?))
    });
    let Some((point, session, id, page)) = found else {
        return;
    };
    let request = devtools::in_session(
        &session,
        id,
        "DOM.getNodeForLocation",
        serde_json::json!({ "x": point.x, "y": point.y }),
    );
    let sent = page
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(request.as_bytes())) == 1);
    if !sent {
        eprintln!("warning: DevTools cannot show the element under the pointer");
    }
}

/// The page answered which element is at the point: DevTools are told to show it, as
/// when the user picks it in the page.
pub(super) fn show_located(tab: TabId, answer: &serde_json::Value) {
    let node = answer["result"]["backendNodeId"].as_i64();
    let (server, connection) = with_shell(|s| {
        let bridge = s.entries.get_mut(&tab).and_then(|e| e.bridge.as_mut());
        bridge
            .map(|b| {
                b.locate = None;
                (b.server.clone(), b.connection)
            })
            .unwrap_or_default()
    });
    let Some(node) = node else {
        return eprintln!("warning: DevTools found no element under the pointer");
    };
    let event = devtools::inspect_event(node);
    if let (Some(server), Some(connection)) = (server, connection) {
        server.send_web_socket_message(connection, Some(event.as_bytes()));
    }
}

// The bridge's server, on its own thread: it checks connections and hands messages to
// the UI thread, where the shell's state lives. `connection` is the connection
// accepted, while it lasts.
wrap_server_handler! {
    pub(super) struct BridgeServerHandler {
        tab: TabId,
        attempt: u32,
        token: String,
        connection: Arc<Mutex<Option<i32>>>,
    }

    impl ServerHandler {
        fn on_server_created(&self, server: Option<&mut Server>) {
            let running = server.as_deref().is_some_and(|s| s.is_running() == 1);
            let mut task = BridgeCreatedTask::new(self.tab, self.attempt, server.cloned(), running);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot report the DevTools server to the UI thread");
            }
        }

        fn on_http_request(
            &self,
            server: Option<&mut Server>,
            connection_id: i32,
            _client_address: Option<&CefString>,
            _request: Option<&mut Request>,
        ) {
            if let Some(server) = server {
                server.send_http404_response(connection_id);
            }
        }

        fn on_web_socket_request(
            &self,
            _server: Option<&mut Server>,
            connection_id: i32,
            _client_address: Option<&CefString>,
            request: Option<&mut Request>,
            callback: Option<&mut Callback>,
        ) {
            let Some(callback) = callback else { return };
            let allowed = request.is_some_and(|r| {
                let url = CefString::from(&r.url()).to_string();
                let origin = CefString::from(&r.header_by_name(Some(&CefString::from("Origin")))).to_string();
                devtools::request_allowed(&url, &origin, &self.token)
            });
            let accepted = allowed
                && self.connection.lock().is_ok_and(|mut c| {
                    let free = c.is_none();
                    if free {
                        *c = Some(connection_id);
                    }
                    free
                });
            if accepted {
                callback.cont();
            } else {
                eprintln!("warning: refused a connection to DevTools' server");
                callback.cancel();
            }
        }

        fn on_web_socket_connected(&self, _server: Option<&mut Server>, connection_id: i32) {
            let mut task = BridgeConnectionTask::new(self.tab, Some(connection_id));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot report the DevTools connection to the UI thread");
            }
        }

        fn on_web_socket_message(&self, _server: Option<&mut Server>, connection_id: i32, data: Option<&[u8]>) {
            let current = self.connection.lock().is_ok_and(|c| *c == Some(connection_id));
            if !current {
                return;
            }
            let mut task = BridgeMessageTask::new(self.tab, data.unwrap_or_default().to_vec());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot pass a message from DevTools to the UI thread");
            }
        }

        fn on_client_disconnected(&self, _server: Option<&mut Server>, connection_id: i32) {
            let was = self.connection.lock().is_ok_and(|mut c| {
                let was = *c == Some(connection_id);
                if was {
                    *c = None;
                }
                was
            });
            if was {
                let mut task = BridgeConnectionTask::new(self.tab, None);
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot report the DevTools connection to the UI thread");
                }
            }
        }
    }
}

wrap_task! {
    pub(super) struct BridgeCreatedTask {
        tab: TabId,
        attempt: u32,
        server: Option<Server>,
        running: bool,
    }

    impl Task {
        fn execute(&self) {
            bridge_created(self.tab, self.attempt, self.server.clone(), self.running);
        }
    }
}

wrap_task! {
    pub(super) struct BridgeConnectionTask {
        tab: TabId,
        connection: Option<i32>,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|s| {
                if let Some(bridge) = s.entries.get_mut(&self.tab).and_then(|e| e.bridge.as_mut()) {
                    bridge.connection = self.connection;
                }
            });
            reveal_inspected(self.tab);
        }
    }
}

wrap_task! {
    pub(super) struct BridgeMessageTask {
        tab: TabId,
        data: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            bridge_to_page(self.tab, &self.data);
        }
    }
}

// The inspected page's DevTools session, for the bridge (on the UI thread).
wrap_dev_tools_message_observer! {
    pub(super) struct BridgeObserver {
        tab: TabId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            bridge_to_frontend(self.tab, message.unwrap_or_default());
            // Not consumed: the browser's own observers see their answers too.
            0
        }
    }
}

/// DevTools' appearance (`ui/devtools-theme.css`, its fonts inlined by the UI build).
pub(super) const DEVTOOLS_THEME: &str = include_str!("../../ui/dist/devtools-theme.css");

/// Applying `DEVTOOLS_THEME` to one DevTools frontend: the protocol requests on their
/// way, in order (the frame, the stylesheet, its text).
pub(super) struct StyleRun {
    pub(super) browser: Browser,
    pub(super) _registration: Registration,
    pub(super) frame: Option<i32>,
    pub(super) sheet: Option<i32>,
    pub(super) text: Option<i32>,
}

/// Gives the DevTools frontend in `browser` the browser's appearance: a stylesheet of
/// its document, created and filled through the DevTools protocol (`CSS.createStyleSheet`,
/// `CSS.setStyleSheetText`), that overrides its design tokens (see
/// `ui/devtools-theme.css`). Only CSS: no script runs in the frontend. The stylesheet
/// stays when the protocol domains are turned off again, and follows the light and dark
/// switch by itself (DevTools switch a class on their root). Run each time the frontend
/// has loaded.
pub(super) fn style_devtools(browser: &Browser) {
    let Some(host) = browser.host() else { return };
    let mut observer = DevToolsStyleObserver::new(browser.identifier());
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut observer)) else {
        return eprintln!(
            "warning: cannot watch DevTools' own session; they keep Chromium's appearance"
        );
    };
    with_shell(|s| {
        s.devtools_styles.insert(
            browser.identifier(),
            StyleRun {
                browser: browser.clone(),
                _registration: registration,
                frame: None,
                sheet: None,
                text: None,
            },
        )
    });
    for method in ["DOM.enable", "CSS.enable"] {
        host.execute_dev_tools_method(0, Some(&CefString::from(method)), None);
    }
    let id = host.execute_dev_tools_method(0, Some(&CefString::from("Page.getFrameTree")), None);
    if id == 0 {
        return style_failed(browser.identifier(), "the frame tree was not requested");
    }
    with_shell(|s| {
        if let Some(run) = s.devtools_styles.get_mut(&browser.identifier()) {
            run.frame = Some(id);
        }
    });
}

/// The next step of `style_devtools` once the previous one is answered.
pub(super) fn style_answer(browser_id: i32, message_id: i32, success: bool, result: &str) {
    let Some((browser, frame, sheet, text)) = with_shell(|s| {
        let run = s.devtools_styles.get(&browser_id)?;
        Some((run.browser.clone(), run.frame, run.sheet, run.text))
    }) else {
        return;
    };
    let step = Some(message_id);
    if step != frame && step != sheet && step != text {
        return;
    }
    if !success {
        return style_failed(browser_id, result);
    }
    let Some(host) = browser.host() else { return };
    let value = serde_json::from_str::<serde_json::Value>(result).unwrap_or_default();
    let Some(mut params) = dictionary_value_create() else {
        return style_failed(browser_id, "cannot create DevTools parameters");
    };
    let (method, next) = if step == frame {
        let Some(frame_id) = value["frameTree"]["frame"]["id"].as_str() else {
            return style_failed(browser_id, "no frame in the frame tree");
        };
        params.set_string(
            Some(&CefString::from("frameId")),
            Some(&CefString::from(frame_id)),
        );
        ("CSS.createStyleSheet", 1)
    } else if step == sheet {
        let Some(sheet_id) = value["styleSheetId"].as_str() else {
            return style_failed(browser_id, "no stylesheet was created");
        };
        params.set_string(
            Some(&CefString::from("styleSheetId")),
            Some(&CefString::from(sheet_id)),
        );
        params.set_string(
            Some(&CefString::from("text")),
            Some(&CefString::from(DEVTOOLS_THEME)),
        );
        ("CSS.setStyleSheetText", 2)
    } else {
        // Applied: the domains go off again, the stylesheet stays.
        for method in ["CSS.disable", "DOM.disable"] {
            host.execute_dev_tools_method(0, Some(&CefString::from(method)), None);
        }
        let run = with_shell(|s| s.devtools_styles.remove(&browser_id));
        drop(run);
        return;
    };
    let id = host.execute_dev_tools_method(0, Some(&CefString::from(method)), Some(&mut params));
    if id == 0 {
        return style_failed(browser_id, &format!("{method} was not sent"));
    }
    with_shell(|s| {
        if let Some(run) = s.devtools_styles.get_mut(&browser_id) {
            if next == 1 {
                run.sheet = Some(id);
            } else {
                run.text = Some(id);
            }
        }
    });
}

/// DevTools keep Chromium's appearance; said once, with why.
pub(super) fn style_failed(browser_id: i32, why: &str) {
    eprintln!("warning: DevTools keep Chromium's appearance: {why}");
    let run = with_shell(|s| s.devtools_styles.remove(&browser_id));
    drop(run);
}

/// Makes DevTools follow the browser's theme: their own theme setting follows the
/// `prefers-color-scheme` media feature, which is emulated in their browser through
/// the DevTools protocol (no script runs in them).
pub(super) fn theme_devtools(browser: &Browser) {
    let Some(host) = browser.host() else {
        return;
    };
    let scheme = if LIGHT_THEME.load(Ordering::Relaxed) {
        "light"
    } else {
        "dark"
    };
    let message = serde_json::json!({
        "id": 1,
        "method": "Emulation.setEmulatedMedia",
        "params": { "features": [{ "name": "prefers-color-scheme", "value": scheme }] },
    })
    .to_string();
    if host.send_dev_tools_message(Some(message.as_bytes())) == 0 {
        eprintln!("warning: cannot give DevTools the browser's theme; they follow the system's");
    }
}
