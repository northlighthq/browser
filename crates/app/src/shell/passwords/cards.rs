//! Password cards on the surface: the vault card, the save card and the login dropdown,
//! one at a time, placed by the size the UI page measured, and the card actions the UI page
//! sends.

use super::*;

/// The card or dropdown on the surface. Sent when it opens and whenever it changes;
/// the UI page drops it when the card closes. A recovery code is in it only while it is
/// shown once.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "card", rename_all = "snake_case")]
enum UiCard<'a> {
    Vault {
        title: &'a str,
        subject: &'a str,
        methods: &'a [Method],
        method: Option<Method>,
        step: UiStep<'a>,
        error: Option<&'a str>,
        no_pin: bool,
    },
    Save {
        site: &'a str,
        username: &'a str,
        update: bool,
    },
    Dropdown {
        site: &'a str,
        rows: Vec<UiRow<'a>>,
        highlight: Option<usize>,
        /// The field's place in the window (DIP), for the opening animation.
        field: (i32, i32, i32, i32),
    },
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
}

/// The open card a card action applies to, with what decides which actions a vault
/// card takes.
#[derive(Clone, Copy)]
enum Acting {
    /// The vault card at its step, with the key operation it waits for, if any.
    Vault(Step, Option<u32>),
    Save,
    Dropdown,
}

pub(in crate::shell) fn card_action(token: u32, action: CardAction) -> Result<(), String> {
    let acting = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)
            .map(|c| match &c.kind {
                CardKind::Vault(v) => Acting::Vault(v.step, v.op),
                CardKind::Save => Acting::Save,
                CardKind::Dropdown(_) => Acting::Dropdown,
            })
    })
    .ok_or("that card is no longer open")?;
    match (acting, action) {
        (
            Acting::Vault(Step::Choose | Step::Secret { new: false, .. }, None),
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
            let creating = with_shell(|s| {
                matches!(
                    &s.passwords.card,
                    Some(Card {
                        kind: CardKind::Vault(VaultCard {
                            goal: Goal::Create { .. },
                            ..
                        }),
                        ..
                    })
                )
            });
            match method {
                Method::Password | Method::RecoveryCode => update_card_token(token, |v| {
                    v.method = Some(method);
                    v.step = Step::Secret {
                        method,
                        new: creating,
                    };
                    v.error = None;
                }),
                Method::Tpm => check_tpm_access(token),
                Method::SecurityKey => start_vault_op(token, Some(method), None),
            }
            Ok(())
        }
        (Acting::Vault(Step::Secret { method, .. }, None), CardAction::Secret { text }) => {
            start_vault_op(token, Some(method), Some(text.into_secret()));
            Ok(())
        }
        (Acting::Vault(Step::Pin(_), Some(op)), CardAction::Secret { text }) => {
            update_card(op, |v| {
                v.step = Step::Working;
                v.error = None;
            });
            keys::answer(op, Some(text.into_secret()));
            Ok(())
        }
        (Acting::Vault(Step::Code, _), CardAction::Continue) => {
            finish_vault_card();
            Ok(())
        }
        (Acting::Vault(Step::Failed | Step::Access, None), CardAction::Back) => {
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
        (Acting::Vault(Step::Access, None), CardAction::GrantAccess) => {
            grant_tpm_access(token, false)
        }
        (Acting::Vault(Step::Access, None), CardAction::OpenTerminal) => {
            grant_tpm_access(token, true)
        }
        (Acting::Vault(Step::Access, None), CardAction::OtherWay) => skip_tpm_way(token),
        (Acting::Vault(Step::Access, None), CardAction::CopyCommand) => {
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
            copy_text(&command);
            Ok(())
        }
        (Acting::Vault(_, op), CardAction::Cancel) => {
            if let Some(op) = op {
                keys::cancel(op);
            }
            close_card(token);
            Ok(())
        }
        (Acting::Save, CardAction::Save) => {
            close_card(token);
            save_offer();
            Ok(())
        }
        (Acting::Save, CardAction::Never) => {
            close_card(token);
            never_offer();
            Ok(())
        }
        (Acting::Save, CardAction::NotNow | CardAction::Cancel) => {
            close_card(token);
            with_shell(|s| s.passwords.offer = None);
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

/// Shadow margins of password cards: the menus'.
const PASSWORD_SHADOW: surface::Margins = surface::SHADOW;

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

/// The surface's use `token` went on the window: a dropdown arms from now on.
pub(in crate::shell) fn surface_shown(s: &mut Shell, token: u32) {
    if let Some(Card {
        kind: CardKind::Dropdown(d),
        ..
    }) = s.passwords.card.as_mut().filter(|c| c.token == token)
    {
        d.shown = Some(Instant::now());
    }
}

/// Whether the surface's use `token` is a password card that is open.
pub(in crate::shell) fn owns_surface(s: &Shell, token: u32) -> bool {
    s.passwords
        .card
        .as_ref()
        .is_some_and(|c| c.token == token && c.open)
}

pub(super) fn send_card() {
    let message = with_shell(|s| {
        let card = s.passwords.card.as_ref().filter(|c| c.open)?;
        let body = match &card.kind {
            CardKind::Vault(v) => UiCard::Vault {
                title: &v.title,
                subject: &v.subject,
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
                no_pin: v.no_pin,
            },
            CardKind::Save => {
                let offer = s.passwords.offer.as_ref()?;
                UiCard::Save {
                    site: offer.origin.host(),
                    username: &offer.username,
                    update: offer.update,
                }
            }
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
            },
        };
        Some(serde_json::to_string(&UiPasswordCard {
            kind: "password_card",
            token: card.token,
            body: Some(body),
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

/// Places card `token` from the size the UI page measured: a vault or save card at the
/// top of the page area, centred; the dropdown below its field (above it when there is
/// no room below).
pub(in crate::shell) fn layout_card(token: u32, (width, height): (i32, i32)) -> Result<(), String> {
    const MAX: i32 = 100_000;
    if !(1..MAX).contains(&width) || !(1..MAX).contains(&height) {
        return Err("card size out of range".to_string());
    }
    let placed = with_shell(|s| {
        let card = s
            .passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        let window = window_size(s)?;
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
        let area = match &card.kind {
            CardKind::Dropdown(d) => {
                let f = d.field.area;
                let below = f.bottom() + 4;
                let y = if below + height <= window.1 - surface::EDGE {
                    below
                } else {
                    (f.y - 4 - height).max(surface::EDGE)
                };
                let x = f.x.clamp(
                    surface::EDGE,
                    (window.0 - surface::EDGE - width).max(surface::EDGE),
                );
                surface::Area {
                    x,
                    y,
                    width,
                    height,
                }
            }
            _ => surface::Area {
                x: (pages.x + (pages.width - width) / 2).max(surface::EDGE),
                y: pages.y + 16,
                width,
                height,
            },
        };
        Some((area, window))
    });
    let Some((area, window)) = placed else {
        return Err(format!("password card {token} is not open"));
    };
    let cover = surface::cover(&[area], PASSWORD_SHADOW, window).ok_or("the card is empty")?;
    let panel = UiPanel {
        path: Vec::new(),
        x: area.x - cover.x,
        y: area.y - cover.y,
        from_right: false,
        from_bottom: false,
    };
    place_surface(token, cover, vec![panel]);
    Ok(())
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
        s.passwords.card = None;
        Some(())
    });
    if closed.is_some() {
        close_surface_card(token);
    }
}

pub(super) fn close_surface_card(token: u32) {
    surface_closing(token);
    let json = serde_json::to_string(&UiPasswordCard {
        kind: "password_card",
        token,
        body: None,
    });
    if let (Ok(json), Some(subscriber)) = (json, with_shell(|s| s.subscriber.clone())) {
        send(&subscriber, &json);
    }
    schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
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

/// Delay before an open vault or save card takes new snapshots of what it covers, after
/// that changed, in ms.
const CARD_REFRESH_MS: i64 = 400;

/// What the cards cover changed (another tab, a navigation, a scroll, a new layout):
/// the dropdown closes; a vault or save card stays and takes new snapshots.
pub(in crate::shell) fn page_changed() {
    close_dropdown();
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
            if let Some((cover, panels)) = current
                && begin_card_surface(self.token, false)
            {
                place_surface(self.token, cover, panels);
            }
        }
    }
}
