//! Browser commands, as sent by the UI page or produced by keyboard shortcuts.

use crate::tabs::TabId;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Persistent query: the UI receives every state change through it.
    Subscribe,
    NewTab,
    /// Opens `url` (already a URL, not address-bar input) in a new tab.
    OpenTab {
        url: String,
    },
    CloseTab {
        id: Option<TabId>,
    },
    Activate {
        id: TabId,
    },
    /// Moves a tab to just before `before`, or to the end of the list when it is `None`.
    MoveTab {
        id: TabId,
        before: Option<TabId>,
    },
    /// Pins a tab (listed above the other tabs) or unpins it.
    SetPinned {
        id: TabId,
        pinned: bool,
    },
    NextTab,
    PreviousTab,
    /// Raw address-bar input; resolved by `omnibox::resolve`.
    Navigate {
        input: String,
    },
    Back,
    Forward,
    Reload,
    Stop,
    /// Loads the search engine's start page (`omnibox::HOME_URL`) in the active tab.
    Home,
    FocusAddressBar,
}

/// Parses a UI request. Unknown or malformed commands are errors, never ignored.
pub fn parse(request: &str) -> Result<Command, String> {
    serde_json::from_str(request).map_err(|e| format!("invalid command {request:?}: {e}"))
}

// Windows virtual-key codes, which CEF reports on every platform.
const VK_TAB: i32 = 0x09;
const VK_LEFT: i32 = 0x25;
const VK_RIGHT: i32 = 0x27;
const VK_L: i32 = 0x4C;
const VK_R: i32 = 0x52;
const VK_T: i32 = 0x54;
const VK_W: i32 = 0x57;
const VK_F5: i32 = 0x74;

// CEF event flags.
const SHIFT: u32 = 1 << 1;
const CONTROL: u32 = 1 << 2;
const ALT: u32 = 1 << 3;

/// Maps a raw key-down event to a browser shortcut.
pub fn shortcut(key_code: i32, modifiers: u32) -> Option<Command> {
    let mods = modifiers & (SHIFT | CONTROL | ALT);
    match (mods, key_code) {
        (CONTROL, VK_T) => Some(Command::NewTab),
        (CONTROL, VK_W) => Some(Command::CloseTab { id: None }),
        (CONTROL, VK_L) => Some(Command::FocusAddressBar),
        (CONTROL, VK_R) | (0, VK_F5) => Some(Command::Reload),
        (CONTROL, VK_TAB) => Some(Command::NextTab),
        (m, VK_TAB) if m == CONTROL | SHIFT => Some(Command::PreviousTab),
        (ALT, VK_LEFT) => Some(Command::Back),
        (ALT, VK_RIGHT) => Some(Command::Forward),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ui_commands() {
        assert_eq!(parse(r#"{"cmd":"subscribe"}"#), Ok(Command::Subscribe));
        assert_eq!(
            parse(r#"{"cmd":"activate","id":3}"#),
            Ok(Command::Activate { id: 3 })
        );
        assert_eq!(
            parse(r#"{"cmd":"close_tab","id":null}"#),
            Ok(Command::CloseTab { id: None })
        );
        assert_eq!(
            parse(r#"{"cmd":"navigate","input":"example.org"}"#),
            Ok(Command::Navigate {
                input: "example.org".into()
            })
        );
    }

    #[test]
    fn rejects_unknown_and_malformed_commands() {
        assert!(parse(r#"{"cmd":"format_disk"}"#).is_err());
        assert!(parse(r#"{"cmd":"activate"}"#).is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn set_pinned_requires_a_boolean_flag() {
        assert_eq!(
            parse(r#"{"cmd":"set_pinned","id":2,"pinned":true}"#),
            Ok(Command::SetPinned {
                id: 2,
                pinned: true
            })
        );
        assert!(parse(r#"{"cmd":"set_pinned","id":2}"#).is_err());
        assert!(parse(r#"{"cmd":"set_pinned","id":2,"pinned":"yes"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_pinned","id":2,"pinned":1}"#).is_err());
    }

    #[test]
    fn maps_shortcuts() {
        assert_eq!(shortcut(VK_T, CONTROL), Some(Command::NewTab));
        assert_eq!(
            shortcut(VK_W, CONTROL),
            Some(Command::CloseTab { id: None })
        );
        assert_eq!(
            shortcut(VK_TAB, CONTROL | SHIFT),
            Some(Command::PreviousTab)
        );
        assert_eq!(shortcut(VK_F5, 0), Some(Command::Reload));
        assert_eq!(shortcut(VK_LEFT, ALT), Some(Command::Back));
    }

    #[test]
    fn ignores_unrelated_keys_and_extra_modifiers() {
        assert_eq!(shortcut(VK_T, 0), None);
        assert_eq!(shortcut(VK_T, CONTROL | SHIFT), None);
        assert_eq!(shortcut(0x41, CONTROL), None);
    }

    #[test]
    fn ignores_non_modifier_flags() {
        // Caps lock (bit 0) must not break shortcuts.
        assert_eq!(shortcut(VK_T, CONTROL | 1), Some(Command::NewTab));
    }
}
