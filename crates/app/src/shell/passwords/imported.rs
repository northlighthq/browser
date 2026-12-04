//! Logins imported from another browser (`shell::import`), sealed into the Passwords
//! keyring like any saved login. The vault's thread adds them in one write and answers
//! with what it did; the answer comes back to a callback on the UI thread.

use super::*;
use crate::passwords::keys::{ImportCounts, ImportedLogin};

/// What runs once imported logins were sealed, or why they were not.
pub(in crate::shell) type ImportDone = Box<dyn FnOnce(Result<ImportCounts, Failure>)>;

/// Seals `logins` into the Passwords keyring's own logins, then runs `then`. The keyring
/// must be unlocked (`unlock_passwords_then`); a locked one ends with
/// `Failure::Locked`.
pub(in crate::shell) fn import_logins(
    logins: Vec<ImportedLogin>,
    then: ImportDone,
) -> Result<(), String> {
    let (keyring, _) = passwords_keyring().ok_or("the profile has no Passwords keyring")?;
    let op = next_op(After::Import(then));
    keys::submit(Job::Logins {
        op,
        store: StoreRef {
            keyring,
            scope: Scope::Main,
        },
        job: LoginJob::Import {
            logins,
            now: unix_now(),
        },
    })
    .inspect_err(|_| {
        with_shell(|s| s.passwords.afters.remove(&op));
    })
}

/// The vault answered import `op`: its callback runs, and the operation's `Done` then
/// refreshes the list of logins.
pub(super) fn logins_imported(op: u32, counts: ImportCounts) {
    let then = with_shell(|s| match s.passwords.afters.remove(&op) {
        Some(After::Import(then)) => {
            s.passwords.afters.insert(op, After::Quiet);
            Some(then)
        }
        other => {
            if let Some(other) = other {
                s.passwords.afters.insert(op, other);
            }
            None
        }
    });
    if let Some(then) = then {
        then(Ok(counts));
    }
}
