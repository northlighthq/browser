//! Password cards: the vault card, the save card, the login dropdown and the
//! confirmation of a save, one at a time, and the card actions the UI page sends. A card
//! that hangs from nothing is a sheet in the sidebar, like the other questions, so that
//! nothing floats over the page (`free_anchor`); the dropdown, and cards opened from the
//! settings (which cover the sidebar), are on the surface, placed by the size the UI
//! page measured.
//!
//! A card that leads to another (the save card asking to protect the passwords first,
//! the dropdown's unlock row, the unlock card turning back into the dropdown) changes in
//! place: it keeps its token and its place, and the UI page animates it from one to the
//! other instead of closing one card and opening another.

use super::*;

/// The card or dropdown on the surface. Sent when it opens and whenever it changes;
/// the UI page drops it when the card closes. A recovery code is in it only while it is
/// shown once.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "card", rename_all = "snake_case")]
enum UiCard<'a> {
    Vault {
        title: String,
        /// Under the title; empty: nothing.
        subject: String,
        /// It creates a keyring (its password is new, typed twice).
        creating: bool,
        methods: &'a [Method],
        method: Option<Method>,
        step: UiStep<'a>,
        error: Option<&'a str>,
        /// How long the next attempt must wait, in ms, when this was sent.
        #[cfg_attr(test, ts(type = "number | null"))]
        wait_ms: Option<u64>,
        no_pin: bool,
    },
    Save {
        site: &'a str,
        username: &'a str,
        update: bool,
        /// The saved passwords are locked and the login is saved without unlocking
        /// them: it can be filled only after the next unlock.
        locked: bool,
    },
    Dropdown {
        site: &'a str,
        rows: Vec<UiRow<'a>>,
        highlight: Option<usize>,
        /// The field's place in the window (DIP), for the opening animation.
        field: (i32, i32, i32, i32),
        /// Changes whenever the rows are shown anew; they take a click only
        /// `arming_ms` after that.
        epoch: u32,
        #[cfg_attr(test, ts(type = "number"))]
        arming_ms: u64,
    },
    /// A save the user asked for: under way, done, or failed (with why).
    Saved {
        site: &'a str,
        state: UiSaved,
        error: Option<&'a str>,
    },
}

#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum UiSaved {
    Saving,
    Saved,
    /// Sealed while locked; added at the next unlock.
    Queued,
    Failed,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPasswordCard<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"password_card\""))]
    kind: &'static str,
    token: u32,
    /// `None`: the card closed.
    body: Option<UiCard<'a>>,
    /// Drawn in a sheet in the sidebar, not on the surface (`CardAnchor::Sheet`).
    sheet: bool,
}

/// Where a card hangs from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CardAnchor {
    /// Nothing: at the top of the page area, centred.
    None,
    /// A page's login field (window DIP): below it (or above), lined up with its left edge.
    Field(surface::Area),
    /// The address field or a row of the settings (window DIP): below it (or above), lined
    /// up with its edge on its side of the window.
    Row(surface::Area),
    /// Not on the surface: a sheet in the sidebar, so that nothing floats over the page.
    /// Vault and save cards that hang from nothing are drawn there (`free_anchor`).
    Sheet,
}

/// Where a card that hangs from nothing goes: a sheet in the sidebar, unless the
/// settings, which cover the sidebar, are open (the card then goes on the surface).
pub(super) fn free_anchor() -> CardAnchor {
    if with_shell(|s| s.settings_open) {
        CardAnchor::None
    } else {
        CardAnchor::Sheet
    }
}

/// Puts the new card `token` on screen: a sheet takes the keyboard in the sidebar, a
/// card on the surface begins its use there. Returns false when the surface is not
/// available.
pub(super) fn begin_card(token: u32, anchor: CardAnchor) -> bool {
    if anchor == CardAnchor::Sheet {
        focus_ui_view();
        true
    } else {
        begin_card_surface(token, false)
    }
}

/// Gives the keyboard to the UI page, where a sheet waits for it.
fn focus_ui_view() {
    if let Some(view) = with_shell(|s| s.ui_view.clone()) {
        View::from(&view).request_focus();
    }
}

/// Whether the open card `token` is drawn in a sheet in the sidebar.
pub(super) fn in_sheet(token: u32) -> bool {
    with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .is_some_and(|c| c.token == token && c.anchor == CardAnchor::Sheet)
    })
}

/// A save the user asked for, shown in its card until it is confirmed.
pub(super) enum Saved {
    Saving,
    Done,
    /// Sealed while locked, until the next unlock.
    Queued,
    Failed(String),
}

/// How long the confirmation of a save stays on screen, in ms.
const SAVED_MS: i64 = 1_600;
/// How long the confirmation of a save while locked stays, in ms: it says more.
const QUEUED_MS: i64 = 3_200;

/// The open card a card action applies to, with what decides which actions a vault
/// card takes.
#[derive(Clone, Copy)]
enum Acting {
    /// The vault card at its step, with the key operation it waits for, if any, and
    /// whether it creates a keyring.
    Vault(Step, Option<u32>, bool),
    Save,
    Dropdown,
    Saved,
}

pub(in crate::shell) fn card_action(token: u32, action: CardAction) -> Result<(), String> {
    let acting = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)
            .map(|c| match &c.kind {
                CardKind::Vault(v) => {
                    Acting::Vault(v.step, v.op, matches!(v.goal, Goal::Create { .. }))
                }
                CardKind::Save => Acting::Save,
                CardKind::Dropdown(_) => Acting::Dropdown,
                CardKind::Saved(..) => Acting::Saved,
            })
    })
    .ok_or("that card is no longer open")?;
    match (acting, action) {
        (
            Acting::Vault(Step::Choose | Step::Secret { new: false, .. }, None, creating),
            CardAction::Method { method },
        ) => {
            let allowed = with_shell(|s| match &s.passwords.card {
                Some(Card {
                    kind: CardKind::Vault(v),
                    ..
                }) => v.methods.contains(&method),
                _ => false,
            });
            if !allowed {
                return Err("that unlock method is not offered here".into());
            }
            match method {
                Method::Password | Method::RecoveryCode => update_card_token(token, |v| {
                    v.method = Some(method);
                    v.step = Step::Secret {
                        method,
                        new: creating,
                    };
                    v.error = None;
                    v.wait_until = None;
                }),
                Method::Tpm => check_tpm_access(token),
                Method::SecurityKey => start_vault_op(token, Some(method), None),
            }
            Ok(())
        }
        (Acting::Vault(Step::Secret { method, .. }, None, _), CardAction::Secret { text }) => {
            start_vault_op(token, Some(method), Some(text.into_secret()));
            Ok(())
        }
        (Acting::Vault(Step::Pin(_), Some(op), _), CardAction::Secret { text }) => {
            update_card(op, |v| {
                v.step = Step::Working;
                v.error = None;
            });
            keys::answer(op, Some(text.into_secret()));
            Ok(())
        }
        (Acting::Vault(Step::Code, _, _), CardAction::Continue) => {
            finish_vault_card();
            Ok(())
        }
        (Acting::Vault(Step::Code, _, _), CardAction::CopyCode) => {
            let code = with_shell(|s| match &s.passwords.card {
                Some(Card {
                    kind: CardKind::Vault(v),
                    ..
                }) => v
                    .code
                    .as_ref()
                    .map(|c| Zeroizing::new(c.as_str().to_string())),
                _ => None,
            })
            .ok_or("this card shows no recovery code")?;
            copy_recovery_code(&code);
            Ok(())
        }
        // A new keyring's password step offers the other ways to unlock.
        (Acting::Vault(Step::Secret { new: true, .. }, None, true), CardAction::Back) => {
            update_card_token(token, |v| {
                v.step = Step::Choose;
                v.method = None;
                v.error = None;
            });
            Ok(())
        }
        (Acting::Vault(Step::Failed | Step::Access, None, _), CardAction::Back) => {
            let granting = with_shell(|s| match &s.passwords.card {
                Some(Card {
                    kind: CardKind::Vault(v),
                    ..
                }) => v
                    .access
                    .as_ref()
                    .is_some_and(|a| matches!(a.phase, AccessPhase::Granting(_))),
                _ => false,
            });
            if granting {
                return Err("the system is still asking for the password".into());
            }
            update_card_token(token, |v| {
                v.step = Step::Choose;
                v.error = None;
                v.access = None;
            });
            Ok(())
        }
        (Acting::Vault(Step::Access, None, _), CardAction::GrantAccess) => {
            grant_tpm_access(token, false)
        }
        (Acting::Vault(Step::Access, None, _), CardAction::OpenTerminal) => {
            grant_tpm_access(token, true)
        }
        (Acting::Vault(Step::Access, None, _), CardAction::OtherWay) => skip_tpm_way(token),
        (Acting::Vault(Step::Access, None, _), CardAction::CopyCommand) => {
            let command = with_shell(|s| match &s.passwords.card {
                Some(Card {
                    kind: CardKind::Vault(v),
                    ..
                }) => match v.access.as_ref().map(|a| &a.report) {
                    Some(AccessReport::NotMember { command, .. }) => Some(command.clone()),
                    _ => None,
                },
                _ => None,
            })
            .ok_or("this card shows no command")?;
            // It replaces a copied secret on the clipboard, which then needs no clearing.
            with_shell(|s| s.passwords.clipboard = None);
            copy_text(&command);
            Ok(())
        }
        (Acting::Vault(_, op, _), CardAction::Cancel) => {
            if let Some(op) = op {
                keys::cancel(op);
            }
            close_card(token);
            Ok(())
        }
        (Acting::Save, CardAction::Save { username }) => {
            if let Some(username) = username {
                set_offer_username(username)?;
            }
            save_offer(token);
            Ok(())
        }
        (Acting::Save, CardAction::Never) => {
            never_offer(token);
            Ok(())
        }
        (Acting::Save, CardAction::NotNow | CardAction::Cancel) => {
            close_card(token);
            with_shell(|s| s.passwords.offer = None);
            Ok(())
        }
        (Acting::Saved, CardAction::Cancel) => {
            close_card(token);
            Ok(())
        }
        (Acting::Dropdown, CardAction::Fill { row }) => choose_row(token, row as usize),
        (Acting::Dropdown, CardAction::Cancel) => {
            close_card(token);
            Ok(())
        }
        _ => Err("that does not apply to this card now".into()),
    }
}

pub(super) fn begin_card_surface(token: u32, dropdown: bool) -> bool {
    let window = with_shell(|s| window_size(s));
    let Some(window) = window else { return false };
    let reach = surface::Area {
        x: 0,
        y: 0,
        width: window.0,
        height: window.1,
    };
    // A dropdown leaves the keyboard focus in the page's field.
    begin_surface(token, false, dropdown, reach)
}

/// The surface's use `token` went on the window, or was placed again there: a dropdown
/// arms from now on when it is new there or its rows moved (a page cannot move them
/// under a click aimed elsewhere). A dropdown that only changed its size below its top
/// edge stays armed; the UI page is told when its rows arm again.
pub(in crate::shell) fn surface_shown(s: &mut Shell, token: u32) {
    let at = placed_at(s, token);
    if let Some(Card {
        kind: CardKind::Dropdown(d),
        ..
    }) = s.passwords.card.as_mut().filter(|c| c.token == token)
        && (d.armed_at.is_none() || d.armed_at != at)
    {
        let moved = d.armed_at.is_some();
        d.shown = Some(Instant::now());
        d.armed_at = at;
        if moved {
            d.epoch = d.epoch.wrapping_add(1);
            schedule(SendCardTask::new(), 0);
        }
    }
}

/// Where card `token` is on the window (DIP), once the surface is placed for it.
pub(super) fn placed_at(s: &Shell, token: u32) -> Option<(i32, i32)> {
    let usage = s.surface_use.as_ref().filter(|u| u.token == token)?;
    let cover = usage.cover?;
    let panel = usage.panels.first()?;
    Some((cover.x + panel.x, cover.y + panel.y))
}

wrap_task! {
    struct SendCardTask {}

    impl Task {
        fn execute(&self) {
            send_card();
        }
    }
}

/// Whether the surface's use `token` is a password card that is open.
pub(in crate::shell) fn owns_surface(s: &Shell, token: u32) -> bool {
    s.passwords
        .card
        .as_ref()
        .is_some_and(|c| c.token == token && c.open)
}

/// A new token for a card of its own on the surface.
pub(super) fn new_card_token() -> u32 {
    with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    })
}

pub(super) fn send_card() {
    let message = with_shell(|s| {
        let card = s.passwords.card.as_ref().filter(|c| c.open)?;
        let body = match &card.kind {
            CardKind::Vault(v) => {
                let (title, subject) = vault_words(
                    &v.goal,
                    v.passwords,
                    v.site.as_deref(),
                    v.step,
                    &v.keyring_name,
                );
                UiCard::Vault {
                    title,
                    subject,
                    creating: matches!(v.goal, Goal::Create { .. }),
                    methods: &v.methods,
                    method: v.method,
                    step: match v.step {
                        Step::Choose => UiStep::Choose,
                        Step::Secret { method, new } => UiStep::Secret { method, new },
                        Step::Pin(request) => UiStep::Pin {
                            kind: match request.kind {
                                PinKind::SecurityKey => UiPinKind::SecurityKey,
                                PinKind::Tpm => UiPinKind::Tpm,
                                PinKind::NewTpm => UiPinKind::NewTpm,
                            },
                            retries_left: request.retries_left,
                            retry: request.retry,
                        },
                        Step::Touch => UiStep::Touch,
                        Step::Connect => UiStep::Connect,
                        Step::Working => UiStep::Working,
                        Step::Code => UiStep::Code {
                            code: v.code.as_ref().map_or("", |c| c.as_str()),
                        },
                        Step::Failed => UiStep::Failed,
                        Step::Access => access_step(v.access.as_ref()),
                    },
                    error: v.error.as_deref(),
                    wait_ms: v
                        .wait_until
                        .map(|t| t.saturating_duration_since(Instant::now()))
                        .filter(|d| !d.is_zero())
                        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
                    no_pin: v.no_pin,
                }
            }
            CardKind::Save => {
                let offer = s.passwords.offer.as_ref()?;
                let locked = offer.store.is_some_and(|st| {
                    !is_unlocked(s, st.keyring) && saves_while_locked(s, st.keyring)
                });
                UiCard::Save {
                    site: offer.origin.host(),
                    username: &offer.username,
                    update: offer.update,
                    locked,
                }
            }
            CardKind::Saved(site, saved) => UiCard::Saved {
                site,
                state: match saved {
                    Saved::Saving => UiSaved::Saving,
                    Saved::Done => UiSaved::Saved,
                    Saved::Queued => UiSaved::Queued,
                    Saved::Failed(_) => UiSaved::Failed,
                },
                error: match saved {
                    Saved::Failed(e) => Some(e),
                    _ => None,
                },
            },
            CardKind::Dropdown(d) => UiCard::Dropdown {
                site: d.field.origin.host(),
                rows: d
                    .rows
                    .iter()
                    .map(|r| match r {
                        Row::Login { username, .. } => UiRow {
                            kind: UiRowKind::Login,
                            label: if username.is_empty() {
                                "(no user name)"
                            } else {
                                username
                            },
                        },
                        Row::Hint { label, .. } => UiRow {
                            kind: UiRowKind::Hint,
                            label,
                        },
                        Row::Unlock => UiRow {
                            kind: UiRowKind::Unlock,
                            label: "Unlock saved passwords",
                        },
                        Row::Generate => UiRow {
                            kind: UiRowKind::Generate,
                            label: "Use a strong password",
                        },
                    })
                    .collect(),
                highlight: d.highlight,
                field: (
                    d.field.area.x,
                    d.field.area.y,
                    d.field.area.width,
                    d.field.area.height,
                ),
                epoch: d.epoch,
                arming_ms: ARMING_MS,
            },
        };
        Some(serde_json::to_string(&UiPasswordCard {
            kind: "password_card",
            token: card.token,
            body: Some(body),
            sheet: card.anchor == CardAnchor::Sheet,
        }))
    });
    match message {
        Some(Ok(json)) => match with_shell(|s| s.subscriber.clone()) {
            Some(subscriber) => send(&subscriber, &json),
            None => eprintln!("error: the UI page is not listening"),
        },
        Some(Err(e)) => eprintln!("error: cannot serialize a password card: {e}"),
        None => {}
    }
}

/// Places card `token` from the size the UI page measured, hanging from its anchor (see
/// [`CardAnchor`]); a save card hangs from the address field, which the UI page reports in
/// its document (or the top bar's) as `field`. A card without an anchor goes at the top
/// of the page area, centred.
pub(in crate::shell) fn layout_card(
    token: u32,
    (width, height): (i32, i32),
    field: Option<(i32, i32, i32, i32)>,
    top_bar: bool,
) -> Result<(), String> {
    const MAX: i32 = 100_000;
    if !(1..MAX).contains(&width) || !(1..MAX).contains(&height) {
        return Err("card size out of range".to_string());
    }
    let field = field.map(ui_area).transpose()?;
    let placed = with_shell(|s| {
        let window = window_size(s)?;
        let in_window = field.and_then(|f| {
            let view = if top_bar {
                View::from(s.top_bar.as_ref()?)
            } else {
                View::from(s.ui_view.as_ref()?)
            };
            let origin = area_in_window(s, &view);
            Some(surface::Area {
                x: origin.x + f.x,
                y: origin.y + f.y,
                ..f
            })
        });
        let pages = s
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.view.as_ref().map(|v| area_in_window(s, &View::from(v))))
            .filter(|a| a.width > 0 && a.height > 0 && !s.settings_open)
            .unwrap_or(surface::Area {
                x: 0,
                y: 0,
                width: window.0,
                height: window.1,
            });
        let card = s
            .passwords
            .card
            .as_mut()
            .filter(|c| c.token == token && c.open)?;
        // The address field anchors a save card; the cards it turns into keep it.
        if card.anchor == CardAnchor::None
            && matches!(card.kind, CardKind::Save)
            && let Some(f) = in_window
        {
            card.anchor = CardAnchor::Row(f);
        }
        let placed = match card.anchor {
            CardAnchor::Field(f) => {
                surface::place_from(f, (width, height), window, surface::FIELD_GAP, false)
            }
            CardAnchor::Row(r) => {
                let end = r.x + r.width / 2 > window.0 / 2;
                surface::place_from(r, (width, height), window, surface::CARD_GAP, end)
            }
            // Drawn in the sidebar; the UI page never asks to place it.
            CardAnchor::Sheet => return None,
            CardAnchor::None => surface::Placed {
                area: surface::Area {
                    x: (pages.x + (pages.width - width) / 2).max(surface::EDGE),
                    y: pages.y + 16,
                    width,
                    height,
                },
                from_right: false,
                from_bottom: false,
            },
        };
        Some((placed, window))
    });
    let Some((placed, window)) = placed else {
        return Err(format!("password card {token} is not open"));
    };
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
    place_surface(token, cover, vec![panel]);
    Ok(())
}

/// Turns the open card `token` into `kind` in place, keeping its place on the surface.
/// With `keyboard` the card takes the keyboard (a card with fields or buttons); without,
/// the keyboard goes back to the page (a dropdown, a confirmation). Returns false when
/// card `token` is not open any more.
pub(super) fn turn_card(token: u32, kind: CardKind, keyboard: bool) -> bool {
    let turned = with_shell(|s| {
        let card = s
            .passwords
            .card
            .as_mut()
            .filter(|c| c.token == token && c.open)?;
        card.kind = kind;
        Some(())
    });
    if turned.is_none() {
        return false;
    }
    if in_sheet(token) {
        // The sheet keeps the keyboard for its fields and buttons; a confirmation gives
        // it back to the page.
        if keyboard {
            focus_ui_view();
        } else {
            focus_active_tab();
        }
    } else {
        set_surface_keeps_focus(token, !keyboard);
    }
    send_card();
    true
}

/// Closes card `token` with its closing animation.
pub(super) fn close_card(token: u32) {
    let closed = with_shell(|s| {
        let card = s.passwords.card.as_ref().filter(|c| c.token == token)?;
        // A grant still waiting for the system's dialog stops with its card.
        if let CardKind::Vault(VaultCard {
            access: Some(access),
            ..
        }) = &card.kind
        {
            access.cancel.store(true, Ordering::SeqCst);
        }
        let sheet = card.anchor == CardAnchor::Sheet;
        s.passwords.card = None;
        Some(sheet)
    });
    match closed {
        Some(true) => close_sheet_card(token),
        Some(false) => close_surface_card(token),
        None => {}
    }
}

pub(super) fn close_surface_card(token: u32) {
    surface_closing(token);
    send_closed(token);
    schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
}

/// Closes card `token` in its sheet: the keyboard goes back to the page, as from a card
/// on the surface, if the sheet still had it.
pub(super) fn close_sheet_card(token: u32) {
    send_closed(token);
    let ui_focused = with_shell(|s| {
        !s.settings_open
            && s.ui_view
                .as_ref()
                .is_some_and(|v| View::from(v).has_focus() != 0)
    });
    if ui_focused {
        focus_active_tab();
    }
}

/// Tells the UI page that card `token` closed.
fn send_closed(token: u32) {
    let json = serde_json::to_string(&UiPasswordCard {
        kind: "password_card",
        token,
        body: None,
        sheet: false,
    });
    if let (Ok(json), Some(subscriber)) = (json, with_shell(|s| s.subscriber.clone())) {
        send(&subscriber, &json);
    }
}

/// Closes whatever password card is open, without asking: something else takes the
/// surface.
pub(super) fn close_card_now() {
    let token = with_shell(|s| s.passwords.card.as_ref().map(|c| c.token));
    if let Some(token) = token {
        let op = with_shell(|s| match &s.passwords.card {
            Some(Card {
                kind: CardKind::Vault(v),
                ..
            }) => v.op,
            _ => None,
        });
        if let Some(op) = op {
            keys::cancel(op);
        }
        close_card(token);
    }
}

/// Card `token` shows the save the user asked for: under way, then done (and it closes
/// after a moment) or failed (and it says why until it is closed).
pub(super) fn show_saved(token: u32, saved: Saved) {
    let site = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token: t,
            kind: CardKind::Saved(site, _),
            ..
        }) if *t == token => Some(site.clone()),
        _ => None,
    });
    let done = match saved {
        Saved::Done => Some(SAVED_MS),
        Saved::Queued => Some(QUEUED_MS),
        _ => None,
    };
    let failed = matches!(saved, Saved::Failed(_));
    let Some(site) = site else {
        // The card was closed meanwhile: a failure is still said, in the window.
        if let Saved::Failed(e) = saved {
            with_shell(|s| s.notice = Some(e));
            push_state();
        }
        return;
    };
    // A failure has a button to close it; a confirmation leaves the keyboard alone.
    turn_card(token, CardKind::Saved(site, saved), failed);
    if let Some(ms) = done {
        schedule(SavedCloseTask::new(token), ms);
    }
}

wrap_task! {
    struct SavedCloseTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let shown = with_shell(|s| {
                matches!(&s.passwords.card, Some(Card { token, kind: CardKind::Saved(_, Saved::Done | Saved::Queued), .. }) if *token == self.token)
            });
            if shown {
                close_card(self.token);
            }
        }
    }
}

/// Delay before an open vault or save card takes new snapshots of what it covers, after
/// that changed, in ms.
const CARD_REFRESH_MS: i64 = 400;

/// What the cards cover changed (another tab, a navigation, a scroll, a new layout):
/// the dropdown closes; a vault or save card stays and takes new snapshots.
pub(in crate::shell) fn page_changed() {
    close_dropdown();
    refresh_card();
}

/// The open card takes new snapshots of what it covers after a moment: what is under it
/// changed (the settings it was opened from show a new state).
pub(super) fn refresh_card() {
    let token = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.open)
            .map(|c| c.token)
    });
    if let Some(token) = token {
        schedule(RefreshCardTask::new(token), CARD_REFRESH_MS);
    }
}

wrap_task! {
    struct RefreshCardTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let current = with_shell(|s| {
                let usage = s.surface_use.as_ref().filter(|u| u.token == self.token)?;
                Some((usage.cover?, usage.panels.clone()))
            });
            // The same use: it keeps its way with the keyboard.
            if let Some((cover, panels)) = current
                && begin_card_surface(self.token, false)
            {
                place_surface(self.token, cover, panels);
            }
        }
    }
}
