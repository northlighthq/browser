//! Files about installed plugins sealed under the Passwords keyring
//! (`plugins::install::seal`): the plugin-set seal and each plugin's sensitive grants.
//! The vault's thread seals and opens them; the answer comes back to a callback on the
//! UI thread.

// Only installed plugins (Linux) seal files; elsewhere this code is built but not called.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use super::*;
use crate::passwords::keys::{Plain, PluginFile};

/// What runs once a plugin file was sealed (`Ok(None)`) or opened (`Ok(Some(_))`, or
/// `Ok(None)` when there is no such file).
pub(in crate::shell) type PluginFileDone = Box<dyn FnOnce(Result<Option<Plain>, Failure>)>;

/// The Passwords keyring and whether it is unlocked; `None` when the profile has none.
pub(in crate::shell) fn passwords_keyring() -> Option<(KeyringId, bool)> {
    with_shell(|s| s.passwords.passwords.map(|id| (id, is_unlocked(s, id))))
}

/// Seals `plain` as `file` under the Passwords keyring, then runs `then`.
pub(in crate::shell) fn seal_plugin_file(
    file: PluginFile,
    plain: Plain,
    then: PluginFileDone,
) -> Result<(), String> {
    let op = next_op(After::PluginFile { then, plain: None });
    keys::submit(Job::SealPluginFile { op, file, plain }).inspect_err(|_| {
        with_shell(|s| s.passwords.afters.remove(&op));
    })
}

/// Opens `file` under the Passwords keyring, then runs `then` with what it held.
pub(in crate::shell) fn open_plugin_file(
    file: PluginFile,
    then: PluginFileDone,
) -> Result<(), String> {
    let op = next_op(After::PluginFile { then, plain: None });
    keys::submit(Job::OpenPluginFile { op, file }).inspect_err(|_| {
        with_shell(|s| s.passwords.afters.remove(&op));
    })
}

/// Asks for the Passwords keyring to be unlocked, then runs `then`. Fails when the
/// profile has no Passwords keyring.
pub(in crate::shell) fn unlock_passwords_then(
    w: WindowId,
    then: Box<dyn FnOnce()>,
) -> Result<(), String> {
    let (keyring, _) = passwords_keyring().ok_or("the profile has no Passwords keyring")?;
    open_vault(
        w,
        Goal::Unlock {
            keyring,
            then: Then::Run(then),
        },
    )
}

/// An opened plugin file arrived: kept until the operation's end hands it over.
pub(super) fn plugin_file_arrived(op: u32, opened: Option<Plain>) {
    with_shell(|s| {
        if let Some(After::PluginFile { plain, .. }) = s.passwords.afters.get_mut(&op) {
            *plain = opened;
        }
    });
}
