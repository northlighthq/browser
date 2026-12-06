//! What the lock card can tell at once, from the page's navigation entry: the connection's
//! security and the certificate chain.

use super::*;

/// What the lock card can tell at once: the connection, the certificate and the
/// permission answers. Cookies and storage are asked for separately.
pub(super) fn lock_card_now(
    w: WindowId,
    browser: &Browser,
    session: Session,
    token: u32,
) -> LockCard {
    let (scheme, origin, url, from_program) = with_shell(|s| {
        s.win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token)
            .map(|c| {
                let entry = s.entries.get(&c.tab);
                let url = entry.map(|e| e.url.clone()).unwrap_or_default();
                let from_program = entry.is_some_and(|e| e.from_program);
                (
                    c.address.scheme.clone(),
                    c.address.origin.clone(),
                    url,
                    from_program,
                )
            })
    })
    .unwrap_or_default();
    let (ssl, cert, pems) = ssl_facts(browser);
    with_shell(|s| {
        if let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == token) {
            card.pems = pems;
        }
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let permissions = origin
        .as_deref()
        .map(|origin| with_shell(|s| permission_answers(s, session, origin)))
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
        plugins: plugins_on_page(browser, &url, session),
        from_program,
        // A pause is kept in the settings by site, which would record a site visited
        // in a private tab or a protected container.
        pausable: with_shell(|s| s.containers.plugin_scope(session) == Scope::Open),
    }
}

/// Lists again the plugins of every open lock card, after the user paused or resumed
/// one, and sends the cards that changed.
pub(in crate::shell) fn refresh_lock_plugins() {
    let open: Vec<(WindowId, u32, Browser, String, Session)> = with_shell(|s| {
        s.window_ids()
            .into_iter()
            .filter_map(|w| {
                let card = s
                    .win(w)
                    .card
                    .as_ref()
                    .filter(|c| c.open && c.lock.is_some())?;
                let entry = s.entries.get(&card.tab)?;
                Some((
                    w,
                    card.token,
                    card.browser.clone(),
                    entry.url.clone(),
                    entry.session,
                ))
            })
            .collect()
    });
    for (w, token, browser, url, session) in open {
        let listed = plugins_on_page(&browser, &url, session);
        let changed = with_shell(|s| {
            let lock = s
                .win_mut(w)
                .card
                .as_mut()
                .filter(|c| c.token == token)
                .and_then(|c| c.lock.as_mut())?;
            (lock.plugins != listed).then(|| lock.plugins = listed)
        });
        if changed.is_some() {
            send_card(w, token);
        }
    }
}

/// The plugins acting on the page at `url` shown by `browser`, and those paused on its
/// site, for the lock card; in a private tab only those granted `tabs.private`, in a
/// protected container's those allowed it, and none on other systems than Linux.
pub(in crate::shell) fn plugins_on_page(
    browser: &Browser,
    url: &str,
    session: Session,
) -> Vec<sitecard::PluginOnPage> {
    #[cfg(target_os = "linux")]
    {
        let counts = shield::plugin_counts(browser.identifier());
        let facts = with_shell(|s| plugin_hosts::facts_on_page(s, url, session, &counts));
        sitecard::plugins_on_page(facts)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (browser, url, session);
        Vec::new()
    }
}

/// The answers the lock card lists for `origin` in `session`: those remembered for the
/// site first, then those given while the browser runs.
fn permission_answers(s: &Shell, session: Session, origin: &str) -> Vec<PermissionAnswer> {
    let remembered = s
        .site_permissions
        .for_site(session, origin)
        .into_iter()
        .map(|d| PermissionAnswer {
            what: d.permission.words().to_string(),
            allowed: d.allowed,
            automatic: false,
            reason: None,
            remembered: Some(d.permission),
        });
    let given =
        prompts::answers_for(&s.permission_answers, session, origin).map(|a| PermissionAnswer {
            what: a.what.clone(),
            allowed: a.allowed,
            automatic: a.automatic,
            reason: a.reason.map(str::to_string),
            remembered: None,
        });
    remembered.chain(given).collect()
}

/// Forgets the answer remembered for `permission` of the site lock card `token` shows,
/// and sends the card again.
pub(in crate::shell) fn forget_card_permission(
    w: WindowId,
    token: u32,
    permission: Permission,
) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let session = s.entries.get(&card.tab)?.session;
        Some((session, card.address.origin.clone()?))
    });
    let (session, origin) = found.ok_or_else(|| format!("lock card {token} is not open"))?;
    forget_permission(session, &origin, permission)?;
    with_shell(|s| {
        let listed = permission_answers(s, session, &origin);
        if let Some(lock) = s
            .win_mut(w)
            .card
            .as_mut()
            .filter(|c| c.token == token)
            .and_then(|c| c.lock.as_mut())
        {
            lock.permissions = listed;
        }
    });
    send_card(w, token);
    Ok(())
}

/// The connection and certificate of the page `browser` shows, from its navigation
/// entry; `None` for pages without an SSL status (plain http, browser pages).
/// Also the chain in PEM, the site's certificate first.
fn ssl_facts(browser: &Browser) -> (Option<SslFacts>, Option<CertFacts>, Vec<String>) {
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
fn ssl_flags(ssl: &Sslstatus) -> (u32, u32, u32) {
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
