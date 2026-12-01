//! The shield and lock cards: what they show, the site data they gather and clear.

use super::*;

// ---------------------------------------------------------------------------
// Site cards
// ---------------------------------------------------------------------------

/// Shadow margins of a site card: the menus' (`.site-card` uses the menu's shadow), but
/// none at the top, where the address field is: a snapshot there would freeze the field
/// and its icons (the icon of the open card is highlighted after the snapshot is taken).
pub(super) const CARD_SHADOW: surface::Margins = surface::Margins {
    top: 0,
    ..surface::SHADOW
};
/// Longest wait for the cookies and storage of a lock card before it is shown; what has
/// not arrived by then shows as loading and fills in when it does.
pub(super) const CARD_DATA_DEADLINE_MS: i64 = 250;
/// Most cookies read from a jar for one card; the count of the site's cookies stops
/// there.
pub(super) const MAX_COOKIES_READ: usize = 10_000;

/// The site card on screen, or the last one shown (see `sitecard`).
pub(super) struct OpenCard {
    pub(super) token: u32,
    pub(super) kind: CardKind,
    pub(super) open: bool,
    /// The tab and browser it describes; the card closes when either changes.
    pub(super) tab: TabId,
    pub(super) browser: Browser,
    pub(super) address: SiteAddress,
    pub(super) session: CardSession,
    /// The icon that opened it and the address field it opens below, in window
    /// coordinates (DIP).
    pub(super) anchor: surface::Area,
    pub(super) field: surface::Area,
    pub(super) max_height: i32,
    pub(super) opener: Opener,
    pub(super) shield: Option<ShieldCard>,
    pub(super) lock: Option<LockCard>,
    /// Observes the tab's DevTools answers (storage use, clearing), while open.
    pub(super) observer: Option<Registration>,
    pub(super) storage_request: Option<i32>,
    /// Clearing the site's data: the DevTools request and whether the cookies are done.
    pub(super) clear_request: Option<i32>,
    pub(super) clearing_cookies: bool,
    /// Clearing one storage type: the DevTools request.
    pub(super) part_clear_request: Option<i32>,
    /// Why the site's storage could not be cleared, if it could not.
    pub(super) clear_failed: Option<String>,
    /// The cookies the lock card lists, in its order, to delete one by its position.
    pub(super) listed_cookies: Vec<CookieFields>,
    /// The certificate chain in PEM, the site's first, for "Copy".
    pub(super) pems: Vec<String>,
    /// Shown: sent to the UI page once, complete or at its deadline; every change is
    /// sent from then on.
    pub(super) shown: bool,
}

/// The open card as the state names it, so the UI page knows which card to draw.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiCardRef {
    pub(super) token: u32,
    pub(super) card: CardKind,
}

/// What a site card shows: sent when it opens and whenever what it shows changes.
/// It never holds a cookie value or a full URL; the UI page drops it when the card
/// closes.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSiteCard<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"site_card\""))]
    pub(super) kind: &'static str,
    pub(super) token: u32,
    pub(super) card: CardKind,
    /// The site's host (or the page's scheme when it has none).
    pub(super) site: &'a str,
    pub(super) session: &'a CardSession,
    /// The icon that opened it, in window coordinates: x, y, width, height (DIP).
    pub(super) anchor: (i32, i32, i32, i32),
    /// The tallest the card may be, in DIP.
    pub(super) max_height: i32,
    pub(super) shield: Option<&'a ShieldCard>,
    pub(super) lock: Option<&'a LockCard>,
}

pub(super) fn card_session(s: &Shell, session: Session) -> CardSession {
    match session {
        Session::Default => CardSession::Default,
        Session::Private { .. } => CardSession::Private,
        Session::Container { id } => CardSession::Container {
            name: s
                .containers
                .get(id)
                .map_or_else(|| format!("Container {id}"), |c| c.name.clone()),
        },
    }
}

/// An area the UI page reports in its document, checked for range.
pub(super) fn ui_area(
    (x, y, width, height): (i32, i32, i32, i32),
) -> Result<surface::Area, String> {
    const MAX: i32 = 100_000;
    if x.abs() > MAX || y.abs() > MAX || !(0..MAX).contains(&width) || !(0..MAX).contains(&height) {
        return Err("area out of range".to_string());
    }
    Ok(surface::Area {
        x,
        y,
        width,
        height,
    })
}

/// Opens the shield or lock card of the active tab from the icon at `anchor`, below the
/// address field at `field` (both in the UI page's document, or the top bar's).
pub(super) fn open_site_card(
    kind: CardKind,
    anchor: (i32, i32, i32, i32),
    field: (i32, i32, i32, i32),
    top_bar: bool,
) -> Result<(), String> {
    let anchor = ui_area(anchor).map_err(|e| format!("cannot open a site card: {e}"))?;
    let field = ui_area(field).map_err(|e| format!("cannot open a site card: {e}"))?;
    // A menu, the suggestions or another card make way.
    dismiss_menu();
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface();
    }
    let found = with_shell(|s| {
        let view = if top_bar {
            View::from(s.top_bar.as_ref()?)
        } else {
            View::from(s.ui_view.as_ref()?)
        };
        let origin = area_in_window(s, &view);
        let tab = s.tabs.active()?;
        let entry = s.entries.get(&tab)?;
        let in_window = |a: surface::Area| surface::Area {
            x: origin.x + a.x,
            y: origin.y + a.y,
            ..a
        };
        Some((
            in_window(anchor),
            in_window(field),
            window_size(s)?,
            tab,
            entry.browser.clone()?,
            entry.url.clone(),
            card_session(s, entry.session),
            entry.session,
        ))
    });
    let Some((anchor, field, window, tab, browser, url, card_session, session)) = found else {
        return Err("cannot open a site card: there is no page in the active tab".to_string());
    };
    let address =
        sitecard::site_address(&url).ok_or("cannot open a site card: the page has no address")?;
    let token = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    });
    let reach = surface::Area {
        x: 0,
        y: 0,
        width: window.0,
        height: window.1,
    };
    if !begin_surface(token, false, false, reach) {
        return Err("cannot open a site card: the surface is not available".to_string());
    }
    let observer = browser
        .host()
        .and_then(|h| h.add_dev_tools_message_observer(Some(&mut CardObserver::new())));
    with_shell(|s| {
        s.card = Some(OpenCard {
            token,
            kind,
            open: true,
            tab,
            browser: browser.clone(),
            address,
            session: card_session,
            anchor,
            field,
            max_height: surface::card_max_height(field, window).min(CARD_MAX_HEIGHT),
            opener: if top_bar { Opener::TopBar } else { Opener::Ui },
            shield: None,
            lock: None,
            observer,
            storage_request: None,
            clear_request: None,
            clearing_cookies: false,
            part_clear_request: None,
            clear_failed: None,
            listed_cookies: Vec::new(),
            pems: Vec::new(),
            shown: false,
        });
    });
    // The state names the card first: the UI page takes its contents only for the
    // card it knows is open.
    push_state();
    match kind {
        CardKind::Shield => {
            refresh_shield_card();
        }
        CardKind::Lock => {
            let lock = lock_card_now(&browser, session, token);
            with_shell(|s| {
                if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
                    card.lock = Some(lock);
                }
            });
            gather_site_data(token);
            schedule(CardDeadlineTask::new(token), CARD_DATA_DEADLINE_MS);
        }
    }
    Ok(())
}

/// The tallest a card is, in DIP; its lists scroll inside it.
pub(super) const CARD_MAX_HEIGHT: i32 = 560;

/// What the lock card can tell at once: the connection, the certificate and the
/// permission answers. Cookies and storage are asked for separately.
pub(super) fn lock_card_now(browser: &Browser, session: Session, token: u32) -> LockCard {
    let (scheme, origin) = with_shell(|s| {
        s.card
            .as_ref()
            .filter(|c| c.token == token)
            .map(|c| (c.address.scheme.clone(), c.address.origin.clone()))
    })
    .unwrap_or_default();
    let (ssl, cert, pems) = ssl_facts(browser);
    with_shell(|s| {
        if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
            card.pems = pems;
        }
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let permissions = origin
        .as_deref()
        .map(|origin| {
            with_shell(|s| {
                prompts::answers_for(&s.permission_answers, session, origin)
                    .map(|a| PermissionAnswer {
                        what: a.what.clone(),
                        allowed: a.allowed,
                        automatic: a.automatic,
                    })
                    .collect()
            })
        })
        .unwrap_or_default();
    let web = origin.is_some();
    LockCard {
        connection: sitecard::connection(&scheme, ssl),
        certificate: cert.map(|c| sitecard::certificate(&c, now)),
        cookies: if web { Pending::Loading } else { Pending::None },
        storage: if web { Pending::Loading } else { Pending::None },
        permissions,
        can_clear: web,
        cleared: false,
        clear_error: None,
    }
}

/// The connection and certificate of the page `browser` shows, from its navigation
/// entry; `None` for pages without an SSL status (plain http, browser pages).
/// Also the chain in PEM, the site's certificate first.
pub(super) fn ssl_facts(browser: &Browser) -> (Option<SslFacts>, Option<CertFacts>, Vec<String>) {
    let Some(ssl) = browser
        .host()
        .and_then(|h| h.visible_navigation_entry())
        .and_then(|e| e.sslstatus())
    else {
        return (None, None, Vec::new());
    };
    let (cert_status, version, content_status) = ssl_flags(&ssl);
    let facts = SslFacts {
        secure_connection: ssl.is_secure_connection() == 1,
        cert_status,
        version,
        content_status,
    };
    let cert = ssl.x509_certificate().map(|c| {
        let principal = |p: Option<X509CertPrincipal>| {
            p.map(|p| {
                let mut orgs = CefStringList::new();
                p.organization_names(Some(&mut orgs));
                let name = CefString::from(&p.display_name()).to_string();
                (name, orgs.into_iter().take(8).collect::<Vec<String>>())
            })
            .unwrap_or_default()
        };
        let (subject, subject_org) = principal(c.subject());
        let (issuer, issuer_org) = principal(c.issuer());
        let bytes = |b: Option<BinaryValue>| {
            b.map(|b| {
                let mut bytes = vec![0; b.size()];
                b.data(Some(&mut bytes), 0);
                bytes
            })
            .unwrap_or_default()
        };
        let der = bytes(c.derencoded());
        let mut chain = Vec::new();
        c.derencoded_issuer_chain(Some(&mut chain));
        let issuers: Vec<Vec<u8>> = chain.into_iter().map(bytes).collect();
        let mut pem_chain = Vec::new();
        c.pemencoded_issuer_chain(Some(&mut pem_chain));
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap_or_default();
        let pems: Vec<String> = std::iter::once(text(bytes(c.pemencoded())))
            .chain(pem_chain.into_iter().map(|b| text(bytes(b))))
            .collect();
        (
            CertFacts {
                subject,
                subject_org,
                issuer,
                issuer_org,
                valid_from: certificate::basetime_to_unix(c.valid_start().val),
                valid_until: certificate::basetime_to_unix(c.valid_expiry().val),
                der,
                issuers,
            },
            pems,
        )
    });
    match cert {
        Some((cert, pems)) => (Some(facts), Some(cert), pems),
        None => (Some(facts), None, Vec::new()),
    }
}

/// `SslStatus::cert_status`, `sslversion` and `content_status` as the integers CEF
/// returns. The cef crate types them as Rust enums, but CEF returns combinations of the
/// status flags (an untrusted authority with an unchecked revocation, EV with revocation
/// checking on), which are not values of those enums, and a newer Chromium may report a
/// version the enum does not list: reading one as the enum would be undefined
/// behaviour, so the raw getters are called as returning `u32`.
pub(super) fn ssl_flags(ssl: &Sslstatus) -> (u32, u32, u32) {
    let raw = ssl.get_raw();
    // SAFETY: `raw` points to the `cef_sslstatus_t` that `ssl` holds a reference to,
    // alive for this call; CEF does not release `self` in these getters. Each getter
    // returns a `#[repr(u32)]` enum, so calling it through a pointer typed to return
    // `u32` has the same ABI, and the result is never turned into the enum type.
    unsafe {
        let status = &*raw;
        let cert = status.get_cert_status.map_or(0, |f| {
            let f: unsafe extern "C" fn(*mut sys::_cef_sslstatus_t) -> u32 = std::mem::transmute(f);
            f(raw)
        });
        let version = status.get_sslversion.map_or(0, |f| {
            let f: unsafe extern "C" fn(*mut sys::_cef_sslstatus_t) -> u32 = std::mem::transmute(f);
            f(raw)
        });
        let content = status.get_content_status.map_or(0, |f| {
            let f: unsafe extern "C" fn(*mut sys::_cef_sslstatus_t) -> u32 = std::mem::transmute(f);
            f(raw)
        });
        (cert, version, content)
    }
}

/// Asks for the cookies and the storage use of the lock card `token`'s site.
pub(super) fn gather_site_data(token: u32) {
    let found = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        Some((card.browser.clone(), card.address.clone()))
    });
    let Some((browser, address)) = found else {
        return;
    };
    let Some(origin) = address.origin else {
        return;
    };
    if let Err(e) = visit_cookies(&browser, token, &address.host, false, None) {
        set_cookies(token, Pending::Failed(e));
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
            token,
            Pending::Failed("DevTools refused the request".to_string()),
        );
    } else {
        with_shell(|s| {
            if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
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
pub(super) fn visit_cookies(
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
    let visit = Arc::new(CookieVisit {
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
pub(super) struct CookieVisit {
    pub(super) token: u32,
    pub(super) host: String,
    pub(super) delete: bool,
    /// The one cookie to delete, if not all of the site's.
    pub(super) only: Option<CookieFields>,
    pub(super) found: Mutex<Vec<CookieFields>>,
    pub(super) total: AtomicUsize,
    /// CEF accepted the visit. A refused one reports nothing: its caller reports the
    /// failure, which an empty result must not overwrite.
    pub(super) started: AtomicBool,
}

/// What a finished visit found: the site's cookies (at most `MAX_COOKIES_READ`) and how
/// many it has.
pub(super) struct Visited {
    pub(super) found: Vec<CookieFields>,
    pub(super) total: usize,
}

impl Drop for CookieVisit {
    fn drop(&mut self) {
        if !*self.started.get_mut() {
            return;
        }
        let found = std::mem::take(self.found.get_mut().unwrap_or_else(|e| e.into_inner()));
        let total = *self.total.get_mut();
        let mut task = CookiesVisitedTask::new(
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
    pub(super) struct SiteCookieVisitor {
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
    pub(super) struct CookiesVisitedTask {
        token: u32,
        delete: bool,
        one: bool,
        result: Arc<Mutex<Option<Visited>>>,
    }

    impl Task {
        fn execute(&self) {
            let Some(Visited { found, total }) = self.result.lock().ok().and_then(|mut r| r.take()) else {
                return;
            };
            if self.delete && self.one {
                // One cookie deleted: the card reads the jar again.
                gather_site_data(self.token);
            } else if self.delete {
                cookies_cleared(self.token);
            } else {
                let mut found = found;
                let mut list = cookies::list(&mut found);
                list.total = u32::try_from(total).unwrap_or(u32::MAX);
                with_shell(|s| {
                    if let Some(card) = s.card.as_mut().filter(|c| c.token == self.token) {
                        card.listed_cookies = found;
                    }
                });
                set_cookies(self.token, Pending::Ready(list));
            }
        }
    }
}

pub(super) fn set_cookies(token: u32, cookies: Pending<CookieList>) {
    with_shell(|s| {
        if let Some(lock) = s
            .card
            .as_mut()
            .filter(|c| c.token == token)
            .and_then(|c| c.lock.as_mut())
        {
            lock.cookies = cookies;
        }
    });
    card_data_changed(token);
}

pub(super) fn set_storage(token: u32, storage: Pending<StorageUse>) {
    with_shell(|s| {
        if let Some(lock) = s
            .card
            .as_mut()
            .filter(|c| c.token == token)
            .and_then(|c| c.lock.as_mut())
        {
            lock.storage = storage;
        }
    });
    card_data_changed(token);
}

/// Sends the card once everything it waits for has arrived (or its deadline passed),
/// so that it opens at its full size, and again whenever it changes after that.
pub(super) fn card_data_changed(token: u32) {
    let ready = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        let waiting = card.lock.as_ref().is_some_and(|l| {
            matches!(l.cookies, Pending::Loading) || matches!(l.storage, Pending::Loading)
        });
        Some(card.shown || !waiting)
    });
    if ready == Some(true) {
        send_card(token);
    }
}

wrap_task! {
    pub(super) struct CardDeadlineTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let late = with_shell(|s| {
                s.card.as_ref().is_some_and(|c| c.token == self.token && c.open && !c.shown)
            });
            if late {
                send_card(self.token);
            }
        }
    }
}

/// Sends site card `token` to the UI page.
pub(super) fn send_card(token: u32) {
    let message = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.token == token && c.open)?;
        card.shown = true;
        let card = s.card.as_ref()?;
        let site = if card.address.host.is_empty() {
            card.address.scheme.as_str()
        } else {
            card.address.host.as_str()
        };
        Some(serde_json::to_string(&UiSiteCard {
            kind: "site_card",
            token,
            card: card.kind,
            site,
            session: &card.session,
            anchor: (
                card.anchor.x,
                card.anchor.y,
                card.anchor.width,
                card.anchor.height,
            ),
            max_height: card.max_height,
            shield: card.shield.as_ref(),
            lock: card.lock.as_ref(),
        }))
    });
    match message {
        Some(Ok(json)) => match with_shell(|s| s.subscriber.clone()) {
            Some(subscriber) => send(&subscriber, &json),
            None => eprintln!("error: the UI page is not listening"),
        },
        Some(Err(e)) => eprintln!("error: cannot serialize a site card: {e}"),
        None => {}
    }
}

/// Fills the open shield card from what was blocked in its tab, and sends it.
pub(super) fn refresh_shield_card() {
    let token = with_shell(|s| {
        let filters = s.filters.clone();
        let enabled = s.ad_blocking;
        let card = s
            .card
            .as_mut()
            .filter(|c| c.open && c.kind == CardKind::Shield)?;
        let record = shield::page_record(card.browser.identifier());
        let host = &card.address.host;
        let state = sitecard::ShieldState {
            record: &record,
            enabled,
            allowed: !host.is_empty() && shield::is_site_allowed(host),
            hiding_off: !host.is_empty() && shield::is_hiding_off(host),
            lists: shield::active_lists(&filters),
        };
        let shield = Some(sitecard::shield_card(
            &state,
            host,
            &sitecard::shield_sections(),
        ));
        // Counts of other tabs change too; only a change of this card is sent.
        if card.shield == shield {
            return None;
        }
        card.shield = shield;
        Some(card.token)
    });
    if let Some(token) = token {
        send_card(token);
    }
}

/// Places site card `token` from the size the UI page measured.
pub(super) fn layout_site_card(token: u32, (width, height): (i32, i32)) -> Result<(), String> {
    const MAX: i32 = 100_000;
    if !(0..MAX).contains(&width) || !(0..MAX).contains(&height) {
        return Err("card size out of range".to_string());
    }
    let (field, icon, window) = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        Some((card.field, card.anchor, window_size(s)?))
    })
    .ok_or_else(|| format!("site card {token} is not open"))?;
    // The card's own icon, recorded with it when it opened: never another card's.
    let placed = surface::place_card(field, icon, (width, height), window);
    let cover = surface::cover(&[placed.area], CARD_SHADOW, window).ok_or("the card is empty")?;
    let panel = UiPanel {
        path: Vec::new(),
        x: placed.area.x - cover.x,
        y: placed.area.y - cover.y,
        from_right: placed.from_right,
        from_bottom: placed.from_bottom,
    };
    place_surface(token, cover, vec![panel]);
    Ok(())
}

/// Marks site card `token` closed; the UI page plays its closing animation and releases
/// the surface (or the browser does after `SURFACE_RELEASE_MS`). With `refocus` the
/// keyboard focus goes back to where the card was opened. Everything the card held is
/// dropped.
pub(super) fn close_site_card(token: u32, refocus: bool) {
    let opener = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.token == token && c.open)?;
        card.open = false;
        card.observer = None;
        card.shield = None;
        card.lock = None;
        card.listed_cookies.clear();
        card.pems.clear();
        Some(card.opener)
    });
    let Some(opener) = opener else {
        return;
    };
    if refocus {
        focus_opener(opener);
    }
    schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
    push_state();
}

/// Closes the open site card, if any: what it describes changed.
pub(super) fn dismiss_card() {
    let token = with_shell(|s| s.card.as_ref().filter(|c| c.open).map(|c| c.token));
    if let Some(token) = token {
        close_site_card(token, false);
    }
}

/// Clears the cookies and storage of the site in lock card `token`: the site the card
/// was opened for, in the tab's own session, and only while the tab still shows it.
/// The UI page names only the card, never a site.
pub(super) fn clear_site_data(token: u32) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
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
        if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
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

/// Runs switch `key` of section `section` of shield card `token`, if the card last drew
/// it. The switches are the per-site exceptions; both reload the page, which closes the
/// card.
pub(super) fn card_action(
    token: u32,
    section: &str,
    key: &str,
    on: Option<bool>,
) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Shield)?;
        let check = card
            .shield
            .as_ref()
            .map(|shield| sitecard::card_action_allowed(shield, section, key));
        Some((check, card.address.host.clone(), card.browser.clone()))
    });
    let (check, host, browser) = found.ok_or_else(|| format!("shield card {token} is not open"))?;
    check
        .ok_or("the card shows no sections yet")?
        .map_err(|e| format!("cannot use the card: {e}"))?;
    let on = on.ok_or("a switch needs its new state")?;
    if host.is_empty() {
        return Err("the page has no site to make an exception for".to_string());
    }
    match (section, key) {
        (sitecard::SECTION_SITE, sitecard::KEY_BLOCK) => shield::set_site_allowed(&host, !on),
        (sitecard::SECTION_SITE, sitecard::KEY_HIDE) => shield::set_hiding_off(&host, !on),
        _ => return Err(format!("no action for {section}/{key}")),
    }
    // Rules already applied to the page stay until it loads again.
    browser.reload();
    push_state();
    Ok(())
}

/// Deletes cookie `index` of the list lock card `token` shows, from the tab's jar.
pub(super) fn delete_card_cookie(token: u32, index: u32) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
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
pub(super) fn clear_card_storage(token: u32, storage: sitecard::StorageType) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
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
        if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
            card.part_clear_request = Some(message);
        }
    });
    Ok(())
}

/// Copies certificate `index` of lock card `token`'s chain to the clipboard as PEM.
/// Certificates are public; nothing else is copied.
pub(super) fn copy_card_certificate(token: u32, index: u32) -> Result<(), String> {
    let pem = with_shell(|s| {
        let card = s.card.as_ref().filter(|c| c.token == token && c.open)?;
        card.pems
            .get(index as usize)
            .filter(|p| !p.is_empty())
            .cloned()
    })
    .ok_or_else(|| format!("lock card {token} has no certificate {index}"))?;
    copy_text(&pem);
    Ok(())
}

/// The site's cookies are deleted; the card reads the site again once its storage is
/// cleared too.
pub(super) fn cookies_cleared(token: u32) {
    let done = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.token == token)?;
        card.clearing_cookies = false;
        Some(card.clear_request.is_none())
    });
    if done == Some(true) {
        site_data_cleared(token);
    }
}

/// The site's data is cleared (or its storage failed to clear): the card says so and
/// reads the site again (its lists stay as they were until the new ones arrive, so the
/// card does not jump).
pub(super) fn site_data_cleared(token: u32) {
    with_shell(|s| {
        let Some(card) = s.card.as_mut().filter(|c| c.token == token) else {
            return;
        };
        let failed = card.clear_failed.take();
        if let Some(lock) = card.lock.as_mut() {
            lock.cleared = failed.is_none();
            lock.clear_error =
                failed.map(|e| format!("The site's storage could not be cleared: {e}"));
        }
    });
    card_data_changed(token);
    gather_site_data(token);
}

wrap_dev_tools_message_observer! {
    pub(super) struct CardObserver {}

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            card_answer(message_id, success == 1, result.unwrap_or_default());
        }
    }
}

/// Takes in a DevTools answer for the open site card; others are ignored. Never logs
/// the answer: it describes the site's data.
pub(super) fn card_answer(message: i32, success: bool, result: &[u8]) {
    let mut gather = None;
    let which = with_shell(|s| {
        let card = s.card.as_mut().filter(|c| c.open)?;
        if card.storage_request == Some(message) {
            card.storage_request = None;
            Some((card.token, true))
        } else if card.clear_request == Some(message) {
            card.clear_request = None;
            Some((card.token, false))
        } else if card.part_clear_request == Some(message) {
            card.part_clear_request = None;
            // Read again whatever the answer: the card then shows what is left.
            if !success {
                eprintln!("error: cannot clear a storage type of a site");
            }
            gather = Some(card.token);
            None
        } else {
            None
        }
    });
    if let Some(token) = gather {
        gather_site_data(token);
        return;
    }
    let Some((token, storage)) = which else {
        return;
    };
    let parsed = serde_json::from_slice::<serde_json::Value>(result).ok();
    if storage {
        let usage = match parsed.filter(|_| success) {
            Some(v) => sitecard::storage_use(&v),
            None => Err("DevTools could not read the storage use".to_string()),
        };
        set_storage(token, usage.map_or_else(Pending::Failed, Pending::Ready));
        return;
    }
    if !success {
        let reason = parsed
            .as_ref()
            .and_then(|v| v["message"].as_str())
            .unwrap_or("no reason given")
            .to_string();
        eprintln!("error: cannot clear a site's storage: {reason}");
        with_shell(|s| {
            if let Some(card) = s.card.as_mut().filter(|c| c.token == token) {
                card.clear_failed = Some(reason);
            }
        });
    }
    let cookies_done = with_shell(|s| {
        s.card
            .as_ref()
            .filter(|c| c.token == token)
            .is_some_and(|c| !c.clearing_cookies)
    });
    if cookies_done {
        site_data_cleared(token);
    }
}
