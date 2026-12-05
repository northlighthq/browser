//! Offering to save a login a tab submitted: checked against the store first, then asked
//! on the save card, which goes away after a while without an answer. The card asks in
//! place for what saving needs first (protecting the passwords, unlocking them) and
//! confirms the save once it is done.

use super::*;

/// How long a save card waits for an answer before it goes away, in ms.
const OFFER_MS: u64 = 120_000;

/// A login a tab submitted, waiting for the save card's answer.
pub(super) struct Offer {
    pub(super) tab: TabId,
    pub(super) store: Option<StoreRef>,
    pub(super) origin: Origin,
    pub(super) username: String,
    password: Secret,
    pub(super) update: bool,
    since: Instant,
    /// The operation that checks this login against the store, once it is asked.
    check: Option<u32>,
}

pub(super) fn offer(
    w: WindowId,
    tab: TabId,
    store: Option<StoreRef>,
    session: Session,
    submitted: capture::Submitted,
) {
    // A protected container's keyring must be open: its logins never go elsewhere.
    if let Session::Container { id } = session {
        let refused = with_shell(|s| {
            let container = s.containers.get(id)?;
            container.keyring.as_ref()?;
            let store = store?;
            (!is_unlocked(s, store.keyring)).then(|| container.name.clone())
        });
        if let Some(name) = refused {
            with_shell(|s| {
                s.notice = Some(format!(
                    "The password was not saved: logins of the container “{name}” are kept in its own keyring, which is locked."
                ))
            });
            push_state();
            return;
        }
    }
    let same = with_shell(|s| {
        s.passwords.offer.as_ref().is_some_and(|o| {
            o.tab == tab
                && o.origin == submitted.origin
                && o.username == submitted.username
                && o.password.as_str() == submitted.password.as_str()
        })
    });
    if same {
        return;
    }
    let unlocked = with_shell(|s| store.is_some_and(|st| is_unlocked(s, st.keyring)));
    with_shell(|s| {
        s.passwords.offer = Some(Offer {
            tab,
            store,
            origin: submitted.origin.clone(),
            username: submitted.username.clone(),
            password: Secret(submitted.password),
            update: false,
            since: Instant::now(),
            check: None,
        })
    });
    match store.filter(|_| unlocked) {
        Some(store) => {
            let job = with_shell(|s| {
                let o = s.passwords.offer.as_ref()?;
                Some(LoginJob::Check {
                    origin: o.origin.clone(),
                    username: o.username.clone(),
                    password: Secret::new(o.password.as_str().to_string()),
                })
            });
            if let Some(job) = job {
                let op = next_op(After::Offer);
                with_shell(|s| {
                    if let Some(o) = s.passwords.offer.as_mut() {
                        o.check = Some(op);
                    }
                });
                submit(Job::Logins { op, store, job });
            }
        }
        None => show_save_card(w),
    }
}

/// Check `op` of a login against the store answered `outcome`. It applies only to the
/// offer it was asked for: that offer may be gone (answered, or its tab closed) or
/// replaced by a newer one, and a save card opened without an offer would show nothing
/// while keeping the login dropdown from opening.
pub(super) fn offer_checked(w: WindowId, op: u32, outcome: CheckOutcome) {
    let current = with_shell(|s| {
        s.passwords
            .offer
            .as_ref()
            .is_some_and(|o| o.check == Some(op))
    });
    if !current {
        return;
    }
    match outcome {
        CheckOutcome::Save | CheckOutcome::Update => {
            with_shell(|s| {
                if let Some(o) = s.passwords.offer.as_mut() {
                    o.update = outcome == CheckOutcome::Update;
                }
            });
            show_save_card(w);
        }
        CheckOutcome::Saved | CheckOutcome::Never => with_shell(|s| s.passwords.offer = None),
    }
}

fn show_save_card(w: WindowId) {
    // A vault card in progress is not interrupted; the offer waits.
    let busy = with_shell(|s| {
        matches!(
            &s.passwords.card,
            Some(Card {
                kind: CardKind::Vault(_),
                ..
            })
        ) || s.win(w).menu.as_ref().is_some_and(|m| m.open)
            || s.win(w).card.as_ref().is_some_and(|c| c.open)
    });
    if busy {
        return;
    }
    close_dropdown();
    let existing = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            kind: CardKind::Save,
            ..
        }) => Some(*token),
        _ => None,
    });
    let token = existing.unwrap_or_else(new_card_token);
    with_shell(|s| {
        s.passwords.card = Some(Card {
            token,
            window: w,
            open: true,
            kind: CardKind::Save,
            // The UI page reports the address field it hangs from (`layout_card`).
            anchor: CardAnchor::None,
        })
    });
    if existing.is_none() && !begin_card_surface(w, token, false) {
        with_shell(|s| s.passwords.card = None);
        return;
    }
    send_card();
    schedule(OfferTimeoutTask::new(token), OFFER_MS as i64);
}

wrap_task! {
    struct OfferTimeoutTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            // Only the save card itself: a card it turned into (the user is answering
            // it) stays.
            let stale = with_shell(|s| {
                s.passwords.offer.as_ref().is_some_and(|o| o.since.elapsed() >= Duration::from_millis(OFFER_MS))
                    && matches!(&s.passwords.card, Some(Card { token, kind: CardKind::Save, .. }) if *token == self.token)
            });
            if stale {
                with_shell(|s| s.passwords.offer = None);
                close_card(self.token);
            }
        }
    }
}

/// The user corrected the user name on the save card before saving.
///
/// # Errors
/// The name is too long or holds control characters, or there is no offer any more.
pub(super) fn set_offer_username(username: String) -> Result<(), String> {
    if username.len() > crate::passwords::logins::record::MAX_USERNAME_LEN {
        return Err("the user name is too long".into());
    }
    if username.chars().any(char::is_control) {
        return Err("a user name has no control characters".into());
    }
    with_shell(|s| {
        let offer = s
            .passwords
            .offer
            .as_mut()
            .ok_or("there is no password to save")?;
        if offer.username != username {
            offer.username = username;
            // Whether it replaces a saved password is no longer known; saving does the
            // right thing either way.
            offer.update = false;
        }
        Ok(())
    })
}

/// Whether a login can be saved into keyring `id` while it is locked: it is the saved
/// passwords' keyring and its inbox key is usable (see `keys::KeyringView`).
pub(super) fn saves_while_locked(s: &Shell, id: KeyringId) -> bool {
    s.passwords.passwords == Some(id) && view_of(s, id).is_some_and(|k| k.locked_saves)
}

/// Asks in card `token` for what saving needs first, if anything: `goal`. If that
/// cannot be asked, the card closes and the window says why.
fn ask_first(w: WindowId, token: u32, goal: Goal) {
    if let Err(e) = open_vault_at(w, goal, Opening::Turn(token)) {
        eprintln!("warning: saved passwords: {e}");
        close_card(token);
        with_shell(|s| s.notice = Some(capitalized(&format!("the password was not saved: {e}"))));
        push_state();
    }
}

/// Saves the offered login, from save card `token`: protects the saved passwords first
/// if there is no keyring yet, or unlocks them, in the card; the card then confirms the
/// save (`show_saved`).
pub(super) fn save_offer(w: WindowId, token: u32) {
    let state = with_shell(|s| {
        let o = s.passwords.offer.as_ref()?;
        let session = s.entries.get(&o.tab).map(|e| e.session);
        Some((o.store, session))
    });
    let Some((store, session)) = state else {
        close_card(token);
        return;
    };
    // The store may exist now (the keyring was created meanwhile).
    let store =
        store.or_else(|| session.and_then(|s| with_shell(|sh| store_of(sh, s).ok().flatten())));
    let Some(store) = store else {
        ask_first(
            w,
            token,
            Goal::Create {
                purpose: Purpose::Passwords,
                then: Then::SaveOffer,
            },
        );
        return;
    };
    let unlocked = with_shell(|s| is_unlocked(s, store.keyring));
    // Locked: sealed to the keyring's inbox key without an unlock, when that is on.
    let locked_save = !unlocked && with_shell(|s| saves_while_locked(s, store.keyring));
    if !unlocked && !locked_save {
        ask_first(
            w,
            token,
            Goal::Unlock {
                keyring: store.keyring,
                then: Then::SaveOffer,
            },
        );
        return;
    }
    let Some(offer) = with_shell(|s| s.passwords.offer.take()) else {
        close_card(token);
        return;
    };
    if locked_save {
        turn_card(
            w,
            token,
            CardKind::Saved(offer.origin.host().to_string(), Saved::Saving),
            false,
        );
        let op = next_op(After::SavedLocked(token));
        submit(Job::SaveLocked {
            op,
            store,
            origin: offer.origin,
            username: offer.username,
            password: offer.password,
            now: unix_now(),
        });
        return;
    }
    used();
    turn_card(
        w,
        token,
        CardKind::Saved(offer.origin.host().to_string(), Saved::Saving),
        false,
    );
    let op = next_op(After::Saved(token));
    submit(Job::Logins {
        op,
        store,
        job: LoginJob::Save {
            origin: offer.origin,
            username: offer.username,
            password: offer.password,
            now: unix_now(),
        },
    });
}

/// Never offers to save on the offered login's site again, from save card `token`
/// (unlocking the saved passwords first, in the card), then closes the card.
pub(super) fn never_offer(w: WindowId, token: u32) {
    let state = with_shell(|s| {
        let o = s.passwords.offer.as_ref()?;
        Some(o.store)
    });
    let Some(store) = state else {
        close_card(token);
        return;
    };
    let Some(store) = store else {
        // Nothing is saved yet, so there is nowhere to keep "never" either.
        with_shell(|s| s.passwords.offer = None);
        close_card(token);
        return;
    };
    if !with_shell(|s| is_unlocked(s, store.keyring)) {
        ask_first(
            w,
            token,
            Goal::Unlock {
                keyring: store.keyring,
                then: Then::NeverOffer,
            },
        );
        return;
    }
    close_card(token);
    let Some(offer) = with_shell(|s| s.passwords.offer.take()) else {
        return;
    };
    let op = next_op(After::Quiet);
    submit(Job::Logins {
        op,
        store,
        job: LoginJob::Never {
            origin: offer.origin,
        },
    });
}
