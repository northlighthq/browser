//! Tabs' network requests, checked against content blocking (see `shield`) and the
//! request rules of plugins (`shield::plugin_lists`) on the IO thread, where CEF asks
//! about each one. The new tab page's photo is answered here too,
//! from the executable.
//!
//! The IO thread must never block or touch the shell state, so the UI is told about
//! blocked requests through a delayed UI-thread task: a few times per page rather than
//! once per request.

use super::*;

/// Delay before blocked-request counts are shown, so a page that triggers hundreds of
/// blocks refreshes the UI a few times, not once per request.
const BLOCKED_REFRESH_MS: i64 = 500;

/// Who asks to open a link to another program from `frame` of `browser`'s page (see
/// `navigation::external::asking_origin`), and the page's address.
pub(super) fn external_asker(
    browser: &Browser,
    frame: &Frame,
) -> (Result<String, crate::navigation::external::Refusal>, String) {
    let page = browser
        .main_frame()
        .map(|f| CefString::from(&f.url()).to_string())
        .unwrap_or_default();
    let own = CefString::from(&frame.url()).to_string();
    let inside = (frame.is_main() != 1).then_some(page.as_str());
    (
        crate::navigation::external::asking_origin(&own, inside),
        page,
    )
}

wrap_request_handler! {
    pub(in crate::shell) struct TabRequestHandler {
        // Which plugins' filter lists and request rules apply.
        plugins: shield::plugin_lists::Reach,
    }

    impl RequestHandler {
        // Called on the UI thread before a frame of a tab navigates, redirects included.
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            let (Some(browser), Some(frame), Some(request)) = (browser, frame, request) else {
                return 0;
            };
            let url = CefString::from(&request.url()).to_string();
            // A link to another program: Chromium would replace the page with an error
            // document, so the navigation never starts and the tab asks instead.
            if crate::navigation::external::external_scheme(&url).is_some() {
                if let Some(tab) = tab_of(browser) {
                    let (asker, page) = external_asker(browser, frame);
                    external_link(tab, asker, &page, &url, user_gesture == 1);
                }
                return 1;
            }
            let cancel = threat_navigation(browser, frame, &url) || lookalike_navigation(browser, frame, &url);
            if !cancel {
                // The site's scriptlets go ahead to the frame when its renderer will
                // show the new document, so they run before its first script there.
                inject::before_browse(browser, frame, &url);
            }
            i32::from(cancel)
        }

        // Called on the UI thread when a link is to open somewhere other than its frame
        // without a pop-up: Ctrl+click, middle click and Shift+click on a link. CEF's
        // default (0) loads it in the opener's own tab instead. Blink does not block
        // these without a click (Chrome's pop-up blocker does, above the content
        // layer), so a page's script clicking its own links with a modifier would open
        // tabs at will: without a user gesture nothing opens.
        fn on_open_urlfrom_tab(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: i32,
        ) -> i32 {
            let Some(show) = link_disposition(target_disposition) else {
                return 0;
            };
            if user_gesture == 0 {
                eprintln!("warning: blocked a page's link to a new tab opened without a click");
                return 1;
            }
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            // A link to another program asks in the page's tab, however it was clicked.
            if crate::navigation::external::external_scheme(&url).is_some() {
                if let (Some(browser), Some(frame)) = (browser.as_deref(), frame.as_deref())
                    && let Some(tab) = tab_of(browser)
                {
                    let (asker, page) = external_asker(browser, frame);
                    external_link(tab, asker, &page, &url, true);
                }
                return 1;
            }
            if !url.is_empty() {
                open_from(browser.as_deref(), url, show);
            }
            1
        }

        // Called on the UI thread when the renderer of a tab's page ends without the
        // browser asking. CEF then keeps the dead page's last frame on screen.
        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            status: TerminationStatus,
            error_code: i32,
            _error_string: Option<&CefString>,
        ) {
            if let Some(tab) = browser.as_deref().and_then(tab_of) {
                renderer_ended(tab, status, error_code);
            }
        }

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
            Some(BlockingResourceHandler::new(initiator, self.plugins))
        }
    }
}

wrap_resource_request_handler! {
    struct BlockingResourceHandler {
        initiator: String,
        plugins: shield::plugin_lists::Reach,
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
                let url = CefString::from(&request.url()).to_string();
                if plugin_rules_cancel(
                    request,
                    &url,
                    None,
                    &self.initiator,
                    &url,
                    browser_id,
                    self.plugins,
                ) {
                    return ReturnValue::CANCEL;
                }
                strip_navigation(request, &self.initiator);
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
            let blocked = shield::should_block(&url, &source, &top, kind, &method, self.plugins);
            let Some(blocked) = blocked else {
                if plugin_rules_cancel(
                    request,
                    &url,
                    Some(kind),
                    &source,
                    &top,
                    browser_id,
                    self.plugins,
                ) {
                    return ReturnValue::CANCEL;
                }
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

        // Serves the new tab page (ADR 0071) and the photo to the browser's own pages: a
        // tab whose main frame shows a `data:` page, which web content cannot open
        // (Chromium refuses top-level `data:` navigations started by pages). Any other
        // request for these addresses goes to the network and fails like one for any
        // unknown host, so a page cannot tell this browser apart by them.
        //
        // The page's code, style and the theme's tokens are also served to the plugins'
        // tiles, `srcdoc` frames of such a page; the calls that read or change the
        // user's things only to the main frame, and they carry the page's token
        // (`landing_page::answer_call`). The search box's suggestions
        // (`error_page::SUGGEST_URL`) come from `suggestions::answer_new_tab`.
        fn resource_handler(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            use crate::landing::page::{Asset, Route};
            let url = CefString::from(&request?.url()).to_string();
            let query = error_page::suggest_query(&url);
            let route = crate::landing::page::route(&url);
            if route.is_none() && query.is_none() {
                return None;
            }
            let browser = browser?;
            let frame = frame?;
            let main = frame.is_main() == 1;
            let shows_data = |frame: &Frame| CefString::from(&frame.url()).to_string().starts_with("data:");
            let own_page = browser.main_frame().is_some_and(|top| shows_data(&top));
            let tile = !main && CefString::from(&frame.url()).to_string() == "about:srcdoc";
            if !own_page || !(main || tile) {
                return None;
            }
            let pending = || (Arc::new(Mutex::new(None)), Arc::new(AtomicUsize::new(0)));
            match (route, query) {
                (Some(Route::Asset(asset)), _) => {
                    let (body, mime) = match asset {
                        Asset::Script => (LANDING_SCRIPT, "text/javascript"),
                        Asset::Style => (LANDING_STYLE, "text/css"),
                        Asset::Photo => (PHOTO, "image/jpeg"),
                        Asset::Icon => (ICON, "image/png"),
                    };
                    Some(StaticHandler::new(body, mime, Arc::new(AtomicUsize::new(0))))
                }
                (Some(Route::Look), _) => {
                    let (answer, sent) = pending();
                    Some(LandingHandler::new(browser.identifier(), None, answer, sent))
                }
                (Some(Route::Private { token, call }), _) if main => {
                    let (answer, sent) = pending();
                    Some(LandingHandler::new(browser.identifier(), Some((token, call)), answer, sent))
                }
                (Some(Route::Private { .. }), _) => None,
                (None, Some(input)) if main => Some(SuggestHandler::new(
                    browser.identifier(),
                    input,
                    Arc::new(Mutex::new(None)),
                    Arc::new(AtomicUsize::new(0)),
                )),
                (None, _) => None,
            }
        }
    }
}

/// Applies the plugins' request rules to `request` (at `url`, of adblock type `kind`,
/// `None` for a top-level navigation, made by `source` in a page at `top`): changes
/// its headers or address as they say, and returns whether it is to be cancelled.
/// Addresses without a web host are left alone, and so are all when `reach` lets no
/// plugin in. The plugins whose rules matched are counted in the page of `browser`
/// (`shield::record_rule_matches`).
fn plugin_rules_cancel(
    request: &mut Request,
    url: &str,
    kind: Option<&str>,
    source: &str,
    top: &str,
    browser: Option<i32>,
    reach: shield::plugin_lists::Reach,
) -> bool {
    if reach == shield::plugin_lists::Reach::Off {
        return false;
    }
    let Some(host) = shield::site(url) else {
        return false;
    };
    let initiator_host = shield::site(source).unwrap_or_default();
    // A navigation's page is the one it goes to.
    let top_host = match kind {
        None => host.clone(),
        Some(_) => shield::site(top).unwrap_or_default(),
    };
    let method = CefString::from(&request.method())
        .to_string()
        .to_ascii_lowercase();
    let rule_request = plugins::netrules::Request {
        url,
        host: &host,
        initiator_host: &initiator_host,
        top_host: &top_host,
        resource_type: shield::plugin_lists::rule_type(kind),
        method: &method,
        // Typed, pasted or opened from outside: no other party is involved.
        first_party: initiator_host.is_empty() || shield::same_site(url, source),
    };
    let verdict = shield::plugin_lists::verdict(&rule_request, top, reach);
    if let Some(id) = browser
        && shield::record_rule_matches(id, verdict.matched.iter().map(|(p, _)| p.as_str()))
    {
        let mut task = BlockedCountTask::new();
        post_delayed_task(ThreadId::UI, Some(&mut task), BLOCKED_REFRESH_MS);
    }
    if verdict.block {
        return true;
    }
    let removed: Vec<&str> = verdict
        .headers
        .iter()
        .filter(|op| op.value.is_none())
        .map(|op| op.header.as_str())
        .collect();
    if removed.contains(&"referer") {
        request.set_referrer(Some(&CefString::from("")), ReferrerPolicy::NO_REFERRER);
    }
    if removed.iter().any(|h| *h != "referer") {
        let mut headers = CefStringMultimap::new();
        request.header_map(Some(&mut headers));
        let mut kept = CefStringMultimap::new();
        for (name, values) in headers {
            if removed.contains(&name.to_ascii_lowercase().as_str()) {
                continue;
            }
            for value in values {
                kept.append(&name, &value);
            }
        }
        request.set_header_map(Some(&mut kept));
    }
    for op in &verdict.headers {
        if let Some(value) = &op.value {
            request.set_header_by_name(
                Some(&CefString::from(op.header.as_str())),
                Some(&CefString::from(value.as_str())),
                1,
            );
        }
    }
    if let Some(to) = &verdict.redirect {
        request.set_url(Some(&CefString::from(to.as_str())));
    }
    false
}

/// The new tab page's photo (`error_page::PHOTO_URL`), part of the executable.
const PHOTO: &[u8] = include_bytes!("../../../assets/new-tab-cabin.jpg");
/// The new tab page's favicon (`landing::page::ICON_URL`): Nyzuri's mark fitted to
/// 16 px (`docs/brand/nyzuri-mark-16.svg`), drawn at 32 so that it halves sharply.
const ICON: &[u8] = include_bytes!("../../../assets/new-tab-icon.png");
/// The new tab page's code and style (ADR 0071), built by Vite into `ui/dist/landing/`;
/// `build.rs` refuses a missing or stale build.
const LANDING_SCRIPT: &[u8] = include_bytes!("../../../ui/dist/landing/landing.js");
const LANDING_STYLE: &[u8] = include_bytes!("../../../ui/dist/landing/landing.css");

/// Copies what is left of `body` after `sent` bytes into CEF's buffer `data_out` of
/// `bytes_to_read` bytes; returns whether anything was copied (0 bytes: the response is
/// complete).
fn copy_out(
    body: &[u8],
    sent: &AtomicUsize,
    data_out: *mut u8,
    bytes_to_read: i32,
    bytes_read: &mut i32,
) -> bool {
    *bytes_read = 0;
    let start = sent.load(Ordering::Relaxed);
    let count = body
        .len()
        .saturating_sub(start)
        .min(usize::try_from(bytes_to_read).unwrap_or(0));
    if count == 0 || data_out.is_null() {
        return false;
    }
    // SAFETY: CEF hands a buffer of `bytes_to_read` bytes at `data_out` (checked not
    // null) and `count` is at most that; `start + count` is at most `body.len()`, so the
    // source range is inside `body`, which is ours (or read-only data of the
    // executable) and cannot overlap CEF's buffer.
    unsafe { std::ptr::copy_nonoverlapping(body.as_ptr().add(start), data_out, count) };
    sent.store(start + count, Ordering::Relaxed);
    // `count` is at most `bytes_to_read`, an i32.
    *bytes_read = i32::try_from(count).unwrap_or(0);
    true
}

/// The body of `request`, a POST of the new tab page: its bytes elements joined, at
/// most `landing::page::MAX_BODY` bytes. A file element or a larger body is refused.
fn post_body(request: &Request) -> Result<Vec<u8>, String> {
    let Some(data) = request.post_data() else {
        return Ok(Vec::new());
    };
    if data.has_excluded_elements() == 1 {
        return Err("the request is too large".to_string());
    }
    let mut elements = vec![None; data.element_count()];
    data.elements(Some(&mut elements));
    let mut body = Vec::new();
    for element in elements.into_iter().flatten() {
        if element.get_type() != PostdataelementType::BYTES {
            return Err("the request holds a file".to_string());
        }
        let count = element.bytes_count();
        if body.len() + count > crate::landing::page::MAX_BODY {
            return Err("the request is too large".to_string());
        }
        let start = body.len();
        body.resize(start + count, 0);
        // `bytes` writes at most `count` bytes, the room just made after `start`.
        let written = element.bytes(count, body[start..].as_mut_ptr());
        body.truncate(start + written.min(count));
    }
    Ok(body)
}

wrap_resource_handler! {
    struct StaticHandler {
        // The file, its type and how many of its bytes were read so far.
        body: &'static [u8],
        mime: &'static str,
        sent: Arc<AtomicUsize>,
    }

    impl ResourceHandler {
        fn open(&self, _request: Option<&mut Request>, handle_request: Option<&mut i32>, _callback: Option<&mut Callback>) -> i32 {
            // The file is in memory: answer at once.
            if let Some(handle_request) = handle_request {
                *handle_request = 1;
            }
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, response_length: Option<&mut i64>, _redirect_url: Option<&mut CefString>) {
            if let Some(response) = response {
                response.set_status(200);
                response.set_mime_type(Some(&CefString::from(self.mime)));
                // The pages are `data:` documents with opaque origins: their module
                // and style loads are cross-origin requests.
                response.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Origin")),
                    Some(&CefString::from("*")),
                    1,
                );
                response.set_header_by_name(
                    Some(&CefString::from("X-Content-Type-Options")),
                    Some(&CefString::from("nosniff")),
                    1,
                );
            }
            if let Some(length) = response_length {
                *length = i64::try_from(self.body.len()).unwrap_or(-1);
            }
        }

        // CEF's raw output buffer is only written inside `copy_out`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        fn read(&self, data_out: *mut u8, bytes_to_read: i32, bytes_read: Option<&mut i32>, _callback: Option<&mut ResourceReadCallback>) -> i32 {
            let Some(bytes_read) = bytes_read else { return 0 };
            i32::from(copy_out(self.body, &self.sent, data_out, bytes_to_read, bytes_read))
        }
    }
}

wrap_resource_handler! {
    struct LandingHandler {
        // The tab asking; its call and token (`None`: the theme's tokens); the answer
        // once it is there and how many of its bytes were read so far.
        browser_id: i32,
        call: Option<(String, crate::landing::page::Call)>,
        answer: Arc<Mutex<Option<Answer>>>,
        sent: Arc<AtomicUsize>,
    }

    impl ResourceHandler {
        fn open(&self, request: Option<&mut Request>, handle_request: Option<&mut i32>, callback: Option<&mut Callback>) -> i32 {
            // Answered later, from the UI thread or a worker: the handler waits for
            // `callback`.
            let Some(callback) = callback else { return 0 };
            let Some(request) = request else { return 0 };
            let post = CefString::from(&request.method()).to_string() == "POST";
            let body = match post.then(|| post_body(request)).transpose() {
                Ok(body) => body,
                Err(why) => {
                    // Refused at once: the answer is there before `open` returns.
                    if let Ok(mut answer) = self.answer.lock() {
                        *answer = Some(Answer::refused(413, &why));
                    }
                    if let Some(handle_request) = handle_request {
                        *handle_request = 1;
                    }
                    return 1;
                }
            };
            if let Some(handle_request) = handle_request {
                *handle_request = 0;
            }
            let reply = LandingReply { answer: self.answer.clone(), callback: callback.clone() };
            let mut task = LandingCallTask::new(self.browser_id, self.call.clone(), body, reply);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot answer the new tab page");
                return 0;
            }
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, response_length: Option<&mut i64>, _redirect_url: Option<&mut CefString>) {
            let Ok(answer) = self.answer.lock() else { return };
            let Some(answer) = answer.as_ref() else { return };
            if let Some(response) = response {
                response.set_status(answer.status);
                response.set_mime_type(Some(&CefString::from(answer.mime)));
                for (name, value) in [
                    // The page's origin is opaque (see `StaticHandler`).
                    ("Access-Control-Allow-Origin", "*"),
                    ("X-Content-Type-Options", "nosniff"),
                    ("Cache-Control", "no-store"),
                ] {
                    response.set_header_by_name(Some(&CefString::from(name)), Some(&CefString::from(value)), 1);
                }
            }
            if let Some(response_length) = response_length {
                *response_length = i64::try_from(answer.body.len()).unwrap_or(-1);
            }
        }

        // CEF's raw output buffer is only written inside `copy_out`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        fn read(&self, data_out: *mut u8, bytes_to_read: i32, bytes_read: Option<&mut i32>, _callback: Option<&mut ResourceReadCallback>) -> i32 {
            let Some(bytes_read) = bytes_read else { return 0 };
            *bytes_read = 0;
            let Ok(answer) = self.answer.lock() else { return 0 };
            let Some(answer) = answer.as_ref() else { return 0 };
            i32::from(copy_out(&answer.body, &self.sent, data_out, bytes_to_read, bytes_read))
        }
    }
}

// Hands one of the new tab page's calls to the UI thread.
wrap_task! {
    struct LandingCallTask {
        browser_id: i32,
        call: Option<(String, crate::landing::page::Call)>,
        body: Option<Vec<u8>>,
        reply: LandingReply,
    }

    impl Task {
        fn execute(&self) {
            match self.call.clone() {
                None => answer_look(self.reply.clone()),
                Some((token, call)) => {
                    answer_call(self.browser_id, token, call, self.body.clone(), self.reply.clone())
                }
            }
        }
    }
}

wrap_resource_handler! {
    struct SuggestHandler {
        // The tab asking, what its search box holds, the JSON answer once it is there
        // and how many of its bytes were read so far.
        browser_id: i32,
        input: String,
        body: Arc<Mutex<Option<Vec<u8>>>>,
        sent: Arc<AtomicUsize>,
    }

    impl ResourceHandler {
        fn open(&self, _request: Option<&mut Request>, handle_request: Option<&mut i32>, callback: Option<&mut Callback>) -> i32 {
            // Answered later, from the UI thread: the handler waits for `callback`.
            let Some(callback) = callback else { return 0 };
            if let Some(handle_request) = handle_request {
                *handle_request = 0;
            }
            let reply = NewTabReply { body: self.body.clone(), callback: callback.clone() };
            let mut task = NewTabSuggestTask::new(self.browser_id, self.input.clone(), reply);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot ask for the new tab page's suggestions");
                return 0;
            }
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, response_length: Option<&mut i64>, _redirect_url: Option<&mut CefString>) {
            let length = self.body.lock().ok().and_then(|b| b.as_ref().map(Vec::len)).unwrap_or(0);
            if let Some(response) = response {
                response.set_status(200);
                response.set_mime_type(Some(&CefString::from("application/json")));
                // The page is a `data:` document, whose origin is opaque: without this
                // its fetch is refused. Only the browser's own pages get this answer.
                response.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Origin")),
                    Some(&CefString::from("*")),
                    1,
                );
            }
            if let Some(response_length) = response_length {
                *response_length = i64::try_from(length).unwrap_or(-1);
            }
        }

        // CEF's raw output buffer is only written inside the `unsafe` block below.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        fn read(&self, data_out: *mut u8, bytes_to_read: i32, bytes_read: Option<&mut i32>, _callback: Option<&mut ResourceReadCallback>) -> i32 {
            let Some(bytes_read) = bytes_read else { return 0 };
            *bytes_read = 0;
            let Ok(body) = self.body.lock() else { return 0 };
            let Some(body) = body.as_ref() else { return 0 };
            let start = self.sent.load(Ordering::Relaxed);
            let count = body
                .len()
                .saturating_sub(start)
                .min(usize::try_from(bytes_to_read).unwrap_or(0));
            if count == 0 || data_out.is_null() {
                return 0;
            }
            // SAFETY: CEF hands a buffer of `bytes_to_read` bytes at `data_out` (checked
            // not null) and `count` is at most that; `start + count` is at most
            // `body.len()`, so the source range is inside `body`, which is ours and
            // cannot overlap CEF's buffer.
            unsafe { std::ptr::copy_nonoverlapping(body.as_ptr().add(start), data_out, count) };
            self.sent.store(start + count, Ordering::Relaxed);
            *bytes_read = i32::try_from(count).unwrap_or(0);
            1
        }
    }
}

// Shows the latest blocked-request counts; posted at most once per `BLOCKED_REFRESH_MS`
// (see `shield::record_blocked`).
wrap_task! {
    struct BlockedCountTask {}

    impl Task {
        fn execute(&self) {
            shield::take_blocked_changes();
            push_state();
            for w in with_shell(|s| s.window_ids()) {
                refresh_shield_card(w);
            }
        }
    }
}
