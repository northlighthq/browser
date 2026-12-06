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
//! module only names them; what one does is decided where it runs (`shell::menu::perform`).

use crate::input::actions::Action;
use crate::input::keymap::Keymap;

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
    /// Opens the layout mode of plugins' widgets and the widget library (carried out
    /// by the UI page).
    WidgetsArrange = "widgets.arrange",
    /// An item of a plugin's menu; takes the item's key as a text parameter and is
    /// carried out by the plugin.
    PluginItem = "plugin.item",
    /// An entry a plugin's manifest adds to a context menu; takes the plugin, its
    /// command and the context fields it receives, and is carried out by the plugin.
    PluginCommand = "plugin.command",
    TabNew = "tab.new",
    WindowNew = "window.new",
    AppQuit = "app.quit",
    TabNewPrivate = "tab.new_private",
    TabNewPrivateGroup = "tab.new_private_group",
    /// Takes a container parameter.
    TabNewInContainer = "tab.new_in_container",
    /// Shows the container picker beside the new tab row (carried out by the UI page).
    ContainerPicker = "container.picker",
    ContainerNew = "container.new",
    /// Opens the settings at their containers (the UI page shows the category).
    ContainersManage = "containers.manage",
    /// Takes a container parameter.
    WorkspaceNewForContainer = "workspace.new_for_container",
    TabReopen = "tab.reopen",
    TabDuplicate = "tab.duplicate",
    TabSplit = "tab.split",
    TabPin = "tab.pin",
    TabUnpin = "tab.unpin",
    TabMute = "tab.mute",
    TabUnmute = "tab.unmute",
    TabKeepActive = "tab.keep_active",
    TabAllowSleep = "tab.allow_sleep",
    TabNewGroup = "tab.new_group",
    TabUngroup = "tab.ungroup",
    /// Takes a workspace parameter.
    TabMoveToWorkspace = "tab.move_to_workspace",
    TabMoveToNewWindow = "tab.move_to_new_window",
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
    /// Takes a workspace parameter.
    GroupMoveToWorkspace = "group.move_to_workspace",
    GroupMoveToNewWindow = "group.move_to_new_window",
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
    /// Locks every keyring; protected containers' tabs are saved sealed and closed.
    KeyringsLockAll = "keyrings.lock_all",
    SettingsClose = "settings.close",
    SettingToggle = "setting.toggle",
    /// Takes the option's value as parameter.
    SettingChoose = "setting.choose",
    SettingReset = "setting.reset",
    DownloadCancel = "download.cancel",
    DownloadCopyName = "download.copy_name",
    DownloadsShowFolder = "downloads.show_folder",
    /// Opens the downloads sheet in the sidebar (carried out by the UI page).
    DownloadsShow = "downloads.show",
    /// The find bar's next match, or the find bar (carried out by the UI page).
    FindNext = "find.next",
    /// The find bar's previous match, or the find bar (carried out by the UI page).
    FindPrevious = "find.previous",
    /// Opens the history sheet in the sidebar (carried out by the UI page).
    HistoryShow = "history.show",
    /// Opens the tab search sheet in the sidebar (carried out by the UI page).
    TabsSearch = "tabs.search",
    SplitCenter = "split.center",
    SplitClose = "split.close",
    NavBack = "nav.back",
    NavForward = "nav.forward",
    NavReload = "nav.reload",
    NavStop = "nav.stop",
    PageCopyAddress = "page.copy_address",
    /// Opens the page's source in a new tab of its session.
    PageViewSource = "page.view_source",
    /// Saves the page as a PDF in the download folder (printing to a printer is not
    /// supported).
    PagePrint = "page.print",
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
    ImageCopy = "image.copy",
    PageSave = "page.save",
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

// CEF event flags (`cef_event_flags_t`), as the keymap reads them.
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

impl MenuAction {
    /// The keymap action that does what this entry does, so the entry shows the
    /// shortcut the user bound to it. Entries that act on what the menu was opened for
    /// (a tab that is not the active one, a link) have none: a shortcut acts on the
    /// active tab, and showing it there would promise something else.
    pub fn bound_action(self) -> Option<Action> {
        Some(match self {
            MenuAction::TabNew => Action::NewTab,
            MenuAction::WindowNew => Action::NewWindow,
            MenuAction::AppQuit => Action::Quit,
            MenuAction::TabNewPrivate => Action::NewPrivateTab,
            MenuAction::TabReopen => Action::ReopenClosedTab,
            MenuAction::NavBack => Action::Back,
            MenuAction::NavForward => Action::Forward,
            MenuAction::NavReload => Action::Reload,
            MenuAction::NavStop => Action::Stop,
            MenuAction::WorkspaceNew => Action::NewWorkspace,
            MenuAction::SplitClose => Action::CloseSplit,
            MenuAction::SidebarToggleCompact => Action::ToggleCompact,
            MenuAction::SettingsOpen => Action::OpenSettings,
            MenuAction::KeyringsLockAll => Action::LockEverything,
            MenuAction::PagePrint => Action::Print,
            MenuAction::PageSave => Action::SavePage,
            MenuAction::HistoryShow => Action::ShowHistory,
            MenuAction::TabsSearch => Action::SearchTabs,
            MenuAction::DownloadsShow => Action::ShowDownloads,
            MenuAction::FindNext => Action::FindNext,
            MenuAction::FindPrevious => Action::FindPrevious,
            _ => return None,
        })
    }

    /// The chord shown next to the action in menus: one the user's keymap binds to the
    /// same action, so menus follow the user's shortcuts and never advertise a chord
    /// that does something else. Editing chords are Chromium's own, handled by pages
    /// and text fields, not by the keymap. Of several chords, Ctrl comes first and the
    /// main keyboard before the numeric keypad.
    pub fn chord(self, keymap: &Keymap) -> Option<Chord> {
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
        fixed.or_else(|| shown_chord(keymap, self.bound_action()?))
    }
}

/// The chord menus show for `action`: of the chords the user's keymap binds to it,
/// Ctrl comes first and the main keyboard before the numeric keypad.
pub fn shown_chord(keymap: &Keymap, action: Action) -> Option<Chord> {
    keymap
        .chords(action)
        .iter()
        .map(|c| {
            let mods = c.modifiers();
            Chord {
                key: c.key(),
                shift: mods & SHIFT != 0,
                ctrl: mods & CONTROL != 0,
                alt: mods & ALT != 0,
            }
        })
        .min_by_key(|c| {
            let order = MODIFIER_ORDER.iter().position(|&m| m == c.flags());
            (
                order.unwrap_or(MODIFIER_ORDER.len()),
                NUMPAD.contains(&c.key),
            )
        })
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
    fn shown_chords_run_the_same_action_in_the_keymap() {
        use crate::input::keymap::Target;
        let keymap = Keymap::default();
        for action in MenuAction::ALL {
            let Some(bound) = action.bound_action() else {
                continue;
            };
            let Some(chord) = action.chord(&keymap) else {
                continue;
            };
            let key = crate::input::keymap::Chord::new(chord.key, chord.flags());
            assert_eq!(
                keymap.lookup(key),
                Some(Target::Action(bound)),
                "{}",
                action.id()
            );
        }
    }

    #[test]
    fn chord_labels_prefer_control_and_the_main_keyboard() {
        let keymap = Keymap::default();
        let label = |a: MenuAction| a.chord(&keymap).map(Chord::label);
        assert_eq!(label(MenuAction::TabNew).as_deref(), Some("Ctrl+T"));
        assert_eq!(
            label(MenuAction::TabReopen).as_deref(),
            Some("Ctrl+Shift+T")
        );
        assert_eq!(
            label(MenuAction::TabNewPrivate).as_deref(),
            Some("Ctrl+Shift+N")
        );
        // Reload has Ctrl+R and F5: the Ctrl chord wins.
        assert_eq!(label(MenuAction::NavReload).as_deref(), Some("Ctrl+R"));
        assert_eq!(label(MenuAction::NavBack).as_deref(), Some("Alt+Left"));
        assert_eq!(label(MenuAction::EditRedo).as_deref(), Some("Ctrl+Shift+Z"));
        assert_eq!(label(MenuAction::PagePrint).as_deref(), Some("Ctrl+P"));
        assert_eq!(label(MenuAction::TabPin), None);
    }

    #[test]
    fn chord_labels_follow_the_users_bindings() {
        let mut keymap = Keymap::default();
        let ctrl_t: crate::input::keymap::Chord = "Ctrl+T".parse().unwrap();
        keymap.unbind(Action::NewTab, ctrl_t);
        assert_eq!(MenuAction::TabNew.chord(&keymap), None, "no binding left");
        keymap
            .bind(Action::NewTab, "Alt+F2".parse().unwrap(), false)
            .unwrap();
        assert_eq!(
            MenuAction::TabNew
                .chord(&keymap)
                .map(Chord::label)
                .as_deref(),
            Some("Alt+F2")
        );
        // The chord moved to another action is shown there, not on New tab.
        keymap.bind(Action::Home, ctrl_t, false).unwrap();
        assert_ne!(
            MenuAction::TabNew
                .chord(&keymap)
                .map(Chord::label)
                .as_deref(),
            Some("Ctrl+T")
        );
    }
}
