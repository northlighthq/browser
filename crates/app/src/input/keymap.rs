//! Keymap and gesture bindings: which chord or sidebar gesture runs which action.
//!
//! Hotkeys are matched in the browser process before any page sees the key, so a
//! binding takes its chord away from every page and from the UI's own text fields.
//! Bindings come in layers, lowest priority first: the built-in defaults, plugin
//! suggestions (active only once the user confirmed them, never over a built-in or
//! user binding, and never for a reserved chord), and the user's own bindings, which
//! replace an action's defaults. User bindings are stored in the profile as names
//! (`"reload": ["Ctrl+R", "F5"]`) and validated when loaded, since other programs can
//! write the profile.
//!
//! Matching is a table lookup on the UI thread; plugins never see a key stream, only
//! the hotkeys bound to their own commands (`contribution.hotkey_pressed`).

use crate::input::actions::Action;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

// Windows virtual-key codes, which CEF reports on every platform.
const VK_BACK: i32 = 0x08;
const VK_TAB: i32 = 0x09;
const VK_RETURN: i32 = 0x0D;
const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_MENU: i32 = 0x12;
const VK_PAUSE: i32 = 0x13;
const VK_CAPITAL: i32 = 0x14;
const VK_ESCAPE: i32 = 0x1B;
const VK_SPACE: i32 = 0x20;
const VK_PRIOR: i32 = 0x21;
const VK_NEXT: i32 = 0x22;
const VK_END: i32 = 0x23;
const VK_HOME: i32 = 0x24;
const VK_LEFT: i32 = 0x25;
const VK_UP: i32 = 0x26;
const VK_RIGHT: i32 = 0x27;
const VK_DOWN: i32 = 0x28;
const VK_INSERT: i32 = 0x2D;
const VK_DELETE: i32 = 0x2E;
const VK_0: i32 = 0x30;
const VK_1: i32 = 0x31;
const VK_9: i32 = 0x39;
const VK_A: i32 = 0x41;
const VK_C: i32 = 0x43;
const VK_F: i32 = 0x46;
const VK_G: i32 = 0x47;
const VK_I: i32 = 0x49;
const VK_J: i32 = 0x4A;
const VK_L: i32 = 0x4C;
const VK_E: i32 = 0x45;
const VK_N: i32 = 0x4E;
const VK_H: i32 = 0x48;
const VK_P: i32 = 0x50;
const VK_R: i32 = 0x52;
const VK_S: i32 = 0x53;
const VK_D: i32 = 0x44;
const VK_T: i32 = 0x54;
const VK_U: i32 = 0x55;
const VK_V: i32 = 0x56;
const VK_W: i32 = 0x57;
const VK_X: i32 = 0x58;
const VK_Y: i32 = 0x59;
const VK_Z: i32 = 0x5A;
const VK_LWIN: i32 = 0x5B;
const VK_RWIN: i32 = 0x5C;
const VK_APPS: i32 = 0x5D;
const VK_NUMPAD0: i32 = 0x60;
const VK_NUMPAD9: i32 = 0x69;
const VK_MULTIPLY: i32 = 0x6A;
const VK_ADD: i32 = 0x6B;
const VK_SUBTRACT: i32 = 0x6D;
const VK_DECIMAL: i32 = 0x6E;
const VK_DIVIDE: i32 = 0x6F;
const VK_F1: i32 = 0x70;
const VK_F4: i32 = 0x73;
const VK_F3: i32 = 0x72;
const VK_F5: i32 = 0x74;
const VK_F6: i32 = 0x75;
const VK_F7: i32 = 0x76;
const VK_F11: i32 = 0x7A;
const VK_F12: i32 = 0x7B;
const VK_F24: i32 = 0x87;
const VK_NUMLOCK: i32 = 0x90;
const VK_SCROLL: i32 = 0x91;
const VK_LSHIFT: i32 = 0xA0;
const VK_RMENU: i32 = 0xA5;
const VK_OEM_1: i32 = 0xBA;
/// `=`/`+` key on US layouts (and the key left of Backspace on others).
const VK_OEM_PLUS: i32 = 0xBB;
const VK_OEM_COMMA: i32 = 0xBC;
const VK_OEM_MINUS: i32 = 0xBD;
const VK_OEM_PERIOD: i32 = 0xBE;
const VK_OEM_2: i32 = 0xBF;
const VK_OEM_3: i32 = 0xC0;
const VK_OEM_4: i32 = 0xDB;
const VK_OEM_5: i32 = 0xDC;
const VK_OEM_6: i32 = 0xDD;
const VK_OEM_7: i32 = 0xDE;

// CEF event flags. Other flags (caps lock, num lock, mouse buttons) never take part in
// matching.
pub const SHIFT: u32 = 1 << 1;
pub const CONTROL: u32 = 1 << 2;
pub const ALT: u32 = 1 << 3;
const MODIFIERS: u32 = SHIFT | CONTROL | ALT;
/// CEF's flag for the AltGr key (`EVENTFLAG_ALTGR_DOWN`).
const ALTGR: u32 = 1 << 12;

/// Whether a key event types a character through AltGr, so that no shortcut may take
/// it. On Windows, AltGr arrives as Ctrl+Alt (Chromium sets the AltGr flag besides
/// both): without this, a user's or a plugin's Ctrl+Alt+E would swallow the `€` that
/// AltGr+E types on many European layouts, and Ctrl+Alt+Q the `@` on German ones. A
/// Ctrl+Alt chord pressed with the left Ctrl and Alt keys still runs.
pub fn types_with_altgr(modifiers: u32, windows: bool) -> bool {
    windows && modifiers & ALTGR != 0
}

/// Names of the keys that are not letters, digits, function keys or numpad digits.
/// The `=`/`+` key is `Plus`, so `+` only ever separates parts of a chord.
const NAMED_KEYS: &[(i32, &str)] = &[
    (VK_BACK, "Backspace"),
    (VK_TAB, "Tab"),
    (VK_RETURN, "Enter"),
    (VK_PAUSE, "Pause"),
    (VK_ESCAPE, "Escape"),
    (VK_SPACE, "Space"),
    (VK_PRIOR, "PageUp"),
    (VK_NEXT, "PageDown"),
    (VK_END, "End"),
    (VK_HOME, "Home"),
    (VK_LEFT, "Left"),
    (VK_UP, "Up"),
    (VK_RIGHT, "Right"),
    (VK_DOWN, "Down"),
    (VK_INSERT, "Insert"),
    (VK_DELETE, "Delete"),
    (VK_APPS, "Menu"),
    (VK_MULTIPLY, "NumpadMultiply"),
    (VK_ADD, "NumpadAdd"),
    (VK_SUBTRACT, "NumpadSubtract"),
    (VK_DECIMAL, "NumpadDecimal"),
    (VK_DIVIDE, "NumpadDivide"),
    (VK_OEM_1, "Semicolon"),
    (VK_OEM_PLUS, "Plus"),
    (VK_OEM_COMMA, "Comma"),
    (VK_OEM_MINUS, "Minus"),
    (VK_OEM_PERIOD, "Period"),
    (VK_OEM_2, "Slash"),
    (VK_OEM_3, "Backquote"),
    (VK_OEM_4, "BracketLeft"),
    (VK_OEM_5, "Backslash"),
    (VK_OEM_6, "BracketRight"),
    (VK_OEM_7, "Quote"),
];

/// Escape without modifiers: cancels recording a shortcut and is never one itself.
pub const CANCEL: Chord = Chord {
    key: VK_ESCAPE,
    mods: 0,
};

/// The escape chord, Ctrl+Shift+L: shows the browser's own lock card for the active
/// tab and offers to turn plugins' replacements of the interface off (ADR 0032). The
/// browser matches it in every view before anything else (shortcuts, a shortcut being
/// recorded, pages, plugins), so it works whatever a plugin draws; neither plugins nor
/// the user can bind it. Next to Ctrl+L, which focuses the address bar. Pages never
/// see it: web applications that use it (Google Docs aligns text left with it) lose it.
pub const ESCAPE: Chord = Chord {
    key: VK_L,
    mods: CONTROL | SHIFT,
};

/// Longest chord text accepted from the profile; longer values are refused unread.
const MAX_CHORD_TEXT: usize = 64;

/// A key with modifiers, as CEF reports a key-down event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Chord {
    key: i32,
    mods: u32,
}

impl Chord {
    /// The Windows virtual-key code.
    pub fn key(self) -> i32 {
        self.key
    }

    /// Shift, Ctrl and Alt as CEF event flags.
    pub fn modifiers(self) -> u32 {
        self.mods
    }

    /// The chord of a key event; flags other than Shift, Ctrl and Alt are ignored.
    pub fn new(key_code: i32, modifiers: u32) -> Self {
        Self {
            key: key_code,
            mods: modifiers & MODIFIERS,
        }
    }

    /// Shift, Ctrl, Alt, the Windows keys and the lock keys: pressed on their own,
    /// they are part of a chord being typed, not a chord.
    pub fn is_modifier_key(self) -> bool {
        matches!(
            self.key,
            VK_SHIFT
                | VK_CONTROL
                | VK_MENU
                | VK_CAPITAL
                | VK_LWIN
                | VK_RWIN
                | VK_NUMLOCK
                | VK_SCROLL
                | VK_LSHIFT..=VK_RMENU
        )
    }

    fn is_function_key(self) -> bool {
        (VK_F1..=VK_F24).contains(&self.key)
    }

    fn has(self, modifier: u32) -> bool {
        self.mods & modifier != 0
    }
}

fn key_name(key: i32) -> Option<String> {
    match key {
        // Digit and letter keys have the code of their (upper-case) character.
        VK_0..=VK_9 | VK_A..=VK_Z => char::from_u32(key as u32).map(String::from),
        VK_F1..=VK_F24 => Some(format!("F{}", key - VK_F1 + 1)),
        VK_NUMPAD0..=VK_NUMPAD9 => Some(format!("Numpad{}", key - VK_NUMPAD0)),
        _ => NAMED_KEYS
            .iter()
            .find(|(code, _)| *code == key)
            .map(|(_, name)| (*name).to_string()),
    }
}

fn key_code(name: &str) -> Option<i32> {
    let upper = name.to_ascii_uppercase();
    let mut chars = upper.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && (c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Some(c as i32);
    }
    let number = |prefix: &str| {
        upper
            .strip_prefix(prefix)
            .filter(|n| !n.starts_with('0') || n.len() == 1)
            .and_then(|n| n.parse::<i32>().ok())
    };
    if let Some(n) = number("F").filter(|n| (1..=24).contains(n)) {
        return Some(VK_F1 + n - 1);
    }
    if let Some(n) = number("NUMPAD").filter(|n| (0..=9).contains(n)) {
        return Some(VK_NUMPAD0 + n);
    }
    NAMED_KEYS
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(code, _)| *code)
}

impl fmt::Display for Chord {
    /// `Ctrl+Alt+Shift+K`: modifiers in that order, then the key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (flag, name) in [(CONTROL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift")] {
            if self.has(flag) {
                write!(f, "{name}+")?;
            }
        }
        match key_name(self.key) {
            Some(name) => write!(f, "{name}"),
            None => write!(f, "Key{:#04X}", self.key),
        }
    }
}

impl std::str::FromStr for Chord {
    type Err = String;

    /// Parses `Ctrl+Shift+T`: any case, modifiers in any order and each at most once,
    /// no spaces.
    fn from_str(text: &str) -> Result<Self, String> {
        if text.len() > MAX_CHORD_TEXT {
            return Err(format!(
                "a shortcut of {} characters is not a shortcut",
                text.len()
            ));
        }
        let parts: Vec<&str> = text.split('+').collect();
        let (key, modifiers) = parts
            .split_last()
            .ok_or_else(|| "empty shortcut".to_string())?;
        let mut mods = 0;
        for part in modifiers {
            let flag = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => CONTROL,
                "alt" => ALT,
                "shift" => SHIFT,
                _ => return Err(format!("unknown modifier {part:?} in {text:?}")),
            };
            if mods & flag != 0 {
                return Err(format!("repeated modifier {part:?} in {text:?}"));
            }
            mods |= flag;
        }
        let key = key_code(key).ok_or_else(|| format!("unknown key {key:?} in {text:?}"))?;
        Ok(Chord::new(key, mods))
    }
}

/// Defaults added after users could save their own bindings. A saved file may already
/// give one of these chords to another action; the user's binding keeps it and the
/// newer default's action goes without it, instead of the user's binding being dropped.
const LATER_DEFAULTS: &[(Action, i32, u32)] = &[
    (Action::NewWindow, VK_N, CONTROL),
    (Action::ShowHistory, VK_H, CONTROL),
    (Action::ShowDownloads, VK_J, CONTROL),
    (Action::NextTab, VK_NEXT, CONTROL),
    (Action::PreviousTab, VK_PRIOR, CONTROL),
    (Action::Home, VK_HOME, ALT),
    (Action::SelectTab1, VK_1, CONTROL),
    (Action::SelectTab2, VK_1 + 1, CONTROL),
    (Action::SelectTab3, VK_1 + 2, CONTROL),
    (Action::SelectTab4, VK_1 + 3, CONTROL),
    (Action::SelectTab5, VK_1 + 4, CONTROL),
    (Action::SelectTab6, VK_1 + 5, CONTROL),
    (Action::SelectTab7, VK_1 + 6, CONTROL),
    (Action::SelectTab8, VK_1 + 7, CONTROL),
    (Action::SelectLastTab, VK_9, CONTROL),
    (Action::FindNext, VK_F3, 0),
    (Action::FindNext, VK_G, CONTROL),
    (Action::FindPrevious, VK_F3, SHIFT),
    (Action::FindPrevious, VK_G, CONTROL | SHIFT),
    (Action::SavePage, VK_S, CONTROL),
    (Action::ToggleBookmark, VK_D, CONTROL),
    (Action::ToggleFullscreen, VK_F11, 0),
    (Action::SearchTabs, VK_A, CONTROL | SHIFT),
    (Action::FocusNextRegion, VK_F6, 0),
    (Action::FocusPreviousRegion, VK_F6, SHIFT),
    (Action::FocusAddressBar, VK_D, ALT),
    (Action::ToggleCaretBrowsing, VK_F7, 0),
    (Action::ShowHints, VK_SPACE, CONTROL | SHIFT),
];

/// Actions whose chords reach a page before the browser: pressed in a tab, the key goes
/// to the page first, and the action runs only if the page did not take the key
/// (`preventDefault`), as in other browsers. Web editors save with Ctrl+S and some
/// use Ctrl+D; taking those chords first would break them.
pub const PAGE_FIRST: &[Action] = &[Action::SavePage, Action::ToggleBookmark];

/// Built-in bindings, unchanged from the browser's original fixed shortcuts.
const DEFAULTS: &[(Action, i32, u32)] = &[
    (Action::NewTab, VK_T, CONTROL),
    // Added after users could save bindings: see `LATER_DEFAULTS`.
    (Action::NewWindow, VK_N, CONTROL),
    (Action::CloseTab, VK_W, CONTROL),
    (Action::FocusAddressBar, VK_L, CONTROL),
    (Action::FocusFind, VK_F, CONTROL),
    (Action::Print, VK_P, CONTROL),
    // Added after users could save bindings: see `LATER_DEFAULTS`.
    (Action::ShowHistory, VK_H, CONTROL),
    (Action::ReopenClosedTab, VK_T, CONTROL | SHIFT),
    (Action::NewPrivateTab, VK_N, CONTROL | SHIFT),
    (Action::NewContainerTab, VK_E, CONTROL | SHIFT),
    (Action::ZoomIn, VK_OEM_PLUS, CONTROL),
    (Action::ZoomIn, VK_ADD, CONTROL),
    // Ctrl+Shift+= is how Ctrl++ arrives on layouts where + needs Shift.
    (Action::ZoomIn, VK_OEM_PLUS, CONTROL | SHIFT),
    (Action::ZoomOut, VK_OEM_MINUS, CONTROL),
    (Action::ZoomOut, VK_SUBTRACT, CONTROL),
    (Action::ZoomReset, VK_0, CONTROL),
    (Action::ZoomReset, VK_NUMPAD0, CONTROL),
    (Action::SwitchWorkspace1, VK_1, ALT),
    (Action::SwitchWorkspace2, VK_1 + 1, ALT),
    (Action::SwitchWorkspace3, VK_1 + 2, ALT),
    (Action::SwitchWorkspace4, VK_1 + 3, ALT),
    (Action::SwitchWorkspace5, VK_1 + 4, ALT),
    (Action::SwitchWorkspace6, VK_1 + 5, ALT),
    (Action::SwitchWorkspace7, VK_1 + 6, ALT),
    (Action::SwitchWorkspace8, VK_1 + 7, ALT),
    (Action::SwitchWorkspace9, VK_9, ALT),
    (Action::Reload, VK_R, CONTROL),
    (Action::Reload, VK_F5, 0),
    // As in other browsers.
    (Action::ReloadBypassingCache, VK_R, CONTROL | SHIFT),
    (Action::ReloadBypassingCache, VK_F5, SHIFT),
    (Action::ReloadBypassingCache, VK_F5, CONTROL),
    (Action::NextTab, VK_TAB, CONTROL),
    (Action::PreviousTab, VK_TAB, CONTROL | SHIFT),
    (Action::Back, VK_LEFT, ALT),
    (Action::Forward, VK_RIGHT, ALT),
    // Not Ctrl+S, which pages such as online editors use to save.
    (Action::ToggleCompact, VK_S, CONTROL | SHIFT),
    // As in other browsers.
    (Action::ToggleDevTools, VK_F12, 0),
    (Action::ToggleDevTools, VK_I, CONTROL | SHIFT),
    // From here to the end of the list, added after users could save bindings: see
    // `LATER_DEFAULTS`. As in other browsers.
    (Action::ShowDownloads, VK_J, CONTROL),
    (Action::NextTab, VK_NEXT, CONTROL),
    (Action::PreviousTab, VK_PRIOR, CONTROL),
    (Action::Home, VK_HOME, ALT),
    (Action::SelectTab1, VK_1, CONTROL),
    (Action::SelectTab2, VK_1 + 1, CONTROL),
    (Action::SelectTab3, VK_1 + 2, CONTROL),
    (Action::SelectTab4, VK_1 + 3, CONTROL),
    (Action::SelectTab5, VK_1 + 4, CONTROL),
    (Action::SelectTab6, VK_1 + 5, CONTROL),
    (Action::SelectTab7, VK_1 + 6, CONTROL),
    (Action::SelectTab8, VK_1 + 7, CONTROL),
    (Action::SelectLastTab, VK_9, CONTROL),
    (Action::FindNext, VK_F3, 0),
    (Action::FindNext, VK_G, CONTROL),
    (Action::FindPrevious, VK_F3, SHIFT),
    (Action::FindPrevious, VK_G, CONTROL | SHIFT),
    // Added after users could save bindings: see `LATER_DEFAULTS`. The page may take
    // them first (`PAGE_FIRST`).
    (Action::SavePage, VK_S, CONTROL),
    (Action::ToggleBookmark, VK_D, CONTROL),
    (Action::ToggleFullscreen, VK_F11, 0),
    (Action::SearchTabs, VK_A, CONTROL | SHIFT),
    // As in other browsers: F6 from a page reaches the address bar first (`regions`),
    // where F6 alone used to focus it, and Alt+D focuses it as Ctrl+L does.
    (Action::FocusNextRegion, VK_F6, 0),
    (Action::FocusPreviousRegion, VK_F6, SHIFT),
    (Action::FocusAddressBar, VK_D, ALT),
    // As in Chromium and Firefox.
    (Action::ToggleCaretBrowsing, VK_F7, 0),
    // Link hints. No browser, desktop or input method on Linux uses Ctrl+Shift+Space
    // (Ctrl+Space and Alt+Space are theirs, see `RESERVED`), and it is held next to
    // the home row the labels are typed on. It reaches the browser first, so that a
    // page that takes every key cannot keep keyboard users from its links.
    (Action::ShowHints, VK_SPACE, CONTROL | SHIFT),
];

/// Chords no plugin can bind, even with the user's confirmation, because a plugin
/// holding them could take control of the interface away from the user or break what
/// pages and the system do with them. The user can still bind them to built-in actions,
/// except [`ESCAPE`], which nothing can bind.
pub const RESERVED: &[(i32, u32, &str)] = &[
    // Keep the user in control of security-relevant interface.
    (
        VK_L,
        CONTROL | SHIFT,
        "shows the browser's own lock card, whatever plugins draw",
    ),
    (VK_L, CONTROL, "focuses the address bar"),
    (VK_W, CONTROL, "closes the tab"),
    (VK_T, CONTROL, "opens a tab"),
    (VK_TAB, CONTROL, "shows the next tab"),
    (VK_TAB, CONTROL | SHIFT, "shows the previous tab"),
    (VK_ESCAPE, 0, "closes menus and dialogs"),
    (VK_F5, 0, "reloads the page"),
    (VK_R, CONTROL, "reloads the page"),
    // Editing and clipboard chords that pages and text fields rely on.
    (VK_C, CONTROL, "copies"),
    (VK_V, CONTROL, "pastes"),
    (VK_X, CONTROL, "cuts"),
    (VK_A, CONTROL, "selects all"),
    (VK_Z, CONTROL, "undoes"),
    (VK_Z, CONTROL | SHIFT, "redoes"),
    (VK_Y, CONTROL, "redoes"),
    // Chromium's own page chords.
    (VK_F, CONTROL, "finds in the page"),
    (VK_P, CONTROL, "prints"),
    (VK_S, CONTROL, "saves the page"),
    // Chords the desktop or the input method use.
    (VK_SPACE, CONTROL, "switches the input method"),
    (VK_SPACE, ALT, "opens the window menu"),
    (VK_TAB, ALT, "switches windows"),
    (VK_F4, ALT, "closes the window"),
    (
        VK_U,
        CONTROL | SHIFT,
        "types a Unicode character (GTK input method)",
    ),
    (VK_DELETE, CONTROL | ALT, "is handled by the system"),
];

/// Whether a plugin may bind `chord` at all: never a reserved chord, never one that
/// would capture typing, never one the desktop uses.
pub fn plugin_may_bind(chord: Chord) -> Result<(), String> {
    if let Some((_, _, why)) = RESERVED
        .iter()
        .find(|(key, mods, _)| Chord::new(*key, *mods) == chord)
    {
        return Err(format!("{chord} is reserved: it {why}"));
    }
    if chord.is_modifier_key() {
        return Err(format!("{chord} is a modifier, not a shortcut"));
    }
    if chord.mods == 0 && !chord.is_function_key() {
        return Err(format!("{chord} is for typing: plugins need a modifier"));
    }
    if chord.mods == SHIFT && !chord.is_function_key() {
        return Err(format!("{chord} is for typing: Shift alone is not enough"));
    }
    // Ctrl+Alt+F1 to F12 switch virtual terminals on Linux.
    if chord.has(CONTROL) && chord.has(ALT) && (VK_F1..=VK_F12).contains(&chord.key) {
        return Err(format!("{chord} is used by the system"));
    }
    Ok(())
}

/// Whether the user may bind `chord` to a built-in action. A chord is matched before
/// any text field sees it, so one that types a character would make every field in the
/// browser and in pages unusable: it needs Ctrl or Alt, or is a function key. The
/// escape chord is never bindable: the browser takes it before any binding.
pub fn user_may_bind(chord: Chord) -> Result<(), String> {
    if chord == ESCAPE {
        return Err(format!(
            "{chord} is reserved: it shows the browser's own lock card, whatever plugins draw"
        ));
    }
    if chord.is_modifier_key() {
        return Err(format!("{chord} is a modifier, not a shortcut"));
    }
    if chord.has(CONTROL) || chord.has(ALT) || chord.is_function_key() {
        Ok(())
    } else {
        Err(format!(
            "{chord} types text: a shortcut needs Ctrl or Alt, or a function key"
        ))
    }
}

/// A plugin's proposed binding for one of its commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub owner: String,
    pub command: String,
    pub chord: Chord,
    /// The user accepted it (on the consent sheet or in the settings).
    pub confirmed: bool,
}

/// What a chord runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target<'a> {
    Action(Action),
    Plugin { owner: &'a str, command: &'a str },
}

/// Why a binding was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    /// The chord may not be bound (the reason is shown to the user).
    Refused(String),
    /// Another action has the chord.
    Conflict(Action),
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindError::Refused(why) => write!(f, "{why}"),
            BindError::Conflict(action) => write!(f, "the shortcut is used by {action:?}"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keymap {
    /// The user's chords for an action, replacing its defaults (empty: unbound).
    overrides: BTreeMap<Action, Vec<Chord>>,
    suggestions: Vec<Suggestion>,
}

fn defaults(action: Action) -> Vec<Chord> {
    DEFAULTS
        .iter()
        .filter(|(a, _, _)| *a == action)
        .map(|&(_, key, mods)| Chord::new(key, mods))
        .collect()
}

impl Keymap {
    /// The chords that run `action`: the user's if they changed it, else the defaults.
    pub fn chords(&self, action: Action) -> Vec<Chord> {
        self.overrides
            .get(&action)
            .cloned()
            .unwrap_or_else(|| defaults(action))
    }

    /// Whether the user changed the action's chords.
    pub fn is_customized(&self, action: Action) -> bool {
        self.overrides.contains_key(&action)
    }

    /// The built-in action other than `except` that `chord` runs.
    fn action_with(&self, chord: Chord, except: Option<Action>) -> Option<Action> {
        Action::ALL
            .into_iter()
            .filter(|a| Some(*a) != except)
            .find(|a| self.chords(*a).contains(&chord))
    }

    /// What `chord` runs: a built-in or user binding first, then a confirmed plugin
    /// binding that no built-in binding and no reserved rule claims.
    pub fn lookup(&self, chord: Chord) -> Option<Target<'_>> {
        if let Some(action) = self.action_with(chord, None) {
            return Some(Target::Action(action));
        }
        self.suggestions
            .iter()
            .find(|s| s.confirmed && s.chord == chord && plugin_may_bind(chord).is_ok())
            .map(|s| Target::Plugin {
                owner: &s.owner,
                command: &s.command,
            })
    }

    /// Adds `chord` to `action`. A chord another action has is a conflict, unless
    /// `replace`, which takes it from that action.
    pub fn bind(&mut self, action: Action, chord: Chord, replace: bool) -> Result<(), BindError> {
        if !action.bindable_to_keys() {
            return Err(BindError::Refused(
                "this action needs the clipboard, which only a sidebar gesture can read"
                    .to_string(),
            ));
        }
        user_may_bind(chord).map_err(BindError::Refused)?;
        let mut chords = self.chords(action);
        if chords.contains(&chord) {
            return Ok(());
        }
        if let Some(other) = self.action_with(chord, Some(action)) {
            if !replace {
                return Err(BindError::Conflict(other));
            }
            self.unbind(other, chord);
        }
        chords.push(chord);
        self.overrides.insert(action, chords);
        Ok(())
    }

    /// Removes `chord` from `action`.
    pub fn unbind(&mut self, action: Action, chord: Chord) {
        let mut chords = self.chords(action);
        chords.retain(|c| *c != chord);
        self.overrides.insert(action, chords);
    }

    /// Restores the defaults of `action`, or of every action when `None`. A default
    /// chord the user gave another action stays with that action, so restoring never
    /// creates a conflict; the restored action then lacks that chord.
    pub fn reset(&mut self, action: Option<Action>) {
        let Some(action) = action else {
            self.overrides.clear();
            return;
        };
        if self.overrides.remove(&action).is_none() {
            return;
        }
        let free: Vec<Chord> = defaults(action)
            .into_iter()
            .filter(|c| self.action_with(*c, Some(action)).is_none())
            .collect();
        if free != defaults(action) {
            self.overrides.insert(action, free);
        }
    }

    /// Records a plugin's suggestion for one of its commands, inactive until confirmed.
    /// Plugin suggestions come from plugin manifests (`contributes.hotkeys`).
    /// A new suggestion for the same command replaces the old one.
    pub fn suggest(&mut self, owner: &str, command: &str, chord: Chord) {
        self.suggestions
            .retain(|s| !(s.owner == owner && s.command == command));
        self.suggestions.push(Suggestion {
            owner: owner.to_string(),
            command: command.to_string(),
            chord,
            confirmed: false,
        });
    }

    /// Activates a plugin's suggestion after the user accepted it. Refused for
    /// reserved chords and for chords a built-in, user or other plugin binding has.
    pub fn confirm(&mut self, owner: &str, command: &str) -> Result<(), BindError> {
        let index = self
            .suggestions
            .iter()
            .position(|s| s.owner == owner && s.command == command)
            .ok_or_else(|| BindError::Refused(format!("{owner} suggested no {command:?}")))?;
        let chord = self.suggestions[index].chord;
        plugin_may_bind(chord).map_err(BindError::Refused)?;
        if let Some(action) = self.action_with(chord, None) {
            return Err(BindError::Conflict(action));
        }
        if self
            .suggestions
            .iter()
            .any(|s| s.confirmed && s.chord == chord)
        {
            return Err(BindError::Refused(format!(
                "{chord} is bound to another plugin's command"
            )));
        }
        self.suggestions[index].confirmed = true;
        Ok(())
    }

    /// Every plugin's suggestions, confirmed or not.
    pub fn suggestions(&self) -> &[Suggestion] {
        &self.suggestions
    }

    /// Drops every suggestion of plugin `owner` (it was stopped or removed).
    pub fn withdraw(&mut self, owner: &str) {
        self.suggestions.retain(|s| s.owner != owner);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    /// Plugin suggestions that cannot be active as suggested: reserved chords and
    /// chords a built-in or user binding has. The settings list them so the user can
    /// give the command another chord.
    pub fn conflicts(&self) -> Vec<&Suggestion> {
        self.suggestions
            .iter()
            .filter(|s| {
                plugin_may_bind(s.chord).is_err() || self.action_with(s.chord, None).is_some()
            })
            .collect()
    }

    /// The user's bindings in the form `settings.json` keeps them.
    pub fn saved(&self) -> BTreeMap<String, Vec<String>> {
        self.overrides
            .iter()
            .map(|(action, chords)| {
                (
                    action_name(*action),
                    chords.iter().map(Chord::to_string).collect(),
                )
            })
            .collect()
    }

    /// Rebuilds the user's bindings from `settings.json`, dropping, with a warning
    /// each, unknown actions, unreadable or unbindable chords and chords another action
    /// already has.
    pub fn restore(saved: &BTreeMap<String, Vec<String>>) -> (Keymap, Vec<String>) {
        let mut warnings = Vec::new();
        let mut parsed: Vec<(Action, Vec<Chord>)> = Vec::new();
        for (name, texts) in saved {
            let Some(action) = action_from_name(name) else {
                warnings.push(format!(
                    "ignoring shortcuts for the unknown action {}",
                    shown(name)
                ));
                continue;
            };
            let mut chords = Vec::new();
            for text in texts {
                let refused = match text.parse::<Chord>() {
                    Err(e) => Some(e),
                    Ok(_) if !action.bindable_to_keys() => {
                        Some(format!("{name} cannot be bound to a key"))
                    }
                    Ok(chord) => user_may_bind(chord).err().or_else(|| {
                        chords.push(chord);
                        None
                    }),
                };
                if let Some(why) = refused {
                    warnings.push(format!(
                        "ignoring the shortcut {} for {name}: {why}",
                        shown(text)
                    ));
                }
            }
            chords.dedup();
            parsed.push((action, chords));
        }
        // Conflicts are judged against the final layer: defaults count only for actions
        // the user did not change.
        let overridden: BTreeSet<Action> = parsed.iter().map(|(a, _)| *a).collect();
        let mut keymap = Keymap::default();
        for (action, chords) in parsed {
            let mut kept = Vec::new();
            for chord in chords {
                let taken_by_default = DEFAULTS.iter().find(|&&(a, key, mods)| {
                    a != action
                        && !overridden.contains(&a)
                        && Chord::new(key, mods) == chord
                        && !LATER_DEFAULTS.contains(&(a, key, mods))
                });
                let taken = taken_by_default.map(|(a, _, _)| *a).or_else(|| {
                    keymap
                        .overrides
                        .iter()
                        .find(|(_, c)| c.contains(&chord))
                        .map(|(a, _)| *a)
                });
                match taken {
                    Some(other) => warnings.push(format!(
                        "ignoring the shortcut {chord} for {}: {} has it",
                        action_name(action),
                        action_name(other)
                    )),
                    None if !kept.contains(&chord) => kept.push(chord),
                    None => {}
                }
            }
            keymap.overrides.insert(action, kept);
        }
        for &(action, key, mods) in LATER_DEFAULTS {
            let chord = Chord::new(key, mods);
            let holder = keymap
                .overrides
                .iter()
                .find(|(a, c)| **a != action && c.contains(&chord))
                .map(|(a, _)| *a);
            if let (Some(holder), false) = (holder, overridden.contains(&action)) {
                keymap.unbind(action, chord);
                warnings.push(format!(
                    "{} has no shortcut {chord}: the saved settings give it to {}",
                    action_name(action),
                    action_name(holder)
                ));
            }
        }
        (keymap, warnings)
    }
}

/// A value from the profile, quoted and cut short for a warning.
pub(crate) fn shown(text: &str) -> String {
    let cut: String = text.chars().take(MAX_CHORD_TEXT).collect();
    if cut.len() < text.len() {
        format!("{cut:?}...")
    } else {
        format!("{cut:?}")
    }
}

pub(crate) fn action_name(action: Action) -> String {
    match serde_json::to_value(action) {
        Ok(serde_json::Value::String(name)) => name,
        // Unit variants always serialize to their name (see the `actions` tests).
        _ => format!("{action:?}"),
    }
}

pub(crate) fn action_from_name(name: &str) -> Option<Action> {
    serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
}

/// Pointer gestures on the sidebar, recognised by the UI page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    /// Middle-click on empty space in the tab list.
    SidebarEmptyMiddleClick,
    /// Double-click on empty space in the tab list.
    SidebarEmptyDoubleClick,
}

impl Gesture {
    pub const ALL: [Gesture; 2] = [
        Gesture::SidebarEmptyMiddleClick,
        Gesture::SidebarEmptyDoubleClick,
    ];

    /// What the gesture does until the user changes it.
    pub fn default_action(self) -> Option<Action> {
        match self {
            Gesture::SidebarEmptyMiddleClick => Some(Action::OpenTabFromClipboard),
            Gesture::SidebarEmptyDoubleClick => Some(Action::NewTab),
        }
    }
}

/// The action bound to each gesture: the user's choice or the default. A gesture can
/// run any action, including ones that read the clipboard, because it is handled by the
/// UI page while it handles the user's input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gestures {
    /// `None`: the user turned the gesture off.
    overrides: BTreeMap<Gesture, Option<Action>>,
}

impl Gestures {
    pub fn action(&self, gesture: Gesture) -> Option<Action> {
        self.overrides
            .get(&gesture)
            .copied()
            .unwrap_or_else(|| gesture.default_action())
    }

    pub fn is_customized(&self, gesture: Gesture) -> bool {
        self.overrides.contains_key(&gesture)
    }

    /// Binds a gesture; binding it to its default forgets the override.
    pub fn set(&mut self, gesture: Gesture, action: Option<Action>) {
        if action == gesture.default_action() {
            self.overrides.remove(&gesture);
        } else {
            self.overrides.insert(gesture, action);
        }
    }

    pub fn saved(&self) -> BTreeMap<String, Option<String>> {
        self.overrides
            .iter()
            .map(|(gesture, action)| (gesture_name(*gesture), action.map(action_name)))
            .collect()
    }

    /// Rebuilds the gesture bindings from `settings.json`, dropping unknown gestures
    /// and actions with a warning each.
    pub fn restore(saved: &BTreeMap<String, Option<String>>) -> (Gestures, Vec<String>) {
        let mut gestures = Gestures::default();
        let mut warnings = Vec::new();
        for (name, action) in saved {
            let gesture: Option<Gesture> =
                serde_json::from_value(serde_json::Value::String(name.clone())).ok();
            let Some(gesture) = gesture else {
                warnings.push(format!("ignoring the unknown gesture {}", shown(name)));
                continue;
            };
            match action.as_deref().map(action_from_name) {
                Some(None) => warnings.push(format!(
                    "ignoring the gesture {name}: unknown action {}",
                    shown(action.as_deref().unwrap_or(""))
                )),
                Some(Some(action)) => gestures.set(gesture, Some(action)),
                None => gestures.set(gesture, None),
            }
        }
        (gestures, warnings)
    }
}

fn gesture_name(gesture: Gesture) -> String {
    match serde_json::to_value(gesture) {
        Ok(serde_json::Value::String(name)) => name,
        // Unit variants always serialize to their name.
        _ => format!("{gesture:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::commands::Command;

    /// The browser's fixed shortcut table before the keymap, kept as the oracle the
    /// defaults must reproduce.
    fn previous_shortcut(key_code: i32, modifiers: u32) -> Option<Command> {
        let mods = modifiers & (SHIFT | CONTROL | ALT);
        match (mods, key_code) {
            (CONTROL, VK_T) => Some(Command::NewTab),
            // Added with more than one window.
            (CONTROL, VK_N) => Some(Command::NewWindow),
            (CONTROL, VK_W) => Some(Command::CloseTab { id: None }),
            (CONTROL, VK_L) => Some(Command::FocusAddressBar),
            (CONTROL, VK_F) => Some(Command::FocusFind),
            // Added with printing as saving a PDF.
            (CONTROL, VK_P) => Some(Command::Print),
            (m, VK_T) if m == CONTROL | SHIFT => Some(Command::ReopenClosedTab),
            (m, VK_N) if m == CONTROL | SHIFT => Some(Command::NewPrivateTab),
            (CONTROL, VK_OEM_PLUS | VK_ADD) => Some(Command::ZoomIn),
            (m, VK_OEM_PLUS) if m == CONTROL | SHIFT => Some(Command::ZoomIn),
            (CONTROL, VK_OEM_MINUS | VK_SUBTRACT) => Some(Command::ZoomOut),
            (CONTROL, VK_0 | VK_NUMPAD0) => Some(Command::ZoomReset),
            (ALT, k) if (VK_1..=VK_9).contains(&k) => Some(Command::SwitchWorkspaceAt {
                index: (k - VK_1) as usize,
            }),
            (CONTROL, VK_R) | (0, VK_F5) => Some(Command::Reload),
            (CONTROL, VK_TAB) => Some(Command::NextTab),
            (m, VK_TAB) if m == CONTROL | SHIFT => Some(Command::PreviousTab),
            (ALT, VK_LEFT) => Some(Command::Back),
            (ALT, VK_RIGHT) => Some(Command::Forward),
            // Added with the dock of developer tools.
            (0, VK_F12) => Some(Command::ToggleDevTools),
            (m, VK_I) if m == CONTROL | SHIFT => Some(Command::ToggleDevTools),
            // Added with reloading past the cache.
            (m, VK_R) if m == CONTROL | SHIFT => Some(Command::ReloadBypassingCache),
            (SHIFT, VK_F5) | (CONTROL, VK_F5) => Some(Command::ReloadBypassingCache),
            // Added with the shortcuts of other browsers: tabs by position, the page
            // keys for tabs, Alt+Home and F6.
            (CONTROL, k) if (VK_1..VK_9).contains(&k) => Some(Command::ActivateTabAt {
                index: Some((k - VK_1) as usize),
            }),
            (CONTROL, VK_9) => Some(Command::ActivateTabAt { index: None }),
            (CONTROL, VK_NEXT) => Some(Command::NextTab),
            (CONTROL, VK_PRIOR) => Some(Command::PreviousTab),
            (ALT, VK_HOME) => Some(Command::Home),
            // F6 focused the address bar until it moved the focus between the
            // window's regions (`regions`), which it does without a single command:
            // from a page, it still reaches the address bar first.
            (0, VK_F6) => None,
            // Added with keyboard navigation: Alt+D as in other browsers.
            (ALT, VK_D) => Some(Command::FocusAddressBar),
            _ => None,
        }
    }

    fn command_of(keymap: &Keymap, key: i32, modifiers: u32) -> Option<Command> {
        match keymap.lookup(Chord::new(key, modifiers)) {
            Some(Target::Action(action)) => action.command(),
            Some(Target::Plugin { .. }) => panic!("plugin binding in the default keymap"),
            None => None,
        }
    }

    /// The default keymap's command for a key event, as the old fixed table's tests
    /// called it.
    fn shortcut(key: i32, modifiers: u32) -> Option<Command> {
        command_of(&Keymap::default(), key, modifiers)
    }

    #[test]
    fn saving_and_bookmarking_use_other_browsers_chords_and_let_the_page_go_first() {
        let keymap = Keymap::default();
        for (action, key) in [(Action::SavePage, VK_S), (Action::ToggleBookmark, VK_D)] {
            assert_eq!(
                keymap.lookup(Chord::new(key, CONTROL)),
                Some(Target::Action(action))
            );
            assert!(PAGE_FIRST.contains(&action), "{action:?}");
        }
        assert_eq!(
            keymap.lookup(Chord::new(VK_F11, 0)),
            Some(Target::Action(Action::ToggleFullscreen))
        );
        // Chords that must keep working inside web editors' own handling stay
        // with the browser: closing and opening tabs are not the page's to take.
        for action in [Action::CloseTab, Action::NewTab, Action::Print] {
            assert!(!PAGE_FIRST.contains(&action), "{action:?}");
        }
    }

    #[test]
    fn maps_shortcuts() {
        assert_eq!(shortcut(VK_T, CONTROL), Some(Command::NewTab));
        assert_eq!(
            shortcut(VK_N, CONTROL | SHIFT),
            Some(Command::NewPrivateTab)
        );
        assert_eq!(shortcut(VK_N, CONTROL), Some(Command::NewWindow));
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
    fn ignores_non_modifier_flags() {
        // Caps lock (bit 0) must not break shortcuts.
        assert_eq!(shortcut(VK_T, CONTROL | 1), Some(Command::NewTab));
    }

    fn chord(text: &str) -> Chord {
        text.parse().unwrap()
    }

    #[test]
    fn altgr_types_on_windows_and_ctrl_alt_without_it_is_a_chord() {
        assert!(types_with_altgr(CONTROL | ALT | ALTGR, true));
        assert!(types_with_altgr(CONTROL | ALT | SHIFT | ALTGR, true));
        assert!(!types_with_altgr(CONTROL | ALT, true));
        // Elsewhere AltGr does not arrive as Ctrl+Alt; nothing changes there.
        assert!(!types_with_altgr(CONTROL | ALT | ALTGR, false));
    }

    #[test]
    fn defaults_map_every_key_to_the_same_command_as_before() {
        let keymap = Keymap::default();
        // Every key code under every combination of the low eight flag bits, which
        // include caps lock (bit 0), num lock (bit 8 is outside) and mouse buttons.
        for key in 0..=255 {
            for flags in 0..=0xFFu32 {
                for extra in [0, 1 << 8, 1 << 12] {
                    let modifiers = flags | extra;
                    assert_eq!(
                        command_of(&keymap, key, modifiers),
                        previous_shortcut(key, modifiers),
                        "key {key:#x} flags {modifiers:#x}"
                    );
                }
            }
        }
    }

    #[test]
    fn f6_moves_between_regions_and_alt_d_focuses_the_address_bar() {
        let keymap = Keymap::default();
        let action = |key, mods| match keymap.lookup(Chord::new(key, mods)) {
            Some(Target::Action(action)) => Some(action),
            _ => None,
        };
        assert_eq!(action(VK_F6, 0), Some(Action::FocusNextRegion));
        assert_eq!(action(VK_F6, SHIFT), Some(Action::FocusPreviousRegion));
        assert_eq!(action(VK_D, ALT), Some(Action::FocusAddressBar));
        assert_eq!(action(VK_L, CONTROL), Some(Action::FocusAddressBar));
        assert_eq!(action(VK_F7, 0), Some(Action::ToggleCaretBrowsing));
        // Link hints: Ctrl+Shift+Space, never the input method's Ctrl+Space; the new
        // tab variant has no chord of its own (Shift on the last letter does it).
        assert_eq!(action(VK_SPACE, CONTROL | SHIFT), Some(Action::ShowHints));
        assert_eq!(action(VK_SPACE, CONTROL), None);
        assert!(Keymap::default().chords(Action::ShowHintsNewTab).is_empty());
        assert!(!PAGE_FIRST.contains(&Action::ShowHints));
    }

    #[test]
    fn a_saved_f6_for_the_address_bar_keeps_it() {
        // Saved when F6 focused the address bar: the user's binding wins and region
        // cycling goes without F6, with a warning.
        let saved = BTreeMap::from([(
            "focus_address_bar".to_string(),
            vec!["Ctrl+L".to_string(), "F6".to_string()],
        )]);
        let (keymap, warnings) = Keymap::restore(&saved);
        assert_eq!(
            keymap.lookup(chord("F6")),
            Some(Target::Action(Action::FocusAddressBar))
        );
        assert_eq!(
            keymap.chords(Action::FocusPreviousRegion),
            vec![chord("Shift+F6")]
        );
        assert!(keymap.chords(Action::FocusNextRegion).is_empty());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("focus_next_region"), "{warnings:?}");
    }

    #[test]
    fn chords_print_and_parse_back() {
        for &(_, key, mods) in DEFAULTS {
            let chord = Chord::new(key, mods);
            assert_eq!(chord.to_string().parse::<Chord>(), Ok(chord), "{chord}");
        }
        for key in 0..=255 {
            for mods in [0, SHIFT, CONTROL, ALT, CONTROL | ALT | SHIFT] {
                let chord = Chord::new(key, mods);
                if key_name(key).is_some() {
                    assert_eq!(chord.to_string().parse::<Chord>(), Ok(chord), "{chord}");
                }
            }
        }
        assert_eq!(chord("Ctrl+Shift+T").to_string(), "Ctrl+Shift+T");
        assert_eq!(Chord::new(VK_OEM_PLUS, CONTROL).to_string(), "Ctrl+Plus");
        assert_eq!(Chord::new(VK_F5, 0).to_string(), "F5");
    }

    #[test]
    fn parsing_accepts_any_case_and_order_but_nothing_else() {
        let expected = Chord::new(VK_T, CONTROL | SHIFT);
        for text in ["ctrl+shift+t", "SHIFT+CTRL+T", "Control+Shift+t"] {
            assert_eq!(text.parse::<Chord>(), Ok(expected), "{text}");
        }
        for hostile in [
            "",
            "+",
            "Ctrl+",
            "Ctrl++",
            "Ctrl+Ctrl+T",
            "Ctrl+control+T",
            "Super+T",
            "Meta+T",
            "Ctrl+Shift",
            "Ctrl+TT",
            "Ctrl+F0",
            "Ctrl+F25",
            "Ctrl+F01",
            "Ctrl+Numpad10",
            "Ctrl+é",
            "Ctrl+\u{0}",
            "Ctrl+T\n",
            " Ctrl+T",
            "Ctrl + T",
            &format!("Ctrl+{}", "A".repeat(100)),
            &"Ctrl+".repeat(20),
        ] {
            assert!(hostile.parse::<Chord>().is_err(), "{hostile:?}");
        }
    }

    #[test]
    fn plugins_can_never_bind_reserved_chords() {
        for &(key, mods, why) in RESERVED {
            assert!(!why.is_empty());
            let chord = Chord::new(key, mods);
            assert!(plugin_may_bind(chord).is_err(), "{chord}");
            // Not even confirmed by the user.
            let mut keymap = Keymap::default();
            keymap.suggest("org.example.p", "cmd", chord);
            assert!(keymap.confirm("org.example.p", "cmd").is_err(), "{chord}");
            assert!(!matches!(keymap.lookup(chord), Some(Target::Plugin { .. })));
        }
    }

    #[test]
    fn plugins_cannot_bind_keys_that_type() {
        for key in 0..=255 {
            let chord = Chord::new(key, 0);
            let function = (VK_F1..=VK_F24).contains(&key);
            if !function {
                assert!(plugin_may_bind(chord).is_err(), "{chord}");
                assert!(
                    plugin_may_bind(Chord::new(key, SHIFT)).is_err(),
                    "Shift+{chord}"
                );
            }
        }
        for n in 0..12 {
            assert!(plugin_may_bind(Chord::new(VK_F1 + n, CONTROL | ALT)).is_err());
        }
        assert!(plugin_may_bind(chord("F7")).is_ok());
        assert!(plugin_may_bind(chord("Ctrl+Alt+R")).is_ok());
        assert!(plugin_may_bind(Chord::new(VK_CONTROL, CONTROL)).is_err());
    }

    #[test]
    fn a_plugin_suggestion_is_inactive_until_confirmed() {
        let mut keymap = Keymap::default();
        keymap.suggest("org.example.p", "reset", chord("Ctrl+Alt+R"));
        assert_eq!(keymap.lookup(chord("Ctrl+Alt+R")), None);
        keymap.confirm("org.example.p", "reset").unwrap();
        assert_eq!(
            keymap.lookup(chord("Ctrl+Alt+R")),
            Some(Target::Plugin {
                owner: "org.example.p",
                command: "reset"
            })
        );
        assert!(keymap.conflicts().is_empty());
    }

    #[test]
    fn a_plugin_suggestion_never_displaces_a_built_in_or_user_binding() {
        let mut keymap = Keymap::default();
        // A default chord: refused on confirmation, listed as a conflict.
        keymap.suggest("org.example.p", "zoom", chord("Ctrl+Minus"));
        assert_eq!(
            keymap.confirm("org.example.p", "zoom"),
            Err(BindError::Conflict(Action::ZoomOut))
        );
        assert_eq!(
            keymap.lookup(chord("Ctrl+Minus")),
            Some(Target::Action(Action::ZoomOut))
        );
        assert_eq!(keymap.conflicts().len(), 1);
        // A confirmed suggestion yields when the user binds its chord to a built-in.
        keymap.suggest("org.example.p", "reset", chord("Ctrl+Alt+R"));
        keymap.confirm("org.example.p", "reset").unwrap();
        keymap
            .bind(Action::Home, chord("Ctrl+Alt+R"), false)
            .unwrap();
        assert_eq!(
            keymap.lookup(chord("Ctrl+Alt+R")),
            Some(Target::Action(Action::Home))
        );
        assert_eq!(keymap.conflicts().len(), 2);
        // Two plugins cannot share a chord.
        keymap.suggest("org.example.q", "go", chord("Ctrl+Alt+G"));
        keymap.suggest("org.example.r", "go", chord("Ctrl+Alt+G"));
        keymap.confirm("org.example.q", "go").unwrap();
        assert!(keymap.confirm("org.example.r", "go").is_err());
    }

    #[test]
    fn a_withdrawn_plugin_binds_nothing_and_frees_its_chords() {
        let mut keymap = Keymap::default();
        keymap.suggest("org.example.q", "go", chord("Ctrl+Alt+G"));
        keymap.suggest("org.example.q", "stop", chord("Ctrl+Alt+S"));
        keymap.suggest("org.example.r", "go", chord("Ctrl+Alt+G"));
        keymap.confirm("org.example.q", "go").unwrap();
        keymap.withdraw("org.example.q");
        assert_eq!(keymap.lookup(chord("Ctrl+Alt+G")), None);
        assert!(
            keymap
                .suggestions()
                .iter()
                .all(|s| s.owner == "org.example.r")
        );
        keymap.confirm("org.example.r", "go").unwrap();
        assert_eq!(
            keymap.lookup(chord("Ctrl+Alt+G")),
            Some(Target::Plugin {
                owner: "org.example.r",
                command: "go"
            })
        );
    }

    #[test]
    fn user_bindings_replace_defaults_and_detect_conflicts() {
        let mut keymap = Keymap::default();
        assert_eq!(
            keymap.bind(Action::Home, chord("Ctrl+T"), false),
            Err(BindError::Conflict(Action::NewTab))
        );
        assert_eq!(
            keymap.lookup(chord("Ctrl+T")),
            Some(Target::Action(Action::NewTab))
        );
        keymap.bind(Action::Home, chord("Ctrl+T"), true).unwrap();
        assert_eq!(
            keymap.lookup(chord("Ctrl+T")),
            Some(Target::Action(Action::Home))
        );
        assert!(keymap.chords(Action::NewTab).is_empty());
        assert!(keymap.is_customized(Action::NewTab));
        // Binding twice is harmless; unbinding removes only that chord.
        keymap.bind(Action::Reload, chord("Ctrl+R"), false).unwrap();
        keymap.unbind(Action::Reload, chord("F5"));
        assert_eq!(keymap.chords(Action::Reload), vec![chord("Ctrl+R")]);
        assert_eq!(keymap.lookup(chord("F5")), None);
    }

    #[test]
    fn users_cannot_bind_typing_keys_or_the_clipboard_action() {
        let mut keymap = Keymap::default();
        for text in ["A", "Shift+A", "Space", "Escape", "Enter", "Shift+Tab"] {
            assert!(
                matches!(
                    keymap.bind(Action::Home, chord(text), false),
                    Err(BindError::Refused(_))
                ),
                "{text}"
            );
        }
        // A function key no default uses (F7 turns caret browsing on or off).
        assert!(keymap.bind(Action::Home, chord("F8"), false).is_ok());
        assert!(keymap.bind(Action::Stop, chord("Alt+S"), false).is_ok());
        assert!(matches!(
            keymap.bind(Action::OpenTabFromClipboard, chord("Ctrl+Alt+V"), false),
            Err(BindError::Refused(_))
        ));
    }

    #[test]
    fn nobody_can_bind_the_escape_chord() {
        let escape = chord("Ctrl+Shift+L");
        assert_eq!(ESCAPE, escape);
        assert!(plugin_may_bind(escape).is_err());
        assert!(user_may_bind(escape).is_err());
        assert!(
            DEFAULTS
                .iter()
                .all(|&(_, key, mods)| Chord::new(key, mods) != escape)
        );
        let mut keymap = Keymap::default();
        for action in [Action::Home, Action::FocusAddressBar, Action::NewTab] {
            for replace in [false, true] {
                assert!(
                    matches!(
                        keymap.bind(action, escape, replace),
                        Err(BindError::Refused(_))
                    ),
                    "{action:?} {replace}"
                );
            }
        }
        assert_eq!(keymap.lookup(escape), None);
        // A settings file that has it, however written, loses it with a warning each.
        let saved: BTreeMap<String, Vec<String>> = [(
            "home".to_string(),
            vec![
                "Ctrl+Shift+L".to_string(),
                "shift+ctrl+l".to_string(),
                "Alt+H".to_string(),
            ],
        )]
        .into_iter()
        .collect();
        let (keymap, warnings) = Keymap::restore(&saved);
        assert_eq!(warnings.len(), 2, "{warnings:#?}");
        assert_eq!(keymap.chords(Action::Home), vec![chord("Alt+H")]);
        assert_eq!(keymap.lookup(escape), None);
    }

    #[test]
    fn resetting_restores_defaults_without_creating_conflicts() {
        let mut keymap = Keymap::default();
        keymap.bind(Action::Home, chord("Ctrl+T"), true).unwrap();
        keymap.reset(Some(Action::NewTab));
        // Ctrl+T stays with Home; New tab has no chord left to restore.
        assert_eq!(
            keymap.lookup(chord("Ctrl+T")),
            Some(Target::Action(Action::Home))
        );
        assert!(keymap.chords(Action::NewTab).is_empty());
        keymap.reset(None);
        assert_eq!(keymap, Keymap::default());
        assert_eq!(
            keymap.lookup(chord("Ctrl+T")),
            Some(Target::Action(Action::NewTab))
        );
    }

    #[test]
    fn saved_bindings_load_back() {
        let mut keymap = Keymap::default();
        keymap.bind(Action::Home, chord("Alt+Home"), false).unwrap();
        keymap
            .bind(Action::NewTab, chord("Ctrl+Shift+Y"), false)
            .unwrap();
        keymap.unbind(Action::Reload, chord("F5"));
        let saved = keymap.saved();
        assert_eq!(saved["new_tab"], vec!["Ctrl+T", "Ctrl+Shift+Y"]);
        assert_eq!(saved["reload"], vec!["Ctrl+R"]);
        let (restored, warnings) = Keymap::restore(&saved);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(restored, keymap);
    }

    #[test]
    fn a_saved_binding_keeps_a_chord_a_later_default_wants() {
        // Saved before Ctrl+N opened a window: the user's New tab binding wins.
        let saved: BTreeMap<String, Vec<String>> = [(
            "new_tab".to_string(),
            vec!["Ctrl+T".to_string(), "Ctrl+N".to_string()],
        )]
        .into_iter()
        .collect();
        let (keymap, warnings) = Keymap::restore(&saved);
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("new_window"), "{warnings:?}");
        assert_eq!(
            keymap.lookup(chord("Ctrl+N")),
            Some(Target::Action(Action::NewTab))
        );
        assert!(keymap.chords(Action::NewWindow).is_empty());
        // Saved again, the file loads back without a warning.
        let (again, warnings) = Keymap::restore(&keymap.saved());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(again, keymap);
        // Without such a binding, Ctrl+N opens a window.
        let (plain, warnings) = Keymap::restore(&BTreeMap::new());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            plain.lookup(chord("Ctrl+N")),
            Some(Target::Action(Action::NewWindow))
        );
    }

    #[test]
    fn every_later_default_is_a_default() {
        for entry in LATER_DEFAULTS {
            assert!(DEFAULTS.contains(entry), "{entry:?}");
        }
    }

    #[test]
    fn hostile_saved_bindings_are_dropped_with_a_warning_each() {
        let saved: BTreeMap<String, Vec<String>> = [
            ("format_disk", vec!["Ctrl+Q"]),
            ("NEW_TAB", vec!["Ctrl+Q"]),
            ("home", vec!["Ctrl+Ctrl+H", "A", "Ctrl+T", "", "Alt+H"]),
            ("open_tab_from_clipboard", vec!["Ctrl+Alt+V"]),
            ("stop", vec!["Alt+H"]),
        ]
        .into_iter()
        .map(|(a, c)| (a.to_string(), c.into_iter().map(String::from).collect()))
        .collect();
        let (keymap, warnings) = Keymap::restore(&saved);
        // Unknown action (twice), repeated modifier, typing key, Ctrl+T (New tab's
        // default), empty, the clipboard action, and Alt+H (Home has it already).
        assert_eq!(warnings.len(), 8, "{warnings:#?}");
        assert_eq!(keymap.chords(Action::Home), vec![chord("Alt+H")]);
        assert!(keymap.chords(Action::Stop).is_empty());
        assert_eq!(
            keymap.lookup(chord("Ctrl+T")),
            Some(Target::Action(Action::NewTab))
        );
        assert!(keymap.chords(Action::OpenTabFromClipboard).is_empty());
    }

    #[test]
    fn a_default_chord_moved_to_another_action_survives_a_reload() {
        // The user gave Ctrl+T to Home and New tab lost it: whichever order the file
        // lists them in, both load without conflict.
        let saved: BTreeMap<String, Vec<String>> = [
            ("home".to_string(), vec!["Ctrl+T".to_string()]),
            ("new_tab".to_string(), vec![]),
        ]
        .into_iter()
        .collect();
        let (keymap, warnings) = Keymap::restore(&saved);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            keymap.lookup(chord("Ctrl+T")),
            Some(Target::Action(Action::Home))
        );
    }

    #[test]
    fn warnings_cut_oversized_values_short() {
        let long = "x".repeat(10_000);
        let saved: BTreeMap<String, Vec<String>> =
            [(long.clone(), vec![]), ("home".to_string(), vec![long])]
                .into_iter()
                .collect();
        let (_, warnings) = Keymap::restore(&saved);
        assert_eq!(warnings.len(), 2);
        assert!(warnings.iter().all(|w| w.len() < 300), "{warnings:?}");
    }

    #[test]
    fn gestures_default_to_the_clipboard_and_a_new_tab() {
        let gestures = Gestures::default();
        assert_eq!(
            gestures.action(Gesture::SidebarEmptyMiddleClick),
            Some(Action::OpenTabFromClipboard)
        );
        assert_eq!(
            gestures.action(Gesture::SidebarEmptyDoubleClick),
            Some(Action::NewTab)
        );
    }

    #[test]
    fn gesture_bindings_are_saved_validated_and_restored() {
        let mut gestures = Gestures::default();
        gestures.set(Gesture::SidebarEmptyMiddleClick, None);
        gestures.set(Gesture::SidebarEmptyDoubleClick, Some(Action::NewTab));
        assert!(!gestures.is_customized(Gesture::SidebarEmptyDoubleClick));
        let saved = gestures.saved();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved["sidebar_empty_middle_click"], None);
        let (restored, warnings) = Gestures::restore(&saved);
        assert!(warnings.is_empty());
        assert_eq!(restored, gestures);

        let hostile: BTreeMap<String, Option<String>> = [
            ("triple_click".to_string(), Some("new_tab".to_string())),
            (
                "sidebar_empty_double_click".to_string(),
                Some("navigate".to_string()),
            ),
            (
                "sidebar_empty_middle_click".to_string(),
                Some("reopen_closed_tab".to_string()),
            ),
        ]
        .into_iter()
        .collect();
        let (restored, warnings) = Gestures::restore(&hostile);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert_eq!(
            restored.action(Gesture::SidebarEmptyMiddleClick),
            Some(Action::ReopenClosedTab)
        );
        assert_eq!(
            restored.action(Gesture::SidebarEmptyDoubleClick),
            Some(Action::NewTab)
        );
    }
}
