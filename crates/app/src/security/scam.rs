//! The scam protections the user can turn off (Settings, Security, "Scam protection";
//! `docs/adr/0033-scam-prevention.md`). Each is decided in the browser process from
//! local data; none sends anything anywhere. The threat lists are filter lists of their
//! own and have their switches there.

use serde::{Deserialize, Serialize};

/// The user's scam-protection choices, kept in `settings.json` as `scam`. All on unless
/// the user turns one off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "ScamChoices"))]
#[serde(default, deny_unknown_fields)]
pub struct Choices {
    /// Warn when a saved password is typed or sent on another site (`reuse`).
    pub password_reuse: bool,
    /// Remove commands that pages put on the clipboard to have them run, when they
    /// hide what they do (`clickfix`).
    pub clipboard_commands: bool,
    /// Stop addresses that imitate a site the user uses (`lookalike`).
    pub lookalikes: bool,
    /// Stop pages that flood the user with dialogs or ask again for what the user
    /// refused (`flood`).
    pub dialog_floods: bool,
    /// Mark downloads that are programs in disguise (`disguise`).
    pub disguised_downloads: bool,
}

/// What a warning is about; the UI page draws each kind's actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    /// A saved password was typed on another site.
    PasswordTyped,
    /// A saved password was submitted to another site.
    PasswordSent,
    /// A page put a disguised command on the clipboard, and the browser removed it.
    ClipboardCommand,
    /// The browser stopped an address that imitates a site the user uses.
    Lookalike,
    /// The browser stopped an address that a threat list the user turned on names.
    ThreatList,
    /// A page showed too many dialogs in a short time; its further ones are not shown.
    DialogFlood,
}

/// The user's answer to a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum WarningAnswer {
    /// The user knows; for a password, the pair of sites does not warn again this
    /// session.
    Dismiss,
    /// Close the tab the warning is about.
    CloseTab,
    /// Leave the browser's page in place of a stopped address: back, or close a tab
    /// that has nowhere to go back to.
    GoBack,
    /// Load the stopped address anyway; it is allowed in that tab until the browser
    /// closes.
    Continue,
    /// Go to the site the stopped address imitates.
    GoTo,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            password_reuse: true,
            clipboard_commands: true,
            lookalikes: true,
            dialog_floods: true,
            disguised_downloads: true,
        }
    }
}
