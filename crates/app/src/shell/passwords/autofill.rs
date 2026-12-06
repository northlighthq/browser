//! Filling logins: the login script's messages from tab renderers, the dropdown of saved
//! user names under a focused field, and filling the chosen login into that frame.
//!
//! A message from a renderer is never trusted for more than its own frame: the field's
//! origin comes from the frame the browser knows, and a login is filled only into the frame
//! that asked, while it still shows the same origin.

use super::*;

/// A focused login field of a tab.
#[derive(Clone)]
pub(super) struct Field {
    pub(super) tab: TabId,
    browser: i32,
    frame: String,
    pub(super) origin: Origin,
    kind: FieldKind,
    /// In window coordinates (DIP).
    pub(super) area: surface::Area,
    /// `None` until the Passwords keyring exists.
    pub(super) store: Option<StoreRef>,
}

pub(super) struct Dropdown {
    pub(super) field: Field,
    pub(super) rows: Vec<Row>,
    /// When it went on screen (`surface_shown`), or its rows changed; `None` until then.
    pub(super) shown: Option<Instant>,
    pub(super) highlight: Option<usize>,
    /// Counts the times its rows were shown anew, which arms them again.
    pub(super) epoch: u32,
    /// Where it was on the window (DIP) when it armed; `None` until it is on it.
    pub(super) armed_at: Option<(i32, i32)>,
    /// Names of the plugins whose content scripts run in a document of the field's
    /// origin in its tab: they can read what is filled (ADR 0035, "The honest limit").
    pub(super) readers: Vec<String>,
    /// The login row chosen once while `readers` is not empty; choosing it again fills.
    pub(super) confirm: Option<usize>,
}

pub(super) enum Row {
    Login {
        id: LoginId,
        username: String,
    },
    /// A user-name hint while the keyring is locked: choosing it unlocks, then fills
    /// login `id`.
    Hint {
        id: LoginId,
        label: String,
    },
    Unlock,
    Generate,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum UiRowKind {
    Login,
    Hint,
    Unlock,
    Generate,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiRow<'a> {
    pub(super) kind: UiRowKind,
    pub(super) label: &'a str,
}

/// Browser: a message of a tab renderer's login script. Returns whether it was one.
pub(in crate::shell) fn on_tab_message(
    browser: &Browser,
    frame: &Frame,
    message: &ProcessMessage,
) -> bool {
    let name = CefString::from(&message.name()).to_string();
    if name != capture::MSG_SUBMIT && name != capture::MSG_FOCUS && name != capture::MSG_BLUR {
        return false;
    }
    let Some(args) = message.argument_list() else {
        return true;
    };
    let Some(tab) = tab_of(browser) else {
        return true;
    };
    let Some(w) = with_shell(|s| s.window_of_tab(tab)) else {
        return true;
    };
    let (session, top_url) = match with_shell(|s| {
        let entry = s.entries.get(&tab)?;
        Some((
            entry.session,
            entry
                .browser
                .as_ref()?
                .main_frame()
                .map(|f| CefString::from(&f.url()).to_string()),
        ))
    }) {
        Some((session, Some(top))) => (session, top),
        _ => return true,
    };
    let frame_url = CefString::from(&frame.url()).to_string();
    let facts = capture::Frame {
        in_tab: true,
        private: session.private_id().is_some(),
        url: &frame_url,
        top_url: &top_url,
    };
    let claimed = CefString::from(&args.string(0)).to_string();
    if name == capture::MSG_BLUR {
        login_field_left(tab);
        let frame_id = CefString::from(&frame.identifier()).to_string();
        let document_left = args.bool(1) != 0;
        let closes = with_shell(|s| match &s.passwords.card {
            Some(Card {
                kind: CardKind::Dropdown(d),
                ..
            }) if d.field.frame == frame_id => {
                let tab_view_focused = s
                    .entries
                    .get(&tab)
                    .and_then(|e| e.view.as_ref())
                    .is_some_and(|v| View::from(v).has_focus() != 0);
                capture::blur_closes_dropdown(document_left, tab_view_focused)
            }
            _ => false,
        });
        if closes {
            close_dropdown();
        }
        return true;
    }
    let origin = match capture::frame_origin(&facts, &claimed) {
        Ok(origin) => origin,
        // Refusals are expected (private tabs, http pages, iframes); nothing is logged
        // about the page.
        Err(_) => return true,
    };
    let store = match with_shell(|s| store_of(s, session)) {
        Ok(store) => store,
        Err(_) => return true,
    };
    if name == capture::MSG_SUBMIT {
        let username = CefString::from(&args.string(1)).to_string();
        let password = Zeroizing::new(CefString::from(&args.string(2)).to_string());
        let action = CefString::from(&args.string(3)).to_string();
        // Refusals (sizes, a navigation in between) are expected and not logged.
        if let Ok(submitted) = capture::submitted(&facts, &claimed, &action, username, password) {
            submitted_login(tab, top_url.clone(), store, session, submitted);
        }
        return true;
    }
    // Focus: nothing is offered for a form that would send a password in plain form.
    let Some(kind) = FieldKind::from_code(args.int(1)) else {
        return true;
    };
    login_field_focused(tab, kind != FieldKind::Username);
    if capture::secure_action(&CefString::from(&args.string(7)).to_string()).is_err() {
        return true;
    }
    let rect = [
        args.double(2),
        args.double(3),
        args.double(4),
        args.double(5),
    ];
    let ratio = args.double(6);
    let placed = with_shell(|s| {
        let scale = s
            .win(w)
            .window
            .as_ref()
            .and_then(|w| w.display())
            .map_or(1.0, |d| f64::from(d.device_scale_factor()));
        let (x, y, width, height) = capture::field_area(rect, ratio, scale)?;
        let view = s.entries.get(&tab)?.view.as_ref()?;
        let page = area_in_window(s, w, &View::from(view));
        Some(surface::Area {
            x: page.x + x,
            y: page.y + y,
            width,
            height,
        })
    });
    let Some(area) = placed else {
        return true;
    };
    let field = Field {
        tab,
        browser: browser.identifier(),
        frame: CefString::from(&frame.identifier()).to_string(),
        origin,
        kind,
        area,
        store,
    };
    with_shell(|s| s.passwords.field = Some(field.clone()));
    lookup_field(w, field);
    true
}

/// Asks for the user names of a focused field's origin, or offers to unlock.
pub(super) fn lookup_field(w: WindowId, field: Field) {
    let Some(store) = field.store else {
        // No Passwords keyring yet: only a new-password field gets the generator.
        if field.kind == FieldKind::NewPassword {
            open_dropdown(w, field, vec![Row::Generate]);
        }
        return;
    };
    let unlocked = with_shell(|s| is_unlocked(s, store.keyring));
    let exists = with_shell(|s| view_of(s, store.keyring).is_some());
    let hints = with_shell(|s| {
        s.passwords.passwords == Some(store.keyring)
            && view_of(s, store.keyring).is_some_and(|k| k.hints)
    });
    if !unlocked && hints && field.kind != FieldKind::NewPassword {
        // The hints' thread answers in tens of milliseconds (once per site and
        // session); the dropdown opens with its rows then, so they do not move.
        let op = next_op(After::Hints(field.clone()));
        if let Err(e) = keys::lookup_hints(op, store.keyring, store.scope, &field.origin) {
            eprintln!("warning: {e}");
            with_shell(|s| s.passwords.afters.remove(&op));
            show_hint_rows(w, field, Vec::new());
        }
        return;
    }
    if unlocked {
        used();
        let op = next_op(After::Dropdown);
        submit(Job::Logins {
            op,
            store,
            job: LoginJob::Usernames {
                origin: field.origin.clone(),
            },
        });
        return;
    }
    let mut rows = Vec::new();
    if exists {
        rows.push(Row::Unlock);
    }
    if field.kind == FieldKind::NewPassword {
        rows.push(Row::Generate);
    }
    if !rows.is_empty() {
        open_dropdown(w, field, rows);
    }
}

/// The user-name hints for `field` arrived: the dropdown shows them above its unlock
/// row, if the field still has the focus and its keyring is still locked.
pub(super) fn show_hint_rows(w: WindowId, field: Field, hints: Vec<(LoginId, String)>) {
    let current = with_shell(|s| {
        s.passwords.field.as_ref().is_some_and(|f| {
            f.frame == field.frame && f.origin == field.origin && f.tab == field.tab
        })
    });
    let Some(store) = field.store else { return };
    if !current {
        return;
    }
    if with_shell(|s| is_unlocked(s, store.keyring)) {
        lookup_field(w, field);
        return;
    }
    let mut rows: Vec<Row> = hints
        .into_iter()
        .map(|(id, label)| Row::Hint { id, label })
        .collect();
    rows.push(Row::Unlock);
    open_dropdown(w, field, rows);
}

pub(super) fn show_dropdown_rows(w: WindowId, logins: Vec<(LoginId, String)>) {
    let Some(field) = with_shell(|s| s.passwords.field.clone()) else {
        return;
    };
    let mut rows: Vec<Row> = if field.kind == FieldKind::NewPassword {
        Vec::new()
    } else {
        logins
            .into_iter()
            .map(|(id, username)| Row::Login { id, username })
            .collect()
    };
    if field.kind == FieldKind::NewPassword {
        rows.push(Row::Generate);
    }
    if rows.is_empty() {
        close_dropdown();
        return;
    }
    open_dropdown(w, field, rows);
}

fn open_dropdown(w: WindowId, field: Field, rows: Vec<Row>) {
    // Never over another card, menu or the address bar's suggestions.
    let busy = with_shell(|s| {
        s.win(w).menu.as_ref().is_some_and(|m| m.open)
            || s.win(w).card.as_ref().is_some_and(|c| c.open)
            || s.win(w).surface_use.as_ref().is_some_and(|u| u.dropdown)
            || matches!(
                &s.passwords.card,
                Some(Card {
                    kind: CardKind::Vault(_) | CardKind::Save | CardKind::Saved(..),
                    ..
                })
            )
    });
    if busy {
        return;
    }
    let existing = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            window,
            kind: CardKind::Dropdown(d),
            ..
        }) => Some((*token, d.epoch, *window)),
        _ => None,
    });
    // A dropdown open in another window closes there; this window gets one of its own.
    let existing = match existing {
        Some((token, _, window)) if window != w => {
            close_card(token);
            None
        }
        other => other.map(|(token, epoch, _)| (token, epoch)),
    };
    let anchor = CardAnchor::Field(field.area);
    #[cfg(target_os = "linux")]
    let readers = super::super::page_scripts::plugins_at(field.tab, &field.origin.to_string());
    #[cfg(not(target_os = "linux"))]
    let readers: Vec<String> = Vec::new();
    let shown = |token: u32, epoch: u32| {
        CardKind::Dropdown(Dropdown {
            field: field.clone(),
            rows: Vec::new(),
            // Already on screen: it arms from now, where it is.
            shown: Some(Instant::now()),
            highlight: None,
            epoch: epoch.wrapping_add(1),
            armed_at: with_shell(|s| placed_at(s, w, token)),
            readers: readers.clone(),
            confirm: None,
        })
    };
    let token = match existing {
        Some((token, _)) => token,
        None => new_card_token(),
    };
    let mut kind = match existing {
        Some((token, epoch)) => shown(token, epoch),
        // Arms from `surface_shown`.
        None => CardKind::Dropdown(Dropdown {
            field: field.clone(),
            rows: Vec::new(),
            shown: None,
            highlight: None,
            epoch: 1,
            armed_at: None,
            readers: readers.clone(),
            confirm: None,
        }),
    };
    if let CardKind::Dropdown(d) = &mut kind {
        d.rows = rows;
    }
    with_shell(|s| {
        s.passwords.card = Some(Card {
            token,
            window: w,
            open: true,
            kind,
            anchor,
        })
    });
    if existing.is_none() && !begin_card_surface(w, token, true) {
        with_shell(|s| s.passwords.card = None);
        return;
    }
    send_card();
}

/// Closes the dropdown.
pub(super) fn close_dropdown() {
    let token = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            kind: CardKind::Dropdown(_),
            ..
        }) => Some(*token),
        _ => None,
    });
    if let Some(token) = token {
        close_card(token);
    }
}

/// The dropdown's keys, from the tab's key events (which a page cannot synthesize):
/// Down and Up move the highlight, Enter fills the highlighted row, Escape closes.
/// Returns whether the key was used.
pub(in crate::shell) fn dropdown_key(w: WindowId, key: &str) -> bool {
    let state = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            kind: CardKind::Dropdown(d),
            open: true,
            ..
        }) => Some((*token, d.rows.len(), d.highlight)),
        _ => None,
    });
    let Some((token, rows, highlight)) = state else {
        return false;
    };
    let set = |h: Option<usize>| {
        with_shell(|s| {
            if let Some(Card {
                kind: CardKind::Dropdown(d),
                ..
            }) = &mut s.passwords.card
            {
                d.highlight = h;
            }
        });
        send_card();
    };
    match key {
        "Down" => {
            set(Some(highlight.map_or(0, |h| (h + 1) % rows)));
            true
        }
        "Up" => {
            set(Some(highlight.map_or(rows - 1, |h| (h + rows - 1) % rows)));
            true
        }
        "Enter" => match highlight {
            Some(row) => {
                if let Err(e) = choose_row(w, token, row) {
                    eprintln!("warning: {e}");
                }
                true
            }
            None => false,
        },
        "Escape" => {
            close_card(token);
            true
        }
        _ => false,
    }
}

pub(super) fn choose_row(w: WindowId, token: u32, row: usize) -> Result<(), String> {
    let chosen = with_shell(|s| {
        let card = s
            .passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        let CardKind::Dropdown(d) = &card.kind else {
            return None;
        };
        let armed = d
            .shown
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(ARMING_MS));
        let index = row;
        let row = d.rows.get(row)?;
        // A login filled where a plugin's scripts run can be read by them: the first
        // choice asks, the same row chosen again fills.
        let fills = matches!(row, Row::Login { .. } | Row::Hint { .. });
        let ask = fills && !d.readers.is_empty() && d.confirm != Some(index);
        Some((
            ask.then_some(index),
            armed,
            d.field.clone(),
            match row {
                Row::Login { id, .. } => Some(*id),
                _ => None,
            },
            match row {
                Row::Unlock => Some(Then::Field),
                Row::Hint { id, .. } => Some(Then::FillLogin(*id)),
                _ => None,
            },
        ))
    });
    let (ask, armed, field, login, unlock) = chosen.ok_or("that row is not in the dropdown")?;
    if !armed {
        return Err("the dropdown was chosen too soon after it appeared".into());
    }
    if let Some(index) = ask {
        // Shown anew, so the second choice is armed only after the warning was on screen.
        with_shell(|s| {
            if let Some(Card {
                kind: CardKind::Dropdown(d),
                ..
            }) = &mut s.passwords.card
            {
                d.confirm = Some(index);
                d.highlight = Some(index);
                d.shown = Some(Instant::now());
                d.epoch = d.epoch.wrapping_add(1);
            }
        });
        send_card();
        return Ok(());
    }
    if let Some(then) = unlock {
        // The dropdown closes and the unlock card asks in the sidebar; once unlocked, the
        // dropdown opens again on the field with the user names (`finish_vault_card`).
        close_card(token);
        let keyring = field.store.map(|s| s.keyring);
        let opened = keyring
            .ok_or_else(|| "there are no saved passwords yet".to_string())
            .and_then(|keyring| open_vault(w, Goal::Unlock { keyring, then }));
        if let Err(e) = opened {
            return Err(dropdown_failed(format!(
                "cannot ask to unlock saved passwords: {e}"
            )));
        }
        return Ok(());
    }
    close_card(token);
    // A press on the dropdown took the system's focus from the page (see
    // `capture::blur_closes_dropdown`); the page's field gets it back, so that typing
    // goes on there.
    focus_page(w, &field);
    match login {
        Some(id) => {
            used();
            let now = unix_now();
            let store = field
                .store
                .ok_or("there are no saved passwords yet")
                .map_err(dropdown_failed)?;
            let op = next_op(After::Fill(field.clone()));
            submit(Job::Logins {
                op,
                store,
                job: LoginJob::Password {
                    id,
                    filled: Some(now),
                    origin: Some(field.origin.clone()),
                },
            });
        }
        None => {
            let password = generate::password(&mut vault::OsRandom)
                .map_err(|e| dropdown_failed(format!("cannot make a password: {e}")))?;
            fill(&field, "", &Secret(password), true);
        }
    }
    Ok(())
}

/// A row was chosen and the dropdown is gone, but what it was chosen for cannot happen:
/// the window says why, since the dropdown no longer can. Returns `reason` for the log.
pub(super) fn dropdown_failed(reason: impl Into<String>) -> String {
    let reason = reason.into();
    with_shell(|s| {
        s.notices
            .push(Level::Error, Topic::Passwords, capitalized(&reason))
    });
    push_state();
    reason
}

/// Gives the keyboard focus back to the page of `field`, if its tab still shows it.
///
/// After a real press on the dropdown the surface's page has the system's focus while
/// the window's own focus is still on the tab's view, so asking for the tab's view (or
/// `BrowserHost::set_focus`, which does the same) changes nothing, and the surface
/// cannot take the window's focus while it is out of the focus order. The window's focus
/// therefore goes to the UI page's view first and then back to the tab's view, which
/// hands the system's focus to the page. The page's field gets it back without opening
/// the dropdown again (the login script treats it as the focus returning).
pub(super) fn focus_page(w: WindowId, field: &Field) {
    let views = with_shell(|s| {
        let entry = s.entries.get(&field.tab)?;
        entry
            .browser
            .as_ref()
            .filter(|b| b.identifier() == field.browser)?;
        Some((
            View::from(entry.view.as_ref()?),
            View::from(s.win(w).ui_view.as_ref()?),
        ))
    });
    let Some((tab, ui)) = views else { return };
    if tab.has_focus() == 0 {
        // Another view of the window took the focus meanwhile; it keeps it.
        return;
    }
    ui.request_focus();
    tab.request_focus();
}

/// Sends a login to the frame of `field`, if the tab still shows that frame on the same
/// origin, at its top level too.
pub(super) fn fill(field: &Field, username: &str, password: &Secret, password_only: bool) {
    let browser = with_shell(|s| {
        s.entries
            .get(&field.tab)
            .and_then(|e| e.browser.clone())
            .filter(|b| b.identifier() == field.browser)
    });
    let Some(browser) = browser else { return };
    let Some(frame) = browser.frame_by_identifier(Some(&CefString::from(field.frame.as_str())))
    else {
        return;
    };
    let top = browser
        .main_frame()
        .map(|f| CefString::from(&f.url()).to_string());
    let here = Origin::from_url(&CefString::from(&frame.url()).to_string()).ok();
    let top = top.and_then(|t| Origin::from_url(&t).ok());
    if here.as_ref() != Some(&field.origin) || top.as_ref() != Some(&field.origin) {
        return;
    }
    let Some(mut message) = process_message_create(Some(&CefString::from(capture::MSG_FILL)))
    else {
        return;
    };
    if let Some(args) = message.argument_list() {
        args.set_string(0, Some(&CefString::from(field.origin.to_string().as_str())));
        args.set_string(1, Some(&CefString::from(username)));
        args.set_string(2, Some(&CefString::from(password.as_str())));
        args.set_bool(3, i32::from(password_only));
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
}
