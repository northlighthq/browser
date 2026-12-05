//! The site's data as the lock card shows and clears it: cookies read from (or deleted in)
//! the tab's cookie jar, and storage through DevTools' `Storage` domain.
//!
//! Cookie jars are visited asynchronously, one cookie per call; a visit reports what it
//! found when CEF releases the visitor, so a jar that has no cookies still answers.

use super::*;

/// Most cookies read from a jar for one card; the count of the site's cookies stops
/// there.
const MAX_COOKIES_READ: usize = 10_000;

/// Asks for the cookies and the storage use of the lock card `token`'s site.
pub(super) fn gather_site_data(w: WindowId, token: u32) {
    let found = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        Some((card.browser.clone(), card.address.clone()))
    });
    let Some((browser, address)) = found else {
        return;
    };
    let Some(origin) = address.origin else {
        return;
    };
    if let Err(e) = visit_cookies(&browser, token, &address.host, false, None) {
        set_cookies(w, token, Pending::Failed(e));
    }
    let message = browser.host().map_or(0, |h| {
        let mut params = dictionary_value_create();
        if let Some(p) = params.as_mut() {
            p.set_string(
                Some(&CefString::from("origin")),
                Some(&CefString::from(origin.as_str())),
            );
        }
        h.execute_dev_tools_method(
            0,
            Some(&CefString::from("Storage.getUsageAndQuota")),
            params.as_mut(),
        )
    });
    if message == 0 {
        set_storage(
            w,
            token,
            Pending::Failed("DevTools refused the request".to_string()),
        );
    } else {
        with_shell(|s| {
            if let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == token) {
                card.storage_request = Some(message);
            }
        });
    }
}

/// Reads (or with `delete`, deletes) the cookies of `host` in the jar of `browser`'s
/// request context, which is the tab's own: private and container tabs have theirs.
/// The result arrives in `cookies_visited` once CEF has visited the whole jar.
///
/// With `only`, the visit deletes that one cookie (by name, domain and path) and the
/// card reads the jar again afterwards.
fn visit_cookies(
    browser: &Browser,
    token: u32,
    host: &str,
    delete: bool,
    only: Option<CookieFields>,
) -> Result<(), String> {
    let manager = browser
        .host()
        .and_then(|h| h.request_context())
        .and_then(|c| c.cookie_manager(None))
        .ok_or("the tab has no cookie manager")?;
    let window = browser_window(browser).ok_or("the tab is in no window")?;
    let visit = Arc::new(CookieVisit {
        window,
        token,
        host: host.to_string(),
        delete,
        only,
        found: Mutex::new(Vec::new()),
        total: AtomicUsize::new(0),
        started: AtomicBool::new(false),
    });
    let mut visitor = SiteCookieVisitor::new(visit.clone());
    if manager.visit_all_cookies(Some(&mut visitor)) != 1 {
        return Err("the cookies cannot be read".to_string());
    }
    visit.started.store(true, Ordering::Release);
    Ok(())
}

/// One visit of a cookie jar. CEF calls the visitor on the UI thread once per cookie
/// (or not at all for an empty jar) and releases it when the visit is over; the last
/// reference going away reports the result.
struct CookieVisit {
    // The window whose card asked.
    window: WindowId,
    token: u32,
    host: String,
    delete: bool,
    /// The one cookie to delete, if not all of the site's.
    only: Option<CookieFields>,
    found: Mutex<Vec<CookieFields>>,
    total: AtomicUsize,
    /// CEF accepted the visit. A refused one reports nothing: its caller reports the
    /// failure, which an empty result must not overwrite.
    started: AtomicBool,
}

/// What a finished visit found: the site's cookies (at most `MAX_COOKIES_READ`) and how
/// many it has.
struct Visited {
    found: Vec<CookieFields>,
    total: usize,
}

impl Drop for CookieVisit {
    fn drop(&mut self) {
        if !*self.started.get_mut() {
            return;
        }
        let found = std::mem::take(self.found.get_mut().unwrap_or_else(|e| e.into_inner()));
        let total = *self.total.get_mut();
        let mut task = CookiesVisitedTask::new(
            self.window,
            self.token,
            self.delete,
            self.only.is_some(),
            Arc::new(Mutex::new(Some(Visited { found, total }))),
        );
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the cookies of a site card");
        }
    }
}

wrap_cookie_visitor! {
    struct SiteCookieVisitor {
        visit: Arc<CookieVisit>,
    }

    impl CookieVisitor {
        // Never reads `cookie.value`: the card shows names and attributes only.
        fn visit(&self, cookie: Option<&Cookie>, _count: i32, _total: i32, delete_cookie: Option<&mut i32>) -> i32 {
            let Some(cookie) = cookie else { return 1 };
            let domain = cookie.domain.to_string();
            if !cookies::belongs_to(&domain, &self.visit.host) {
                return 1;
            }
            self.visit.total.fetch_add(1, Ordering::Relaxed);
            if self.visit.delete {
                let chosen = self.visit.only.as_ref().is_none_or(|only| {
                    only.domain == domain
                        && only.name == cookie.name.to_string()
                        && only.path == cookie.path.to_string()
                });
                if chosen && let Some(delete) = delete_cookie {
                    *delete = 1;
                }
                return 1;
            }
            if let Ok(mut found) = self.visit.found.lock()
                && found.len() < MAX_COOKIES_READ
            {
                found.push(CookieFields {
                    name: cookie.name.to_string(),
                    domain,
                    path: cookie.path.to_string(),
                    secure: cookie.secure == 1,
                    http_only: cookie.httponly == 1,
                    expires: (cookie.has_expires == 1)
                        .then(|| certificate::basetime_to_unix(cookie.expires.val))
                        .flatten(),
                    same_site: *cookie.same_site.as_ref() as i32,
                });
            }
            1
        }
    }
}

wrap_task! {
    struct CookiesVisitedTask {
        window: WindowId,
        token: u32,
        delete: bool,
        one: bool,
        result: Arc<Mutex<Option<Visited>>>,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let Some(Visited { found, total }) = self.result.lock().ok().and_then(|mut r| r.take()) else {
                return;
            };
            if self.delete && self.one {
                // One cookie deleted: the card reads the jar again.
                gather_site_data(w, self.token);
            } else if self.delete {
                cookies_cleared(w, self.token);
            } else {
                let mut found = found;
                let mut list = cookies::list(&mut found);
                list.total = u32::try_from(total).unwrap_or(u32::MAX);
                with_shell(|s| {
                    if let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == self.token) {
                        card.listed_cookies = found;
                    }
                });
                set_cookies(w, self.token, Pending::Ready(list));
            }
        }
    }
}

fn set_cookies(w: WindowId, token: u32, cookies: Pending<CookieList>) {
    with_shell(|s| {
        if let Some(lock) = s
            .win_mut(w)
            .card
            .as_mut()
            .filter(|c| c.token == token)
            .and_then(|c| c.lock.as_mut())
        {
            lock.cookies = cookies;
        }
    });
    card_data_changed(w, token);
}

pub(super) fn set_storage(w: WindowId, token: u32, storage: Pending<StorageUse>) {
    with_shell(|s| {
        if let Some(lock) = s
            .win_mut(w)
            .card
            .as_mut()
            .filter(|c| c.token == token)
            .and_then(|c| c.lock.as_mut())
        {
            lock.storage = storage;
        }
    });
    card_data_changed(w, token);
}

/// Clears the cookies and storage of the site in lock card `token`: the site the card
/// was opened for, in the tab's own session, and only while the tab still shows it.
/// The UI page names only the card, never a site.
pub(in crate::shell) fn clear_site_data(w: WindowId, token: u32) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let current = s.entries.get(&card.tab)?.url.clone();
        Some((card.browser.clone(), card.address.clone(), current))
    });
    let (browser, address, current) =
        found.ok_or_else(|| format!("lock card {token} is not open"))?;
    let origin = address
        .origin
        .clone()
        .ok_or("this page has no site data to clear")?;
    if sitecard::site_address(&current)
        .and_then(|a| a.origin)
        .as_deref()
        != Some(origin.as_str())
    {
        return Err("the tab no longer shows the site the card was opened for".to_string());
    }
    // The cookies first: if they cannot be cleared, nothing is.
    visit_cookies(&browser, token, &address.host, true, None)
        .map_err(|e| format!("cannot clear the site's cookies: {e}"))?;
    let message = browser.host().map_or(0, |h| {
        let mut params = dictionary_value_create();
        if let Some(p) = params.as_mut() {
            p.set_string(
                Some(&CefString::from("origin")),
                Some(&CefString::from(origin.as_str())),
            );
            p.set_string(
                Some(&CefString::from("storageTypes")),
                Some(&CefString::from("all")),
            );
        }
        h.execute_dev_tools_method(
            0,
            Some(&CefString::from("Storage.clearDataForOrigin")),
            params.as_mut(),
        )
    });
    with_shell(|s| {
        if let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == token) {
            card.clearing_cookies = true;
            if message == 0 {
                card.clear_failed = Some("DevTools refused the request".to_string());
            } else {
                card.clear_request = Some(message);
            }
        }
    });
    Ok(())
}

/// Deletes cookie `index` of the list lock card `token` shows, from the tab's jar.
pub(in crate::shell) fn delete_card_cookie(
    w: WindowId,
    token: u32,
    index: u32,
) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let cookie = card.listed_cookies.get(index as usize)?.clone();
        Some((card.browser.clone(), card.address.host.clone(), cookie))
    });
    let (browser, host, cookie) =
        found.ok_or_else(|| format!("lock card {token} lists no cookie {index}"))?;
    visit_cookies(&browser, token, &host, true, Some(cookie))
        .map_err(|e| format!("cannot delete the cookie: {e}"))
}

/// Clears one storage type of the site of lock card `token`; the card reads the
/// site's storage again when DevTools answers.
pub(in crate::shell) fn clear_card_storage(
    w: WindowId,
    token: u32,
    storage: sitecard::StorageType,
) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let current = s.entries.get(&card.tab)?.url.clone();
        Some((card.browser.clone(), card.address.origin.clone(), current))
    });
    let (browser, origin, current) =
        found.ok_or_else(|| format!("lock card {token} is not open"))?;
    let origin = origin.ok_or("this page has no site data to clear")?;
    if sitecard::site_address(&current)
        .and_then(|a| a.origin)
        .as_deref()
        != Some(origin.as_str())
    {
        return Err("the tab no longer shows the site the card was opened for".to_string());
    }
    let message = browser.host().map_or(0, |h| {
        let mut params = dictionary_value_create();
        if let Some(p) = params.as_mut() {
            p.set_string(
                Some(&CefString::from("origin")),
                Some(&CefString::from(origin.as_str())),
            );
            p.set_string(
                Some(&CefString::from("storageTypes")),
                Some(&CefString::from(storage.devtools_name())),
            );
        }
        h.execute_dev_tools_method(
            0,
            Some(&CefString::from("Storage.clearDataForOrigin")),
            params.as_mut(),
        )
    });
    if message == 0 {
        return Err("cannot clear the site's storage: DevTools refused the request".to_string());
    }
    with_shell(|s| {
        if let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == token) {
            card.part_clear_request = Some(message);
        }
    });
    Ok(())
}

/// Copies certificate `index` of lock card `token`'s chain to the clipboard as PEM.
/// Certificates are public; nothing else is copied.
pub(in crate::shell) fn copy_card_certificate(
    w: WindowId,
    token: u32,
    index: u32,
) -> Result<(), String> {
    let pem = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        card.pems
            .get(index as usize)
            .filter(|p| !p.is_empty())
            .cloned()
    })
    .ok_or_else(|| format!("lock card {token} has no certificate {index}"))?;
    copy_text(w, &pem);
    Ok(())
}

/// The site's cookies are deleted; the card reads the site again once its storage is
/// cleared too.
fn cookies_cleared(w: WindowId, token: u32) {
    let done = with_shell(|s| {
        let card = s.win_mut(w).card.as_mut().filter(|c| c.token == token)?;
        card.clearing_cookies = false;
        Some(card.clear_request.is_none())
    });
    if done == Some(true) {
        site_data_cleared(w, token);
    }
}

/// The site's data is cleared (or its storage failed to clear): the card says so and
/// reads the site again (its lists stay as they were until the new ones arrive, so the
/// card does not jump).
pub(super) fn site_data_cleared(w: WindowId, token: u32) {
    with_shell(|s| {
        let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == token) else {
            return;
        };
        let failed = card.clear_failed.take();
        if let Some(lock) = card.lock.as_mut() {
            lock.cleared = failed.is_none();
            lock.clear_error =
                failed.map(|e| format!("The site's storage could not be cleared: {e}"));
        }
    });
    card_data_changed(w, token);
    gather_site_data(w, token);
}
