//! Whether the default session's cookies are encrypted with a key from the system's
//! keyring (Linux).
//!
//! Chromium encrypts the cookie values it writes to the profile (`Default/Cookies`)
//! with a key it keeps in the desktop's keyring: the Secret Service
//! (`org.freedesktop.secrets`, values tagged `v11`), or KWallet on KDE. When that
//! service cannot be reached it still starts, and encrypts with a fixed key that is
//! the same for every Chromium (values tagged `v10`), which any program can undo. CEF
//! 158 behaved so on a throwaway profile: `v11` with a Secret Service on the session
//! bus (Hyprland, and with no desktop named), `v10` without a session bus, also when
//! `--password-store=gnome-libsecret` was given (`docs/security/threat-model.md`,
//! "Cookies of the default session"). Chromium does
//! not tell its embedder which key it used, so the browser looks for the service the
//! way Chromium chooses it, before CEF starts, and says when it is missing.
//!
//! The key is the same for every request context of the browser process, so protected
//! containers at the "Passwords" level, which keep their cookies on disk, get the same
//! protection as the default session; at the other levels cookies stay in memory and
//! are sealed by the browser itself (ADR 0025).
//!
//! The decisions are pure: the caller passes the environment and the lookup of the names
//! on the session bus, which [`check`] runs on a thread of its own so that a bus that
//! never answers cannot hold up the start.

use std::sync::mpsc;
use std::time::Duration;

/// The D-Bus name of the service Chromium keeps the cookie key in on this desktop, as
/// Chromium chooses it (`base::nix::GetDesktopEnvironment` and `os_crypt`'s backend
/// selection): KWallet of the session's version on KDE, the Secret Service elsewhere.
/// `lookup` reads the environment. The KDE rule follows Chromium's sources; it was not
/// observed on a KDE session.
pub fn keyring_service(lookup: impl Fn(&str) -> Option<String>) -> &'static str {
    let kde = lookup("XDG_CURRENT_DESKTOP")
        .is_some_and(|desktops| desktops.split(':').any(|d| d.trim() == "KDE"));
    if !kde {
        return SECRET_SERVICE;
    }
    match lookup("KDE_SESSION_VERSION").as_deref().map(str::trim) {
        Some("6") => "org.kde.kwalletd6",
        Some("5") => "org.kde.kwalletd5",
        _ => "org.kde.kwalletd",
    }
}

/// The Secret Service's name on the session bus (freedesktop.org Secret Service API).
pub const SECRET_SERVICE: &str = "org.freedesktop.secrets";

/// The warning to give when `service` is not on the session bus, neither running nor
/// activatable: `names` are the bus's names of both kinds, or why the bus could not be
/// asked. `None` when the service is there.
pub fn missing_keyring_warning(service: &str, names: Result<&[String], &str>) -> Option<String> {
    let why = match names {
        Ok(names) if names.iter().any(|n| n == service) => return None,
        Ok(_) => format!("{service} is not available on the session bus"),
        Err(e) => format!("the session bus cannot be reached ({e})"),
    };
    Some(format!(
        "the default session's cookies are not protected by a system keyring: {why}, so \
         Chromium encrypts them with a fixed key that any program can undo; only \
         protected containers at the Cookies or Everything level keep their cookies \
         sealed"
    ))
}

/// How long the start waits for the session bus's names. Connecting to the bus and
/// asking it twice are local round trips, expected to take a few milliseconds even on a
/// busy machine (an estimate; not measured); half a second leaves a wide margin while a
/// bus that never answers delays the start by no more than a pause the user barely
/// notices.
pub const DEADLINE: Duration = Duration::from_millis(500);

/// What [`check`] found out about the keyring that holds the cookie key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// The service is on the session bus, running or activatable.
    Protected,
    /// It is not, or the bus cannot be reached: the warning to give (see
    /// [`missing_keyring_warning`]).
    Unprotected(String),
    /// The bus did not answer in time, or the lookup failed to run: whether the cookies
    /// are protected is unknown. The warning to give.
    Unchecked(String),
}

/// Looks for `service` among the session bus's names, which `names` returns (running
/// and activatable, or why the bus could not be asked), waiting at most `deadline`.
/// `names` runs on a thread of its own; when the deadline passes first, the thread is
/// left to finish or block on its own and the result is [`Finding::Unchecked`].
pub fn check(
    service: &'static str,
    deadline: Duration,
    names: impl FnOnce() -> Result<Vec<String>, String> + Send + 'static,
) -> Finding {
    let unchecked = |why: String| {
        Finding::Unchecked(format!(
            "whether the default session's cookies are protected by a system keyring could \
             not be checked: {why}; the browser starts without knowing"
        ))
    };
    let (sender, receiver) = mpsc::channel();
    let started = std::thread::Builder::new()
        .name("keyring-check".into())
        .spawn(move || {
            // The receiver is gone when the deadline passed; nothing waits for this.
            let _ = sender.send(names());
        });
    if let Err(e) = started {
        return unchecked(format!("cannot start a thread to ask the session bus: {e}"));
    }
    match receiver.recv_timeout(deadline) {
        Ok(names) => {
            match missing_keyring_warning(service, names.as_deref().map_err(String::as_str)) {
                None => Finding::Protected,
                Some(warning) => Finding::Unprotected(warning),
            }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => unchecked(format!(
            "the session bus did not answer within {} ms",
            deadline.as_millis()
        )),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            unchecked("asking the session bus failed".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn kde_sessions_use_kwallet_of_their_version_and_every_other_desktop_the_secret_service() {
        for (pairs, service) in [
            (&[][..], SECRET_SERVICE),
            (&[("XDG_CURRENT_DESKTOP", "GNOME")][..], SECRET_SERVICE),
            (&[("XDG_CURRENT_DESKTOP", "Hyprland")][..], SECRET_SERVICE),
            (
                &[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")][..],
                SECRET_SERVICE,
            ),
            // Only the whole name counts.
            (&[("XDG_CURRENT_DESKTOP", "KDE-like")][..], SECRET_SERVICE),
            (
                &[("XDG_CURRENT_DESKTOP", "KDE"), ("KDE_SESSION_VERSION", "6")][..],
                "org.kde.kwalletd6",
            ),
            (
                &[
                    ("XDG_CURRENT_DESKTOP", "foo:KDE"),
                    ("KDE_SESSION_VERSION", "5"),
                ][..],
                "org.kde.kwalletd5",
            ),
            (&[("XDG_CURRENT_DESKTOP", "KDE")][..], "org.kde.kwalletd"),
            (
                &[("XDG_CURRENT_DESKTOP", "KDE"), ("KDE_SESSION_VERSION", "4")][..],
                "org.kde.kwalletd",
            ),
            // The version alone does not make a KDE session.
            (&[("KDE_SESSION_VERSION", "6")][..], SECRET_SERVICE),
        ] {
            let pairs: &'static [(&'static str, &'static str)] = pairs;
            assert_eq!(keyring_service(env(pairs)), service, "{pairs:?}");
        }
    }

    #[test]
    fn a_keyring_on_the_bus_running_or_activatable_means_no_warning() {
        let names = vec![
            "org.freedesktop.DBus".to_string(),
            ":1.44".to_string(),
            SECRET_SERVICE.to_string(),
        ];
        assert_eq!(missing_keyring_warning(SECRET_SERVICE, Ok(&names)), None);
        let kde = vec!["org.kde.kwalletd6".to_string()];
        assert_eq!(missing_keyring_warning("org.kde.kwalletd6", Ok(&kde)), None);
    }

    #[test]
    fn a_missing_keyring_or_bus_is_warned_about() {
        // The Secret Service of another desktop does not help KWallet's users.
        let names = vec![SECRET_SERVICE.to_string(), "org.kde.kwalletd5".to_string()];
        let warning = missing_keyring_warning("org.kde.kwalletd6", Ok(&names)).unwrap();
        assert!(
            warning.contains("org.kde.kwalletd6 is not available"),
            "{warning}"
        );
        // A name that only starts like it is another name.
        let names = vec![format!("{SECRET_SERVICE}.x")];
        assert!(missing_keyring_warning(SECRET_SERVICE, Ok(&names)).is_some());
        assert!(missing_keyring_warning(SECRET_SERVICE, Ok(&[])).is_some());
        let warning = missing_keyring_warning(SECRET_SERVICE, Err("no such file")).unwrap();
        assert!(
            warning.starts_with("the default session's cookies are not protected")
                && warning.contains("session bus cannot be reached (no such file)")
                && warning.contains("protected containers"),
            "{warning}"
        );
    }

    #[test]
    fn a_bus_that_does_not_answer_in_time_leaves_the_keyring_unchecked() {
        // The lookup blocks until the test ends, long after the deadline.
        let (keep, blocked) = mpsc::channel::<()>();
        let finding = check(SECRET_SERVICE, Duration::from_millis(20), move || {
            let _ = blocked.recv();
            Ok(vec![SECRET_SERVICE.to_string()])
        });
        let Finding::Unchecked(warning) = finding else {
            panic!("{finding:?}");
        };
        assert!(
            warning.contains("could not be checked")
                && warning.contains("did not answer within 20 ms")
                && !warning.contains("not protected"),
            "{warning}"
        );
        drop(keep);
    }

    #[test]
    fn an_answer_in_time_decides_whether_the_cookies_are_protected() {
        let deadline = Duration::from_secs(30);
        let found = check(SECRET_SERVICE, deadline, || {
            Ok(vec![":1.2".to_string(), SECRET_SERVICE.to_string()])
        });
        assert_eq!(found, Finding::Protected);
        let missing = check(SECRET_SERVICE, deadline, || Ok(vec![":1.2".to_string()]));
        assert!(
            matches!(&missing, Finding::Unprotected(w) if w.contains("not available")),
            "{missing:?}"
        );
        let no_bus = check(SECRET_SERVICE, deadline, || Err("refused".to_string()));
        assert!(
            matches!(&no_bus, Finding::Unprotected(w) if w.contains("cannot be reached (refused)")),
            "{no_bus:?}"
        );
    }
}
