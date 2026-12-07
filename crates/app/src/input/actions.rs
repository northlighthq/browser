//! Actions: the browser operations a hotkey, a gesture or a menu entry can be bound to,
//! by stable name.
//!
//! A binding is stored in the profile (`settings.json`), which other programs can
//! write, so it names an action from this closed list, never a `Command` with
//! arguments: a stored binding cannot navigate somewhere, change the download folder
//! or carry any other value. Every binding surface (the keymap, sidebar gestures,
//! menus built from data) refers to actions by these names.

use crate::ui::commands::Command;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Action {
    NewTab,
    /// Opens a new window with a new tab.
    NewWindow,
    /// Closes every window and ends the browser.
    Quit,
    /// Opens a tab in a new private session (see `session`).
    NewPrivateTab,
    CloseTab,
    ReopenClosedTab,
    NextTab,
    PreviousTab,
    Back,
    Forward,
    Reload,
    /// Reloads the page and everything it loads from the network, never from the cache.
    ReloadBypassingCache,
    Stop,
    Home,
    FocusAddressBar,
    FocusFind,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    NewWorkspace,
    #[serde(rename = "switch_workspace_1")]
    SwitchWorkspace1,
    #[serde(rename = "switch_workspace_2")]
    SwitchWorkspace2,
    #[serde(rename = "switch_workspace_3")]
    SwitchWorkspace3,
    #[serde(rename = "switch_workspace_4")]
    SwitchWorkspace4,
    #[serde(rename = "switch_workspace_5")]
    SwitchWorkspace5,
    #[serde(rename = "switch_workspace_6")]
    SwitchWorkspace6,
    #[serde(rename = "switch_workspace_7")]
    SwitchWorkspace7,
    #[serde(rename = "switch_workspace_8")]
    SwitchWorkspace8,
    #[serde(rename = "switch_workspace_9")]
    SwitchWorkspace9,
    CloseSplit,
    ToggleCompact,
    OpenSettings,
    /// Opens the clipboard's text in a new tab if it is an `http` or `https` URL,
    /// otherwise a blank tab (see `omnibox::clipboard_url`).
    OpenTabFromClipboard,
    /// Opens or closes the active tab's developer tools (throwaway profiles only).
    ToggleDevTools,
    /// Shows the containers to open a new tab in, beside the new tab row.
    NewContainerTab,
    /// Locks every keyring; protected containers' tabs are saved sealed and closed. No
    /// chord by default.
    LockEverything,
    /// Prints the active tab's page: saves it as a PDF in the download folder.
    Print,
    /// Opens the history sheet in the sidebar.
    ShowHistory,
    /// Opens the downloads sheet in the sidebar.
    ShowDownloads,
    #[serde(rename = "select_tab_1")]
    SelectTab1,
    #[serde(rename = "select_tab_2")]
    SelectTab2,
    #[serde(rename = "select_tab_3")]
    SelectTab3,
    #[serde(rename = "select_tab_4")]
    SelectTab4,
    #[serde(rename = "select_tab_5")]
    SelectTab5,
    #[serde(rename = "select_tab_6")]
    SelectTab6,
    #[serde(rename = "select_tab_7")]
    SelectTab7,
    #[serde(rename = "select_tab_8")]
    SelectTab8,
    /// Shows the last tab of the workspace on screen.
    SelectLastTab,
    /// Shows the next match of the find bar's text, opening the find bar if it is closed.
    FindNext,
    /// Shows the previous match of the find bar's text, opening it if it is closed.
    FindPrevious,
    /// Saves the shown page in the download folder (see `saved_page`).
    SavePage,
    /// Bookmarks the shown page and opens its bookmark card, where it is filed or
    /// removed. The stable name is older than the card.
    ToggleBookmark,
    /// Makes the window fill the screen, or gives it back its size; the browser's
    /// interface stays. A page that has the window gives it back instead.
    ToggleFullscreen,
    /// Shows the tab search sheet: every tab of the window, in every workspace.
    SearchTabs,
    /// Moves the keyboard focus to the next region of the window (see `regions`).
    FocusNextRegion,
    /// Moves the keyboard focus to the previous region of the window.
    FocusPreviousRegion,
    /// Turns caret browsing on (after asking, see `caret`) or off.
    ToggleCaretBrowsing,
    /// Labels everything that can be clicked in the page and the interface, to be
    /// chosen by typing its label (see `hints`).
    ShowHints,
    /// The same, but a chosen link opens in a new tab.
    ShowHintsNewTab,
    /// Scrolls the page a line down (see `vim`).
    ScrollDown,
    /// Scrolls the page a line up.
    ScrollUp,
    /// Scrolls the page half its height down.
    ScrollHalfPageDown,
    /// Scrolls the page half its height up.
    ScrollHalfPageUp,
    /// Scrolls to the top of the page.
    ScrollToTop,
    /// Scrolls to the bottom of the page.
    ScrollToBottom,
    /// Vim mode's insert mode: keys go to the page until Escape.
    PassKeysToPage,
    /// Puts the shown tab (or the selected tabs) in a new group, ready to be named. No
    /// chord by default.
    GroupTab,
    /// Collapses the shown tab's group, or expands it. No chord by default.
    ToggleGroup,
    /// Opens a new tab in the shown tab's group. No chord by default.
    NewTabInGroup,
}

impl Action {
    /// Every action, in the order the settings list them.
    pub const ALL: [Action; 69] = [
        Action::NewTab,
        Action::NewPrivateTab,
        Action::CloseTab,
        Action::ReopenClosedTab,
        Action::NextTab,
        Action::PreviousTab,
        Action::Back,
        Action::Forward,
        Action::Reload,
        Action::ReloadBypassingCache,
        Action::Stop,
        Action::Home,
        Action::FocusAddressBar,
        Action::FocusFind,
        Action::ZoomIn,
        Action::ZoomOut,
        Action::ZoomReset,
        Action::NewWorkspace,
        Action::SwitchWorkspace1,
        Action::SwitchWorkspace2,
        Action::SwitchWorkspace3,
        Action::SwitchWorkspace4,
        Action::SwitchWorkspace5,
        Action::SwitchWorkspace6,
        Action::SwitchWorkspace7,
        Action::SwitchWorkspace8,
        Action::SwitchWorkspace9,
        Action::CloseSplit,
        Action::ToggleCompact,
        Action::OpenSettings,
        Action::OpenTabFromClipboard,
        Action::ToggleDevTools,
        Action::NewContainerTab,
        Action::LockEverything,
        Action::Print,
        Action::NewWindow,
        Action::Quit,
        Action::ShowHistory,
        Action::ShowDownloads,
        Action::SelectTab1,
        Action::SelectTab2,
        Action::SelectTab3,
        Action::SelectTab4,
        Action::SelectTab5,
        Action::SelectTab6,
        Action::SelectTab7,
        Action::SelectTab8,
        Action::SelectLastTab,
        Action::FindNext,
        Action::FindPrevious,
        Action::SavePage,
        Action::ToggleBookmark,
        Action::ToggleFullscreen,
        Action::SearchTabs,
        Action::FocusNextRegion,
        Action::FocusPreviousRegion,
        Action::ToggleCaretBrowsing,
        Action::ShowHints,
        Action::ShowHintsNewTab,
        Action::ScrollDown,
        Action::ScrollUp,
        Action::ScrollHalfPageDown,
        Action::ScrollHalfPageUp,
        Action::ScrollToTop,
        Action::ScrollToBottom,
        Action::PassKeysToPage,
        Action::GroupTab,
        Action::ToggleGroup,
        Action::NewTabInGroup,
    ];

    /// The command that performs this action, when one command does it alone.
    /// `None` for actions that depend on state (`ToggleCompact`), on data only a
    /// gesture can supply (`OpenTabFromClipboard`), on the UI page (`NewContainerTab`
    /// shows a picker beside the new tab row; `ShowHistory`, `ShowDownloads` and
    /// `SearchTabs` a sheet; `FindNext` and `FindPrevious` the find bar's text; the
    /// region actions where its focus is; caret browsing its question), on the shown tab (`SavePage`,
    /// `ToggleBookmark` and the group actions) or on the window (`ToggleFullscreen`); the
    /// browser performs those itself.
    pub fn command(self) -> Option<Command> {
        let workspace = |index| Some(Command::SwitchWorkspaceAt { index });
        let tab = |index| Some(Command::ActivateTabAt { index });
        match self {
            Action::NewTab => Some(Command::NewTab),
            Action::NewWindow => Some(Command::NewWindow),
            Action::Quit => Some(Command::Quit),
            Action::NewPrivateTab => Some(Command::NewPrivateTab),
            Action::CloseTab => Some(Command::CloseTab { id: None }),
            Action::ReopenClosedTab => Some(Command::ReopenClosedTab),
            Action::NextTab => Some(Command::NextTab),
            Action::PreviousTab => Some(Command::PreviousTab),
            Action::Back => Some(Command::Back),
            Action::Forward => Some(Command::Forward),
            Action::Reload => Some(Command::Reload),
            Action::ReloadBypassingCache => Some(Command::ReloadBypassingCache),
            Action::Stop => Some(Command::Stop),
            Action::Home => Some(Command::Home),
            Action::FocusAddressBar => Some(Command::FocusAddressBar),
            Action::FocusFind => Some(Command::FocusFind),
            Action::Print => Some(Command::Print),
            Action::ZoomIn => Some(Command::ZoomIn),
            Action::ZoomOut => Some(Command::ZoomOut),
            Action::ZoomReset => Some(Command::ZoomReset),
            Action::NewWorkspace => Some(Command::NewWorkspace),
            Action::SwitchWorkspace1 => workspace(0),
            Action::SwitchWorkspace2 => workspace(1),
            Action::SwitchWorkspace3 => workspace(2),
            Action::SwitchWorkspace4 => workspace(3),
            Action::SwitchWorkspace5 => workspace(4),
            Action::SwitchWorkspace6 => workspace(5),
            Action::SwitchWorkspace7 => workspace(6),
            Action::SwitchWorkspace8 => workspace(7),
            Action::SwitchWorkspace9 => workspace(8),
            Action::SelectTab1 => tab(Some(0)),
            Action::SelectTab2 => tab(Some(1)),
            Action::SelectTab3 => tab(Some(2)),
            Action::SelectTab4 => tab(Some(3)),
            Action::SelectTab5 => tab(Some(4)),
            Action::SelectTab6 => tab(Some(5)),
            Action::SelectTab7 => tab(Some(6)),
            Action::SelectTab8 => tab(Some(7)),
            Action::SelectLastTab => tab(None),
            Action::CloseSplit => Some(Command::CloseSplit),
            Action::OpenSettings => Some(Command::SetSettingsOpen { open: true }),
            Action::ToggleDevTools => Some(Command::ToggleDevTools),
            Action::LockEverything => Some(Command::Passwords {
                action: crate::ui::commands::PasswordsAction::Lock,
            }),
            Action::ToggleCompact
            | Action::OpenTabFromClipboard
            | Action::NewContainerTab
            | Action::ShowHistory
            | Action::ShowDownloads
            | Action::SearchTabs
            | Action::FindNext
            | Action::FindPrevious
            | Action::SavePage
            | Action::ToggleBookmark
            | Action::ToggleFullscreen
            | Action::FocusNextRegion
            | Action::FocusPreviousRegion
            | Action::ToggleCaretBrowsing
            | Action::ShowHints
            | Action::ShowHintsNewTab
            | Action::ScrollDown
            | Action::ScrollUp
            | Action::ScrollHalfPageDown
            | Action::ScrollHalfPageUp
            | Action::ScrollToTop
            | Action::ScrollToBottom
            | Action::PassKeysToPage
            | Action::GroupTab
            | Action::ToggleGroup
            | Action::NewTabInGroup => None,
        }
    }

    /// Whether a hotkey can run this action. The clipboard can only be read by the UI
    /// page while it handles the user's own input (Chromium refuses the read
    /// otherwise), and a hotkey is handled in the browser process, before any page.
    pub fn bindable_to_keys(self) -> bool {
        self != Action::OpenTabFromClipboard
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_lists_every_action_once_with_a_distinct_name() {
        let names: std::collections::BTreeSet<String> = Action::ALL
            .iter()
            .map(|a| serde_json::to_string(a).unwrap())
            .collect();
        assert_eq!(names.len(), Action::ALL.len());
        for action in Action::ALL {
            let name = serde_json::to_string(&action).unwrap();
            let back: Action = serde_json::from_str(&name).unwrap();
            assert_eq!(back, action);
        }
    }

    #[test]
    fn names_are_stable_snake_case() {
        assert_eq!(
            serde_json::to_string(&Action::OpenTabFromClipboard).unwrap(),
            r#""open_tab_from_clipboard""#
        );
        assert_eq!(
            serde_json::to_string(&Action::SwitchWorkspace3).unwrap(),
            r#""switch_workspace_3""#
        );
        assert!(serde_json::from_str::<Action>(r#""Navigate""#).is_err());
        assert!(serde_json::from_str::<Action>(r#""NEW_TAB""#).is_err());
    }

    #[test]
    fn only_state_gesture_ui_or_tab_dependent_actions_lack_a_command() {
        for action in Action::ALL {
            let expected = !matches!(
                action,
                Action::ToggleCompact
                    | Action::OpenTabFromClipboard
                    | Action::NewContainerTab
                    | Action::ShowHistory
                    | Action::ShowDownloads
                    | Action::SearchTabs
                    | Action::FindNext
                    | Action::FindPrevious
                    | Action::SavePage
                    | Action::ToggleBookmark
                    | Action::ToggleFullscreen
                    | Action::FocusNextRegion
                    | Action::FocusPreviousRegion
                    | Action::ToggleCaretBrowsing
                    | Action::ShowHints
                    | Action::ShowHintsNewTab
                    | Action::ScrollDown
                    | Action::ScrollUp
                    | Action::ScrollHalfPageDown
                    | Action::ScrollHalfPageUp
                    | Action::ScrollToTop
                    | Action::ScrollToBottom
                    | Action::PassKeysToPage
                    | Action::GroupTab
                    | Action::ToggleGroup
                    | Action::NewTabInGroup
            );
            assert_eq!(action.command().is_some(), expected, "{action:?}");
        }
    }

    #[test]
    fn workspace_actions_switch_to_their_position() {
        let switches = &Action::ALL[18..27];
        for (index, action) in switches.iter().enumerate() {
            assert_eq!(action.command(), Some(Command::SwitchWorkspaceAt { index }));
        }
    }

    #[test]
    fn tab_actions_pick_their_position_and_the_last() {
        let picks = &Action::ALL[39..48];
        for (index, action) in picks[..8].iter().enumerate() {
            assert_eq!(
                action.command(),
                Some(Command::ActivateTabAt { index: Some(index) })
            );
        }
        assert_eq!(
            picks[8].command(),
            Some(Command::ActivateTabAt { index: None })
        );
    }

    #[test]
    fn the_clipboard_action_cannot_be_bound_to_keys() {
        for action in Action::ALL {
            assert_eq!(
                action.bindable_to_keys(),
                action != Action::OpenTabFromClipboard
            );
        }
    }
}
