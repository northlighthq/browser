//! One-shot GET requests the browser makes for the user that keep nothing: search
//! suggestions (`suggest`), plugin marketplaces (`shell::plugin_install`) and files the
//! upload menu fetches from a link (`stream`); and, apart from them, an image the user
//! copies from a page (`get_for_page`).
//!
//! They go through a request context of their own, separate from the tabs', so they
//! share no cookies, connections or TLS sessions with any page and cannot be tied to
//! one. Chromium's network stack makes them, with its certificate verification and the
//! system's proxy settings, like the tabs. The request runs on the CEF UI thread
//! through CEF's asynchronous URL requests, so nothing blocks; its body is bounded
//! while it arrives.

use cef::*;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Whether requests carry `Sec-GPC: 1`, as the tabs of the profile's own session do
/// (the Global Privacy Control choice, Settings, Privacy). Chromium adds the header to
/// pages' requests from the context's preference, but not to the browser's own URL
/// requests, so it is set on each one here.
static SEND_GPC: AtomicBool = AtomicBool::new(true);

/// Sets whether requests carry `Sec-GPC: 1` (see [`SEND_GPC`]).
pub fn set_gpc(on: bool) {
    SEND_GPC.store(on, Ordering::Relaxed);
}

thread_local! {
    /// The request context, created on first use on the UI thread.
    static CONTEXT: RefCell<Option<RequestContext>> = const { RefCell::new(None) };
}

/// A request context that keeps nothing: with an empty cache path CEF keeps its state
/// in memory, and no scheme may store cookies.
fn context() -> Option<RequestContext> {
    CONTEXT.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            let settings = RequestContextSettings {
                cache_path: CefString::from(""),
                persist_session_cookies: 0,
                cookieable_schemes_list: CefString::from(""),
                cookieable_schemes_exclude_defaults: 1,
                ..Default::default()
            };
            *c = request_context_create_context(Some(&settings), None);
        }
        c.clone()
    })
}

/// How a request ended: the body, or why it failed.
pub type Outcome = Result<Vec<u8>, String>;

/// What runs when a request ends, on the CEF UI thread.
pub type Done = Box<dyn FnOnce(Outcome) + Send>;

/// Starts a GET request for `url` asking for `accept`, refusing a body over `limit`
/// bytes. Must run on the CEF UI thread; `done` is called there, once, with the
/// outcome (an error too when the request is cancelled or the status is not 200). The
/// caller must not hold state borrowed while calling this or `Urlrequest::cancel`,
/// which can complete the request at once.
///
/// The request carries no cookies, credentials or referrer, does not use or fill a
/// cache and does not follow redirects ([`get_stopping_at_redirects`] hands them to the
/// caller). Chromium adds its User-Agent (the same as the
/// tabs send, so it does not single the request out), `Accept-Language`,
/// `Accept-Encoding` and `Sec-Fetch-*`; `Sec-GPC: 1` is added while the user sends
/// Global Privacy Control, and nothing else.
///
/// Chromium computes `Sec-Fetch-Site` from the request's initiator, which CEF sets to
/// the origin of the address requested, so these requests say `same-origin` where a
/// request the user started from the browser itself would say `none`. Neither a header
/// set on the request nor its first party for cookies changes that (CEF 158, tested
/// against an echo server: `tools/spike-metasearch/headers.mjs`).
pub fn get(url: &str, accept: &str, limit: usize, done: Done) -> Result<Urlrequest, String> {
    let context = context().ok_or("cannot create the request context")?;
    let request = cookieless_request(url, accept)?;
    start(request, context, limit, done)
}

/// A GET request for `url` asking for `accept`, as [`get`] describes it.
fn cookieless_request(url: &str, accept: &str) -> Result<Request, String> {
    let request = request_create().ok_or("cannot create a request")?;
    request.set_url(Some(&CefString::from(url)));
    request.set_method(Some(&CefString::from("GET")));
    request.set_referrer(Some(&CefString::from("")), ReferrerPolicy::NO_REFERRER);
    // Without UR_FLAG_ALLOW_STORED_CREDENTIALS no cookies or HTTP authentication are
    // sent or stored. A redirect could leave https or the host the caller checked, so
    // it ends the request.
    let flags = sys::cef_urlrequest_flags_t::UR_FLAG_DISABLE_CACHE
        | sys::cef_urlrequest_flags_t::UR_FLAG_STOP_ON_REDIRECT
        | sys::cef_urlrequest_flags_t::UR_FLAG_NO_RETRY_ON_5XX;
    // The flags fit in 8 bits. Their type is u32 on Linux and i32 on Windows, where C
    // enums are `int`, so the cast does nothing there.
    #[allow(clippy::unnecessary_cast)]
    let flags = flags.0 as i32;
    request.set_flags(flags);
    request.set_header_by_name(
        Some(&CefString::from("Accept")),
        Some(&CefString::from(accept)),
        1,
    );
    if SEND_GPC.load(Ordering::Relaxed) {
        request.set_header_by_name(
            Some(&CefString::from("Sec-GPC")),
            Some(&CefString::from("1")),
            1,
        );
    }
    Ok(request)
}

/// The head of a streamed response: what the caller decides on.
#[derive(Debug, Clone, Default)]
pub struct Head {
    /// The HTTP status; 0 when there was no response.
    pub status: i32,
    /// The MIME type the server gives, without parameters; empty when none.
    pub mime: String,
    pub disposition: Option<String>,
    /// Where a redirect leads (`Location`), unresolved.
    pub location: Option<String>,
    /// The size the server announces (`Content-Length`).
    pub length: Option<u64>,
}

/// Something that arrived for a streamed request.
pub enum Streamed<'a> {
    /// A piece of the body, in order.
    Data(&'a [u8]),
    /// Bytes received so far.
    Progress(u64),
}

/// What a streamed request does with what arrives: `false` cancels it.
pub type OnStreamed = Box<dyn FnMut(&Head, Streamed) -> bool + Send>;

/// How a streamed request ended: the response's head (any status: a redirect too, which
/// is not followed), or why there was none or the body broke off.
pub type StreamEnd = Box<dyn FnOnce(Result<Head, String>) + Send>;

/// Starts a GET request for `url` that hands its body over in pieces as it arrives,
/// with the same request as [`get`] (no cookies, credentials, cache or referrer, no
/// redirect followed) in the same request context. Must run on the CEF UI thread;
/// `on_streamed` and then `done`, once, are called there. A body cut short (cancelled,
/// or a network error) ends with an error; a complete one with its head, whatever the
/// status, which the caller checks. The caller must not hold state borrowed while
/// calling this or `Urlrequest::cancel`.
pub fn stream(
    url: &str,
    accept: &str,
    on_streamed: OnStreamed,
    done: StreamEnd,
) -> Result<Urlrequest, String> {
    let mut context = context().ok_or("cannot create the request context")?;
    let mut request = cookieless_request(url, accept)?;
    let mut client = Streaming::new(
        Arc::new(Mutex::new(None)),
        Arc::new(Mutex::new(Some(on_streamed))),
        Arc::new(Mutex::new(Some(done))),
    );
    urlrequest_create(Some(&mut request), Some(&mut client), Some(&mut context))
        .ok_or_else(|| "cannot start a request".to_string())
}

/// The head of `request`'s response, if it has one.
fn head_of(request: &Urlrequest) -> Option<Head> {
    let response = request.response()?;
    let header = |name: &str| {
        let value =
            CefString::from(&response.header_by_name(Some(&CefString::from(name)))).to_string();
        (!value.is_empty()).then_some(value)
    };
    Some(Head {
        status: response.status(),
        mime: CefString::from(&response.mime_type())
            .to_string()
            .to_ascii_lowercase(),
        disposition: header("Content-Disposition"),
        location: header("Location"),
        length: header("Content-Length").and_then(|v| v.trim().parse().ok()),
    })
}

wrap_urlrequest_client! {
    struct Streaming {
        // The response's head, read with the first piece.
        head: Arc<Mutex<Option<Head>>>,
        // Dropped once the caller cancels.
        on_streamed: Arc<Mutex<Option<OnStreamed>>>,
        // Taken when the request completes.
        done: Arc<Mutex<Option<StreamEnd>>>,
    }

    impl UrlrequestClient {
        fn on_download_data(&self, request: Option<&mut Urlrequest>, data: *const u8, data_length: usize) {
            let Some(request) = request else { return };
            if data.is_null() {
                return;
            }
            // SAFETY: CEF passes `data_length` readable bytes at `data`, valid for the
            // duration of this call.
            let chunk = unsafe { std::slice::from_raw_parts(data, data_length) };
            let keep = self.deliver(request, Streamed::Data(chunk));
            // Cancelled outside the locks: cancelling can complete the request at once.
            if !keep {
                request.cancel();
            }
        }

        fn on_download_progress(&self, request: Option<&mut Urlrequest>, current: i64, _total: i64) {
            let Some(request) = request else { return };
            let keep = self.deliver(request, Streamed::Progress(u64::try_from(current).unwrap_or(0)));
            if !keep {
                request.cancel();
            }
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            // Nothing more is delivered.
            let handler = self.on_streamed.lock().ok().and_then(|mut h| h.take());
            drop(handler);
            let outcome = match request {
                None => Err("CEF reported no request".to_string()),
                Some(request) => {
                    let head = head_of(request);
                    let status = request.request_status();
                    match head {
                        // UR_FLAG_STOP_ON_REDIRECT ends the request at the redirect, which
                        // CEF reports as aborted with the 3xx response.
                        Some(head) if (300..400).contains(&head.status) => Ok(head),
                        Some(head) if status == UrlrequestStatus::SUCCESS => Ok(head),
                        _ if status == UrlrequestStatus::CANCELED => Err("cancelled".to_string()),
                        _ => Err(format!(
                            "network error {}",
                            request.request_error().get_raw()
                        )),
                    }
                }
            };
            let done = self.done.lock().ok().and_then(|mut d| d.take());
            if let Some(done) = done {
                done(outcome);
            }
        }
    }
}

impl Streaming {
    /// Hands `what` to the caller's handler with the response's head; `false` when the
    /// request is to be cancelled (the handler said so, or it is gone).
    fn deliver(&self, request: &Urlrequest, what: Streamed) -> bool {
        let Ok(mut head) = self.head.lock() else {
            return false;
        };
        if head.is_none() {
            *head = head_of(request);
        }
        let Some(head) = head.as_ref() else {
            // Progress before the response: nothing to decide on yet.
            return true;
        };
        let Ok(mut handler) = self.on_streamed.lock() else {
            return false;
        };
        match handler.as_mut() {
            Some(handler) => handler(head, what),
            None => false,
        }
    }
}

/// Starts a GET request for `url` as the page at `referrer` would make it, in that
/// tab's request context `context`: with its cookies, cache and connections, following
/// redirects, like Chromium's own "Download image". For what the user asked the browser
/// to fetch from a page, never for requests of the browser's own. Otherwise as [`get`]:
/// a body over `limit` bytes is refused, and `done` runs once on the CEF UI thread.
pub fn get_for_page(
    url: &str,
    referrer: &str,
    limit: usize,
    context: RequestContext,
    done: Done,
) -> Result<Urlrequest, String> {
    let request = request_create().ok_or("cannot create a request")?;
    request.set_url(Some(&CefString::from(url)));
    request.set_method(Some(&CefString::from("GET")));
    request.set_referrer(
        Some(&CefString::from(referrer)),
        // Chromium's default policy for pages (strict-origin-when-cross-origin).
        ReferrerPolicy::REDUCE_REFERRER_GRANULARITY_ON_TRANSITION_CROSS_ORIGIN,
    );
    let flags = sys::cef_urlrequest_flags_t::UR_FLAG_ALLOW_STORED_CREDENTIALS
        | sys::cef_urlrequest_flags_t::UR_FLAG_NO_RETRY_ON_5XX;
    // As in `get`: the cast does nothing on Windows.
    #[allow(clippy::unnecessary_cast)]
    let flags = flags.0 as i32;
    request.set_flags(flags);
    start(request, context, limit, done)
}

/// The answer to a request that stops at redirects.
#[derive(Debug)]
pub enum Answer {
    /// The body of a 200 answer.
    Body(Vec<u8>),
    /// A redirect, not followed: its HTTP status and `Location`, unresolved.
    Redirect {
        status: i32,
        location: Option<String>,
    },
}

/// What runs when a request that stops at redirects ends, on the CEF UI thread.
pub type Answered = Box<dyn FnOnce(Result<Answer, String>) + Send>;

/// Starts a GET request for `url` exactly as [`get`] does (no cookies, credentials,
/// cache or referrer, a body over `limit` bytes refused, in the same request context),
/// except that a redirect ends it with [`Answer::Redirect`] instead of an error. For a
/// caller that checks each redirect itself and requests where it leads, so that no
/// redirect is followed unchecked. Must run on the CEF UI thread; `done` is called
/// there, once.
pub fn get_stopping_at_redirects(
    url: &str,
    accept: &str,
    limit: usize,
    done: Answered,
) -> Result<Urlrequest, String> {
    let context = context().ok_or("cannot create the request context")?;
    let request = cookieless_request(url, accept)?;
    start_answering(request, context, limit, done)
}

fn start(
    request: Request,
    context: RequestContext,
    limit: usize,
    done: Done,
) -> Result<Urlrequest, String> {
    start_answering(
        request,
        context,
        limit,
        Box::new(move |answer| {
            done(answer.and_then(|answer| match answer {
                Answer::Body(body) => Ok(body),
                Answer::Redirect { status, .. } => Err(format!(
                    "the server answered with a redirect (HTTP status {status}), which is not followed"
                )),
            }))
        }),
    )
}

fn start_answering(
    mut request: Request,
    mut context: RequestContext,
    limit: usize,
    done: Answered,
) -> Result<Urlrequest, String> {
    let mut client = OneShot::new(
        Arc::new(Mutex::new(Some(Vec::new()))),
        limit,
        Arc::new(Mutex::new(Some(done))),
    );
    urlrequest_create(Some(&mut request), Some(&mut client), Some(&mut context))
        .ok_or_else(|| "cannot start a request".to_string())
}

wrap_urlrequest_client! {
    struct OneShot {
        // The body so far; `None` once it grew past `limit`.
        body: Arc<Mutex<Option<Vec<u8>>>>,
        limit: usize,
        // Taken when the request completes.
        done: Arc<Mutex<Option<Answered>>>,
    }

    impl UrlrequestClient {
        fn on_download_data(&self, request: Option<&mut Urlrequest>, data: *const u8, data_length: usize) {
            if data.is_null() {
                return;
            }
            // SAFETY: CEF passes `data_length` readable bytes at `data`, valid for the
            // duration of this call.
            let chunk = unsafe { std::slice::from_raw_parts(data, data_length) };
            let too_large = match self.body.lock() {
                Ok(mut body) => match body.as_mut() {
                    Some(b) if b.len() + chunk.len() <= self.limit => {
                        b.extend_from_slice(chunk);
                        false
                    }
                    Some(_) => {
                        *body = None;
                        true
                    }
                    None => false,
                },
                Err(_) => true,
            };
            // Cancelled outside the lock: cancelling can complete the request at once.
            if too_large && let Some(request) = request {
                request.cancel();
            }
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let body = match self.body.lock() {
                Ok(mut body) => body.take(),
                Err(_) => None,
            };
            let outcome = match request {
                None => Err("CEF reported no request".to_string()),
                Some(request) => {
                    let response = request.response();
                    let http = response.as_ref().map_or(0, |r| r.status());
                    match body {
                        None => Err(format!("the answer is larger than {} bytes", self.limit)),
                        // UR_FLAG_STOP_ON_REDIRECT ends the request at the redirect, which
                        // CEF reports as aborted (network error -3) with the 3xx response.
                        Some(_) if (300..400).contains(&http) => {
                            let location = response.as_ref().and_then(|r| {
                                let value = CefString::from(
                                    &r.header_by_name(Some(&CefString::from("Location"))),
                                )
                                .to_string();
                                (!value.is_empty()).then_some(value)
                            });
                            Ok(Answer::Redirect { status: http, location })
                        }
                        Some(_) if request.request_status() != UrlrequestStatus::SUCCESS => Err(format!(
                            "the request failed with network error {}",
                            request.request_error().get_raw()
                        )),
                        Some(_) if http != 200 => Err(format!("the server answered with HTTP status {http}")),
                        Some(body) => Ok(Answer::Body(body)),
                    }
                }
            };
            let done = self.done.lock().ok().and_then(|mut d| d.take());
            if let Some(done) = done {
                done(outcome);
            }
        }
    }
}
