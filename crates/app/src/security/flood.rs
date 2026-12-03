//! Pages that keep the user from leaving (`docs/adr/0033-scam-prevention.md`, section
//! 4): a page that shows dialog after dialog, or asks again for what the user refused,
//! so that its tab cannot be used or closed in peace.
//!
//! What is counted belongs to a tab and the site of its page, not to one document: a
//! page that reloads itself, or shows its dialogs from frames of other sites, is still
//! the same page to the user. The count starts over when the tab shows another site.
//! The caller passes the time (a monotonic clock), so the rules are tested without one.

use std::time::Duration;

/// Dialogs a page may show within `WINDOW`; the next one is not shown.
pub const MAX_DIALOGS: usize = 3;

/// The span in which `MAX_DIALOGS` are allowed.
pub const WINDOW: Duration = Duration::from_secs(10);

/// What to do with a page's dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    /// Ask the user.
    Show,
    /// The page went over the limit with this dialog: it is not shown, nor any later one
    /// of this site in this tab, and the user is told once. `count` dialogs were shown
    /// or attempted within `WINDOW`, this one included.
    Stop { count: usize },
    /// The page was stopped before: not shown, and nothing more is said.
    Suppress,
}

/// What a tab's page has done so far.
#[derive(Debug, Default)]
pub struct Pressure {
    /// The site of the tab's page this is about; another site starts over.
    site: String,
    /// When the dialogs within the last `WINDOW` came, oldest first.
    dialogs: Vec<Duration>,
    /// The page's dialogs are no longer shown (over the limit, or the escape chord).
    stopped: bool,
    /// The page showed more than `MAX_DIALOGS` within `WINDOW`, whether or not the rule
    /// was on to stop it then.
    flooded: bool,
    /// Permission requests the user refused on this site: requesting origin and what
    /// was asked, in the prompt's words.
    refused: Vec<(String, String)>,
}

/// What the browser sees of a tab's page when the user presses the escape chord: the
/// signs that the page keeps the user from leaving.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Trap {
    /// The page is in fullscreen.
    pub fullscreen: bool,
    /// One of the page's dialogs (`alert`, `confirm`, `prompt`, "Leave this page?") is
    /// shown or waits to be.
    pub dialog_waiting: bool,
}

/// Most refused requests kept per tab; the oldest are forgotten first.
const MAX_REFUSED: usize = 32;

impl Pressure {
    /// Starts over if the tab now shows `site`, another site than before.
    /// The tab now shows a page of `site`. A page of another site starts over: what was
    /// counted and refused there no longer counts, so leaving a site and coming back is
    /// a new visit, while a page that reloads itself stays the same visit.
    pub fn visit(&mut self, site: &str) {
        self.on(site);
    }

    fn on(&mut self, site: &str) {
        if self.site != site {
            *self = Pressure {
                site: site.to_string(),
                ..Pressure::default()
            };
        }
    }

    /// A page of `site` asks to show a dialog at `now`. Its dialogs are counted either
    /// way; `enforce` (the user's setting) says whether going over the limit stops the
    /// page. A page stopped before is suppressed whatever `enforce` says.
    pub fn dialog(&mut self, site: &str, now: Duration, enforce: bool) -> Dialog {
        self.on(site);
        if self.stopped {
            return Dialog::Suppress;
        }
        self.dialogs
            .retain(|&at| now.saturating_sub(at) < WINDOW && at <= now);
        self.dialogs.push(now);
        if self.dialogs.len() > MAX_DIALOGS {
            self.flooded = true;
            if enforce {
                self.stopped = true;
                return Dialog::Stop {
                    count: self.dialogs.len(),
                };
            }
        }
        Dialog::Show
    }

    /// The user pressed the escape chord on a page of `site`. Only a page that shows
    /// signs of trapping the user is stopped (no more of its dialogs are shown): it is
    /// in fullscreen, one of its dialogs is shown or waits, or it went over the dialog
    /// limit. A press that only looks at the lock card changes nothing about dialogs.
    /// Returns whether the page was stopped.
    pub fn escape(&mut self, site: &str, trap: Trap) -> bool {
        self.on(site);
        let trapped = trap.fullscreen || trap.dialog_waiting || self.flooded;
        if trapped {
            self.stopped = true;
        }
        trapped
    }

    /// Whether dialogs of `site` are no longer shown. The browser asks through
    /// [`Pressure::dialog`]; the tests look at the state directly.
    #[cfg(test)]
    pub fn stopped(&self, site: &str) -> bool {
        self.site == site && self.stopped
    }

    /// The user refused `what` to `origin` on a page of `site`.
    pub fn refused(&mut self, site: &str, origin: &str, what: &str) {
        self.on(site);
        if self.was_refused(site, origin, what) {
            return;
        }
        if self.refused.len() >= MAX_REFUSED {
            self.refused.remove(0);
        }
        self.refused.push((origin.to_string(), what.to_string()));
    }

    /// Whether the user refused `what` to `origin` on a page of `site` before.
    pub fn was_refused(&self, site: &str, origin: &str, what: &str) -> bool {
        self.site == site && self.refused.iter().any(|(o, w)| o == origin && w == what)
    }
}

/// The warning for a page stopped after `count` dialogs.
pub fn warning_text(site: &str, count: usize) -> String {
    format!(
        "{site} opened {count} dialogs in {} seconds; its further dialogs are not shown.",
        WINDOW.as_secs()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn the_fourth_dialog_within_ten_seconds_stops_the_page() {
        let mut p = Pressure::default();
        for at in [0.0, 1.0, 2.0] {
            assert_eq!(p.dialog("bad.example", secs(at), true), Dialog::Show);
        }
        assert_eq!(
            p.dialog("bad.example", secs(9.9), true),
            Dialog::Stop { count: 4 }
        );
        // Told once; later dialogs go unseen, however late.
        assert_eq!(p.dialog("bad.example", secs(10.0), true), Dialog::Suppress);
        assert_eq!(
            p.dialog("bad.example", secs(3600.0), true),
            Dialog::Suppress
        );
        assert!(p.stopped("bad.example"));
    }

    #[test]
    fn dialogs_spread_over_more_than_ten_seconds_are_shown() {
        let mut p = Pressure::default();
        // Every fourth dialog is ten seconds or more after the first of the four.
        for i in 0..20 {
            assert_eq!(
                p.dialog("slow.example", secs(f64::from(i) * 3.4), true),
                Dialog::Show,
                "dialog {i}"
            );
        }
        assert!(!p.stopped("slow.example"));
    }

    #[test]
    fn a_dialog_exactly_ten_seconds_after_the_first_no_longer_counts_it() {
        let mut p = Pressure::default();
        for at in [0.0, 5.0, 6.0] {
            assert_eq!(p.dialog("a.example", secs(at), true), Dialog::Show);
        }
        assert_eq!(p.dialog("a.example", secs(10.0), true), Dialog::Show);
        assert_eq!(
            p.dialog("a.example", secs(10.5), true),
            Dialog::Stop { count: 4 }
        );
    }

    #[test]
    fn another_site_in_the_tab_starts_over() {
        let mut p = Pressure::default();
        for at in [0.0, 1.0, 2.0, 3.0] {
            p.dialog("bad.example", secs(at), true);
        }
        p.refused("bad.example", "https://bad.example", "know your location");
        assert!(p.stopped("bad.example"));
        assert_eq!(p.dialog("good.example", secs(4.0), true), Dialog::Show);
        assert!(!p.stopped("good.example"));
        assert!(!p.was_refused("good.example", "https://bad.example", "know your location"));
        // Coming back is a new page too.
        assert_eq!(p.dialog("bad.example", secs(5.0), true), Dialog::Show);
    }

    #[test]
    fn a_clock_that_goes_back_does_not_keep_old_dialogs_alive() {
        let mut p = Pressure::default();
        p.dialog("a.example", secs(100.0), true);
        p.dialog("a.example", secs(101.0), true);
        // An earlier time than those seen: they are dropped rather than counted forever.
        assert_eq!(p.dialog("a.example", secs(50.0), true), Dialog::Show);
        assert_eq!(p.dialog("a.example", secs(51.0), true), Dialog::Show);
        assert_eq!(p.dialog("a.example", secs(52.0), true), Dialog::Show);
        assert_eq!(
            p.dialog("a.example", secs(53.0), true),
            Dialog::Stop { count: 4 }
        );
    }

    #[test]
    fn a_plain_escape_chord_changes_nothing_about_dialogs() {
        let mut p = Pressure::default();
        assert!(!p.escape("good.example", Trap::default()));
        assert!(!p.stopped("good.example"));
        for at in [0.0, 1.0, 2.0] {
            assert_eq!(p.dialog("good.example", secs(at), true), Dialog::Show);
        }
        // Pressed again after the page's dialogs were answered: none waits.
        assert!(!p.escape("good.example", Trap::default()));
        assert_eq!(p.dialog("good.example", secs(20.0), true), Dialog::Show);
    }

    #[test]
    fn the_escape_chord_stops_a_fullscreen_page_or_one_with_a_waiting_dialog() {
        for trap in [
            Trap {
                fullscreen: true,
                dialog_waiting: false,
            },
            Trap {
                fullscreen: false,
                dialog_waiting: true,
            },
        ] {
            let mut p = Pressure::default();
            assert!(p.escape("bad.example", trap), "{trap:?}");
            assert_eq!(p.dialog("bad.example", secs(0.0), true), Dialog::Suppress);
            // Whatever the setting says.
            assert_eq!(p.dialog("bad.example", secs(0.0), false), Dialog::Suppress);
            assert!(!p.stopped("other.example"));
        }
    }

    #[test]
    fn the_escape_chord_stops_a_page_that_went_over_the_limit_with_the_rule_off() {
        let mut p = Pressure::default();
        for at in [0.0, 1.0, 2.0, 3.0, 4.0] {
            assert_eq!(p.dialog("bad.example", secs(at), false), Dialog::Show);
        }
        assert!(!p.stopped("bad.example"));
        // Long after the flood, with nothing waiting: the page flooded the tab.
        assert!(p.escape("bad.example", Trap::default()));
        assert_eq!(
            p.dialog("bad.example", secs(600.0), false),
            Dialog::Suppress
        );
    }

    #[test]
    fn a_flood_of_another_site_does_not_count_for_the_escape_chord() {
        let mut p = Pressure::default();
        for at in [0.0, 1.0, 2.0, 3.0] {
            p.dialog("bad.example", secs(at), false);
        }
        assert!(!p.escape("good.example", Trap::default()));
        assert_eq!(p.dialog("good.example", secs(5.0), true), Dialog::Show);
    }

    #[test]
    fn with_the_rule_off_every_dialog_is_shown() {
        let mut p = Pressure::default();
        for i in 0..10 {
            assert_eq!(
                p.dialog("busy.example", secs(f64::from(i) * 0.1), false),
                Dialog::Show
            );
        }
        assert!(!p.stopped("busy.example"));
    }

    #[test]
    fn a_refused_request_is_refused_again_only_for_that_origin_and_what() {
        let mut p = Pressure::default();
        p.refused("bad.example", "https://bad.example", "know your location");
        assert!(p.was_refused("bad.example", "https://bad.example", "know your location"));
        assert!(!p.was_refused("bad.example", "https://bad.example", "use your camera"));
        assert!(!p.was_refused("bad.example", "https://ads.example", "know your location"));
        assert!(!p.was_refused("bad.example", "https://BAD.example", "know your location"));
    }

    #[test]
    fn a_refusal_lasts_until_the_tab_shows_another_site() {
        let mut p = Pressure::default();
        p.refused("bad.example", "https://bad.example", "use your camera");
        p.visit("bad.example");
        assert!(p.was_refused("bad.example", "https://bad.example", "use your camera"));
        p.visit("other.example");
        p.visit("bad.example");
        assert!(!p.was_refused("bad.example", "https://bad.example", "use your camera"));
    }

    #[test]
    fn refused_requests_are_bounded_and_the_oldest_forgotten() {
        let mut p = Pressure::default();
        for i in 0..=MAX_REFUSED {
            p.refused(
                "a.example",
                &format!("https://{i}.example"),
                "use your camera",
            );
        }
        assert!(!p.was_refused("a.example", "https://0.example", "use your camera"));
        assert!(p.was_refused(
            "a.example",
            &format!("https://{MAX_REFUSED}.example"),
            "use your camera"
        ));
        // Refusing again what is kept adds nothing.
        p.refused("a.example", "https://1.example", "use your camera");
        assert!(p.was_refused("a.example", "https://1.example", "use your camera"));
    }

    #[test]
    fn the_warning_names_the_site_and_the_count() {
        assert_eq!(
            warning_text("bad.example", 4),
            "bad.example opened 4 dialogs in 10 seconds; its further dialogs are not shown."
        );
    }
}
