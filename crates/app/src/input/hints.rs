//! Link hints: short letter labels over everything that can be clicked, in the page
//! and in the browser's interface, so that any of it can be reached by typing.
//!
//! The browser holds the session: it asks the page and the UI page for their targets,
//! gives every target a label from one set (so a label is never ambiguous between the
//! two), takes the keys typed while the labels are shown and tells both documents what
//! is left. A label is never a prefix of another, so a target is chosen as soon as its
//! label is typed in full; labels are as short as the number of targets allows, and
//! the shortest go to the first targets.

use serde_json::{Value, json};
use theme::colour::{Rgba, contrast};

/// The letters labels are made of, best first: the home row of a QWERTY keyboard,
/// then the keys next to it. Labels are compared without case.
pub const ALPHABET: &[u8; 14] = b"sadfjklewcmpgh";

/// Most targets labelled at once. A page with more is labelled from its first targets
/// (in document order); the label set and the messages carrying it stay small.
pub const MAX_TARGETS: usize = 1500;

/// Labels for `count` targets: distinct, none a prefix of another, as short as
/// possible, and the same for the same count. The first labels are the shortest, and
/// among labels of one length those starting with earlier letters of [`ALPHABET`] come
/// first.
pub fn labels(count: usize) -> Vec<String> {
    let count = count.min(MAX_TARGETS);
    if count == 0 {
        return Vec::new();
    }
    // A tree of labels, grown breadth-first: while there are too few leaves, the last
    // leaf of the shortest length becomes a branch with a child per letter. Branching
    // the last (least convenient) leaf keeps the best single letters as labels.
    let mut leaves: Vec<Vec<u8>> = ALPHABET.iter().map(|&c| vec![c]).collect();
    while leaves.len() < count {
        let shortest = leaves.iter().map(Vec::len).min().unwrap_or(1);
        let Some(at) = leaves.iter().rposition(|l| l.len() == shortest) else {
            break;
        };
        let branch = leaves.remove(at);
        // Children go after every leaf of their length, in alphabet order.
        let end = leaves
            .iter()
            .rposition(|l| l.len() <= shortest + 1)
            .map_or(0, |i| i + 1);
        let children = ALPHABET.iter().map(|&c| {
            let mut child = branch.clone();
            child.push(c);
            child
        });
        leaves.splice(end..end, children);
    }
    leaves.truncate(count);
    leaves
        .into_iter()
        .map(|l| String::from_utf8_lossy(&l).into_owned())
        .collect()
}

/// What a typed key did to a hint session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The typed text is the start of `left` labels; the documents dim the others.
    Narrowed { typed: String, left: usize },
    /// The label of target `index` was typed in full.
    Chosen(usize),
    /// No label starts with the typed text plus this key: the key is ignored.
    Unmatched,
}

/// The labels shown and what has been typed so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    labels: Vec<String>,
    typed: String,
}

impl Session {
    /// A session over `count` targets, labelled with [`labels`].
    pub fn new(count: usize) -> Self {
        Self {
            labels: labels(count),
            typed: String::new(),
        }
    }

    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    fn left(&self, typed: &str) -> usize {
        self.labels.iter().filter(|l| l.starts_with(typed)).count()
    }

    /// Types `key`; anything but a letter of [`ALPHABET`] (in either case) is unmatched.
    pub fn press(&mut self, key: char) -> Step {
        let key = key.to_ascii_lowercase();
        if !key.is_ascii() || !ALPHABET.contains(&(key as u8)) {
            return Step::Unmatched;
        }
        let typed = format!("{}{key}", self.typed);
        if let Some(index) = self.labels.iter().position(|l| *l == typed) {
            self.typed = typed;
            return Step::Chosen(index);
        }
        match self.left(&typed) {
            0 => Step::Unmatched,
            left => {
                self.typed.clone_from(&typed);
                Step::Narrowed { typed, left }
            }
        }
    }

    /// Takes the last typed letter back (Backspace).
    pub fn back(&mut self) -> Step {
        self.typed.pop();
        Step::Narrowed {
            typed: self.typed.clone(),
            left: self.left(&self.typed.clone()),
        }
    }
}

/// The world the page's labels are drawn from: an isolated world of the main frame,
/// created for each session. The page's own scripts cannot reach into it.
pub const WORLD_NAME: &str = "link-hints";

/// The script drawing labels in a page; it defines `__linkHints` in its world.
const PAGE_SCRIPT: &str = include_str!("hints_page.js");

/// Parameters of `Page.createIsolatedWorld` for frame `frame_id`, without universal
/// access: the world gets the page's origin and nothing more.
pub fn world_params(frame_id: &str) -> String {
    json!({ "frameId": frame_id, "worldName": WORLD_NAME, "grantUniveralAccess": false })
        .to_string()
}

/// `Runtime.evaluate` of `expression` in context `context`, its value returned as JSON.
/// `silent` keeps an exception out of the page's console; `gesture` lets what the
/// expression does count as the user's (a click opening a popup).
fn evaluate(context: i64, expression: String, gesture: bool) -> String {
    json!({
        "expression": expression,
        "contextId": context,
        "returnByValue": true,
        "userGesture": gesture,
        "silent": true,
    })
    .to_string()
}

/// Defines the page script in context `context` and collects the targets on screen;
/// the answer's value is their number ([`count`]).
pub fn collect_params(context: i64) -> String {
    evaluate(
        context,
        format!("{PAGE_SCRIPT}\n__linkHints.collect({MAX_TARGETS})"),
        false,
    )
}

/// The colours of the labels drawn in a page, as CSS colours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Colours {
    /// The labels' background: the theme's accent, opaque.
    pub accent: String,
    /// Their letters: black or white, whichever contrasts more with the accent.
    pub ink: String,
    /// A thin outline that keeps a label apart from any page colour.
    pub ring: String,
    pub shadow: String,
}

impl Colours {
    /// The labels' colours for a theme whose accent is `accent`.
    pub fn for_accent(accent: Rgba) -> Self {
        let black = Rgba::rgb(0, 0, 0);
        let white = Rgba::rgb(0xff, 0xff, 0xff);
        let accent = Rgba { a: 0xff, ..accent };
        let ink = if contrast(black, accent) > contrast(white, accent) {
            black
        } else {
            white
        };
        let ring = if ink == black { white } else { black };
        let hex = |c: Rgba| format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
        Self {
            accent: hex(accent),
            ink: hex(ink),
            ring: format!("{}99", hex(ring)),
            shadow: "#00000059".into(),
        }
    }
}

/// Draws `labels`, one per collected target in order.
pub fn show_params(context: i64, labels: &[String], colours: &Colours) -> String {
    let labels = Value::from(labels.to_vec());
    let colours = json!({
        "accent": colours.accent,
        "ink": colours.ink,
        "ring": colours.ring,
        "shadow": colours.shadow,
    });
    evaluate(
        context,
        format!("__linkHints.show({labels}, {colours})"),
        false,
    )
}

/// Shows only the labels starting with `typed`; the answer is how many are left, or
/// null if the labels were taken away in the page (a click there cancels them).
pub fn filter_params(context: i64, typed: &str) -> String {
    let typed = Value::from(typed);
    evaluate(
        context,
        format!("globalThis.__linkHints?.filter({typed}) ?? null"),
        false,
    )
}

/// Acts on target `index` (see [`choice`]), as the user's gesture, so that a popup the
/// page opens from the click is allowed.
pub fn choose_params(context: i64, index: usize, new_tab: bool) -> String {
    evaluate(
        context,
        format!("globalThis.__linkHints?.choose({index}, {new_tab}) ?? {{ done: \"gone\" }}"),
        true,
    )
}

/// Takes the labels out of the page and forgets the script's state and functions.
pub fn end_params(context: i64) -> String {
    evaluate(
        context,
        "globalThis.__linkHints?.remove(); delete globalThis.__linkHints; true".into(),
        false,
    )
}

/// The number of targets in a page, from the answer to [`collect_params`]; nothing for
/// an exception or a value that is not a count.
pub fn count(result: &Value) -> Option<usize> {
    if result.get("exceptionDetails").is_some() {
        return None;
    }
    result["result"]["value"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .map(|n| n.min(MAX_TARGETS))
}

/// Whether the labels are still in the page, from the answer to [`filter_params`].
pub fn still_shown(result: &Value) -> bool {
    result.get("exceptionDetails").is_none() && result["result"]["value"].is_number()
}

/// What choosing a target in a page did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// The page acted on it, or it was gone.
    Done,
    /// A link to open in a new tab: the address the page gave, not yet checked.
    Open(String),
}

/// The outcome of [`choose_params`]; an exception is an error in words for the user.
pub fn choice(result: &Value) -> Result<Choice, String> {
    if result.get("exceptionDetails").is_some() {
        return Err("the page refused the hint".into());
    }
    let value = &result["result"]["value"];
    match (value["open"].as_str(), value["done"].as_str()) {
        (Some(url), _) => Ok(Choice::Open(url.to_string())),
        (None, Some(_)) => Ok(Choice::Done),
        _ => Err("the page gave no answer about the hint".into()),
    }
}

/// The kind of a key event, as far as link hints care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// A key going down (CEF's `RAWKEYDOWN`).
    Down,
    /// The character a key typed (CEF's `CHAR`), which follows its key down.
    Char,
    /// A key going up, or a key-down report that is not the raw one; neither types.
    Other,
}

/// Where a key event goes while link hints may be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyRoute {
    /// Link hints take the event: neither the page nor the interface sees it.
    pub taken: bool,
    /// The event is a key for the session.
    pub to_session: bool,
    /// The next character event is taken whatever happens before it.
    pub take_next_char: bool,
}

/// Routes a key event. `shown`: a session is showing labels in the event's window;
/// `modifier`: the key is Shift, Control, Alt or Meta alone; `take_next_char`: the
/// state the previous event left.
///
/// A key the session takes ends the session when it completes a label, and the page or
/// interface may get the focus before the key's character event arrives (an input
/// method can deliver it later), so that character is taken even with no session left.
pub fn route_key(kind: KeyKind, shown: bool, modifier: bool, take_next_char: bool) -> KeyRoute {
    match kind {
        KeyKind::Char if take_next_char => KeyRoute {
            taken: true,
            to_session: false,
            take_next_char: false,
        },
        KeyKind::Char => KeyRoute {
            taken: shown,
            to_session: false,
            take_next_char: false,
        },
        // A modifier alone types nothing: a pending character stays pending.
        KeyKind::Down if modifier => KeyRoute {
            taken: false,
            to_session: false,
            take_next_char,
        },
        KeyKind::Down if shown => KeyRoute {
            taken: true,
            to_session: true,
            take_next_char: true,
        },
        // A key down that hints leave alone starts a new key: its character is its own.
        KeyKind::Down => KeyRoute {
            taken: false,
            to_session: false,
            take_next_char: false,
        },
        KeyKind::Other => KeyRoute {
            taken: shown && !modifier,
            to_session: false,
            take_next_char,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_label_key_s_character_is_taken_after_the_session_ended() {
        let down = route_key(KeyKind::Down, true, false, false);
        assert!(down.taken && down.to_session && down.take_next_char);
        // The key completed a label: the session is gone when its character arrives.
        let char_ = route_key(KeyKind::Char, false, false, down.take_next_char);
        assert!(char_.taken && !char_.to_session && !char_.take_next_char);
        // The character after it belongs to the field the label focused.
        let next = route_key(KeyKind::Char, false, false, char_.take_next_char);
        assert!(!next.taken);
    }

    #[test]
    fn a_key_down_hints_leave_alone_clears_the_pending_character() {
        let after_escape = route_key(KeyKind::Down, false, false, true);
        assert!(!after_escape.taken && !after_escape.take_next_char);
        assert!(!route_key(KeyKind::Char, false, false, after_escape.take_next_char).taken);
    }

    #[test]
    fn modifier_keys_alone_pass_while_labels_are_shown() {
        let shift = route_key(KeyKind::Down, true, true, false);
        assert!(!shift.taken && !shift.to_session);
        assert!(!route_key(KeyKind::Other, true, true, false).taken);
        // A modifier going down or up between a label key and its character does not let
        // the character through, even once the session ended.
        let pending = route_key(KeyKind::Down, false, true, true).take_next_char;
        let pending = route_key(KeyKind::Other, false, true, pending).take_next_char;
        assert!(route_key(KeyKind::Char, false, false, pending).taken);
    }

    #[test]
    fn without_a_session_nothing_is_taken() {
        for kind in [KeyKind::Down, KeyKind::Char, KeyKind::Other] {
            for modifier in [false, true] {
                let route = route_key(kind, false, modifier, false);
                assert!(!route.taken && !route.to_session, "{kind:?} {modifier}");
            }
        }
    }

    #[test]
    fn while_shown_every_character_and_key_up_is_taken() {
        assert!(route_key(KeyKind::Char, true, false, false).taken);
        assert!(route_key(KeyKind::Other, true, false, false).taken);
    }

    fn prefix_free(labels: &[String]) -> bool {
        labels.iter().enumerate().all(|(i, a)| {
            labels
                .iter()
                .enumerate()
                .all(|(j, b)| i == j || !b.starts_with(a.as_str()))
        })
    }

    #[test]
    fn few_targets_get_single_home_row_letters_in_order() {
        assert_eq!(labels(0), Vec::<String>::new());
        assert_eq!(labels(1), ["s"]);
        assert_eq!(labels(4), ["s", "a", "d", "f"]);
        assert_eq!(labels(7), ["s", "a", "d", "f", "j", "k", "l"]);
        assert_eq!(labels(14).concat(), "sadfjklewcmpgh");
    }

    #[test]
    fn one_more_target_than_letters_branches_only_the_last_letter() {
        // Worked by hand: 13 single letters stay, "h" becomes "hs", "ha".
        assert_eq!(
            labels(15),
            [
                "s", "a", "d", "f", "j", "k", "l", "e", "w", "c", "m", "p", "g", "hs", "ha"
            ]
        );
        // 27 targets: 13 letters and the 14 children of "h".
        let l = labels(27);
        assert_eq!(l[12], "g");
        assert_eq!(l[13], "hs");
        assert_eq!(l[26], "hh");
        // 28 targets: "g" branches too; its children come after those of "h".
        let l = labels(28);
        assert_eq!(&l[..12].concat(), "sadfjklewcmp");
        assert_eq!(l[12..14], ["hs", "ha"]);
        assert_eq!(l[26..28], ["gs", "ga"]);
    }

    #[test]
    fn labels_are_distinct_prefix_free_and_as_short_as_possible() {
        for count in [1, 2, 13, 14, 15, 27, 28, 100, 195, 196, 197, 500, 1500] {
            let l = labels(count);
            assert_eq!(l.len(), count);
            assert_eq!(l.iter().collect::<BTreeSet<_>>().len(), count, "{count}");
            assert!(prefix_free(&l), "{count}");
            // The longest label is the shortest length that can hold `count` labels:
            // 14 letters give 14 labels of one letter, 196 of two, 2744 of three.
            let longest = l.iter().map(String::len).max().unwrap();
            let needed = match count {
                0..=14 => 1,
                15..=196 => 2,
                _ => 3,
            };
            assert_eq!(longest, needed, "{count}");
            // Shortest first.
            assert!(l.windows(2).all(|w| w[0].len() <= w[1].len()), "{count}");
            assert!(l.iter().all(|s| s.bytes().all(|b| ALPHABET.contains(&b))));
        }
    }

    #[test]
    fn labels_are_deterministic_and_capped() {
        assert_eq!(labels(321), labels(321));
        assert_eq!(labels(MAX_TARGETS + 10).len(), MAX_TARGETS);
    }

    #[test]
    fn typing_narrows_then_chooses() {
        let mut session = Session::new(15);
        assert_eq!(
            session.press('H'),
            Step::Narrowed {
                typed: "h".into(),
                left: 2
            }
        );
        assert_eq!(session.press('a'), Step::Chosen(14));
        let mut session = Session::new(15);
        assert_eq!(session.press('d'), Step::Chosen(2));
    }

    #[test]
    fn keys_that_match_no_label_are_ignored_without_losing_what_was_typed() {
        let mut session = Session::new(15);
        assert_eq!(
            session.press('h'),
            Step::Narrowed {
                typed: "h".into(),
                left: 2
            }
        );
        assert_eq!(session.press('k'), Step::Unmatched);
        assert_eq!(session.press('z'), Step::Unmatched);
        assert_eq!(session.press('1'), Step::Unmatched);
        assert_eq!(session.press('é'), Step::Unmatched);
        assert_eq!(session.press('s'), Step::Chosen(13));
        // A letter of the alphabet beyond the labels in use.
        let mut session = Session::new(3);
        assert_eq!(session.press('h'), Step::Unmatched);
    }

    #[test]
    fn page_labels_take_the_ink_that_reads_best_on_the_accent() {
        // A dark blue accent takes white letters and a black outline.
        let c = Colours::for_accent(Rgba::rgb(0x1f, 0x4f, 0xd8));
        assert_eq!((c.accent.as_str(), c.ink.as_str()), ("#1f4fd8", "#ffffff"));
        assert_eq!(c.ring, "#00000099");
        // A light yellow accent takes black letters; a translucent accent is drawn
        // opaque.
        let c = Colours::for_accent(Rgba {
            a: 0x40,
            ..Rgba::rgb(0xff, 0xd6, 0x0a)
        });
        assert_eq!((c.accent.as_str(), c.ink.as_str()), ("#ffd60a", "#000000"));
        assert_eq!(c.ring, "#ffffff99");
    }

    #[test]
    fn the_page_script_runs_only_in_the_hints_world_of_the_main_frame() {
        let world: Value = serde_json::from_str(&world_params("F1")).unwrap();
        assert_eq!(world["frameId"], "F1");
        assert_eq!(world["worldName"], WORLD_NAME);
        assert_eq!(world["grantUniveralAccess"], false);
        for params in [
            collect_params(7),
            show_params(7, &["s".into()], &Colours::for_accent(Rgba::rgb(0, 0, 0))),
            filter_params(7, "s"),
            choose_params(7, 0, false),
            end_params(7),
        ] {
            let params: Value = serde_json::from_str(&params).unwrap();
            assert_eq!(params["contextId"], 7, "{params}");
            assert_eq!(params["returnByValue"], true);
        }
        // Only a choice counts as the user's gesture.
        let gesture = |p: String| serde_json::from_str::<Value>(&p).unwrap()["userGesture"].clone();
        assert_eq!(gesture(choose_params(7, 3, true)), true);
        assert_eq!(gesture(collect_params(7)), false);
        assert_eq!(gesture(filter_params(7, "a")), false);
    }

    #[test]
    fn typed_text_reaches_the_page_as_a_string_literal() {
        let params: Value = serde_json::from_str(&filter_params(1, "\")+alert(1)//")).unwrap();
        assert_eq!(
            params["expression"],
            r#"globalThis.__linkHints?.filter("\")+alert(1)//") ?? null"#
        );
    }

    #[test]
    fn page_answers_are_read_strictly() {
        let value = |v: Value| json!({ "result": { "type": "x", "value": v } });
        assert_eq!(count(&value(json!(12))), Some(12));
        assert_eq!(count(&value(json!(1_000_000))), Some(MAX_TARGETS));
        assert_eq!(count(&value(json!(-1))), None);
        assert_eq!(count(&value(json!("12"))), None);
        assert_eq!(
            count(&json!({ "exceptionDetails": {}, "result": { "value": 3 } })),
            None
        );
        assert!(still_shown(&value(json!(0))));
        assert!(!still_shown(&value(Value::Null)));
        assert_eq!(
            choice(&value(json!({ "done": "pressed" }))),
            Ok(Choice::Done)
        );
        assert_eq!(
            choice(&value(json!({ "open": "https://example.org/a" }))),
            Ok(Choice::Open("https://example.org/a".into()))
        );
        assert!(choice(&value(json!({}))).is_err());
        assert!(choice(&json!({ "exceptionDetails": {} })).is_err());
    }

    #[test]
    fn backspace_takes_a_letter_back() {
        let mut session = Session::new(100);
        assert!(matches!(session.press('h'), Step::Narrowed { .. }));
        assert_eq!(
            session.back(),
            Step::Narrowed {
                typed: String::new(),
                left: 100
            }
        );
        assert_eq!(
            session.back(),
            Step::Narrowed {
                typed: String::new(),
                left: 100
            }
        );
    }
}
