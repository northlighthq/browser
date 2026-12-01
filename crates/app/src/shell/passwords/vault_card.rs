//! Vault cards: the card that asks for an unlock method and its secret, and shows a vault
//! operation (unlocking, creating a keyring, adding or changing a method) until it ends.
//!
//! The operation runs on the vault's thread; the card follows it by operation number, so a
//! result for an operation the card no longer shows is ignored.

use super::*;

/// A card that asks for an unlock method or shows a vault operation.
pub(super) struct VaultCard {
    pub(super) goal: Goal,
    pub(super) title: String,
    /// What the card is about, for the user: "Passwords", a container's name.
    pub(super) subject: String,
    pub(super) methods: Vec<Method>,
    pub(super) method: Option<Method>,
    pub(super) op: Option<u32>,
    pub(super) step: Step,
    pub(super) error: Option<String>,
    /// A recovery code to show once before the card finishes.
    pub(super) code: Option<Secret>,
    /// The security key being enrolled has no PIN.
    pub(super) no_pin: bool,
    /// What the TPM method needs before it can run (`Step::Access`).
    pub(super) access: Option<AccessCard>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Choose,
    /// A password or recovery code; `new` asks for a new password (typed twice).
    Secret {
        method: Method,
        new: bool,
    },
    Pin(PinRequest),
    Touch,
    Connect,
    Working,
    Code,
    Failed,
    /// The TPM method cannot open the TPM device; the card says why and how to fix it.
    Access,
}

/// What a vault card is for.
pub(super) enum Goal {
    Unlock { keyring: KeyringId, then: Then },
    Verify { keyring: KeyringId, then: Then },
    Create { purpose: Purpose, then: Then },
    AddMethod { keyring: KeyringId, method: Method },
    ChangePassword { keyring: KeyringId, slot: SlotId },
    Rotate { keyring: KeyringId },
}

/// What happens after a card's operation succeeded.
pub(super) enum Then {
    Nothing,
    SaveOffer,
    NeverOffer,
    /// Show the dropdown of the focused field again.
    Field,
    Reveal(LoginId),
    Copy(LoginId),
    Run(Box<dyn FnOnce()>),
}

/// A step of a vault card as the UI page draws it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "step", rename_all = "snake_case")]
pub(super) enum UiStep<'a> {
    Choose,
    Secret {
        method: Method,
        new: bool,
    },
    Pin {
        kind: UiPinKind,
        retries_left: Option<u32>,
        retry: bool,
    },
    Touch,
    Connect,
    Working,
    /// The recovery code, shown once.
    Code {
        code: &'a str,
    },
    Failed,
    /// The TPM device cannot be opened (see `tpm_access`).
    Access {
        state: UiAccess,
        /// The command to run in a terminal instead.
        command: &'a str,
        /// The browser can ask the system for access.
        can_grant: bool,
        /// How the grant button asks, or how the running grant asks.
        way: Option<crate::tpm_access::Way>,
        /// The file name of the program the user sees for `way` (kdesu, the askpass
        /// helper, the agent or the terminal).
        helper: Option<&'a str>,
        /// A terminal can be opened instead of `way`.
        terminal: bool,
        /// The way that follows `way`, which the user may switch to.
        next: Option<crate::tpm_access::Way>,
        /// Why it cannot, or why joining the group would not help.
        note: Option<&'a str>,
    },
}

#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum UiPinKind {
    SecurityKey,
    Tpm,
    NewTpm,
}

/// Asks for container keyring `keyring` to be unlocked, then runs `then`.
pub(in crate::shell) fn unlock_then(
    keyring: &session::KeyringRef,
    then: Box<dyn FnOnce()>,
) -> Result<(), String> {
    let id = KeyringId::from_hex(&String::from(keyring.clone()))
        .ok_or("the container's keyring id is not valid")?;
    if !with_shell(|s| view_of(s, id).is_some()) {
        return Err("the container's keyring is not in the profile; it cannot be opened".into());
    }
    open_vault(Goal::Unlock {
        keyring: id,
        then: Then::Run(then),
    })
}

pub(super) fn open_vault(goal: Goal) -> Result<(), String> {
    let (title, subject, methods, step) = with_shell(|s| -> Result<_, String> {
        let name = |id: KeyringId| keyring_name(s, id);
        Ok(match &goal {
            Goal::Unlock { keyring, .. } => {
                let methods = methods_of(s, *keyring);
                let step = only_step(&methods);
                ("Unlock".to_string(), name(*keyring), methods, step)
            }
            Goal::Verify { keyring, .. } => {
                let methods = methods_of(s, *keyring);
                let step = only_step(&methods);
                (
                    "Confirm it is you".to_string(),
                    name(*keyring),
                    methods,
                    step,
                )
            }
            Goal::Create { purpose, .. } => {
                let subject = match purpose {
                    Purpose::Passwords => "Passwords".to_string(),
                    Purpose::Container => "New protected container".to_string(),
                };
                (
                    "Choose how to unlock".to_string(),
                    subject,
                    vec![Method::Password, Method::SecurityKey, Method::Tpm],
                    Step::Choose,
                )
            }
            Goal::AddMethod { keyring, method } => {
                if !is_unlocked(s, *keyring) {
                    return Err("unlock the keyring first".into());
                }
                let step = match method {
                    Method::Password => Step::Secret {
                        method: Method::Password,
                        new: true,
                    },
                    _ => Step::Working,
                };
                (
                    "Add an unlock method".to_string(),
                    name(*keyring),
                    vec![*method],
                    step,
                )
            }
            Goal::ChangePassword { keyring, .. } => {
                if !is_unlocked(s, *keyring) {
                    return Err("unlock the keyring first".into());
                }
                (
                    "Change the password".to_string(),
                    name(*keyring),
                    vec![Method::Password],
                    Step::Secret {
                        method: Method::Password,
                        new: true,
                    },
                )
            }
            Goal::Rotate { keyring } => {
                if !is_unlocked(s, *keyring) {
                    return Err("unlock the keyring first".into());
                }
                let methods = methods_of(s, *keyring);
                let step = if methods.contains(&Method::Password) {
                    Step::Secret {
                        method: Method::Password,
                        new: true,
                    }
                } else {
                    Step::Working
                };
                ("Rotate the keys".to_string(), name(*keyring), methods, step)
            }
        })
    })?;
    // Replaces whatever the surface shows.
    close_card_now();
    dismiss_menu();
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface();
    }
    let token = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    });
    let method = match step {
        Step::Secret { method, .. } => Some(method),
        _ => methods.first().copied().filter(|_| methods.len() == 1),
    };
    let start_now = step == Step::Working;
    with_shell(|s| {
        s.passwords.card = Some(Card {
            token,
            open: true,
            kind: CardKind::Vault(VaultCard {
                goal,
                title,
                subject,
                methods,
                method,
                op: None,
                step,
                error: None,
                code: None,
                no_pin: false,
                access: None,
            }),
        })
    });
    if !begin_card_surface(token, false) {
        with_shell(|s| s.passwords.card = None);
        return Err("the surface for cards is not available".into());
    }
    if start_now {
        if method == Some(Method::Tpm) {
            check_tpm_access(token);
        } else {
            start_vault_op(token, None, None);
        }
    }
    send_card();
    Ok(())
}

/// The first step when a keyring offers `methods`: straight to the only one, else a
/// choice.
fn only_step(methods: &[Method]) -> Step {
    match methods {
        [Method::Password] => Step::Secret {
            method: Method::Password,
            new: false,
        },
        [Method::Password, Method::RecoveryCode] | [Method::RecoveryCode, Method::Password] => {
            Step::Secret {
                method: Method::Password,
                new: false,
            }
        }
        _ => Step::Choose,
    }
}

/// Starts the operation of vault card `token` with `method` (and `secret` for typed
/// methods).
pub(super) fn start_vault_op(token: u32, method: Option<Method>, secret: Option<Secret>) {
    // One operation at a time per card.
    let idle = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)
            .is_some_and(|c| matches!(&c.kind, CardKind::Vault(v) if v.op.is_none()))
    });
    if !idle {
        return;
    }
    let op = next_op(After::Card);
    let job = with_shell(|s| {
        let card = s.passwords.card.as_mut()?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        v.op = Some(op);
        v.step = Step::Working;
        v.error = None;
        let method = method.or(v.method);
        if let Some(m) = method {
            v.method = Some(m);
        }
        Some(match &v.goal {
            Goal::Unlock { keyring, .. } => Job::Unlock {
                op,
                keyring: *keyring,
                method: method?,
                secret,
            },
            Goal::Verify { keyring, .. } => Job::Verify {
                op,
                keyring: *keyring,
                method: method?,
                secret,
            },
            Goal::Create { purpose, .. } => Job::Create {
                op,
                purpose: *purpose,
                method: method?,
                secret,
            },
            Goal::AddMethod { keyring, method } => Job::AddMethod {
                op,
                keyring: *keyring,
                method: *method,
                secret,
            },
            Goal::ChangePassword { keyring, slot } => Job::ChangePassword {
                op,
                keyring: *keyring,
                slot: *slot,
                secret: secret?,
            },
            Goal::Rotate { keyring } => Job::Rotate {
                op,
                keyring: *keyring,
                password: secret,
            },
        })
    });
    match job {
        Some(job) => {
            used();
            submit(job);
        }
        None => {
            with_shell(|s| s.passwords.afters.remove(&op));
            update_card_token(token, |v| {
                v.op = None;
                v.step = Step::Failed;
                v.error = Some("Something is missing to start; try again.".into());
            });
        }
    }
}

pub(super) fn update_card(op: u32, f: impl FnOnce(&mut VaultCard)) {
    let changed = with_shell(|s| {
        let card = s.passwords.card.as_mut().filter(|c| c.open)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        if v.op != Some(op) {
            return None;
        }
        f(v);
        Some(())
    });
    if changed.is_some() {
        send_card();
    }
}

pub(super) fn update_card_token(token: u32, f: impl FnOnce(&mut VaultCard)) {
    let changed = with_shell(|s| {
        let card = s
            .passwords
            .card
            .as_mut()
            .filter(|c| c.open && c.token == token)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        f(v);
        Some(())
    });
    if changed.is_some() {
        send_card();
    }
}

pub(super) fn card_done(op: u32, result: Result<(), Failure>) {
    match result {
        Ok(()) => {
            let show_code = with_shell(|s| {
                let card = s.passwords.card.as_mut().filter(|c| c.open)?;
                let CardKind::Vault(v) = &mut card.kind else {
                    return None;
                };
                if v.op != Some(op) {
                    return None;
                }
                if v.code.is_some() {
                    v.step = Step::Code;
                    return Some(true);
                }
                Some(false)
            });
            match show_code {
                Some(true) => send_card(),
                Some(false) => finish_vault_card(),
                None => {}
            }
        }
        Err(Failure::Canceled) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Failed;
            v.error = Some("Canceled.".into());
        }),
        Err(Failure::Wrong { wait }) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Secret {
                method: v.method.unwrap_or(Method::Password),
                new: false,
            };
            v.error = Some(match wait {
                Some(wait) => format!(
                    "That is not right. Wait {} s before the next try.",
                    wait.as_secs().max(1)
                ),
                None => "That is not right.".into(),
            });
        }),
        Err(Failure::Throttled(wait)) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Secret {
                method: v.method.unwrap_or(Method::Password),
                new: false,
            };
            v.error = Some(format!(
                "Too many wrong attempts. Try again in {} s.",
                wait.as_secs().max(1)
            ));
        }),
        Err(e) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Failed;
            v.error = Some(capitalized(&e.to_string()));
        }),
    }
}

pub(super) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>() + ".",
        None => String::new(),
    }
}

/// The vault card's operation succeeded (and its recovery code, if any, was seen): it
/// closes and what it was opened for happens.
pub(super) fn finish_vault_card() {
    let goal = with_shell(|s| {
        let card = s.passwords.card.take()?;
        let token = card.token;
        match card.kind {
            CardKind::Vault(v) => Some((token, v.goal)),
            other => {
                s.passwords.card = Some(Card {
                    token,
                    open: card.open,
                    kind: other,
                });
                None
            }
        }
    });
    let Some((token, goal)) = goal else { return };
    close_surface_card(token);
    let then = match goal {
        Goal::Unlock { then, .. } | Goal::Verify { then, .. } | Goal::Create { then, .. } => then,
        _ => Then::Nothing,
    };
    match then {
        Then::Nothing => {}
        Then::SaveOffer => save_offer(),
        Then::NeverOffer => never_offer(),
        Then::Field => {
            if let Some(field) = with_shell(|s| s.passwords.field.clone()) {
                lookup_field(field);
            }
        }
        Then::Reveal(id) | Then::Copy(id) => {
            let copy = matches!(then, Then::Copy(_));
            if let Ok(store) = login_store(id) {
                let op = next_op(if copy { After::Copy } else { After::Reveal(id) });
                submit(Job::Logins {
                    op,
                    store,
                    job: LoginJob::Password { id, filled: None },
                });
            }
        }
        Then::Run(f) => f(),
    }
    refresh_list();
    push_state();
}
