//! Offering to save a login a tab submitted: checked against the store first, then asked
//! on the save card, which goes away after a while without an answer.

use super::*;

/// How long a save card waits for an answer before it goes away, in ms.
const OFFER_MS: u64 = 120_000;

/// A login a tab submitted, waiting for the save card's answer.
pub(super) struct Offer {
    pub(super) tab: TabId,
    store: Option<StoreRef>,
    pub(super) origin: Origin,
    pub(super) username: String,
    password: Secret,
    pub(super) update: bool,
    since: Instant,
}

pub(super) fn offer(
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
                submit(Job::Logins { op, store, job });
            }
        }
        None => show_save_card(),
    }
}

pub(super) fn offer_checked(outcome: CheckOutcome) {
    match outcome {
        CheckOutcome::Save | CheckOutcome::Update => {
            with_shell(|s| {
                if let Some(o) = s.passwords.offer.as_mut() {
                    o.update = outcome == CheckOutcome::Update;
                }
            });
            show_save_card();
        }
        CheckOutcome::Saved | CheckOutcome::Never => with_shell(|s| s.passwords.offer = None),
    }
}

fn show_save_card() {
    // A vault card in progress is not interrupted; the offer waits.
    let busy = with_shell(|s| {
        matches!(
            &s.passwords.card,
            Some(Card {
                kind: CardKind::Vault(_),
                ..
            })
        ) || s.menu.as_ref().is_some_and(|m| m.open)
            || s.card.as_ref().is_some_and(|c| c.open)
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
    let token = existing.unwrap_or_else(|| {
        with_shell(|s| {
            s.next_menu = s.next_menu.wrapping_add(1);
            s.next_menu
        })
    });
    with_shell(|s| {
        s.passwords.card = Some(Card {
            token,
            open: true,
            kind: CardKind::Save,
        })
    });
    if existing.is_none() && !begin_card_surface(token, false) {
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
            let stale = with_shell(|s| {
                s.passwords.offer.as_ref().is_some_and(|o| o.since.elapsed() >= Duration::from_millis(OFFER_MS))
            });
            if stale {
                with_shell(|s| s.passwords.offer = None);
                close_card(self.token);
            }
        }
    }
}

pub(super) fn save_offer() {
    let state = with_shell(|s| {
        let o = s.passwords.offer.as_ref()?;
        let session = s.entries.get(&o.tab).map(|e| e.session);
        Some((o.store, session))
    });
    let Some((store, session)) = state else {
        return;
    };
    // The store may exist now (the keyring was created meanwhile).
    let store =
        store.or_else(|| session.and_then(|s| with_shell(|sh| store_of(sh, s).ok().flatten())));
    let Some(store) = store else {
        let _ = open_vault(Goal::Create {
            purpose: Purpose::Passwords,
            then: Then::SaveOffer,
        });
        return;
    };
    if !with_shell(|s| is_unlocked(s, store.keyring)) {
        let _ = open_vault(Goal::Unlock {
            keyring: store.keyring,
            then: Then::SaveOffer,
        });
        return;
    }
    let Some(offer) = with_shell(|s| s.passwords.offer.take()) else {
        return;
    };
    used();
    let op = next_op(After::Quiet);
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

pub(super) fn never_offer() {
    let state = with_shell(|s| {
        let o = s.passwords.offer.as_ref()?;
        Some(o.store)
    });
    let Some(store) = state else { return };
    let Some(store) = store else {
        // Nothing is saved yet, so there is nowhere to keep "never" either.
        with_shell(|s| s.passwords.offer = None);
        return;
    };
    if !with_shell(|s| is_unlocked(s, store.keyring)) {
        let _ = open_vault(Goal::Unlock {
            keyring: store.keyring,
            then: Then::NeverOffer,
        });
        return;
    }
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
