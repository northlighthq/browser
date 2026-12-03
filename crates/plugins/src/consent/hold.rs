//! The hold-to-confirm decision (`docs/plugins/permissions.md`, section 4.3).
//!
//! The UI page draws the sheet and reports what the user does; the browser decides,
//! with the times at which it received each report and the time it recorded when the
//! sheet was fully shown. Nothing the UI page claims about durations is believed: a
//! confirmation counts only when the browser itself saw the press start at least
//! [`HOLD`] before the release, and the press start no earlier than [`ARMING`] after
//! the sheet was shown (and after the sheet was scrolled to its end, when its text
//! overflows). The clock is passed in, so the rules are tested without waiting.

use std::time::{Duration, Instant};

/// How long the control stays disabled after the sheet is fully shown.
pub const ARMING: Duration = Duration::from_secs(3);
/// How long the control must be held.
pub const HOLD: Duration = Duration::from_secs(2);

/// One sheet's state, as the browser sees it.
#[derive(Debug, Clone)]
pub struct Hold {
    shown: Instant,
    /// The sheet's text overflows and was not scrolled to its end yet.
    unread: bool,
    pressed: Option<Instant>,
    ended: Option<Ended>,
}

/// How a sheet ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Confirmed,
    Cancelled,
}

/// What a report from the UI page did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing yet: a press started, or a report changed nothing.
    Pending,
    Confirmed,
    /// Refused: the control is not armed, the sheet ended, or a release came without a
    /// press. The sheet stays; the user can try again.
    Refused(&'static str),
    /// Released before [`HOLD`]: the ring empties, the user can try again.
    TooShort,
}

impl Hold {
    /// A sheet fully shown at `shown`; `overflows` when its text must be scrolled to
    /// its end before the control arms.
    pub fn new(shown: Instant, overflows: bool) -> Hold {
        Hold {
            shown,
            unread: overflows,
            pressed: None,
            ended: None,
        }
    }

    /// Whether the control takes a press at `now`.
    pub fn armed(&self, now: Instant) -> bool {
        self.ended.is_none() && !self.unread && now >= self.shown + ARMING
    }

    pub fn ended(&self) -> Option<Ended> {
        self.ended
    }

    /// The sheet was scrolled to its end.
    pub fn read_to_end(&mut self) {
        self.unread = false;
    }

    /// The UI page reports the pointer, Space or Enter going down on the control.
    pub fn press(&mut self, now: Instant) -> Outcome {
        if self.ended.is_some() {
            return Outcome::Refused("the sheet has ended");
        }
        if !self.armed(now) {
            self.pressed = None;
            return Outcome::Refused("the control is not armed yet");
        }
        self.pressed = Some(now);
        Outcome::Pending
    }

    /// The UI page reports the press ending.
    pub fn release(&mut self, now: Instant) -> Outcome {
        if self.ended.is_some() {
            return Outcome::Refused("the sheet has ended");
        }
        let Some(pressed) = self.pressed.take() else {
            return Outcome::Refused("the control was not pressed");
        };
        if now.saturating_duration_since(pressed) >= HOLD {
            self.ended = Some(Ended::Confirmed);
            Outcome::Confirmed
        } else {
            Outcome::TooShort
        }
    }

    /// The accessible alternative: the user typed the plugin's name and pressed Enter.
    /// The control must be armed, as for a hold.
    pub fn typed(&mut self, typed: &str, name: &str, now: Instant) -> Outcome {
        if self.ended.is_some() {
            return Outcome::Refused("the sheet has ended");
        }
        if !self.armed(now) {
            return Outcome::Refused("the control is not armed yet");
        }
        if same_name(typed, name) {
            self.ended = Some(Ended::Confirmed);
            Outcome::Confirmed
        } else {
            Outcome::Refused("the name does not match")
        }
    }

    /// Escape, a click outside, a tab switch, the window losing focus or the plugin
    /// being disabled.
    pub fn cancel(&mut self) {
        if self.ended.is_none() {
            self.ended = Some(Ended::Cancelled);
        }
        self.pressed = None;
    }
}

/// Whether `typed` names `name`, ignoring case and white space around it. ASCII letters
/// match ignoring ASCII case; other characters match only characters that are not
/// ASCII and have the same lowercase form, so a look-alike (Cyrillic `а`, a fullwidth
/// letter, the Kelvin sign for `K`) never stands in for an ASCII letter.
pub fn same_name(typed: &str, name: &str) -> bool {
    let typed: Vec<char> = typed.trim().chars().collect();
    let name: Vec<char> = name.chars().collect();
    typed.len() == name.len()
        && typed.iter().zip(&name).all(|(a, b)| {
            a == b
                || (a.is_ascii() && b.is_ascii() && a.eq_ignore_ascii_case(b))
                || (!a.is_ascii() && !b.is_ascii() && a.to_lowercase().eq(b.to_lowercase()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_hold_of_two_seconds_after_arming_confirms() {
        let t = Instant::now();
        let mut hold = Hold::new(t, false);
        assert_eq!(hold.press(at(t, 3_000)), Outcome::Pending);
        assert_eq!(hold.release(at(t, 5_000)), Outcome::Confirmed);
        assert_eq!(hold.ended(), Some(Ended::Confirmed));
    }

    #[test]
    fn a_press_before_arming_is_refused_and_does_not_count_later() {
        let t = Instant::now();
        let mut hold = Hold::new(t, false);
        assert!(matches!(hold.press(at(t, 2_999)), Outcome::Refused(_)));
        // Held through the arming time: the press began before it, so it is no press.
        assert!(matches!(hold.release(at(t, 6_000)), Outcome::Refused(_)));
        assert_eq!(hold.ended(), None);
    }

    #[test]
    fn too_short_a_hold_empties_and_can_be_tried_again() {
        let t = Instant::now();
        let mut hold = Hold::new(t, false);
        hold.press(at(t, 4_000));
        assert_eq!(hold.release(at(t, 5_999)), Outcome::TooShort);
        // Released and pressed again: the time starts over.
        hold.press(at(t, 6_000));
        assert_eq!(hold.release(at(t, 7_500)), Outcome::TooShort);
        hold.press(at(t, 8_000));
        assert_eq!(hold.release(at(t, 10_000)), Outcome::Confirmed);
    }

    #[test]
    fn a_second_press_restarts_the_hold() {
        let t = Instant::now();
        let mut hold = Hold::new(t, false);
        hold.press(at(t, 3_000));
        // A press reported again while held (key repeat) starts the time over.
        hold.press(at(t, 4_500));
        assert_eq!(hold.release(at(t, 5_100)), Outcome::TooShort);
    }

    #[test]
    fn nothing_counts_after_a_cancel() {
        let t = Instant::now();
        let mut hold = Hold::new(t, false);
        hold.press(at(t, 3_000));
        hold.cancel();
        assert!(matches!(hold.release(at(t, 6_000)), Outcome::Refused(_)));
        assert!(matches!(hold.press(at(t, 7_000)), Outcome::Refused(_)));
        assert!(matches!(
            hold.typed("Agent", "Agent", at(t, 7_000)),
            Outcome::Refused(_)
        ));
        assert_eq!(hold.ended(), Some(Ended::Cancelled));
    }

    #[test]
    fn an_overflowing_sheet_arms_only_once_read_to_its_end() {
        let t = Instant::now();
        let mut hold = Hold::new(t, true);
        assert!(!hold.armed(at(t, 10_000)));
        assert!(matches!(hold.press(at(t, 10_000)), Outcome::Refused(_)));
        hold.read_to_end();
        assert_eq!(hold.press(at(t, 10_000)), Outcome::Pending);
        assert_eq!(hold.release(at(t, 12_000)), Outcome::Confirmed);
    }

    #[test]
    fn a_confirmed_sheet_takes_nothing_more() {
        let t = Instant::now();
        let mut hold = Hold::new(t, false);
        hold.press(at(t, 3_000));
        hold.release(at(t, 5_000));
        hold.cancel();
        assert_eq!(hold.ended(), Some(Ended::Confirmed));
        assert!(matches!(hold.press(at(t, 6_000)), Outcome::Refused(_)));
    }

    #[test]
    fn typing_the_name_confirms_once_armed() {
        let t = Instant::now();
        let mut hold = Hold::new(t, false);
        assert!(matches!(
            hold.typed("Agent", "Agent", at(t, 1_000)),
            Outcome::Refused(_)
        ));
        assert!(matches!(
            hold.typed("Agnet", "Agent", at(t, 3_000)),
            Outcome::Refused(_)
        ));
        assert_eq!(
            hold.typed("  aGENT ", "Agent", at(t, 3_000)),
            Outcome::Confirmed
        );
    }

    #[test]
    fn the_typed_name_ignores_case_but_not_look_alikes() {
        for (typed, name, same) in [
            ("tab counter", "Tab Counter", true),
            ("TAB COUNTER", "Tab Counter", true),
            ("émile", "Émile", true),
            ("ΑΓΕΝΤ", "αγεντ", true),
            // Cyrillic а and е in place of Latin a and e.
            ("\u{430}g\u{435}nt", "Agent", false),
            // Fullwidth A.
            ("\u{ff21}gent", "Agent", false),
            // The Kelvin sign lowercases to k.
            ("\u{212a}it", "Kit", false),
            // Dotless i, and a dotted capital I.
            ("\u{131}nk", "Ink", false),
            ("\u{130}nk", "ink", false),
            // Zero-width space inside.
            ("Ag\u{200b}ent", "Agent", false),
            ("Agen", "Agent", false),
            ("", "Agent", false),
        ] {
            assert_eq!(same_name(typed, name), same, "{typed:?} {name:?}");
        }
    }
}
