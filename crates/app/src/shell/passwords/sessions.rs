//! The open tabs of earlier runs, sealed to the Passwords keyring
//! (`workspace::saved_session`): the vault's thread opens them; the answer comes back
//! to a callback on the UI thread (`session_restore`).

use super::*;
use crate::workspace::saved_session::SavedSession;
use std::path::PathBuf;

/// The sessions that opened, and those that did not with why, by file.
pub(in crate::shell) type Opened = (Vec<(PathBuf, SavedSession)>, Vec<(PathBuf, String)>);

/// What runs once the waiting sessions were opened.
pub(in crate::shell) type SessionsDone = Box<dyn FnOnce(Result<Opened, Failure>)>;

/// Opens the sessions of earlier runs with the Passwords keyring `keyring`, which must
/// be unlocked, then runs `then`.
pub(in crate::shell) fn open_sessions(
    keyring: KeyringId,
    then: SessionsDone,
) -> Result<(), String> {
    let op = next_op(After::Sessions { then, opened: None });
    keys::submit(Job::OpenSessions { op, keyring }).inspect_err(|_| {
        with_shell(|s| s.passwords.afters.remove(&op));
    })
}

/// The opened sessions arrived: kept until the operation's end hands them over.
pub(super) fn sessions_arrived(op: u32, arrived: Opened) {
    with_shell(|s| {
        if let Some(After::Sessions { opened, .. }) = s.passwords.afters.get_mut(&op) {
            *opened = Some(arrived);
        }
    });
}

/// The Passwords keyring and whether it is unlocked; `None` when the profile has none.
pub(in crate::shell) fn passwords_keyring_of(s: &Shell) -> Option<(KeyringId, bool)> {
    s.passwords.passwords.map(|id| (id, is_unlocked(s, id)))
}

/// The operation ended: `then` gets the sessions, or why they could not be opened.
pub(super) fn sessions_done(
    then: SessionsDone,
    opened: Option<Opened>,
    result: Result<(), Failure>,
) {
    then(result.and_then(|()| {
        opened.ok_or_else(|| Failure::Other("the vault did not answer with the sessions".into()))
    }));
}
