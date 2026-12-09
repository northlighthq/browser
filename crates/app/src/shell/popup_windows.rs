//! Pop-up windows: a page's `window.open` with window features (Chromium's `NEW_POPUP`
//! disposition, used by sign-in and payment flows) opens in a small window of its own
//! instead of a tab, so the page keeps its link to the window it opened
//! (`window.opener`, `postMessage`) and gets its answer. Links with `target=_blank` and
//! `window.open` without features open as tabs: Chromium makes them too, and the
//! browser adopts their views as tabs placed as links of the opener
//! (`tab_views::register_popup_tab`, ADR 0081), so their first request is the page's
//! own (its referrer, a form's body, `Sec-Fetch-Site`, no SameSite=Strict cookie of
//! another site).
//!
//! CEF creates the pop-up's browser in the opener's request context, so a private tab's
//! pop-up stays in its private session. The pop-up is no tab: the tab list, the
//! governor, session saving and the password manager never see it. Its client keeps
//! content blocking and tracking-parameter removal, denies permission requests (no
//! prompt can be shown for a window that is not a tab), downloads as its opener tab
//! would (the opener's session decides the folder and whether plugins learn of the
//! file), chooses files through the desktop portal as tabs do (the portal draws the
//! chooser), and opens its own pop-ups and links as tabs of the opener's session.
//!
//! A window without an address bar would let any page pose as another site's sign-in
//! page, so the browser draws the pop-up's host above the page, where the page cannot
//! draw, and keeps it current as the pop-up navigates.
//!
//! CEF asks the opener's view delegate for the pop-up's delegate and then hands it the
//! pop-up's view, without saying which request they belong to; requests are therefore
//! queued per opener tab in `on_before_popup` and taken in order.

use super::*;

/// Size of a pop-up whose page gave none, in DIP.
const DEFAULT_SIZE: Size = Size {
    width: 520,
    height: 640,
};

/// Smallest and largest pop-up a page can ask for, in DIP: a tiny window could hide
/// what it shows, a huge one could cover the screen.
const MIN_SIZE: Size = Size {
    width: 260,
    height: 200,
};
const MAX_SIZE: Size = Size {
    width: 1400,
    height: 1000,
};

/// Height of the line with the pop-up's host above its page, in DIP.
const ORIGIN_HEIGHT: i32 = 28;

/// A pop-up between `on_before_popup` and its view: a window of its own, or a tab.
pub(super) enum PopupRequest {
    Window {
        opener: TabId,
        popup_id: i32,
        session: Session,
        group: Option<GroupId>,
        size: Size,
    },
    /// A tab placed as a link of `opener` (see `link_tab`), shown unless `show` is
    /// false; `url` is the address Chromium will load in it.
    Tab {
        opener: TabId,
        popup_id: i32,
        url: String,
        show: bool,
    },
}

impl PopupRequest {
    fn opener(&self) -> TabId {
        match self {
            PopupRequest::Window { opener, .. } | PopupRequest::Tab { opener, .. } => *opener,
        }
    }

    /// The opener's tab and CEF's id of the pop-up, unique among that opener's pop-ups.
    fn id(&self) -> (TabId, i32) {
        match self {
            PopupRequest::Window {
                opener, popup_id, ..
            }
            | PopupRequest::Tab {
                opener, popup_id, ..
            } => (*opener, *popup_id),
        }
    }
}

/// What the next pop-up view CEF hands over becomes, in the order their delegates were
/// given: a window (`popups`' key), a tab registered for it, or nothing (its tab could
/// not be registered: the pop-up is closed rather than shown in a window of CEF's).
pub(super) enum PopupView {
    Window(u32),
    Tab(PopupTab),
    Refused,
}

/// An open pop-up window.
pub(super) struct PopupWindow {
    session: Session,
    group: Option<GroupId>,
    size: Size,
    view: Option<BrowserView>,
    window: Option<Window>,
    browser: Option<Browser>,
    origin: Option<LabelButton>,
}

/// The size a pop-up asked for, within `MIN_SIZE` and `MAX_SIZE`.
fn popup_size(features: Option<&PopupFeatures>) -> Size {
    let asked = |set: i32, value: i32, default: i32| if set != 0 { value } else { default };
    let (width, height) = features.map_or((DEFAULT_SIZE.width, DEFAULT_SIZE.height), |f| {
        (
            asked(f.width_set, f.width, DEFAULT_SIZE.width),
            asked(f.height_set, f.height, DEFAULT_SIZE.height),
        )
    });
    Size {
        width: width.clamp(MIN_SIZE.width, MAX_SIZE.width),
        height: height.clamp(MIN_SIZE.height, MAX_SIZE.height),
    }
}

/// What the line above a pop-up's page says about `url`: its host and port exactly as
/// the address has them (no `www.` removed, no user information), after "Not secure"
/// for plain http; for other schemes the scheme alone.
pub(super) fn origin_line(url: &str) -> String {
    // The scheme ends at the first colon: `blob:https://…` and `data:…,https://…` are
    // not web addresses whatever follows.
    let Some((scheme, rest)) = url.split_once(':').filter(|(s, _)| !s.is_empty()) else {
        return "about:blank".to_string();
    };
    let scheme = scheme.to_ascii_lowercase();
    let host = |rest: &str| {
        let authority = rest
            .strip_prefix("//")
            .and_then(|r| r.split(['/', '?', '#']).next())
            .unwrap_or_default();
        authority
            .rsplit_once('@')
            .map_or(authority, |(_, h)| h)
            .to_string()
    };
    match scheme.as_str() {
        "https" => host(rest),
        "http" => format!("Not secure · {}", host(rest)),
        other => format!("{other}:"),
    }
}

/// Whether a page may open `url` in a tab of its own: a web page (http, https) or a
/// blank one (`about:blank`, or no address), which its opener fills. `opener` is the
/// address of the frame that asks, when Chromium itself makes the tab (an adopted
/// pop-up, see `take_tab_popup`): a `blob:` address of that frame's own origin is then
/// allowed too, the page's own document. Anything else (`data:`, `javascript:`,
/// `file:`, `filesystem:`, another origin's `blob:`, internal pages) is refused, and
/// the error names its scheme: Chromium filters some of these before it asks, but the
/// browser does not rely on that.
pub(super) fn page_may_open(url: &str, opener: Option<&str>) -> Result<(), String> {
    if url.is_empty() || url.eq_ignore_ascii_case("about:blank") {
        return Ok(());
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return Err("an unknown".to_string());
    };
    let scheme = scheme.to_ascii_lowercase();
    let web = |url: &str| crate::navigation::external::web_origin(url);
    let allowed = match scheme.as_str() {
        "http" | "https" => web(url).is_some(),
        "blob" => opener.is_some_and(|o| web(o).is_some_and(|o| web(rest) == Some(o))),
        _ => false,
    };
    match allowed {
        true => Ok(()),
        false => Err(format!("a {scheme}:")),
    }
}

/// Says that a page's link or pop-up to `what` (as `page_may_open` names it) did not
/// open. Runs on the UI thread.
pub(super) fn refused_page_link(what: &str) {
    link_not_opened(format!(
        "A page tried to open {what} address in a tab of its own; only web pages open from a page."
    ));
}

/// Whether a pop-up of the page in `opener` opens in a window of its own: `window.open`
/// with window features from a known tab. Records the request for the opener's view
/// delegate and returns the opener's session; the caller then lets CEF create the
/// pop-up with a `PopupClient` of that session. `None` when it opens as a tab.
pub(super) fn take_popup(
    opener: Option<&Browser>,
    popup_id: i32,
    disposition: WindowOpenDisposition,
    features: Option<&PopupFeatures>,
) -> Option<Session> {
    if disposition != WindowOpenDisposition::NEW_POPUP {
        return None;
    }
    let tab = opener.and_then(tab_of)?;
    with_shell(|s| {
        let entry = s.entries.get(&tab)?;
        let request = PopupRequest::Window {
            opener: tab,
            popup_id,
            session: entry.session,
            group: entry.group,
            size: popup_size(features),
        };
        s.popup_requests.push_back(request);
        Some(entry.session)
    })
}

/// Records that a pop-up of tab `opener`'s page, to `url`, becomes a tab placed as a
/// link of it, shown unless `show` is false. Returns what the caller gives CEF for the
/// pop-up's browser: the opener's plugin reach and session, whose request context
/// Chromium uses for it. `None` when the opener is no tab.
pub(super) fn take_tab_popup(
    opener: TabId,
    popup_id: i32,
    url: &str,
    show: bool,
) -> Option<(shield::plugin_lists::Reach, Session)> {
    with_shell(|s| {
        let session = s.entries.get(&opener)?.session;
        let scope = s.containers.plugin_scope(session);
        s.popup_requests.push_back(PopupRequest::Tab {
            opener,
            popup_id,
            url: url.to_string(),
            show,
        });
        Some((shield::plugin_lists::Reach::of_tab(scope), session))
    })
}

/// The delegate of the next pop-up of tab `opener`'s page, or `None` when no pop-up of
/// that tab is waiting (CEF then shows it in a window of its own making). A pop-up that
/// becomes a tab is registered here, before CEF creates its browser, so that the tab's
/// delegate binds it (`on_browser_created`).
pub(super) fn popup_delegate(opener: TabId) -> Option<BrowserViewDelegate> {
    let request = with_shell(|s| {
        let at = s.popup_requests.iter().position(|r| r.opener() == opener)?;
        s.popup_requests.remove(at)
    })?;
    let id = request.id();
    match request {
        PopupRequest::Window {
            session,
            group,
            size,
            ..
        } => {
            let key = with_shell(|s| {
                s.next_popup = s.next_popup.wrapping_add(1);
                let key = s.next_popup;
                s.popups.insert(
                    key,
                    PopupWindow {
                        session,
                        group,
                        size,
                        view: None,
                        window: None,
                        browser: None,
                        origin: None,
                    },
                );
                s.popup_views.push_back((id, PopupView::Window(key)));
                key
            });
            Some(PopupViewDelegate::new(key))
        }
        PopupRequest::Tab {
            opener, url, show, ..
        } => match register_popup_tab(opener, &url, show) {
            Ok(tab) => {
                let tab_id = tab.id;
                with_shell(|s| s.popup_views.push_back((id, PopupView::Tab(tab))));
                Some(TabViewDelegate::new(tab_id))
            }
            Err(e) => {
                eprintln!("error: cannot open a pop-up as a tab: {e}");
                with_shell(|s| s.popup_views.push_back((id, PopupView::Refused)));
                None
            }
        },
    }
}

/// Puts the view of a tab's pop-up in a window of its own, or adopts it as a tab.
/// Returns false when no pop-up was waiting for its view, so that CEF shows it in a
/// window of its own making.
pub(super) fn show_popup(popup: &BrowserView) -> bool {
    let key = match with_shell(|s| s.popup_views.pop_front()).map(|(_, view)| view) {
        Some(PopupView::Window(key)) => key,
        Some(PopupView::Tab(tab)) => {
            adopt_popup_tab(popup, tab);
            return true;
        }
        Some(PopupView::Refused) => {
            // Closed rather than shown as a stray window.
            if let Some(host) = popup.browser().and_then(|b| b.host()) {
                host.close_browser(1);
            }
            return true;
        }
        None => return false,
    };
    if with_shell(|s| {
        s.popups
            .get_mut(&key)
            .map(|entry| entry.view = Some(popup.clone()))
    })
    .is_none()
    {
        return false;
    }
    let mut delegate = PopupWindowDelegate::new(key);
    if window_create_top_level(Some(&mut delegate)).is_none() {
        eprintln!("error: cannot create a pop-up window; it opens in a window of CEF's");
        with_shell(|s| s.popups.remove(&key));
        return false;
    }
    true
}

/// Forgets pop-up `popup_id` of tab `opener`'s page, which Chromium did not create after
/// all (`on_before_popup_aborted`): its request, or the window entry or tab registered
/// for its view, so that the opener's next pop-up does not take its place.
pub(super) fn popup_aborted(opener: TabId, popup_id: i32) {
    let id = (opener, popup_id);
    let view = with_shell(|s| {
        if let Some(at) = s.popup_requests.iter().position(|r| r.id() == id) {
            s.popup_requests.remove(at);
            return None;
        }
        let at = s.popup_views.iter().position(|(v, _)| *v == id)?;
        s.popup_views.remove(at).map(|(_, view)| view)
    });
    match view {
        Some(PopupView::Window(key)) => {
            with_shell(|s| s.popups.remove(&key));
        }
        Some(PopupView::Tab(tab)) => abandon_popup_tab(tab),
        Some(PopupView::Refused) | None => {}
    }
}

/// Lays out pop-up `key`'s window: the line with its host above its page.
fn build_popup_window(key: u32, window: &mut Window) -> Result<(), String> {
    let view = with_shell(|s| s.popups.get(&key).and_then(|p| p.view.clone()))
        .ok_or("the pop-up's view is gone")?;
    View::from(&*window).set_background_color(background());
    let vertical = BoxLayoutSettings {
        horizontal: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let layout = window
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the pop-up window's layout")?;
    let mut button = OriginButtonDelegate::new();
    let origin = label_button_create(Some(&mut button), Some(&CefString::from("about:blank")))
        .ok_or("cannot create the pop-up's host line")?;
    origin.set_font_list(Some(&CefString::from("sans-serif, 12px")));
    origin.set_horizontal_alignment(HorizontalAlignment::CENTER);
    paint_origin(&origin);
    let mut origin_view = View::from(&origin);
    origin_view.set_focusable(0);
    window.add_child_view(Some(&mut origin_view));
    let mut page = View::from(&view);
    window.add_child_view(Some(&mut page));
    layout.set_flex_for_view(Some(&mut page), 1);
    with_shell(|s| {
        if let Some(entry) = s.popups.get_mut(&key) {
            entry.window = Some(window.clone());
            entry.origin = Some(origin);
        }
    });
    Ok(())
}

/// Gives the host line the window's colours. CEF resets view colours to its theme
/// whenever the theme changes, once at startup too (`on_theme_changed`).
fn paint_origin(origin: &LabelButton) {
    for state in [
        ButtonState::NORMAL,
        ButtonState::HOVERED,
        ButtonState::PRESSED,
        ButtonState::DISABLED,
    ] {
        origin.set_text_color(state, origin_text_color());
    }
    View::from(origin).set_background_color(background());
}

/// The host line's text colour, readable on `background()`.
fn origin_text_color() -> u32 {
    if LIGHT_THEME.load(Ordering::Relaxed) {
        0xFF3A_3A3C
    } else {
        0xFFD8_D8DC
    }
}

/// The pop-up holding `browser`, if any.
fn popup_of(browser: &Browser) -> Option<u32> {
    let id = browser.identifier();
    with_shell(|s| {
        s.popups
            .iter()
            .find(|(_, p)| p.browser.as_ref().is_some_and(|b| b.identifier() == id))
            .map(|(&key, _)| key)
    })
}

/// The window of the pop-up whose page is `browser`.
#[cfg(target_os = "linux")]
pub(super) fn popup_window_of(browser: &Browser) -> Option<Window> {
    let key = popup_of(browser)?;
    with_shell(|s| s.popups.get(&key).and_then(|p| p.window.clone()))
}

/// Shows where pop-up `key` is now.
fn show_origin(key: u32, url: &str) {
    let origin = with_shell(|s| s.popups.get(&key).and_then(|p| p.origin.clone()));
    if let Some(origin) = origin {
        origin.set_text(Some(&CefString::from(origin_line(url).as_str())));
    }
}

/// The browsers of every open pop-up, to close with the main window.
pub(super) fn popup_browsers() -> Vec<Browser> {
    with_shell(|s| {
        s.popups
            .values()
            .filter_map(|p| p.browser.clone())
            .collect()
    })
}

wrap_browser_view_delegate! {
    struct PopupViewDelegate {
        key: u32,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            with_shell(|s| s.popups.get(&self.key).map(|p| p.size.clone())).unwrap_or(DEFAULT_SIZE)
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            with_shell(|s| {
                if let Some(entry) = s.popups.get_mut(&self.key) {
                    entry.browser = browser.cloned();
                }
            });
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_window_delegate! {
    struct PopupWindowDelegate {
        key: u32,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let size = with_shell(|s| s.popups.get(&self.key).map(|p| p.size.clone())).unwrap_or(DEFAULT_SIZE);
            Size { width: size.width, height: size.height + ORIGIN_HEIGHT }
        }

        // As the main window's: CEF resets the colour with the theme.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else {
                return;
            };
            if let Err(e) = build_popup_window(self.key, window) {
                eprintln!("error: cannot show a pop-up window: {e}");
                window.close();
                return;
            }
            set_app_icon(window);
            window.show();
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            // Views and controls are CEF objects: released with the window, never after
            // CEF shut down with the thread-local shell.
            with_shell(|s| {
                if let Some(entry) = s.popups.get_mut(&self.key) {
                    entry.window = None;
                    entry.origin = None;
                    entry.view = None;
                }
            });
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            // The page may ask first (`beforeunload`); the window closes with its browser.
            let browser = with_shell(|s| s.popups.get(&self.key).and_then(|p| p.browser.clone()));
            match browser.and_then(|b| b.host()) {
                Some(host) => host.try_close_browser(),
                None => 1,
            }
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_button_delegate! {
    struct OriginButtonDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: ORIGIN_HEIGHT }
        }

        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(origin) = view.and_then(|v| v.as_button()).and_then(|b| b.as_label_button()) {
                paint_origin(&origin);
            }
        }
    }

    impl ButtonDelegate {
        // The host line only shows where the pop-up is.
        fn on_button_pressed(&self, _button: Option<&mut Button>) {}
    }
}

wrap_client! {
    pub(super) struct PopupClient {
        // The opener tab's session, whose request context the pop-up shares.
        session: Session,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(PopupLifeSpanHandler::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(PopupDisplayHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(PopupKeyHandler::new())
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            // Asks only for tabs; a pop-up's requests are denied.
            Some(PromptPermissionHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            // Plugins' lists and rules apply to tabs only: a pop-up's session (private
            // or not) is its opener's, which is not known here.
            Some(TabRequestHandler::new(shield::plugin_lists::Reach::Off))
        }

        // Saved as its opener tab's downloads are; the cef crate's
        // default answer would cancel every download.
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(SaveDownloadHandler::new(self.session))
        }

        // The portal draws file choosers, so a pop-up chooses files as a tab does.
        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(PortalDialogHandler::new())
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            // Cosmetic rules only; login forms are reported for tabs alone.
            match (browser, frame, message) {
                (Some(browser), Some(frame), Some(message)) => {
                    i32::from(inject::on_browser_message(
                        browser,
                        frame,
                        message,
                        shield::plugin_lists::Reach::Off,
                    ))
                }
                _ => 0,
            }
        }
    }
}

// A pop-up's keys: the escape chord and Escape out of fullscreen, as in tabs (see
// `handlers::keyboard`), before the page sees them. The other shortcuts act on a
// window's tabs (Ctrl+W would close the active tab of another window, not the pop-up),
// and a pop-up is no tab, so their keys stay the page's.
wrap_keyboard_handler! {
    struct PopupKeyHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let (Some(browser), Some(event)) = (browser, event) else {
                return 0;
            };
            let chord = is_escape_chord(event);
            // Escape is taken only from a page in fullscreen; otherwise it is the page's.
            let leaves = is_plain_escape(event)
                && browser.host().is_some_and(|h| h.is_fullscreen() == 1);
            if !chord && !leaves {
                return 0;
            }
            let mut task = PopupEscapeTask::new(browser.clone(), chord);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a pop-up's escape key to the UI thread");
            }
            1
        }
    }
}

wrap_task! {
    struct PopupEscapeTask {
        browser: Browser,
        chord: bool,
    }

    impl Task {
        fn execute(&self) {
            // The page leaves fullscreen inside its window, which never becomes
            // fullscreen itself, so the host line stays in view.
            if let Some(host) = self.browser.host()
                && host.is_fullscreen() == 1
            {
                host.exit_fullscreen(0);
            }
            if !self.chord {
                return;
            }
            // The escape chord also brings the window the user last used to the front,
            // with the browser's own lock card for its active tab: a pop-up has no
            // address bar of its own to show it under.
            let Some(w) = with_shell(|s| s.focused_window()) else {
                return;
            };
            if let Some(window) = with_shell(|s| s.win(w).window.clone()) {
                window.activate();
            }
            escape(w);
        }
    }
}

wrap_life_span_handler! {
    struct PopupLifeSpanHandler;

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
            // A pop-up's own pop-ups and links open as tabs of its session, made by the
            // browser: only web pages (`page_may_open`).
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            if let Err(what) = page_may_open(&url, None) {
                refused_page_link(&what);
                return 1;
            }
            let place = browser
                .as_deref()
                .and_then(popup_of)
                .and_then(|key| with_shell(|s| s.popups.get(&key).map(|p| (p.session, p.group))));
            match place {
                Some((session, group)) if !url.is_empty() => {
                    // As tabs of the window the user last activated.
                    let w = with_shell(|s| s.focused_window()).unwrap_or_default();
                    open_in_session(w, url, session, group);
                }
                Some(_) => {}
                None => eprintln!("error: refused to open a page from an unknown pop-up"),
            }
            1
        }

        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // Not handled: CEF closes the pop-up's window with it.
            0
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                shield::reset_blocked(browser.identifier());
                // Its choosers close with it.
                #[cfg(target_os = "linux")]
                withdraw_file_choosers(browser.identifier());
                if let Some(key) = popup_of(browser) {
                    with_shell(|s| s.popups.remove(&key));
                }
            }
            browser_closed();
        }
    }
}

wrap_display_handler! {
    struct PopupDisplayHandler;

    impl DisplayHandler {
        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if !frame.is_some_and(|f| f.is_main() == 1) {
                return;
            }
            let (Some(browser), Some(url)) = (browser, url) else {
                return;
            };
            if let Some(key) = popup_of(browser) {
                show_origin(key, &url.to_string());
            }
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(browser) = browser else {
                return;
            };
            let Some(key) = popup_of(browser) else {
                return;
            };
            let window = with_shell(|s| s.popups.get(&key).and_then(|p| p.window.clone()));
            let url = browser
                .main_frame()
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            if let Some(window) = window {
                let text = format!("{title} — {}", origin_line(&url));
                window.set_title(Some(&CefString::from(text.as_str())));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_line_keeps_the_exact_host_and_port() {
        assert_eq!(
            origin_line("https://www.example.org:8443/a?b#c"),
            "www.example.org:8443"
        );
        assert_eq!(
            origin_line("https://accounts.example.com"),
            "accounts.example.com"
        );
    }

    #[test]
    fn origin_line_drops_user_information_that_could_pose_as_a_host() {
        assert_eq!(
            origin_line("https://bank.example@evil.example/login"),
            "evil.example"
        );
    }

    #[test]
    fn origin_line_marks_plain_http_as_not_secure() {
        assert_eq!(
            origin_line("http://example.org/"),
            "Not secure · example.org"
        );
        assert_eq!(
            origin_line("HTTP://example.org/"),
            "Not secure · example.org"
        );
    }

    #[test]
    fn origin_line_names_only_the_scheme_of_other_addresses() {
        assert_eq!(origin_line("data:text/html,<h1>Bank</h1>"), "data:");
        assert_eq!(origin_line("blob:https://example.org/uuid"), "blob:");
        assert_eq!(origin_line("data:text/html,https://bank.example/"), "data:");
        assert_eq!(origin_line("file:///etc/passwd"), "file:");
        assert_eq!(origin_line(""), "about:blank");
    }

    #[test]
    fn pages_open_web_pages_and_blank_ones_in_tabs() {
        for url in [
            "https://example.org/a?b",
            "http://127.0.0.1:8080/",
            "HTTPS://example.org/",
            "about:blank",
            "ABOUT:BLANK",
            "",
        ] {
            assert_eq!(page_may_open(url, None), Ok(()), "{url:?}");
            assert_eq!(
                page_may_open(url, Some("https://example.org/")),
                Ok(()),
                "{url:?}"
            );
        }
    }

    #[test]
    fn pages_cannot_open_other_addresses_in_tabs() {
        for (url, named) in [
            ("data:text/html,<h1>Bank</h1>", "data"),
            ("DATA:text/html,x", "data"),
            ("javascript:alert(1)", "javascript"),
            ("file:///etc/passwd", "file"),
            ("filesystem:https://example.org/temporary/x", "filesystem"),
            ("blob:https://evil.example/0b1c", "blob"),
            ("chrome://settings", "chrome"),
            ("view-source:https://example.org/", "view-source"),
            ("about:srcdoc", "about"),
            ("https:", "https"),
        ] {
            for opener in [None, Some("https://example.org/page")] {
                assert_eq!(
                    page_may_open(url, opener),
                    Err(format!("a {named}:")),
                    "{url:?} from {opener:?}"
                );
            }
        }
    }

    #[test]
    fn only_a_pop_up_chromium_makes_may_open_its_own_origin_s_blob() {
        let blob = "blob:https://example.org/0b1c";
        assert_eq!(
            page_may_open(blob, Some("https://example.org/page")),
            Ok(())
        );
        // The browser making the tab itself: no frame to compare with.
        assert!(page_may_open(blob, None).is_err());
        for opener in [
            "https://example.org.evil.example/",
            "http://example.org/",
            "https://example.org:444/",
            "about:blank",
            "data:text/html,x",
        ] {
            assert!(page_may_open(blob, Some(opener)).is_err(), "{opener}");
        }
    }

    #[test]
    fn popup_size_follows_the_page_within_limits() {
        let features = |width, height| PopupFeatures {
            width,
            width_set: 1,
            height,
            height_set: 1,
            ..Default::default()
        };
        let size = popup_size(Some(&features(600, 700)));
        assert_eq!((size.width, size.height), (600, 700));
        let tiny = popup_size(Some(&features(1, 1)));
        assert_eq!((tiny.width, tiny.height), (MIN_SIZE.width, MIN_SIZE.height));
        let huge = popup_size(Some(&features(10_000, 10_000)));
        assert_eq!((huge.width, huge.height), (MAX_SIZE.width, MAX_SIZE.height));
        let unset = popup_size(Some(&PopupFeatures::default()));
        assert_eq!(
            (unset.width, unset.height),
            (DEFAULT_SIZE.width, DEFAULT_SIZE.height)
        );
        let none = popup_size(None);
        assert_eq!(
            (none.width, none.height),
            (DEFAULT_SIZE.width, DEFAULT_SIZE.height)
        );
    }
}
