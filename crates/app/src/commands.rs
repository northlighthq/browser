//! Browser commands, as sent by the UI page or produced by keyboard shortcuts.

use crate::search::EngineId;
use crate::session::ContainerId;
use crate::settings::{AddressBar, SidebarSide};
use crate::spaces::{Color, GroupId, Icon, WorkspaceId};
use crate::tabs::TabId;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Persistent query: the UI receives every state change through it.
    Subscribe,
    NewTab,
    /// Opens a new tab in a private session of its own (see `session::Session`).
    NewPrivateTab,
    /// Opens a new private tab in a new group; tabs added to the group share its session.
    NewPrivateGroup,
    /// Opens a new tab at the end of a group, in the group's session when it is private.
    NewTabInGroup {
        group: GroupId,
    },
    /// Opens a new tab in a container. A protected container is refused (see
    /// `session::Containers::unlock`) and the UI shows why.
    NewContainerTab {
        container: ContainerId,
    },
    /// Adds a container with a default name and colour.
    NewContainer,
    RenameContainer {
        id: ContainerId,
        name: String,
    },
    SetContainerColor {
        id: ContainerId,
        color: Color,
    },
    /// Forgets a container and closes its tabs; its data is removed at the next start.
    DeleteContainer {
        id: ContainerId,
    },
    /// Makes new tabs of a workspace open in `container` (`None`: the default session).
    SetWorkspaceContainer {
        id: WorkspaceId,
        container: Option<ContainerId>,
    },
    /// Hides the message the UI shows (see `UiState::notice`).
    DismissNotice,
    /// Opens `url` (already a URL, not address-bar input) in a new tab.
    OpenTab {
        url: String,
    },
    CloseTab {
        id: Option<TabId>,
    },
    /// Shows a tab. With `focus` false the keyboard focus stays where it is: a press on
    /// a tab row activates it at once, and moving the focus to the page then would
    /// release the mouse capture of the press and cancel a drag that starts with it.
    Activate {
        id: TabId,
        focus: bool,
    },
    /// Places a tab just before `before` (`None`: at the end of the list), in
    /// `workspace` (`None`: the one it is in) and in `group` (`None`: in no group). One
    /// command covers reordering, grouping and moving tabs between workspaces.
    MoveTab {
        id: TabId,
        before: Option<TabId>,
        workspace: Option<WorkspaceId>,
        group: Option<GroupId>,
    },
    /// Pins a tab (listed above the other tabs) or unpins it.
    SetPinned {
        id: TabId,
        pinned: bool,
    },
    NextTab,
    PreviousTab,
    /// Creates a workspace with one new tab and shows it.
    NewWorkspace,
    /// Shows a workspace. With `focus` false the keyboard focus stays in the UI, as when
    /// a dragged tab rests on the workspace (see `Activate`).
    SwitchWorkspace {
        id: u32,
        focus: bool,
    },
    /// Switches to the workspace at `index` (0-based, in creation order), if it exists.
    SwitchWorkspaceAt {
        index: usize,
    },
    RenameWorkspace {
        id: u32,
        name: String,
    },
    /// Removes a workspace and closes its tabs. The last workspace cannot be removed.
    DeleteWorkspace {
        id: WorkspaceId,
    },
    /// Moves a workspace just before `before`, or to the end when it is `None`.
    MoveWorkspace {
        id: WorkspaceId,
        before: Option<WorkspaceId>,
    },
    StyleWorkspace {
        id: WorkspaceId,
        icon: Icon,
        color: Color,
    },
    /// Puts a tab in a new group of its own.
    NewGroup {
        tab: TabId,
    },
    RenameGroup {
        id: GroupId,
        name: String,
    },
    SetGroupColor {
        id: GroupId,
        color: Color,
    },
    SetGroupCollapsed {
        id: GroupId,
        collapsed: bool,
    },
    /// Dissolves a group; its tabs stay where they are.
    Ungroup {
        id: GroupId,
    },
    /// Closes every tab of a group.
    CloseGroup {
        id: GroupId,
    },
    /// Shows tab `id` next to the active tab.
    SplitWith {
        id: TabId,
    },
    CloseSplit,
    /// Moves the split between the two pages to the pointer's screen position (`None`:
    /// back to the middle). The only command the split view divider may send.
    DragSplit {
        screen_x: Option<i32>,
    },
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
    /// Opens the find bar in the UI.
    FocusFind,
    /// Finds `text` in the active tab; `next` continues the current search instead of
    /// starting a new one, `forward` picks the direction.
    Find {
        text: String,
        forward: bool,
        next: bool,
    },
    /// Ends the search in the active tab and clears its highlights.
    StopFind,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Reopens the most recently closed tab.
    ReopenClosedTab,
    /// Mutes or unmutes a tab's audio.
    SetMuted {
        id: TabId,
        muted: bool,
    },
    /// Narrows the sidebar to icons, or widens it back.
    SetCompact {
        compact: bool,
    },
    /// Puts the address bar and the navigation buttons in the sidebar or above the pages.
    SetAddressBar {
        position: AddressBar,
    },
    /// Puts the sidebar on the left or the right of the window.
    SetSidebarSide {
        side: SidebarSide,
    },
    /// Height the top bar needs, in DIP: taller while it shows address-bar suggestions,
    /// which cannot be drawn over the page. Kept within the bar's limits.
    SetTopBarHeight {
        height: i32,
    },
    /// Asks for address-bar suggestions for what the user is typing (empty: none).
    Suggest {
        input: String,
    },
    /// Switches between the dark and the light theme.
    SetTheme {
        light: bool,
    },
    /// Follows the system's light or dark preference (the UI page reports it with
    /// `SetTheme`), or keeps the chosen theme.
    SetFollowSystemTheme {
        follow: bool,
    },
    /// Opens the settings over the page area, or closes them.
    SetSettingsOpen {
        open: bool,
    },
    /// Makes `engine` the default search engine.
    SetSearchEngine {
        engine: EngineId,
    },
    /// Adds a search engine (`id` is `None`) or changes the custom engine `id`. The
    /// browser validates it (`search::CustomEngine::check`) and answers the query with
    /// the problem when it is refused.
    SaveSearchEngine {
        id: Option<u32>,
        name: String,
        search_url: String,
        suggest_url: Option<String>,
        keyword: Option<String>,
    },
    /// Removes a custom engine; if it was the default, the built-in default takes over.
    RemoveSearchEngine {
        id: u32,
    },
    /// Turns suggestions from the search engine on or off (see `suggest`).
    SetRemoteSuggestions {
        enabled: bool,
    },
    SetAdBlocking {
        enabled: bool,
    },
    /// Saves downloads in `path` (absolute), or in the system's folder when `None`.
    SetDownloadDir {
        path: Option<String>,
    },
    /// Memory budget of the tab governor in MiB (Linux), or the default when `None`.
    SetMemoryBudget {
        #[cfg_attr(test, ts(type = "number | null"))]
        mib: Option<u64>,
    },
    CancelDownload {
        id: u32,
    },
    /// Opens the download directory in the file manager.
    ShowDownloads,
    /// Answers a page dialog or permission request; `text` is a `prompt()` reply.
    AnswerPrompt {
        id: u32,
        accept: bool,
        text: String,
    },
}

/// Parses a UI request. Unknown or malformed commands are errors, never ignored.
pub fn parse(request: &str) -> Result<Command, String> {
    serde_json::from_str(request).map_err(|e| format!("invalid command {request:?}: {e}"))
}

// Windows virtual-key codes, which CEF reports on every platform.
const VK_TAB: i32 = 0x09;
const VK_LEFT: i32 = 0x25;
const VK_RIGHT: i32 = 0x27;
const VK_0: i32 = 0x30;
const VK_1: i32 = 0x31;
const VK_9: i32 = 0x39;
const VK_F: i32 = 0x46;
const VK_L: i32 = 0x4C;
const VK_N: i32 = 0x4E;
const VK_NUMPAD0: i32 = 0x60;
const VK_ADD: i32 = 0x6B;
const VK_SUBTRACT: i32 = 0x6D;
/// `=`/`+` key on US layouts (and the key left of Backspace on others).
const VK_OEM_PLUS: i32 = 0xBB;
const VK_OEM_MINUS: i32 = 0xBD;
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
        (CONTROL, VK_F) => Some(Command::FocusFind),
        (m, VK_T) if m == CONTROL | SHIFT => Some(Command::ReopenClosedTab),
        (m, VK_N) if m == CONTROL | SHIFT => Some(Command::NewPrivateTab),
        // Ctrl+Shift+= is how Ctrl++ arrives on layouts where + needs Shift.
        (CONTROL, VK_OEM_PLUS | VK_ADD) => Some(Command::ZoomIn),
        (m, VK_OEM_PLUS) if m == CONTROL | SHIFT => Some(Command::ZoomIn),
        (CONTROL, VK_OEM_MINUS | VK_SUBTRACT) => Some(Command::ZoomOut),
        (CONTROL, VK_0 | VK_NUMPAD0) => Some(Command::ZoomReset),
        // Alt+1 to Alt+9: the first nine workspaces.
        (ALT, k) if (VK_1..=VK_9).contains(&k) => Some(Command::SwitchWorkspaceAt {
            // `k - VK_1` is 0 to 8.
            index: (k - VK_1) as usize,
        }),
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
            parse(r#"{"cmd":"activate","id":3,"focus":false}"#),
            Ok(Command::Activate {
                id: 3,
                focus: false
            })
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
    fn search_engine_commands_take_built_in_names_or_custom_ids() {
        use crate::omnibox::SearchEngine;
        use crate::search::CustomRef;
        assert_eq!(
            parse(r#"{"cmd":"set_search_engine","engine":"brave"}"#),
            Ok(Command::SetSearchEngine {
                engine: EngineId::Builtin(SearchEngine::Brave)
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"set_search_engine","engine":{"custom":2}}"#),
            Ok(Command::SetSearchEngine {
                engine: EngineId::Custom(CustomRef { custom: 2 })
            })
        );
        assert!(parse(r#"{"cmd":"set_search_engine","engine":"https://evil.test/?q="}"#).is_err());
        assert!(parse(r#"{"cmd":"save_search_engine","id":null,"name":"a"}"#).is_err());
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
    fn a_tab_is_added_to_a_group_by_its_id() {
        assert_eq!(
            parse(r#"{"cmd":"new_tab_in_group","group":4}"#),
            Ok(Command::NewTabInGroup { group: 4 })
        );
        assert!(parse(r#"{"cmd":"new_tab_in_group"}"#).is_err());
        assert!(parse(r#"{"cmd":"new_tab_in_group","group":-1}"#).is_err());
    }

    #[test]
    fn layout_commands_take_only_known_values() {
        assert_eq!(
            parse(r#"{"cmd":"set_address_bar","position":"top"}"#),
            Ok(Command::SetAddressBar {
                position: AddressBar::Top
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"set_sidebar_side","side":"right"}"#),
            Ok(Command::SetSidebarSide {
                side: SidebarSide::Right
            })
        );
        assert!(parse(r#"{"cmd":"set_address_bar","position":"bottom"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_address_bar","position":"Top"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_sidebar_side","side":null}"#).is_err());
        assert!(parse(r#"{"cmd":"set_top_bar_height","height":"big"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_top_bar_height","height":1e10}"#).is_err());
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
        assert_eq!(
            shortcut(VK_N, CONTROL | SHIFT),
            Some(Command::NewPrivateTab)
        );
        assert_eq!(shortcut(VK_N, CONTROL), None);
    }

    #[test]
    fn ignores_unrelated_keys_and_extra_modifiers() {
        assert_eq!(shortcut(VK_T, 0), None);
        assert_eq!(shortcut(VK_W, CONTROL | SHIFT), None);
        assert_eq!(shortcut(VK_F, CONTROL | ALT), None);
        assert_eq!(shortcut(VK_0, 0), None);
        assert_eq!(shortcut(0x41, CONTROL), None);
    }

    #[test]
    fn maps_find_zoom_and_reopen_shortcuts() {
        assert_eq!(shortcut(VK_F, CONTROL), Some(Command::FocusFind));
        assert_eq!(
            shortcut(VK_T, CONTROL | SHIFT),
            Some(Command::ReopenClosedTab)
        );
        for (key, mods) in [
            (VK_OEM_PLUS, CONTROL),
            (VK_OEM_PLUS, CONTROL | SHIFT),
            (VK_ADD, CONTROL),
        ] {
            assert_eq!(shortcut(key, mods), Some(Command::ZoomIn), "{key:#x}");
        }
        for key in [VK_OEM_MINUS, VK_SUBTRACT] {
            assert_eq!(shortcut(key, CONTROL), Some(Command::ZoomOut), "{key:#x}");
        }
        for key in [VK_0, VK_NUMPAD0] {
            assert_eq!(shortcut(key, CONTROL), Some(Command::ZoomReset), "{key:#x}");
        }
    }

    #[test]
    fn alt_digits_switch_workspaces() {
        for (key, index) in (VK_1..=VK_9).zip(0..) {
            assert_eq!(
                shortcut(key, ALT),
                Some(Command::SwitchWorkspaceAt { index }),
                "{key:#x}"
            );
        }
        assert_eq!(shortcut(VK_0, ALT), None);
        assert_eq!(shortcut(VK_1, 0), None);
        assert_eq!(shortcut(VK_1, ALT | CONTROL), None);
    }

    #[test]
    fn find_requires_text_and_both_flags() {
        assert_eq!(
            parse(r#"{"cmd":"find","text":"rust","forward":true,"next":false}"#),
            Ok(Command::Find {
                text: "rust".into(),
                forward: true,
                next: false
            })
        );
        assert!(parse(r#"{"cmd":"find","text":"rust"}"#).is_err());
        assert!(parse(r#"{"cmd":"find","forward":true,"next":false}"#).is_err());
    }

    #[test]
    fn ignores_non_modifier_flags() {
        // Caps lock (bit 0) must not break shortcuts.
        assert_eq!(shortcut(VK_T, CONTROL | 1), Some(Command::NewTab));
    }
}
