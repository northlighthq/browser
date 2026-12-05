//! The settings' "Passwords & keys" section: keyrings, their unlock methods and the saved
//! logins, as the state shows them, and the commands that change them.
//!
//! Revealing or copying a saved password checks an unlock method first, every time; a
//! revealed password is sent once and hidden again by the UI page after a while.

use super::*;

/// How long a revealed password stays shown in the settings, in ms.
pub(super) const REVEAL_MS: i64 = 20_000;

/// An unlock method of a keyring, in the settings.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiSlot {
    slot: String,
    /// `None`: a kind this build does not know.
    method: Option<Method>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiKeyring {
    id: String,
    name: String,
    /// The Passwords keyring (else a container's).
    passwords: bool,
    unlocked: bool,
    methods: Vec<UiSlot>,
    /// Its key is locked in memory and left out of core dumps (when unlocked).
    protected: bool,
    /// Logins can be saved while it is locked (the saved passwords' keyring only).
    locked_saves: bool,
    /// The saved passwords' options, while their keyring is unlocked.
    options: Option<UiOptions>,
}

/// The saved passwords' options (`logins::options`).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiOptions {
    save_while_locked: bool,
    hints: bool,
}

/// What happened to a login saved while locked.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum UiReviewKind {
    Added,
    Conflict,
    Rejected,
    Unreadable,
}

/// A login saved while locked, for the review list (never its password).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiReviewEntry {
    id: String,
    kind: UiReviewKind,
    /// Empty for an entry that cannot be opened.
    site: String,
    username: String,
    /// Seconds since the Unix epoch; 0: unknown.
    #[cfg_attr(test, ts(type = "number"))]
    saved_at: i64,
    /// The container whose tabs it was saved in; `None`: default tabs.
    container: Option<String>,
    /// Why it was rejected or cannot be opened.
    reason: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiLogin {
    id: String,
    site: String,
    username: String,
    /// Seconds since the Unix epoch; `used` 0: never filled.
    #[cfg_attr(test, ts(type = "number"))]
    created: i64,
    #[cfg_attr(test, ts(type = "number"))]
    used: i64,
    has_note: bool,
    /// The container whose tabs it is offered in; `None`: default tabs.
    container: Option<String>,
}

/// The "Passwords & keys" settings, in the state.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(in crate::shell) struct UiPasswords {
    /// The key vault runs (else `message` says why).
    available: bool,
    /// The Passwords keyring exists.
    created: bool,
    keyrings: Vec<UiKeyring>,
    auto_lock_minutes: u32,
    /// The saved logins, while the settings show them and their keyring is open.
    logins: Option<Vec<UiLogin>>,
    /// Logins saved while locked that wait for the user's review (while the saved
    /// passwords are unlocked).
    review: Vec<UiReviewEntry>,
    message: Option<String>,
}

/// A revealed password, sent once; the UI page hides it after a while.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRevealed<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"password_revealed\""))]
    pub(super) kind: &'static str,
    pub(super) id: &'a str,
    pub(super) password: &'a str,
    #[cfg_attr(test, ts(type = "number"))]
    pub(super) hide_after_ms: i64,
}

/// Asks for the saved logins of every unlocked store while the settings show them, and
/// for their origins only while the look-alike or download checks need their sites
/// (`warnings::lookalike_navigation`, `handlers::download`).
pub(in crate::shell) fn refresh_list() {
    let (list, origins) = with_shell(|s| {
        (
            s.passwords.logins_open,
            s.scam.lookalikes || s.scam.disguised_downloads,
        )
    });
    if !origins {
        with_shell(|s| s.passwords.origins.clear());
    }
    let stores = with_shell(|s| {
        if !list && !origins {
            return Vec::new();
        }
        let mut stores = Vec::new();
        if let Some(keyring) = s.passwords.passwords.filter(|id| is_unlocked(s, *id)) {
            stores.push(StoreRef {
                keyring,
                scope: Scope::Main,
            });
            for c in s.containers.list().iter().filter(|c| c.keyring.is_none()) {
                stores.push(StoreRef {
                    keyring,
                    scope: Scope::Container(c.id),
                });
            }
        }
        for c in s.containers.list() {
            if let Some(Ok(Some(store))) = c
                .keyring
                .as_ref()
                .map(|_| store_of(s, Session::Container { id: c.id }))
                && is_unlocked(s, store.keyring)
            {
                stores.push(store);
            }
        }
        stores
    });
    for store in stores {
        let jobs = [(list, LoginJob::List), (origins, LoginJob::Origins)];
        for job in jobs
            .into_iter()
            .filter(|(wanted, _)| *wanted)
            .map(|(_, job)| job)
        {
            let op = next_op(After::List);
            submit(Job::Logins { op, store, job });
        }
    }
}

/// Adds a container protected by `keyring`, which was just created for it.
pub(super) fn add_protected_container(keyring: KeyringId) {
    let added = with_shell(|s| {
        let protection = s.passwords.new_protection;
        s.containers.add_protected(&keyring.to_string(), protection)
    });
    match added {
        Ok(_) => {
            save_settings();
            push_state();
        }
        Err(e) => {
            eprintln!("error: {e}");
            with_shell(|s| s.passwords.message = Some(e));
        }
    }
}

pub(in crate::shell) fn ui_state(s: &Shell) -> UiPasswords {
    let p = &s.passwords;
    let keyrings = p
        .keyrings
        .iter()
        .map(|k| UiKeyring {
            id: k.id.to_string(),
            name: keyring_name(s, k.id),
            passwords: p.passwords == Some(k.id),
            unlocked: k.unlocked,
            methods: k
                .methods
                .iter()
                .map(|(slot, method)| UiSlot {
                    slot: slot.to_string(),
                    method: *method,
                })
                .collect(),
            protected: k.protected,
            locked_saves: k.locked_saves,
            options: k.options.map(|o| UiOptions {
                save_while_locked: o.save_while_locked,
                hints: o.hints,
            }),
        })
        .collect();
    let container_name = |scope: Scope| match scope {
        Scope::Main => None,
        Scope::Container(id) => Some(
            s.containers
                .get(id)
                .map_or_else(|| format!("Container {id}"), |c| c.name.clone()),
        ),
    };
    let review = p
        .review
        .iter()
        .map(|e| UiReviewEntry {
            id: e.id.to_string(),
            kind: match e.kind {
                ReviewKind::Added => UiReviewKind::Added,
                ReviewKind::Conflict => UiReviewKind::Conflict,
                ReviewKind::Rejected => UiReviewKind::Rejected,
                ReviewKind::Unreadable => UiReviewKind::Unreadable,
            },
            site: e
                .origin
                .as_ref()
                .map_or_else(String::new, |o| o.host().to_string()),
            username: e.username.clone(),
            saved_at: e.saved_at,
            container: container_name(e.scope),
            reason: e.reason.clone(),
        })
        .collect();
    let any_open = p.keyrings.iter().any(|k| k.unlocked);
    let logins = (p.logins_open && any_open).then(|| {
        let mut list: Vec<UiLogin> = p
            .logins
            .iter()
            .map(|(store, e)| UiLogin {
                id: e.id.to_string(),
                site: e.origin.host().to_string(),
                username: e.username.clone(),
                created: e.created,
                used: e.used,
                has_note: e.has_note,
                container: match store.scope {
                    Scope::Main => None,
                    Scope::Container(id) => Some(
                        s.containers
                            .get(id)
                            .map_or_else(|| format!("Container {id}"), |c| c.name.clone()),
                    ),
                },
            })
            .collect();
        list.sort_by(|a, b| a.site.cmp(&b.site).then(a.username.cmp(&b.username)));
        list
    });
    UiPasswords {
        available: p.running,
        created: p.passwords.is_some(),
        keyrings,
        auto_lock_minutes: p.auto_lock_minutes,
        logins,
        review,
        message: p.message.clone(),
    }
}

/// The saved passwords' keyring, which must be unlocked, for the review list and the
/// options.
fn unlocked_passwords() -> Result<KeyringId, String> {
    with_shell(|s| {
        let id = s
            .passwords
            .passwords
            .ok_or("there are no saved passwords")?;
        if !is_unlocked(s, id) {
            return Err("unlock saved passwords first".to_string());
        }
        Ok(id)
    })
}

/// Runs an action of the settings' "Passwords & keys" section. A card it opens hangs from
/// `anchor`, the row of the settings it came from (in the UI page's document).
pub(in crate::shell) fn run_settings(
    w: WindowId,
    action: PasswordsAction,
    anchor: Option<(i32, i32, i32, i32)>,
) -> Result<(), String> {
    let anchor = match anchor {
        Some(rect) => {
            let row = ui_area(rect)?;
            with_shell(|s| {
                let origin = area_in_window(s, w, &View::from(s.win(w).ui_view.as_ref()?));
                Some(CardAnchor::Row(surface::Area {
                    x: origin.x + row.x,
                    y: origin.y + row.y,
                    ..row
                }))
            })
            .unwrap_or(CardAnchor::None)
        }
        None => CardAnchor::None,
    };
    let open = |goal: Goal| open_vault_at(w, goal, Opening::New(anchor));
    // A new action replaces what the section said; showing the logins is not one (the
    // section asks for them whenever it is drawn).
    if !matches!(action, PasswordsAction::ShowLogins { .. }) {
        with_shell(|s| s.passwords.message = None);
    }
    match action {
        PasswordsAction::Create => {
            if with_shell(|s| s.passwords.passwords.is_some()) {
                return Err("the Passwords keyring exists already".into());
            }
            open(Goal::Create {
                purpose: Purpose::Passwords,
                then: Then::Nothing,
            })
        }
        PasswordsAction::Unlock { keyring } => open(Goal::Unlock {
            keyring: keyring_arg(&keyring)?,
            then: Then::Nothing,
        }),
        PasswordsAction::Lock => {
            lock_keyrings(None);
            Ok(())
        }
        PasswordsAction::LockKeyring { keyring } => {
            lock_keyrings(Some(keyring_arg(&keyring)?));
            Ok(())
        }
        PasswordsAction::AddMethod { keyring, method } => open(Goal::AddMethod {
            keyring: keyring_arg(&keyring)?,
            method,
        }),
        PasswordsAction::RemoveMethod { keyring, slot } => {
            let keyring = keyring_arg(&keyring)?;
            let slot = SlotId::from_hex(&slot).ok_or("not a slot id")?;
            let op = next_op(After::Quiet);
            submit(Job::RemoveMethod { op, keyring, slot });
            Ok(())
        }
        PasswordsAction::ChangePassword { keyring, slot } => open(Goal::ChangePassword {
            keyring: keyring_arg(&keyring)?,
            slot: SlotId::from_hex(&slot).ok_or("not a slot id")?,
        }),
        PasswordsAction::Rotate { keyring } => open(Goal::Rotate {
            keyring: keyring_arg(&keyring)?,
        }),
        PasswordsAction::SetAutoLock { minutes } => {
            if !keys::AUTO_LOCK_MINUTES.contains(&minutes) {
                return Err(format!(
                    "the auto-lock time must be between {} and {} minutes",
                    keys::AUTO_LOCK_MINUTES.start(),
                    keys::AUTO_LOCK_MINUTES.end()
                ));
            }
            with_shell(|s| s.passwords.auto_lock_minutes = minutes);
            save_settings();
            push_state();
            Ok(())
        }
        PasswordsAction::ShowLogins { open } => {
            with_shell(|s| {
                s.passwords.logins_open = open;
                if !open {
                    s.passwords.logins.clear();
                }
            });
            refresh_list();
            push_state();
            Ok(())
        }
        PasswordsAction::Reveal { id } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            open(Goal::Verify {
                keyring: store.keyring,
                then: Then::Reveal(id),
            })
        }
        PasswordsAction::Copy { id } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            open(Goal::Verify {
                keyring: store.keyring,
                then: Then::Copy(id),
            })
        }
        PasswordsAction::Edit {
            id,
            username,
            password,
            note,
        } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            let op = next_op(After::Quiet);
            used();
            submit(Job::Logins {
                op,
                store,
                job: LoginJob::Edit {
                    id,
                    username,
                    password: password.map(SecretText::into_secret),
                    note: note.map(SecretText::into_secret),
                },
            });
            Ok(())
        }
        PasswordsAction::Delete { id } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            let op = next_op(After::Quiet);
            submit(Job::Logins {
                op,
                store,
                job: LoginJob::Delete { id },
            });
            Ok(())
        }
        PasswordsAction::SetOptions {
            save_while_locked,
            hints,
        } => {
            let keyring = unlocked_passwords()?;
            let op = next_op(After::Quiet);
            submit(Job::SetOptions {
                op,
                keyring,
                options: Options {
                    save_while_locked,
                    hints,
                },
            });
            Ok(())
        }
        PasswordsAction::ReviewKeep {
            id,
            username,
            password,
        } => {
            let keyring = unlocked_passwords()?;
            let id = ItemId::from_hex(&id).ok_or("not a review entry")?;
            let op = next_op(After::Quiet);
            used();
            submit(Job::Review {
                op,
                keyring,
                action: ReviewAction::Keep {
                    id,
                    username,
                    password: password.map(SecretText::into_secret),
                },
            });
            Ok(())
        }
        PasswordsAction::ReviewDiscard { id } => {
            let keyring = unlocked_passwords()?;
            let id = ItemId::from_hex(&id).ok_or("not a review entry")?;
            let op = next_op(After::Quiet);
            submit(Job::Review {
                op,
                keyring,
                action: ReviewAction::Discard { id },
            });
            Ok(())
        }
        PasswordsAction::ReviewKeepAdded => {
            let keyring = unlocked_passwords()?;
            let op = next_op(After::Quiet);
            submit(Job::Review {
                op,
                keyring,
                action: ReviewAction::KeepAdded,
            });
            Ok(())
        }
        PasswordsAction::DismissLockedSaves => {
            with_shell(|s| s.passwords.review_notice = None);
            push_state();
            Ok(())
        }
        PasswordsAction::NewProtectedContainer { protection } => {
            with_shell(|s| s.passwords.new_protection = protection.unwrap_or_default());
            open(Goal::Create {
                purpose: Purpose::Container,
                then: Then::Nothing,
            })
        }
    }
}

/// The origins of the saved logins of the unlocked stores (see `refresh_list`); empty
/// while locked. Only origins are kept for this, never user names.
pub(in crate::shell) fn saved_origins(s: &Shell) -> Vec<String> {
    s.passwords
        .origins
        .iter()
        .map(|(_, origin)| origin.to_string())
        .collect()
}
