//! Vault cards: the card that asks for an unlock method and its secret, and shows a vault
//! operation (unlocking, creating a keyring, adding or changing a method) until it ends.
//!
//! The operation runs on the vault's thread; the card follows it by operation number, so a
//! result for an operation the card no longer shows is ignored.

use super::*;

/// A card that asks for an unlock method or shows a vault operation.
pub(super) struct VaultCard {
    pub(super) goal: Goal,
    /// It is about the Passwords keyring (else a container's).
    pub(super) passwords: bool,
    /// The site (host) it was opened for: a field to fill, a password to save.
    pub(super) site: Option<String>,
    /// The keyring's name, for the user: "Passwords", a container's name.
    pub(super) keyring_name: String,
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
    /// Typed attempts are refused until then (too many wrong ones).
    pub(super) wait_until: Option<Instant>,
    /// Unlocked from the login dropdown: it turns back into the dropdown once the user
    /// names arrive (`open_dropdown`).
    pub(super) then_rows: bool,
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
    /// Fill this login into the focused field (a user-name hint was chosen).
    FillLogin(LoginId),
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
        way: Option<crate::passwords::tpm_access::Way>,
        /// The file name of the program the user sees for `way` (kdesu, the askpass
        /// helper, the agent or the terminal).
        helper: Option<&'a str>,
        /// A terminal can be opened instead of `way`.
        terminal: bool,
        /// The way that follows `way`, which the user may switch to.
        next: Option<crate::passwords::tpm_access::Way>,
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
    w: WindowId,
    keyring: &session::KeyringRef,
    then: Box<dyn FnOnce()>,
) -> Result<(), String> {
    let id = KeyringId::from_hex(&String::from(keyring.clone()))
        .ok_or("the container's keyring id is not valid")?;
    if !with_shell(|s| view_of(s, id).is_some()) {
        return Err("the container's keyring is not in the profile; it cannot be opened".into());
    }
    open_vault(
        w,
        Goal::Unlock {
            keyring: id,
            then: Then::Run(then),
        },
    )
}

/// How a vault card comes on screen.
#[derive(Clone, Copy)]
pub(super) enum Opening {
    /// A card of its own, replacing whatever the surface shows, hanging from `CardAnchor`.
    New(CardAnchor),
    /// In place of open card `token` (the save card, the login dropdown), keeping its
    /// place; a card of its own if that one is gone.
    Turn(u32),
}

/// Opens a vault card for `goal`, at the top of the page area.
pub(super) fn open_vault(w: WindowId, goal: Goal) -> Result<(), String> {
    open_vault_at(w, goal, Opening::New(CardAnchor::None))
}

/// Opens a vault card for `goal`, as `opening` says.
pub(super) fn open_vault_at(w: WindowId, goal: Goal, opening: Opening) -> Result<(), String> {
    let (passwords, keyring_name, methods, step) = with_shell(|s| -> Result<_, String> {
        let name = |id: KeyringId| keyring_name(s, id);
        let is_passwords = |id: KeyringId| s.passwords.passwords == Some(id);
        Ok(match &goal {
            Goal::Unlock { keyring, .. } | Goal::Verify { keyring, .. } => {
                let methods = methods_of(s, *keyring);
                let step = only_step(&methods);
                (is_passwords(*keyring), name(*keyring), methods, step)
            }
            Goal::Create { purpose, .. } => {
                let methods = vec![Method::Password, Method::SecurityKey, Method::Tpm];
                match purpose {
                    // Saved passwords start with a password; the other ways are a click
                    // away.
                    Purpose::Passwords => (
                        true,
                        "Passwords".to_string(),
                        methods,
                        Step::Secret {
                            method: Method::Password,
                            new: true,
                        },
                    ),
                    Purpose::Container => (
                        false,
                        "New protected container".to_string(),
                        methods,
                        Step::Choose,
                    ),
                }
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
                (is_passwords(*keyring), name(*keyring), vec![*method], step)
            }
            Goal::ChangePassword { keyring, .. } => {
                if !is_unlocked(s, *keyring) {
                    return Err("unlock the keyring first".into());
                }
                (
                    is_passwords(*keyring),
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
                (is_passwords(*keyring), name(*keyring), methods, step)
            }
        })
    })?;
    // The site the card is for, when it was opened for a page.
    let site = with_shell(|s| match &goal {
        Goal::Unlock {
            then: Then::Field | Then::FillLogin(_),
            ..
        } => s
            .passwords
            .field
            .as_ref()
            .map(|f| f.origin.host().to_string()),
        Goal::Unlock {
            then: Then::SaveOffer | Then::NeverOffer,
            ..
        }
        | Goal::Create {
            then: Then::SaveOffer,
            ..
        } => s
            .passwords
            .offer
            .as_ref()
            .map(|o| o.origin.host().to_string()),
        _ => None,
    });
    let method = match step {
        Step::Secret { method, .. } => Some(method),
        _ => methods.first().copied().filter(|_| methods.len() == 1),
    };
    let start_now = step == Step::Working;
    let card = VaultCard {
        goal,
        passwords,
        site,
        keyring_name,
        methods,
        method,
        op: None,
        step,
        error: None,
        code: None,
        no_pin: false,
        access: None,
        wait_until: None,
        then_rows: false,
    };
    let turn = match opening {
        Opening::Turn(token)
            if with_shell(|s| {
                s.win(w)
                    .surface_use
                    .as_ref()
                    .is_some_and(|u| u.token == token)
            }) =>
        {
            Some(token)
        }
        _ => None,
    };
    let token = match turn {
        Some(token) => {
            if !turn_card(w, token, CardKind::Vault(card), true) {
                return Err("the card to ask in is no longer open".into());
            }
            token
        }
        None => {
            let anchor = match opening {
                Opening::New(anchor) => anchor,
                Opening::Turn(_) => CardAnchor::None,
            };
            // Replaces whatever the surface shows.
            close_card_now();
            dismiss_menu(w);
            if with_shell(|s| s.win(w).surface_use.as_ref().is_some_and(|u| u.dropdown)) {
                end_surface(w);
            }
            let token = new_card_token();
            with_shell(|s| {
                s.passwords.card = Some(Card {
                    token,
                    window: w,
                    open: true,
                    kind: CardKind::Vault(card),
                    anchor,
                })
            });
            if !begin_card_surface(w, token, false) {
                with_shell(|s| s.passwords.card = None);
                return Err("the surface for cards is not available".into());
            }
            send_card();
            token
        }
    };
    if start_now {
        if method == Some(Method::Tpm) {
            check_tpm_access(token);
        } else {
            start_vault_op(token, None, None);
        }
    }
    Ok(())
}

/// The title of a vault card for `goal` at `step`, and the line under it (empty:
/// none). `passwords`: the keyring is the Passwords keyring; `site`: the site the card
/// was opened for; `keyring`: the keyring's name, for other keyrings.
pub(super) fn vault_words(
    goal: &Goal,
    passwords: bool,
    site: Option<&str>,
    step: Step,
    keyring: &str,
) -> (String, String) {
    let words = |title: &str, subject: String| (title.to_string(), subject);
    let for_site = |text: &str| site.map_or_else(String::new, |site| format!("{text} {site}"));
    if step == Step::Code {
        return words("Write down your recovery code", String::new());
    }
    let subject = if passwords {
        "Saved passwords".to_string()
    } else {
        keyring.to_string()
    };
    match goal {
        Goal::Unlock { then, .. } if passwords => words(
            "Unlock saved passwords",
            match then {
                Then::Field | Then::FillLogin(_) => for_site("to fill"),
                Then::SaveOffer => for_site("to save the password for"),
                Then::NeverOffer => for_site("to stop offering to save on"),
                _ => String::new(),
            },
        ),
        Goal::Unlock { .. } => words("Unlock", subject),
        Goal::Verify { then, .. } => words(
            "Confirm it is you",
            match then {
                Then::Reveal(_) => "to show a saved password".to_string(),
                Then::Copy(_) => "to copy a saved password".to_string(),
                _ => subject,
            },
        ),
        Goal::Create {
            purpose: Purpose::Passwords,
            ..
        } => words(
            "Protect your saved passwords",
            match step {
                Step::Choose => "Choose how to lock them.".to_string(),
                Step::Secret { .. } => {
                    "Choose a password to lock them. You will type it once per session.".to_string()
                }
                _ => String::new(),
            },
        ),
        Goal::Create { .. } => words(
            "Choose how to unlock",
            "New protected container".to_string(),
        ),
        Goal::AddMethod { .. } => words("Add an unlock method", subject),
        Goal::ChangePassword { .. } => words("Change the password", subject),
        Goal::Rotate { .. } => words("Rotate the keys", subject),
    }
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
            // The card shows that it is checking (a key derivation takes a moment).
            send_card();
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
    let w = with_shell(card_window);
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
                Some(false) => finish_vault_card(w),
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
            let method = v.method.unwrap_or(Method::Password);
            v.step = Step::Secret { method, new: false };
            v.error = Some(wrong_secret(method, wait.is_some()).into());
            v.wait_until = wait.map(|w| Instant::now() + w);
        }),
        Err(Failure::Throttled(wait)) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Secret {
                method: v.method.unwrap_or(Method::Password),
                new: false,
            };
            v.error = Some("Too many wrong attempts.".into());
            v.wait_until = Some(Instant::now() + wait);
        }),
        Err(e) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Failed;
            v.error = Some(capitalized(&e.to_string()));
        }),
    }
}

/// What a vault card says when the typed `method` did not open the keyring. With
/// `waits` the next try must wait, and the UI page says how long, counting down.
pub(super) fn wrong_secret(method: Method, waits: bool) -> &'static str {
    match (method, waits) {
        (Method::RecoveryCode, false) => "Wrong recovery code. Try again.",
        (Method::RecoveryCode, true) => "Wrong recovery code.",
        (_, false) => "Wrong password. Try again.",
        (_, true) => "Wrong password.",
    }
}

pub(in crate::shell) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>() + ".",
        None => String::new(),
    }
}

/// The vault card's operation succeeded (and its recovery code, if any, was seen): it
/// closes and what it was opened for happens.
///
/// Opened from a save card or the login dropdown, it goes on in place: into the
/// confirmation of the save, or back into the dropdown with the user names.
pub(super) fn finish_vault_card(w: WindowId) {
    // Back into the dropdown of the field it was opened from, once the names arrive.
    let rows_for = with_shell(|s| {
        let field = s.passwords.field.clone()?;
        let card = s.passwords.card.as_mut()?;
        let CardAnchor::Field(_) = card.anchor else {
            return None;
        };
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        if !matches!(
            v.goal,
            Goal::Unlock {
                then: Then::Field,
                ..
            }
        ) {
            return None;
        }
        v.then_rows = true;
        v.step = Step::Working;
        v.op = None;
        Some(field)
    });
    if let Some(field) = rows_for {
        send_card();
        lookup_field(w, field);
        refresh_list();
        push_state();
        return;
    }
    let goal = with_shell(|s| {
        let card = s.passwords.card.take()?;
        let token = card.token;
        match card.kind {
            CardKind::Vault(v) => {
                // The save card's own questions keep the card for what comes next.
                let keep = matches!(
                    v.goal,
                    Goal::Unlock {
                        then: Then::SaveOffer | Then::NeverOffer,
                        ..
                    } | Goal::Create {
                        then: Then::SaveOffer,
                        ..
                    }
                );
                if keep {
                    s.passwords.card = Some(Card {
                        token,
                        window: card.window,
                        open: card.open,
                        kind: CardKind::Save,
                        anchor: card.anchor,
                    });
                }
                Some((token, v.goal, keep))
            }
            other => {
                s.passwords.card = Some(Card {
                    token,
                    window: card.window,
                    open: card.open,
                    kind: other,
                    anchor: card.anchor,
                });
                None
            }
        }
    });
    let Some((token, goal, kept)) = goal else {
        return;
    };
    if !kept {
        close_surface_card(w, token);
    }
    let then = match goal {
        Goal::Unlock { then, .. } | Goal::Verify { then, .. } | Goal::Create { then, .. } => then,
        _ => Then::Nothing,
    };
    match then {
        Then::Nothing => {}
        Then::SaveOffer => save_offer(w, token),
        Then::NeverOffer => never_offer(w, token),
        Then::Field => {
            if let Some(field) = with_shell(|s| s.passwords.field.clone()) {
                lookup_field(w, field);
            }
        }
        Then::FillLogin(id) => {
            if let Some(field) = with_shell(|s| s.passwords.field.clone()) {
                focus_page(w, &field);
                if let Some(store) = field.store {
                    let op = next_op(After::Fill(field.clone()));
                    submit(Job::Logins {
                        op,
                        store,
                        job: LoginJob::Password {
                            id,
                            filled: Some(unix_now()),
                            origin: Some(field.origin.clone()),
                        },
                    });
                }
            }
        }
        Then::Reveal(id) | Then::Copy(id) => {
            let copy = matches!(then, Then::Copy(_));
            if let Ok(store) = login_store(id) {
                let op = next_op(if copy { After::Copy } else { After::Reveal(id) });
                submit(Job::Logins {
                    op,
                    store,
                    job: LoginJob::Password {
                        id,
                        filled: None,
                        origin: None,
                    },
                });
            }
        }
        Then::Run(f) => f(),
    }
    refresh_list();
    push_state();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyring() -> KeyringId {
        KeyringId::from_hex("0123456789abcdef0123456789abcdef").unwrap()
    }

    const ASKING: Step = Step::Secret {
        method: Method::Password,
        new: false,
    };

    #[test]
    fn unlocking_saved_passwords_for_a_page_names_the_site() {
        let fill = Goal::Unlock {
            keyring: keyring(),
            then: Then::Field,
        };
        assert_eq!(
            vault_words(&fill, true, Some("example.com"), ASKING, "Passwords"),
            (
                "Unlock saved passwords".into(),
                "to fill example.com".into()
            )
        );
        let save = Goal::Unlock {
            keyring: keyring(),
            then: Then::SaveOffer,
        };
        assert_eq!(
            vault_words(&save, true, Some("example.com"), ASKING, "Passwords").1,
            "to save the password for example.com"
        );
        // From the settings: nothing under the title.
        let plain = Goal::Unlock {
            keyring: keyring(),
            then: Then::Nothing,
        };
        assert_eq!(
            vault_words(&plain, true, None, ASKING, "Passwords"),
            ("Unlock saved passwords".into(), String::new())
        );
    }

    #[test]
    fn a_containers_keyring_keeps_its_own_words() {
        let goal = Goal::Unlock {
            keyring: keyring(),
            then: Then::Nothing,
        };
        assert_eq!(
            vault_words(&goal, false, None, ASKING, "Container “Bank”"),
            ("Unlock".into(), "Container “Bank”".into())
        );
        let create = Goal::Create {
            purpose: Purpose::Container,
            then: Then::Nothing,
        };
        assert_eq!(
            vault_words(
                &create,
                false,
                None,
                Step::Choose,
                "New protected container"
            ),
            (
                "Choose how to unlock".into(),
                "New protected container".into()
            )
        );
    }

    #[test]
    fn protecting_saved_passwords_keeps_its_title_while_its_steps_change() {
        let goal = Goal::Create {
            purpose: Purpose::Passwords,
            then: Then::SaveOffer,
        };
        let new = Step::Secret {
            method: Method::Password,
            new: true,
        };
        for step in [Step::Choose, new, Step::Touch, Step::Working] {
            assert_eq!(
                vault_words(&goal, true, Some("example.com"), step, "Passwords").0,
                "Protect your saved passwords"
            );
        }
        assert_eq!(
            vault_words(&goal, true, None, new, "Passwords").1,
            "Choose a password to lock them. You will type it once per session."
        );
        assert_eq!(
            vault_words(&goal, true, None, Step::Choose, "Passwords").1,
            "Choose how to lock them."
        );
    }

    #[test]
    fn the_recovery_code_step_says_what_to_do_with_it_for_every_goal() {
        let goals = [
            Goal::Create {
                purpose: Purpose::Passwords,
                then: Then::Nothing,
            },
            Goal::Create {
                purpose: Purpose::Container,
                then: Then::Nothing,
            },
            Goal::AddMethod {
                keyring: keyring(),
                method: Method::RecoveryCode,
            },
            Goal::Rotate { keyring: keyring() },
        ];
        for goal in &goals {
            assert_eq!(
                vault_words(goal, true, None, Step::Code, "Passwords"),
                ("Write down your recovery code".into(), String::new())
            );
        }
    }

    #[test]
    fn confirming_names_what_it_is_for() {
        let id = LoginId::from_hex("00112233445566778899aabbccddeeff").unwrap();
        let reveal = Goal::Verify {
            keyring: keyring(),
            then: Then::Reveal(id),
        };
        assert_eq!(
            vault_words(&reveal, true, None, ASKING, "Passwords"),
            (
                "Confirm it is you".into(),
                "to show a saved password".into()
            )
        );
        let change = Goal::ChangePassword {
            keyring: keyring(),
            slot: SlotId::from_hex("00112233445566778899aabbccddeeff").unwrap(),
        };
        assert_eq!(
            vault_words(&change, true, None, ASKING, "Passwords"),
            ("Change the password".into(), "Saved passwords".into())
        );
    }

    #[test]
    fn a_wrong_secret_is_named_after_what_was_typed() {
        assert_eq!(
            wrong_secret(Method::Password, false),
            "Wrong password. Try again."
        );
        assert_eq!(
            wrong_secret(Method::RecoveryCode, false),
            "Wrong recovery code. Try again."
        );
        // The wait is said by the card, counting down.
        assert_eq!(wrong_secret(Method::Password, true), "Wrong password.");
    }
}
