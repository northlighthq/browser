//! Whether a profile syncs with an account, as far as its own settings file says, so
//! that the offer to remove imported secrets from it can warn that sync may bring them
//! back (or remove them on the user's other devices too).
//!
//! Only a few named preferences are looked at, and only whether they are set: no
//! account name, address or identifier leaves this module. The files are input from
//! another program, and anything malformed or of an unexpected type counts as "not
//! seen"; the caller then shows the general caveat, never a reassurance.

use crate::firefox::prefs::{self, Pref};
use crate::sources::{Family, Profile};
use crate::{Error, db};
use serde_json::Value;
use std::collections::BTreeMap;

/// What a profile's settings say about syncing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncState {
    /// Sync with an account is turned on.
    On,
    /// Signed in to an account without sync turned on; Chromium can still keep
    /// passwords in that account ("Login Data For Account") and download them again.
    SignedIn,
    /// Nothing in the settings says so. Sync may still be on in a way not recognised
    /// here (another browser's own sync service, a newer format).
    NotSeen,
}

/// The state a Chromium `Preferences` file (JSON) gives.
///
/// Preference names, from Chromium's `components/signin/public/base/signin_pref_names.cc`
/// and `components/sync/base/pref_names.h`, and Brave's
/// `components/brave_sync/brave_sync_prefs.cc`:
/// - `google.services.account_id`: the primary account; set while signed in.
/// - `google.services.consented_to_sync` and `sync.has_setup_completed`: sync was
///   turned on for that account. Either can outlive a sign-out, so both count only
///   with an account.
/// - `brave_sync_v2.seed`: Brave Sync's own chain (no Google account).
pub fn chromium(text: &str) -> SyncState {
    let Ok(prefs) = serde_json::from_str::<Value>(text) else {
        return SyncState::NotSeen;
    };
    let text_set = |pointer: &str| {
        prefs
            .pointer(pointer)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    };
    let flag = |pointer: &str| prefs.pointer(pointer).and_then(Value::as_bool) == Some(true);
    if text_set("/brave_sync_v2/seed") {
        return SyncState::On;
    }
    if !text_set("/google/services/account_id") {
        return SyncState::NotSeen;
    }
    if flag("/google/services/consented_to_sync") || flag("/sync/has_setup_completed") {
        SyncState::On
    } else {
        SyncState::SignedIn
    }
}

/// The state a Firefox profile's `prefs.js` gives: `services.sync.username` names the
/// Mozilla account sync runs with, and is cleared when the user disconnects it.
pub fn firefox(prefs: &BTreeMap<String, Pref>) -> SyncState {
    match prefs.get("services.sync.username") {
        Some(Pref::Text(name)) if !name.trim().is_empty() => SyncState::On,
        _ => SyncState::NotSeen,
    }
}

/// Reads the settings file of `profile` (`Preferences` or `prefs.js`) for its sync
/// state. A missing file is `NotSeen`; one that cannot be read is an error.
pub fn of_profile(profile: &Profile) -> Result<SyncState, Error> {
    let (name, label) = match profile.browser.family {
        Family::Chromium => ("Preferences", "the preferences file"),
        Family::Firefox => ("prefs.js", "prefs.js"),
    };
    let path = profile.dir.join(name);
    if !path.exists() {
        return Ok(SyncState::NotSeen);
    }
    let bytes = db::read_file(&path, label)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(match profile.browser.family {
        Family::Chromium => chromium(&text),
        Family::Firefox => firefox(&prefs::parse_prefs(&text)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_sync_needs_an_account_and_its_consent() {
        let on = r#"{"google":{"services":{"account_id":"1234","consented_to_sync":true}}}"#;
        assert_eq!(chromium(on), SyncState::On);
        let setup = r#"{"google":{"services":{"account_id":"1234"}},
            "sync":{"has_setup_completed":true}}"#;
        assert_eq!(chromium(setup), SyncState::On);
        let signed_in = r#"{"google":{"services":{"account_id":"1234",
            "consented_to_sync":false}},"sync":{"has_setup_completed":false}}"#;
        assert_eq!(chromium(signed_in), SyncState::SignedIn);
        // Left behind by a sign-out: no account, so no sync.
        let stale = r#"{"google":{"services":{"account_id":"","consented_to_sync":true}},
            "sync":{"has_setup_completed":true}}"#;
        assert_eq!(chromium(stale), SyncState::NotSeen);
        assert_eq!(chromium("{}"), SyncState::NotSeen);
    }

    #[test]
    fn brave_sync_is_its_seed() {
        assert_eq!(
            chromium(r#"{"brave_sync_v2":{"seed":"djEw..."}}"#),
            SyncState::On
        );
        assert_eq!(
            chromium(r#"{"brave_sync_v2":{"seed":""}}"#),
            SyncState::NotSeen
        );
        // The deprecated preferences Brave removes no longer mean anything.
        assert_eq!(
            chromium(r#"{"brave_sync":{"enabled":true,"seed":"x"}}"#),
            SyncState::NotSeen
        );
    }

    #[test]
    fn odd_chromium_preferences_are_not_seen_as_sync() {
        for text in [
            "",
            "not json",
            "[]",
            "null",
            r#"{"google":"services"}"#,
            // Flattened names are not how Chromium writes its preferences.
            r#"{"google.services.account_id":"1","google.services.consented_to_sync":true}"#,
            // Values of the wrong type.
            r#"{"google":{"services":{"account_id":1234,"consented_to_sync":true}}}"#,
            r#"{"google":{"services":{"account_id":["1"],"consented_to_sync":true}}}"#,
            r#"{"google":{"services":{"account_id":"   ","consented_to_sync":true}}}"#,
            r#"{"brave_sync_v2":{"seed":true}}"#,
            r#"{"brave_sync_v2":{"seed":{"a":"b"}}}"#,
            // Truncated in the middle of the account.
            r#"{"google":{"services":{"account_id":"1234","consented_to_sync":tr"#,
        ] {
            assert_eq!(chromium(text), SyncState::NotSeen, "{text}");
        }
        // A string "true" is not a flag: signed in, but sync is not said to be on.
        assert_eq!(
            chromium(r#"{"google":{"services":{"account_id":"1","consented_to_sync":"true"}}}"#),
            SyncState::SignedIn
        );
        // Nested deeper than the JSON reader allows: refused, not a crash.
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert_eq!(chromium(&deep), SyncState::NotSeen);
    }

    #[test]
    fn firefox_sync_is_its_account_name() {
        let on = prefs::parse_prefs(r#"user_pref("services.sync.username", "a@example.test");"#);
        assert_eq!(firefox(&on), SyncState::On);
        for text in [
            "",
            r#"user_pref("services.sync.username", "");"#,
            r#"user_pref("services.sync.username", "  ");"#,
            r#"user_pref("services.sync.username", true);"#,
            r#"user_pref("services.sync.username", 1);"#,
            r#"// user_pref("services.sync.username", "a@example.test");"#,
            r#"user_pref("services.sync.username", "a@example.test""#,
            r#"user_pref("Services.Sync.Username", "a@example.test");"#,
            r#"user_pref("services.sync.username.x", "a@example.test");"#,
            r#"user_pref("identity.fxaccounts.account.device.name", "laptop");"#,
        ] {
            assert_eq!(
                firefox(&prefs::parse_prefs(text)),
                SyncState::NotSeen,
                "{text}"
            );
        }
        // The last line wins, as when Firefox reads the file: a later clear disconnects.
        let cleared = prefs::parse_prefs(
            "user_pref(\"services.sync.username\", \"a@example.test\");\n\
             user_pref(\"services.sync.username\", \"\");",
        );
        assert_eq!(firefox(&cleared), SyncState::NotSeen);
    }

    #[test]
    fn a_profile_without_a_settings_file_is_not_seen_and_a_link_is_refused() {
        use crate::sources::{BROWSERS, Install};
        let dir = crate::db::tests::temp_dir("sync");
        let profile = |id: &str| Profile {
            browser: BROWSERS.iter().find(|b| b.id == id).unwrap(),
            install: Install::System,
            root: dir.clone(),
            dir: dir.clone(),
            name: String::new(),
        };
        assert_eq!(of_profile(&profile("chrome")).unwrap(), SyncState::NotSeen);
        std::fs::write(
            dir.join("prefs.js"),
            r#"user_pref("services.sync.username", "a@example.test");"#,
        )
        .unwrap();
        assert_eq!(of_profile(&profile("firefox")).unwrap(), SyncState::On);
        // A link is not followed: an error, which the browser reports.
        std::os::unix::fs::symlink(dir.join("prefs.js"), dir.join("Preferences")).unwrap();
        assert!(of_profile(&profile("chrome")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
