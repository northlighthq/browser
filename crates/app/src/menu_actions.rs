//! Menu actions: everything a context menu entry can be bound to, each with a stable
//! string id.
//!
//! Menus are data (see `menus`): an entry names an action, never code, so plugin
//! manifests and user settings can refer to built-in behaviour by id. The ids are part
//! of that compatibility promise: once released, an id keeps its meaning and is never
//! reused. They are `area.verb`, lowercase, with underscores.
//!
//! Unlike actions bound to hotkeys, most of these apply to what the menu was opened for
//! (a tab, a link, a text field) and may take a parameter (a workspace, a colour). This
//! module only names them; what one does is decided where it runs (`shell::perform`).

use crate::commands::Command;

macro_rules! actions {
    ($($(#[$doc:meta])* $variant:ident = $id:literal,)*) => {
        /// A built-in action. See the module documentation for the id rules.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum MenuAction {
            $($(#[$doc])* $variant,)*
        }

        impl MenuAction {
            /// Every action, so rules over all of them are tested for each.
            #[cfg(test)]
            pub const ALL: &'static [MenuAction] = &[$(MenuAction::$variant,)*];

            /// The stable id, such as `tab.pin`.
            pub fn id(self) -> &'static str {
                match self {
                    $(MenuAction::$variant => $id,)*
                }
            }
        }
    };
}

actions! {
    TabNew = "tab.new",
    TabNewPrivate = "tab.new_private",
    TabNewPrivateGroup = "tab.new_private_group",
    /// Takes a container parameter.
    TabNewInContainer = "tab.new_in_container",
    TabReopen = "tab.reopen",
    TabDuplicate = "tab.duplicate",
    TabSplit = "tab.split",
    TabPin = "tab.pin",
    TabUnpin = "tab.unpin",
    TabMute = "tab.mute",
    TabUnmute = "tab.unmute",
    TabNewGroup = "tab.new_group",
    TabUngroup = "tab.ungroup",
    /// Takes a workspace parameter.
    TabMoveToWorkspace = "tab.move_to_workspace",
    TabCopyAddress = "tab.copy_address",
    TabCloseOthers = "tab.close_others",
    TabClose = "tab.close",
    GroupCollapse = "group.collapse",
    GroupExpand = "group.expand",
    GroupRename = "group.rename",
    GroupNewTab = "group.new_tab",
    /// Takes a colour parameter.
    GroupSetColor = "group.set_color",
    GroupUngroup = "group.ungroup",
    GroupClose = "group.close",
    WorkspaceNew = "workspace.new",
    WorkspaceSwitch = "workspace.switch",
    WorkspaceRename = "workspace.rename",
    /// Takes an icon parameter.
    WorkspaceSetIcon = "workspace.set_icon",
    /// Takes a colour parameter.
    WorkspaceSetColor = "workspace.set_color",
    WorkspaceManage = "workspace.manage",
    WorkspaceDelete = "workspace.delete",
    SidebarToggleCompact = "sidebar.toggle_compact",
    ThemeSystem = "theme.system",
    ThemeLight = "theme.light",
    ThemeDark = "theme.dark",
    SettingsOpen = "settings.open",
    SettingsClose = "settings.close",
    SettingToggle = "setting.toggle",
    /// Takes the option's value as parameter.
    SettingChoose = "setting.choose",
    SettingReset = "setting.reset",
    DownloadCancel = "download.cancel",
    DownloadCopyName = "download.copy_name",
    DownloadsShowFolder = "downloads.show_folder",
    SplitCenter = "split.center",
    SplitClose = "split.close",
    NavBack = "nav.back",
    NavForward = "nav.forward",
    NavReload = "nav.reload",
    NavStop = "nav.stop",
    PageCopyAddress = "page.copy_address",
    /// Developer tools; offered on throwaway profiles only.
    PageInspect = "page.inspect",
    AddressPasteAndGo = "address.paste_and_go",
    LinkOpenInNewTab = "link.open_in_new_tab",
    LinkOpenInPrivateTab = "link.open_in_private_tab",
    /// Takes a container parameter.
    LinkOpenInContainerTab = "link.open_in_container_tab",
    LinkDownload = "link.download",
    LinkCopy = "link.copy",
    ImageOpenInNewTab = "image.open_in_new_tab",
    ImageDownload = "image.download",
    ImageCopyAddress = "image.copy_address",
    MediaOpenInNewTab = "media.open_in_new_tab",
    MediaDownload = "media.download",
    MediaCopyAddress = "media.copy_address",
    SelectionSearch = "selection.search",
    /// Takes the replacement word as parameter.
    SpellingReplace = "spelling.replace",
    SpellingAddWord = "spelling.add_word",
    EditUndo = "edit.undo",
    EditRedo = "edit.redo",
    EditCut = "edit.cut",
    EditCopy = "edit.copy",
    EditPaste = "edit.paste",
    EditPastePlain = "edit.paste_plain",
    EditDelete = "edit.delete",
    EditSelectAll = "edit.select_all",
}

/// A keyboard chord as CEF reports it: a Windows virtual-key code and modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: i32,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

// CEF event flags (`cef_event_flags_t`), as `commands::shortcut` reads them.
const SHIFT: u32 = 1 << 1;
const CONTROL: u32 = 1 << 2;
const ALT: u32 = 1 << 3;

/// Modifier sets tried for an action's chord, most familiar first.
const MODIFIER_ORDER: [u32; 4] = [CONTROL, CONTROL | SHIFT, ALT, 0];
/// Numeric keypad codes (`VK_NUMPAD0` to `VK_DIVIDE`): tried last, so `Ctrl++` is shown
/// rather than its keypad twin.
const NUMPAD: std::ops::RangeInclusive<i32> = 0x60..=0x6F;

impl Chord {
    const fn ctrl(key: u8) -> Self {
        Chord {
            key: key as i32,
            shift: false,
            ctrl: true,
            alt: false,
        }
    }

    fn flags(self) -> u32 {
        (if self.shift { SHIFT } else { 0 })
            | (if self.ctrl { CONTROL } else { 0 })
            | (if self.alt { ALT } else { 0 })
    }

    /// How the chord is written in menus, such as `Ctrl+Shift+T`.
    pub fn label(self) -> String {
        let key = match self.key {
            k @ (0x30..=0x39 | 0x41..=0x5A) => char::from(k as u8).to_string(),
            k @ 0x70..=0x7B => format!("F{}", k - 0x6F),
            0x09 => "Tab".into(),
            0x25 => "Left".into(),
            0x27 => "Right".into(),
            0x2E => "Delete".into(),
            0xBB | 0x6B => "+".into(),
            0xBD | 0x6D => "-".into(),
            k => format!("0x{k:02X}"),
        };
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(&key);
        parts.join("+")
    }
}

/// The command the built-in keymap runs for a key event.
fn default_shortcut(key: i32, flags: u32) -> Option<Command> {
    use crate::keymap::{Keymap, Target};
    match Keymap::default().lookup(crate::keymap::Chord::new(key, flags)) {
        Some(Target::Action(action)) => action.command(),
        _ => None,
    }
}

impl MenuAction {
    /// The browser command a keyboard shortcut runs for this action, if one can.
    fn shortcut_command(self) -> Option<Command> {
        Some(match self {
            MenuAction::TabNew => Command::NewTab,
            MenuAction::TabReopen => Command::ReopenClosedTab,
            MenuAction::NavBack => Command::Back,
            MenuAction::NavForward => Command::Forward,
            MenuAction::NavReload => Command::Reload,
            _ => return None,
        })
    }

    /// The chord shown next to the action in menus, looked up in the browser's
    /// shortcuts, so menus never advertise a chord that does something else. Editing
    /// chords are Chromium's own, handled by pages and text fields, not by the browser.
    pub fn chord(self) -> Option<Chord> {
        let fixed = match self {
            MenuAction::EditUndo => Some(Chord::ctrl(b'Z')),
            MenuAction::EditRedo => Some(Chord {
                shift: true,
                ..Chord::ctrl(b'Z')
            }),
            MenuAction::EditCut => Some(Chord::ctrl(b'X')),
            MenuAction::EditCopy => Some(Chord::ctrl(b'C')),
            MenuAction::EditPaste => Some(Chord::ctrl(b'V')),
            MenuAction::EditPastePlain => Some(Chord {
                shift: true,
                ..Chord::ctrl(b'V')
            }),
            MenuAction::EditSelectAll => Some(Chord::ctrl(b'A')),
            _ => None,
        };
        fixed.or_else(|| {
            let command = self.shortcut_command()?;
            let keys = (0x08..=0xFE).filter(|k| !NUMPAD.contains(k)).chain(NUMPAD);
            let keys: Vec<i32> = keys.collect();
            MODIFIER_ORDER.iter().find_map(|&mods| {
                keys.iter().find_map(|&key| {
                    let chord = Chord {
                        key,
                        shift: mods & SHIFT != 0,
                        ctrl: mods & CONTROL != 0,
                        alt: mods & ALT != 0,
                    };
                    (default_shortcut(key, chord.flags()).as_ref() == Some(&command))
                        .then_some(chord)
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for action in MenuAction::ALL {
            let id = action.id();
            assert!(seen.insert(id), "duplicate id {id}");
            let (area, verb) = id.split_once('.').expect("area.verb");
            for part in [area, verb] {
                assert!(
                    !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                    "{id}"
                );
            }
        }
    }

    #[test]
    fn shown_chords_run_the_same_command_as_the_shortcut() {
        for action in MenuAction::ALL {
            let (Some(chord), Some(command)) = (action.chord(), action.shortcut_command()) else {
                continue;
            };
            assert_eq!(
                default_shortcut(chord.key, chord.flags()),
                Some(command),
                "{}",
                action.id()
            );
        }
    }

    #[test]
    fn chord_labels_prefer_control_and_the_main_keyboard() {
        let label = |a: MenuAction| a.chord().map(Chord::label);
        assert_eq!(label(MenuAction::TabNew).as_deref(), Some("Ctrl+T"));
        assert_eq!(
            label(MenuAction::TabReopen).as_deref(),
            Some("Ctrl+Shift+T")
        );
        // Reload has Ctrl+R and F5: the Ctrl chord wins.
        assert_eq!(label(MenuAction::NavReload).as_deref(), Some("Ctrl+R"));
        assert_eq!(label(MenuAction::NavBack).as_deref(), Some("Alt+Left"));
        assert_eq!(label(MenuAction::EditRedo).as_deref(), Some("Ctrl+Shift+Z"));
        assert_eq!(label(MenuAction::TabPin), None);
    }
}
