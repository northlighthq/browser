//! Vim mode: single keys (`j`, `G`, `/`) and two-key sequences (`gg`) that run actions
//! in a tab's page, as Vimium does. Off by default.
//!
//! It is a layer of its own beside the keymap, because its keys type text: the keymap
//! takes only chords with Ctrl or Alt or a function key (`keymap::user_may_bind`), and
//! must keep doing so. Vim keys are characters as the keyboard layout gives them (a `/`
//! typed with Shift+7 is a `/`), and they never act while a field has the focus, while
//! the page is fullscreen, while link hints are shown, in insert mode (`i`, left with
//! Escape), or when the page took the key itself. Those rules are [`resolve`]'s, so that
//! they are tested here; the keyboard handler only gathers the facts.

use super::actions::Action;
use super::keymap::{action_from_name, action_name, shown};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// Longest key sequence, in keys.
pub const MAX_KEYS: usize = 2;

/// How long the first key of a sequence waits for the second, in ms: Vim's default
/// `timeoutlen`.
pub const SEQUENCE_TIMEOUT_MS: u64 = 1000;

/// The default keys, as in Vimium. Escape leaves insert mode and is not a binding.
const DEFAULTS: &[(Action, &str)] = &[
    (Action::ScrollDown, "j"),
    (Action::ScrollUp, "k"),
    (Action::ScrollHalfPageDown, "d"),
    (Action::ScrollHalfPageUp, "u"),
    (Action::ScrollToTop, "gg"),
    (Action::ScrollToBottom, "G"),
    (Action::Back, "H"),
    (Action::Forward, "L"),
    (Action::PreviousTab, "J"),
    (Action::NextTab, "K"),
    (Action::ShowHints, "f"),
    (Action::ShowHintsNewTab, "F"),
    (Action::FocusFind, "/"),
    (Action::CloseTab, "x"),
    (Action::FocusAddressBar, "o"),
    (Action::NewTab, "t"),
    (Action::PassKeysToPage, "i"),
];

/// Whether `keys` can be a Vim binding: one or two characters that type something
/// visible. Controls (Escape, Enter, Tab, Backspace) and spaces are refused, as they
/// are the page's or leave modes.
pub fn valid_keys(keys: &str) -> Result<(), String> {
    let count = keys.chars().count();
    if count == 0 || count > MAX_KEYS {
        return Err(format!(
            "{} is not a Vim key: use one or two keys",
            shown(keys)
        ));
    }
    if let Some(c) = keys.chars().find(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!(
            "{} is not a Vim key: {c:?} types nothing visible",
            shown(keys)
        ));
    }
    Ok(())
}

/// Why keys were not bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    /// Another action has these keys, or keys that start with them or that they start
    /// with (`g` and `gg` cannot both be bound).
    Conflict(Action),
    Refused(String),
}

/// The Vim keys of every action: the defaults, with the user's changes on top.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VimMap {
    /// Actions whose keys the user changed, with their keys (possibly none).
    overrides: BTreeMap<Action, Vec<String>>,
}

/// What a key typed in a page does in Vim mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Runs the action; the key is taken.
    Run(Action),
    /// The first key of a sequence: taken, waiting for the next.
    Wait,
    /// Not Vim's: the key goes on as if Vim mode were off.
    Pass,
}

/// What the keyboard handler knows when a key is typed in a tab's page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Context {
    pub enabled: bool,
    /// A text field, editable element or other editor of the page has the focus.
    pub editable: bool,
    /// Insert mode: keys go to the page until Escape.
    pub insert: bool,
    /// The page has the screen (and may have locked the keyboard).
    pub fullscreen: bool,
    /// Link hints are shown and take every key.
    pub hints: bool,
    /// Ctrl, Alt or Meta is held: the key is a chord, the keymap's.
    pub chord: bool,
}

impl Context {
    /// Whether Vim may look at a key at all.
    pub fn listens(&self) -> bool {
        self.enabled
            && !self.editable
            && !self.insert
            && !self.fullscreen
            && !self.hints
            && !self.chord
    }
}

/// The first key of a sequence and when it was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub key: char,
    pub at_ms: u64,
}

impl VimMap {
    /// The keys of `action`.
    pub fn keys(&self, action: Action) -> Vec<String> {
        match self.overrides.get(&action) {
            Some(keys) => keys.clone(),
            None => DEFAULTS
                .iter()
                .filter(|(a, _)| *a == action)
                .map(|(_, k)| (*k).to_string())
                .collect(),
        }
    }

    /// Whether the user changed the keys of `action`.
    pub fn is_customized(&self, action: Action) -> bool {
        self.overrides.contains_key(&action)
    }

    /// Every binding in force, as (keys, action).
    fn bindings(&self) -> impl Iterator<Item = (String, Action)> + '_ {
        Action::ALL
            .into_iter()
            .flat_map(move |a| self.keys(a).into_iter().map(move |k| (k, a)))
    }

    /// The action bound to exactly `keys`, if any.
    pub fn action(&self, keys: &str) -> Option<Action> {
        self.bindings().find(|(k, _)| k == keys).map(|(_, a)| a)
    }

    /// Whether some binding is longer than `keys` and starts with it.
    fn is_prefix(&self, keys: &str) -> bool {
        self.bindings()
            .any(|(k, _)| k.len() > keys.len() && k.starts_with(keys))
    }

    /// Whether `c` starts any binding: the keys the handler must hold back from the
    /// page to look at them.
    pub fn starts_binding(&self, c: char) -> bool {
        self.bindings().any(|(k, _)| k.starts_with(c))
    }

    /// Binds `keys` to `action`, in addition to its keys. Refused for keys that are no
    /// Vim keys; a conflict is refused unless `replace`, which takes the keys from the
    /// other action.
    pub fn bind(&mut self, action: Action, keys: &str, replace: bool) -> Result<(), BindError> {
        valid_keys(keys).map_err(BindError::Refused)?;
        let clashes: Vec<(String, Action)> = self
            .bindings()
            .filter(|(k, a)| *a != action && (k.starts_with(keys) || keys.starts_with(k.as_str())))
            .collect();
        if let Some((_, other)) = clashes.first() {
            if !replace {
                return Err(BindError::Conflict(*other));
            }
            for (k, other) in clashes {
                self.unbind(other, &k);
            }
        }
        let mut mine = self.keys(action);
        // Keys of this action that the new ones would make ambiguous go.
        mine.retain(|k| !(k.starts_with(keys) || keys.starts_with(k.as_str())));
        mine.push(keys.to_string());
        self.overrides.insert(action, mine);
        Ok(())
    }

    /// Removes `keys` from `action`.
    pub fn unbind(&mut self, action: Action, keys: &str) {
        let mut mine = self.keys(action);
        mine.retain(|k| k != keys);
        self.overrides.insert(action, mine);
    }

    /// Restores the default keys of `action`, or of every action. A default whose keys
    /// another action now has stays off.
    pub fn reset(&mut self, action: Option<Action>) {
        match action {
            None => self.overrides.clear(),
            Some(action) => {
                self.overrides.remove(&action);
                let taken: Vec<String> = self
                    .bindings()
                    .filter(|(_, a)| *a != action)
                    .map(|(k, _)| k)
                    .collect();
                let mine = self.keys(action);
                let kept: Vec<String> = mine
                    .iter()
                    .filter(|k| {
                        !taken
                            .iter()
                            .any(|t| t.starts_with(k.as_str()) || k.starts_with(t.as_str()))
                    })
                    .cloned()
                    .collect();
                if kept != mine {
                    self.overrides.insert(action, kept);
                }
            }
        }
    }

    /// The user's changes for `settings.json`, by action name.
    pub fn saved(&self) -> BTreeMap<String, Vec<String>> {
        self.overrides
            .iter()
            .map(|(a, keys)| (action_name(*a), keys.clone()))
            .collect()
    }

    /// Rebuilds the user's changes from `settings.json`, dropping, with a warning each,
    /// unknown actions, keys that are no Vim keys and keys that clash with keys kept
    /// before them.
    pub fn restore(saved: &BTreeMap<String, Vec<String>>) -> (VimMap, Vec<String>) {
        let mut warnings = Vec::new();
        let mut parsed = Vec::new();
        for (name, keys) in saved {
            let Some(action) = action_from_name(name) else {
                warnings.push(format!(
                    "ignoring Vim keys for the unknown action {}",
                    shown(name)
                ));
                continue;
            };
            let mut kept = Vec::new();
            for k in keys {
                match valid_keys(k) {
                    Ok(()) if !kept.contains(k) => kept.push(k.clone()),
                    Ok(()) => {}
                    Err(why) => warnings.push(format!("ignoring a Vim key for {name}: {why}")),
                }
            }
            parsed.push((action, kept));
        }
        let mut map = VimMap::default();
        // Every changed action starts empty, so that defaults count only for the
        // actions the user left alone; then each key is bound if nothing clashes.
        for (action, _) in &parsed {
            map.overrides.insert(*action, Vec::new());
        }
        for (action, keys) in parsed {
            for k in keys {
                if let Err(BindError::Conflict(other)) = map.bind(action, &k, false) {
                    warnings.push(format!(
                        "ignoring the Vim key {} for {}: {} has it",
                        shown(&k),
                        action_name(action),
                        action_name(other)
                    ));
                }
            }
        }
        (map, warnings)
    }
}

/// What `key`, typed at `now_ms`, does in Vim mode, given what was typed before it
/// (`pending`, updated here).
pub fn resolve(
    map: &VimMap,
    context: Context,
    pending: &mut Option<Pending>,
    key: char,
    now_ms: u64,
) -> Resolution {
    if !context.listens() {
        *pending = None;
        return Resolution::Pass;
    }
    // The first key of a sequence, if the second came in time.
    let first = pending
        .take()
        .filter(|p| now_ms.saturating_sub(p.at_ms) <= SEQUENCE_TIMEOUT_MS);
    if let Some(first) = first {
        let keys: String = [first.key, key].iter().collect();
        if let Some(action) = map.action(&keys) {
            return Resolution::Run(action);
        }
        // Not a sequence: the second key counts on its own, as in Vim.
    }
    let single = key.to_string();
    if map.is_prefix(&single) {
        *pending = Some(Pending { key, at_ms: now_ms });
        return Resolution::Wait;
    }
    match map.action(&single) {
        Some(action) => Resolution::Run(action),
        None => Resolution::Pass,
    }
}

/// How a page is scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scroll {
    Down,
    Up,
    HalfPageDown,
    HalfPageUp,
    Top,
    Bottom,
}

impl Scroll {
    /// The scroll an action asks for, if it is one.
    pub fn of(action: Action) -> Option<Scroll> {
        Some(match action {
            Action::ScrollDown => Scroll::Down,
            Action::ScrollUp => Scroll::Up,
            Action::ScrollHalfPageDown => Scroll::HalfPageDown,
            Action::ScrollHalfPageUp => Scroll::HalfPageUp,
            Action::ScrollToTop => Scroll::Top,
            Action::ScrollToBottom => Scroll::Bottom,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Scroll::Down => "down",
            Scroll::Up => "up",
            Scroll::HalfPageDown => "half-down",
            Scroll::HalfPageUp => "half-up",
            Scroll::Top => "top",
            Scroll::Bottom => "bottom",
        }
    }
}

/// The world pages are scrolled from: an isolated world of the main frame, kept for
/// the document's life. The page's scripts cannot change the functions it calls.
pub const WORLD_NAME: &str = "vim-scroll";

/// Scrolls the element that scrolls where the reader is: the focused element's or the
/// one under the middle of the window's nearest scrolling ancestor, else the document.
/// Lines are 60 px, as Vimium's; smooth unless the reader asked for reduced motion.
const SCROLL: &str = "((kind) => {
  const root = document.scrollingElement || document.documentElement;
  const scrolls = (el) => {
    if (el === root) return true;
    const s = getComputedStyle(el);
    return /(auto|scroll|overlay)/.test(s.overflowY) && el.scrollHeight > el.clientHeight + 1;
  };
  let el = document.activeElement && document.activeElement !== document.body ? document.activeElement
    : document.elementFromPoint(innerWidth / 2, innerHeight / 2);
  while (el && !scrolls(el)) el = el.parentElement;
  el = el || root;
  const height = el === root ? innerHeight : el.clientHeight;
  const behavior = matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth';
  const by = { down: 60, up: -60, 'half-down': height / 2, 'half-up': -height / 2 }[kind];
  if (by !== undefined) el.scrollBy({ top: by, behavior });
  else el.scrollTo({ top: kind === 'top' ? 0 : el.scrollHeight, behavior });
  return true;
})";

/// Parameters of `Page.createIsolatedWorld` for frame `frame_id`, without universal
/// access.
pub fn world_params(frame_id: &str) -> String {
    json!({ "frameId": frame_id, "worldName": WORLD_NAME, "grantUniveralAccess": false })
        .to_string()
}

/// Parameters of the `Runtime.evaluate` that scrolls in context `context`.
pub fn scroll_params(context: i64, scroll: Scroll) -> String {
    json!({
        "expression": format!("{SCROLL}({:?})", scroll.name()),
        "contextId": context,
        "returnByValue": true,
        "silent": true,
    })
    .to_string()
}

/// Every action the defaults bind, for the settings' list.
pub fn default_actions() -> BTreeSet<Action> {
    DEFAULTS.iter().map(|(a, _)| *a).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Context {
        Context {
            enabled: true,
            ..Context::default()
        }
    }

    fn run(map: &VimMap, context: Context, keys: &str) -> Vec<Resolution> {
        let mut pending = None;
        keys.chars()
            .enumerate()
            .map(|(i, c)| resolve(map, context, &mut pending, c, i as u64 * 100))
            .collect()
    }

    #[test]
    fn the_default_keys_are_vimiums() {
        let map = VimMap::default();
        for (keys, action) in [
            ("j", Action::ScrollDown),
            ("k", Action::ScrollUp),
            ("d", Action::ScrollHalfPageDown),
            ("u", Action::ScrollHalfPageUp),
            ("gg", Action::ScrollToTop),
            ("G", Action::ScrollToBottom),
            ("H", Action::Back),
            ("L", Action::Forward),
            ("J", Action::PreviousTab),
            ("K", Action::NextTab),
            ("f", Action::ShowHints),
            ("F", Action::ShowHintsNewTab),
            ("/", Action::FocusFind),
            ("x", Action::CloseTab),
            ("o", Action::FocusAddressBar),
            ("t", Action::NewTab),
            ("i", Action::PassKeysToPage),
        ] {
            assert_eq!(map.action(keys), Some(action), "{keys}");
        }
        // Every default is a valid binding and none is a prefix of another's.
        for (action, keys) in DEFAULTS {
            assert_eq!(valid_keys(keys), Ok(()), "{action:?}");
            for (other, theirs) in DEFAULTS {
                if other != action {
                    assert!(!theirs.starts_with(keys), "{keys} starts {theirs}");
                }
            }
        }
    }

    #[test]
    fn vim_mode_is_silent_when_off() {
        let map = VimMap::default();
        for key in "jkdugGHLJKfF/xoti".chars() {
            let mut pending = None;
            assert_eq!(
                resolve(&map, Context::default(), &mut pending, key, 0),
                Resolution::Pass
            );
            assert_eq!(pending, None);
        }
    }

    #[test]
    fn keys_pass_in_fields_fullscreen_insert_mode_hints_and_chords() {
        let map = VimMap::default();
        let gates = [
            Context {
                editable: true,
                ..on()
            },
            Context {
                insert: true,
                ..on()
            },
            Context {
                fullscreen: true,
                ..on()
            },
            Context {
                hints: true,
                ..on()
            },
            Context {
                chord: true,
                ..on()
            },
        ];
        for context in gates {
            assert!(!context.listens(), "{context:?}");
            assert_eq!(run(&map, context, "j"), [Resolution::Pass], "{context:?}");
            assert_eq!(
                run(&map, context, "gg"),
                [Resolution::Pass; 2],
                "{context:?}"
            );
        }
        assert_eq!(run(&map, on(), "j"), [Resolution::Run(Action::ScrollDown)]);
    }

    #[test]
    fn a_field_taking_the_focus_drops_a_started_sequence() {
        let map = VimMap::default();
        let mut pending = None;
        assert_eq!(resolve(&map, on(), &mut pending, 'g', 0), Resolution::Wait);
        let typing = Context {
            editable: true,
            ..on()
        };
        assert_eq!(
            resolve(&map, typing, &mut pending, 'g', 10),
            Resolution::Pass
        );
        assert_eq!(pending, None);
        // Back out of the field, a single g waits again rather than finishing gg.
        assert_eq!(resolve(&map, on(), &mut pending, 'g', 20), Resolution::Wait);
    }

    #[test]
    fn sequences_complete_within_the_timeout() {
        let map = VimMap::default();
        let mut pending = None;
        assert_eq!(
            resolve(&map, on(), &mut pending, 'g', 1_000),
            Resolution::Wait
        );
        assert_eq!(
            resolve(&map, on(), &mut pending, 'g', 1_000 + SEQUENCE_TIMEOUT_MS),
            Resolution::Run(Action::ScrollToTop)
        );
        // Too late: the second g starts a sequence of its own.
        assert_eq!(
            resolve(&map, on(), &mut pending, 'g', 5_000),
            Resolution::Wait
        );
        assert_eq!(
            resolve(&map, on(), &mut pending, 'g', 5_001 + SEQUENCE_TIMEOUT_MS),
            Resolution::Wait
        );
        // A key that does not finish a sequence counts on its own.
        assert_eq!(
            resolve(&map, on(), &mut pending, 'j', 6_100 + SEQUENCE_TIMEOUT_MS),
            Resolution::Run(Action::ScrollDown)
        );
        assert_eq!(pending, None);
        assert_eq!(run(&map, on(), "gq"), [Resolution::Wait, Resolution::Pass]);
    }

    #[test]
    fn unbound_keys_and_case_matter() {
        let map = VimMap::default();
        assert_eq!(run(&map, on(), "q"), [Resolution::Pass]);
        assert_eq!(run(&map, on(), "X"), [Resolution::Pass]);
        assert_eq!(
            run(&map, on(), "G"),
            [Resolution::Run(Action::ScrollToBottom)]
        );
        assert!(map.starts_binding('g'));
        assert!(!map.starts_binding('q'));
    }

    #[test]
    fn only_one_or_two_visible_keys_can_be_bound() {
        for keys in ["j", "gg", "/", "é", "ß?"] {
            assert_eq!(valid_keys(keys), Ok(()), "{keys}");
        }
        for keys in ["", "ggg", " ", "\u{1b}", "\t", "\r", "g ", "\u{8}"] {
            assert!(valid_keys(keys).is_err(), "{keys:?}");
        }
    }

    #[test]
    fn binding_refuses_clashes_unless_replacing() {
        let mut map = VimMap::default();
        // "j" is taken; "g" would make "gg" ambiguous; "gx" starts with nothing bound.
        assert_eq!(
            map.bind(Action::Reload, "j", false),
            Err(BindError::Conflict(Action::ScrollDown))
        );
        assert_eq!(
            map.bind(Action::Reload, "g", false),
            Err(BindError::Conflict(Action::ScrollToTop))
        );
        assert_eq!(
            map.bind(Action::Reload, "jj", false),
            Err(BindError::Conflict(Action::ScrollDown))
        );
        assert_eq!(map.bind(Action::Reload, "r", false), Ok(()));
        assert_eq!(map.action("r"), Some(Action::Reload));
        // Replacing takes the keys from the other action.
        assert_eq!(map.bind(Action::Reload, "j", true), Ok(()));
        assert_eq!(map.action("j"), Some(Action::Reload));
        assert!(map.keys(Action::ScrollDown).is_empty());
        assert_eq!(map.keys(Action::Reload), ["r", "j"]);
        assert!(map.bind(Action::Reload, "  ", true).is_err());
        // Unbinding and resetting.
        map.unbind(Action::Reload, "r");
        assert_eq!(map.keys(Action::Reload), ["j"]);
        map.reset(Some(Action::ScrollDown));
        assert!(
            map.keys(Action::ScrollDown).is_empty(),
            "j is still Reload's"
        );
        map.reset(None);
        assert_eq!(map, VimMap::default());
    }

    #[test]
    fn saved_keys_round_trip_and_bad_ones_are_dropped_with_warnings() {
        let mut map = VimMap::default();
        map.bind(Action::Reload, "r", false).unwrap();
        map.unbind(Action::CloseTab, "x");
        let saved = map.saved();
        assert_eq!(saved["reload"], ["r"]);
        assert!(saved["close_tab"].is_empty());
        let (back, warnings) = VimMap::restore(&saved);
        assert_eq!(back, map);
        assert!(warnings.is_empty());

        let hostile = BTreeMap::from([
            ("no_such_action".to_string(), vec!["q".to_string()]),
            (
                "reload".to_string(),
                vec![
                    "\u{1b}".into(),
                    "rrr".into(),
                    "j".into(),
                    "r".into(),
                    "r".into(),
                ],
            ),
        ]);
        let (map, warnings) = VimMap::restore(&hostile);
        assert_eq!(map.keys(Action::Reload), ["r"]);
        assert_eq!(map.action("j"), Some(Action::ScrollDown));
        assert_eq!(warnings.len(), 4, "{warnings:?}");
    }

    #[test]
    fn scrolls_run_in_the_vim_world_with_their_kind_as_a_literal() {
        let world: serde_json::Value = serde_json::from_str(&world_params("F")).unwrap();
        assert_eq!(world["worldName"], WORLD_NAME);
        assert_eq!(world["grantUniveralAccess"], false);
        let params: serde_json::Value =
            serde_json::from_str(&scroll_params(9, Scroll::HalfPageDown)).unwrap();
        assert_eq!(params["contextId"], 9);
        assert!(
            params["expression"]
                .as_str()
                .unwrap()
                .ends_with(r#"})("half-down")"#)
        );
        for action in Action::ALL {
            let scroll = Scroll::of(action);
            assert_eq!(
                scroll.is_some(),
                format!("{action:?}").starts_with("Scroll"),
                "{action:?}"
            );
        }
    }
}
