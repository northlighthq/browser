//! When and how the browser takes a disguised command back off the clipboard, per tab.
//!
//! A page's report (`inject`) says what the page wrote, but not that the write
//! happened: `DataTransfer.setData` is reported for any `DataTransfer` the page creates,
//! with no clipboard involved, and a page can fulfil its own `writeText`. Emptying the
//! clipboard on every report would let any page erase what the user copied, without a
//! click. So the browser removes only what the clipboard still holds of what the page
//! wrote: the UI page reads the clipboard, compares it with the reported texts there and
//! empties it only on a match. The user's own text never leaves the UI page. The one
//! exception is `execCommand("copy")`: the original function returns `true` only when
//! the page really copied, and the copied text (Chromium's serialization of the
//! selection, which can differ from `Selection.toString`) is not known exactly, so
//! after one the clipboard is emptied whatever it holds; the page replaced the user's
//! text itself.
//!
//! The write reaches Chromium's clipboard host on a channel of its own, which is not
//! ordered with the report, so the clipboard is checked when the first report comes and
//! again [`RECHECK_AFTER`] after the last one. The work is limited per tab, not the
//! number of removals: a tab has one round of checks at a time, and reports during it
//! join it, so a page that reports without end costs at most two reads of the
//! clipboard per [`RECHECK_AFTER`], and a later disguised command is still removed. A
//! round keeps the newest [`MAX_EXPECTED`] texts: a page that buries its real write
//! under more reports is a page written against the guard, which `inject` already
//! cannot stop.
//!
//! The caller passes the time (a monotonic clock), so the rules are tested without one.

use super::inject::MAX_TEXT;
use std::collections::VecDeque;
use std::time::Duration;

/// How long after a tab's last report the clipboard is checked again.
pub const RECHECK_AFTER: Duration = Duration::from_millis(500);

/// Most reported texts a round compares the clipboard with; older ones are dropped.
pub const MAX_EXPECTED: usize = 8;

/// A text a page reported writing, as the clipboard should hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    /// The reported text.
    pub text: String,
    /// The text may have been cut to [`MAX_TEXT`] on its way here: the clipboard then
    /// holds it followed by more.
    pub cut: bool,
}

/// What to empty the clipboard of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Whatever it holds: the page copied with `execCommand("copy")` in this round.
    Whatever,
    /// Only one of these texts.
    Holding(Vec<Expected>),
}

/// The tab's round of checks: what its page wrote, and when the last check is due.
#[derive(Debug, Default)]
pub struct Removal {
    expected: VecDeque<Expected>,
    whatever: bool,
    /// When the round's last check is due; `None` while no round is open.
    due: Option<Duration>,
}

impl Removal {
    /// The tab's page reported writing `text` (already judged a disguised command) in
    /// the way `how` names (one of `inject::WAYS`) at `now`. Returns whether this opened
    /// a round: the caller then calls [`Removal::check`] right away, and again whenever
    /// that says.
    pub fn written(&mut self, how: &str, text: &str, now: Duration) -> bool {
        if how == "exec_copy" {
            self.whatever = true;
        } else {
            let expected = Expected {
                text: text.to_string(),
                // `inject` cuts at MAX_TEXT bytes on a character boundary, so a cut
                // text keeps at least MAX_TEXT - 3 of them.
                cut: text.len() + 3 >= MAX_TEXT,
            };
            self.expected.retain(|e| *e != expected);
            self.expected.push_back(expected);
            while self.expected.len() > MAX_EXPECTED {
                self.expected.pop_front();
            }
        }
        let opened = self.due.is_none();
        self.due = Some(now + RECHECK_AFTER);
        opened
    }

    /// The check due at `now` and how long until the next one; `None` when no round is
    /// open. The round closes with the check made at or after its due time.
    pub fn check(&mut self, now: Duration) -> Option<(Check, Option<Duration>)> {
        let due = self.due?;
        let check = if self.whatever {
            Check::Whatever
        } else {
            Check::Holding(self.expected.iter().cloned().collect())
        };
        if now >= due {
            *self = Removal::default();
            Some((check, None))
        } else {
            Some((check, Some(due - now)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn holding(texts: &[&str]) -> Check {
        Check::Holding(
            texts
                .iter()
                .map(|t| Expected {
                    text: t.to_string(),
                    cut: false,
                })
                .collect(),
        )
    }

    #[test]
    fn a_report_is_checked_at_once_and_again_after_the_last_one() {
        let mut r = Removal::default();
        assert!(r.written("write_text", "cmd a", MS(1000)));
        assert_eq!(
            r.check(MS(1000)),
            Some((holding(&["cmd a"]), Some(MS(500))))
        );
        // A report during the round joins it and moves its last check.
        assert!(!r.written("set_data", "cmd b", MS(1300)));
        assert_eq!(
            r.check(MS(1500)),
            Some((holding(&["cmd a", "cmd b"]), Some(MS(300))))
        );
        assert_eq!(
            r.check(MS(1800)),
            Some((holding(&["cmd a", "cmd b"]), None))
        );
        // The round is closed: nothing more is checked, and the next report opens one.
        assert_eq!(r.check(MS(1900)), None);
        assert!(r.written("write", "cmd c", MS(2000)));
        assert_eq!(
            r.check(MS(2000)),
            Some((holding(&["cmd c"]), Some(MS(500))))
        );
    }

    #[test]
    fn only_what_the_page_wrote_is_removed_except_after_its_own_copy() {
        let mut r = Removal::default();
        r.written("set_data", "cmd", MS(0));
        assert_eq!(r.check(MS(0)).map(|c| c.0), Some(holding(&["cmd"])));
        r.written("exec_copy", "selected", MS(10));
        assert_eq!(r.check(MS(600)), Some((Check::Whatever, None)));
        // A new round compares again.
        r.written("write_text", "cmd", MS(700));
        assert_eq!(r.check(MS(1200)), Some((holding(&["cmd"]), None)));
    }

    #[test]
    fn a_round_keeps_the_newest_distinct_texts() {
        let mut r = Removal::default();
        for i in 0..(MAX_EXPECTED + 3) {
            r.written("set_data", &format!("cmd {i}"), MS(i as u64));
        }
        r.written("set_data", "cmd 5", MS(20));
        let Some((Check::Holding(texts), _)) = r.check(MS(20)) else {
            panic!("no texts to compare");
        };
        let texts: Vec<&str> = texts.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts.len(), MAX_EXPECTED);
        // The oldest are gone, and a repeated text counts once, as the newest.
        assert!(!texts.contains(&"cmd 2"));
        assert_eq!(texts.last(), Some(&"cmd 5"));
        assert_eq!(texts.iter().filter(|t| **t == "cmd 5").count(), 1);
    }

    #[test]
    fn a_text_at_the_reporting_limit_may_continue_on_the_clipboard() {
        let mut r = Removal::default();
        let long = "a".repeat(MAX_TEXT);
        let almost = "é".repeat(MAX_TEXT / 2 - 1) + "a";
        let short = "a".repeat(MAX_TEXT - 4);
        for text in [&long, &almost, &short] {
            r.written("write_text", text, MS(0));
        }
        let Some((Check::Holding(texts), _)) = r.check(MS(0)) else {
            panic!("no texts to compare");
        };
        let cut: Vec<bool> = texts.iter().map(|e| e.cut).collect();
        assert_eq!(cut, [true, true, false]);
    }

    #[test]
    fn a_page_that_reports_without_end_costs_two_reads_per_interval_and_is_still_checked() {
        // A page reports a disguised command every millisecond for ten seconds; the
        // caller runs each check when it is due, as the browser's tasks do.
        let mut r = Removal::default();
        let mut next: Option<Duration> = None;
        let mut checks = 0;
        let mut last_seen = None;
        for ms in 0..=12_000u64 {
            let now = MS(ms);
            if ms < 10_000 && r.written("set_data", &format!("cmd {ms}"), now) {
                next = Some(now);
            }
            if next == Some(now) {
                let (check, again) = r.check(now).expect("an open round");
                checks += 1;
                last_seen = Some(check);
                next = again.map(|d| now + d);
            }
        }
        // One round, checked once at the start and once per interval while it ran.
        assert!(checks <= 2 + 10_000 / 500, "{checks} checks");
        // The last check, after the reports stopped, still compares with the newest
        // command: the hundredth or thousandth report is removed like the first.
        let Some(Check::Holding(texts)) = last_seen else {
            panic!("the last check compared nothing");
        };
        assert_eq!(texts.last().map(|e| e.text.as_str()), Some("cmd 9999"));
        assert_eq!(r.check(MS(12_000)), None);
    }

    #[test]
    fn every_disguised_command_of_a_tab_opens_its_own_round_after_the_last_closed() {
        // No quota: the hundredth round is checked like the first.
        let mut r = Removal::default();
        for round in 0..100u64 {
            let start = MS(round * 1000);
            assert!(r.written("write_text", "cmd", start));
            assert!(r.check(start).is_some());
            assert_eq!(
                r.check(start + RECHECK_AFTER),
                Some((holding(&["cmd"]), None))
            );
        }
    }
}
