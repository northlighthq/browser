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

pub(super) fn refresh_list() {
    let stores = with_shell(|s| {
        if !s.passwords.logins_open {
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
        let op = next_op(After::List);
        submit(Job::Logins {
            op,
            store,
            job: LoginJob::List,
        });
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
        message: p.message.clone(),
    }
}

/// Runs an action of the settings' "Passwords & keys" section. A card it opens hangs from
/// `anchor`, the row of the settings it came from (in the UI page's document).
pub(in crate::shell) fn run_settings(
    action: PasswordsAction,
    anchor: Option<(i32, i32, i32, i32)>,
) -> Result<(), String> {
    let anchor = match anchor {
        Some(rect) => {
            let row = ui_area(rect)?;
            with_shell(|s| {
                let origin = area_in_window(s, &View::from(s.ui_view.as_ref()?));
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
    let open = |goal: Goal| open_vault_at(goal, Opening::New(anchor));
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
        PasswordsAction::NewProtectedContainer { protection } => {
            with_shell(|s| s.passwords.new_protection = protection.unwrap_or_default());
            open(Goal::Create {
                purpose: Purpose::Container,
                then: Then::Nothing,
            })
        }
    }
}
