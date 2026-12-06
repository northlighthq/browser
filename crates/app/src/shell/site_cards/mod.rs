//! Site cards: the shield card (what was blocked in the active tab) and the lock card (the
//! connection, the certificate, permissions and the site's data), drawn by the UI page on
//! the surface below the icon that opened them (see `sitecard`).
//!
//! What a card shows is gathered while it opens; the lock card waits a short deadline for
//! the site's cookies and storage, then shows whatever has arrived and fills in the rest.

use super::*;

mod lock;
mod site_data;
use lock::*;
pub(super) use lock::{forget_card_permission, refresh_lock_plugins};
pub(super) use site_data::*;

/// Longest wait for the cookies and storage of a lock card before it is shown; what has
/// not arrived by then shows as loading and fills in when it does.
const CARD_DATA_DEADLINE_MS: i64 = 250;

/// The site card on screen, or the last one shown (see `sitecard`).
pub(super) struct OpenCard {
    pub(super) token: u32,
    pub(super) kind: CardKind,
    pub(super) open: bool,
    /// The tab and browser it describes; the card closes when either changes.
    tab: TabId,
    browser: Browser,
    address: SiteAddress,
    session: CardSession,
    /// The icon that opened it and the address field it opens below, in window
    /// coordinates (DIP).
    anchor: surface::Area,
    field: surface::Area,
    max_height: i32,
    opener: Opener,
    shield: Option<ShieldCard>,
    lock: Option<LockCard>,
    /// Observes the tab's DevTools answers (storage use, clearing), while open.
    observer: Option<Registration>,
    storage_request: Option<i32>,
    /// Clearing the site's data: the DevTools request and whether the cookies are done.
    clear_request: Option<i32>,
    clearing_cookies: bool,
    /// Clearing one storage type: the DevTools request.
    part_clear_request: Option<i32>,
    /// Why the site's storage could not be cleared, if it could not.
    clear_failed: Option<String>,
    /// The cookies the lock card lists, in its order, to delete one by its position.
    listed_cookies: Vec<CookieFields>,
    /// The certificate chain in PEM, the site's first, for "Copy".
    pems: Vec<String>,
    /// Shown: sent to the UI page once, complete or at its deadline; every change is
    /// sent from then on.
    shown: bool,
    /// Opened by the escape chord: the lock card offers to turn replacements off.
    escape: bool,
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
struct UiSiteCard<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"site_card\""))]
    kind: &'static str,
    token: u32,
    card: CardKind,
    /// The site's host (or the page's scheme when it has none).
    site: &'a str,
    session: &'a CardSession,
    /// The icon that opened it, in window coordinates: x, y, width, height (DIP).
    anchor: (i32, i32, i32, i32),
    /// The tallest the card may be, in DIP.
    max_height: i32,
    shield: Option<&'a ShieldCard>,
    lock: Option<&'a LockCard>,
    /// Opened by the escape chord (`escape`): the card offers to turn plugins'
    /// replacements of the interface off or back on.
    escape: bool,
}

fn card_session(s: &Shell, session: Session) -> CardSession {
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
    w: WindowId,
    kind: CardKind,
    anchor: (i32, i32, i32, i32),
    field: (i32, i32, i32, i32),
    top_bar: bool,
) -> Result<(), String> {
    // Only the browser marks a card as the escape chord's: the next card the UI page
    // asks for after the chord, taken before anything can refuse it, so a refused open
    // never leaves the mark for a later card.
    let escape =
        with_shell(|s| std::mem::take(&mut s.win_mut(w).escape_pending)) && kind == CardKind::Lock;
    let anchor = ui_area(anchor).map_err(|e| format!("cannot open a site card: {e}"))?;
    let field = ui_area(field).map_err(|e| format!("cannot open a site card: {e}"))?;
    // A menu, the suggestions or another card make way.
    dismiss_menu(w);
    if with_shell(|s| s.win(w).surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface(w);
    }
    let found = with_shell(|s| {
        let view = if top_bar {
            View::from(s.win(w).top_bar.as_ref()?)
        } else {
            View::from(s.win(w).ui_view.as_ref()?)
        };
        let origin = area_in_window(s, w, &view);
        let tab = s.win(w).tabs.active()?;
        let entry = s.entries.get(&tab)?;
        let in_window = |a: surface::Area| surface::Area {
            x: origin.x + a.x,
            y: origin.y + a.y,
            ..a
        };
        Some((
            in_window(anchor),
            in_window(field),
            window_size(s, w)?,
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
    if !begin_surface(w, token, false, false, reach) {
        return Err("cannot open a site card: the surface is not available".to_string());
    }
    let observer = browser
        .host()
        .and_then(|h| h.add_dev_tools_message_observer(Some(&mut CardObserver::new(w))));
    with_shell(|s| {
        s.win_mut(w).card = Some(OpenCard {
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
            escape,
        });
    });
    // The state names the card first: the UI page takes its contents only for the
    // card it knows is open.
    push_state();
    match kind {
        CardKind::Shield => {
            refresh_shield_card(w);
        }
        CardKind::Lock => {
            let lock = lock_card_now(w, &browser, session, token);
            with_shell(|s| {
                if let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == token) {
                    card.lock = Some(lock);
                }
            });
            gather_site_data(w, token);
            schedule(CardDeadlineTask::new(w, token), CARD_DATA_DEADLINE_MS);
        }
    }
    Ok(())
}

/// The escape chord (`keymap::ESCAPE`) was pressed: asks the UI page to open the lock
/// card of the active tab from the browser's own address bar, marked so that it offers
/// to turn plugins' replacements of the interface off. The settings, which cover the
/// address bar, close; the UI page widens a compact sidebar first, as for Ctrl+L, since
/// the address bar needs the room.
pub(super) fn escape(w: WindowId) {
    escape_page(w);
    if with_shell(|s| s.win(w).settings_open) {
        show_settings(w, false);
    }
    let subscriber = with_shell(|s| {
        s.win_mut(w).escape_pending = s.win(w).subscriber.is_some();
        s.win(w).subscriber.clone()
    });
    match subscriber {
        Some(subscriber) => send(&subscriber, r#"{"type":"escape"}"#),
        None => eprintln!(
            "error: cannot show the lock card for the escape chord: the UI page is not connected"
        ),
    }
}

/// Closes the tab of the escape chord's lock card at once, without running its page's
/// `beforeunload` handler: the card offers it for a page that keeps the user from
/// leaving. Refused for any other card.
pub(super) fn close_card_tab_unprompted(w: WindowId) -> Result<(), String> {
    let tab = with_shell(|s| {
        s.win(w)
            .card
            .as_ref()
            .filter(|c| c.open && c.kind == CardKind::Lock && c.escape)
            .map(|c| c.tab)
    })
    .ok_or("cannot close the lock card's tab: no lock card of the escape chord is open")?;
    dismiss_card(w);
    close_tab_unprompted(tab);
    Ok(())
}

/// Turns plugins' replacements of the interface off or back on (the escape chord's
/// lock card). Safe mode leaves the setting as it is and replaces nothing either way.
pub(super) fn set_replacements(enabled: bool) -> Result<(), String> {
    with_shell(|s| s.consent.set_enabled(enabled));
    #[cfg(target_os = "linux")]
    plugin_hosts::pieces_changed();
    push_state();
    save_settings();
    Ok(())
}

/// The tallest a card is, in DIP; its lists scroll inside it.
const CARD_MAX_HEIGHT: i32 = 560;

/// Sends the card once everything it waits for has arrived (or its deadline passed),
/// so that it opens at its full size, and again whenever it changes after that.
pub(super) fn card_data_changed(w: WindowId, token: u32) {
    let ready = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        let waiting = card.lock.as_ref().is_some_and(|l| {
            matches!(l.cookies, Pending::Loading) || matches!(l.storage, Pending::Loading)
        });
        Some(card.shown || !waiting)
    });
    if ready == Some(true) {
        send_card(w, token);
    }
}

wrap_task! {
    struct CardDeadlineTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let late = with_shell(|s| {
                s.win(w).card.as_ref().is_some_and(|c| c.token == self.token && c.open && !c.shown)
            });
            if late {
                send_card(w, self.token);
            }
        }
    }
}

/// Sends site card `token` to the UI page.
pub(super) fn send_card(w: WindowId, token: u32) {
    let message = with_shell(|s| {
        let card = s
            .win_mut(w)
            .card
            .as_mut()
            .filter(|c| c.token == token && c.open)?;
        card.shown = true;
        let card = s.win(w).card.as_ref()?;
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
            escape: card.escape,
        }))
    });
    match message {
        Some(Ok(json)) => match with_shell(|s| s.win(w).subscriber.clone()) {
            Some(subscriber) => send(&subscriber, &json),
            None => eprintln!("error: the UI page is not listening"),
        },
        Some(Err(e)) => eprintln!("error: cannot serialize a site card: {e}"),
        None => {}
    }
}

/// Fills the open shield card from what was blocked in its tab, and sends it.
pub(super) fn refresh_shield_card(w: WindowId) {
    let token = with_shell(|s| {
        let filters = s.filters.clone();
        let enabled = s.ad_blocking;
        let strip_tracking = s.privacy.strip_tracking;
        let card = s
            .win_mut(w)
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
            strip_tracking,
            parameters_kept: !host.is_empty() && keeps_parameters(host),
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
        send_card(w, token);
    }
}

/// Places site card `token` from the size the UI page measured.
pub(super) fn layout_site_card(
    w: WindowId,
    token: u32,
    (width, height): (i32, i32),
) -> Result<(), String> {
    const MAX: i32 = 100_000;
    if !(0..MAX).contains(&width) || !(0..MAX).contains(&height) {
        return Err("card size out of range".to_string());
    }
    let (field, icon, window) = with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        Some((card.field, card.anchor, window_size(s, w)?))
    })
    .ok_or_else(|| format!("site card {token} is not open"))?;
    // The card's own icon, recorded with it when it opened: never another card's.
    let placed = surface::place_card(field, icon, (width, height), window);
    let cover = surface::cover(&[placed.area], window).ok_or("the card is empty")?;
    let panel = UiPanel {
        path: Vec::new(),
        x: placed.area.x - cover.x,
        y: placed.area.y - cover.y,
        width: placed.area.width,
        height: placed.area.height,
        from_right: placed.from_right,
        from_bottom: placed.from_bottom,
    };
    place_surface(w, token, cover, vec![panel]);
    Ok(())
}

/// The session of the tab lock card `token` describes, and the host of its site, while
/// the card is open: what its "Site settings" button opens.
pub(super) fn card_site(w: WindowId, token: u32) -> Result<(Session, String), String> {
    with_shell(|s| {
        let card = s
            .win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open && c.kind == CardKind::Lock)?;
        let session = s.entries.get(&card.tab)?.session;
        Some((session, card.address.host.clone()))
    })
    .ok_or_else(|| format!("lock card {token} is not open"))
}

/// Marks site card `token` closed; the UI page plays its closing animation and releases
/// the surface (or the browser does after `SURFACE_RELEASE_MS`). With `refocus` the
/// keyboard focus goes back to where the card was opened. Everything the card held is
/// dropped.
pub(super) fn close_site_card(w: WindowId, token: u32, refocus: bool) {
    let opener = with_shell(|s| {
        let card = s
            .win_mut(w)
            .card
            .as_mut()
            .filter(|c| c.token == token && c.open)?;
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
        focus_opener(w, opener);
    } else {
        surface_closing(w, token);
    }
    schedule(ReleaseSurfaceTask::new(w, token), SURFACE_RELEASE_MS);
    push_state();
}

/// Closes the open site card, if any: what it describes changed.
pub(super) fn dismiss_card(w: WindowId) {
    let token = with_shell(|s| s.win(w).card.as_ref().filter(|c| c.open).map(|c| c.token));
    if let Some(token) = token {
        close_site_card(w, token, false);
    }
}

/// Runs switch `key` of section `section` of shield card `token`, if the card last drew
/// it. The switches are the per-site exceptions; both reload the page, which closes the
/// card.
pub(super) fn card_action(
    w: WindowId,
    token: u32,
    section: &str,
    key: &str,
    on: Option<bool>,
) -> Result<(), String> {
    let found = with_shell(|s| {
        let card = s
            .win(w)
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
        (sitecard::SECTION_SITE, sitecard::KEY_PARAMETERS) => {
            // Applies to the next link followed; the page shown stays as it is.
            set_keep_parameters(&host, !on);
            refresh_shield_card(w);
            return Ok(());
        }
        _ => return Err(format!("no action for {section}/{key}")),
    }
    send_scriptlet_gate();
    // Rules already applied to the page stay until it loads again.
    browser.reload();
    push_state();
    Ok(())
}

wrap_dev_tools_message_observer! {
    struct CardObserver {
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
            card_answer(w, message_id, success == 1, result.unwrap_or_default());
        }
    }
}

/// Takes in a DevTools answer for the open site card; others are ignored. Never logs
/// the answer: it describes the site's data.
fn card_answer(w: WindowId, message: i32, success: bool, result: &[u8]) {
    let mut gather = None;
    let which = with_shell(|s| {
        let card = s.win_mut(w).card.as_mut().filter(|c| c.open)?;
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
        gather_site_data(w, token);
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
        set_storage(w, token, usage.map_or_else(Pending::Failed, Pending::Ready));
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
            if let Some(card) = s.win_mut(w).card.as_mut().filter(|c| c.token == token) {
                card.clear_failed = Some(reason);
            }
        });
    }
    let cookies_done = with_shell(|s| {
        s.win(w)
            .card
            .as_ref()
            .filter(|c| c.token == token)
            .is_some_and(|c| !c.clearing_cookies)
    });
    if cookies_done {
        site_data_cleared(w, token);
    }
}
