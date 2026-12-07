//! Live address-bar input for plugins granted `omnibox.suggest` (ADR 0075): which input
//! may go to them, and where their rows go in the list.
//!
//! Such a plugin sees what the user types without addressing it, so what it gets is
//! narrowed here: never input from a private or protected tab, never input in a
//! plugin's keyword or prefix mode or after a search engine's keyword, never input that
//! holds credentials, and never the address the field shows on focus. Its rows never
//! take the browser's first row, the one Enter acts on: they go in one small region
//! right below it while the answer is quick, and at the end of the list once it is
//! late, so a row under the pointer or the selection never moves. Pure: the caller
//! passes the input, the route, the shown address and the elapsed time in.

use crate::navigation::keyword::{self, Route};
use crate::navigation::omnibox;
use ipc::request::SuggestionRow;
use std::time::Duration;

/// How soon after its input an answer goes in the region below the browser's first
/// row; a later one goes at the end of the list.
pub const REGION_WITHIN: Duration = Duration::from_millis(150);

/// How late an answer may come at all; a later one is dropped.
pub const DROP_AFTER: Duration = Duration::from_secs(2);

/// Most rows of one plugin shown for one input.
pub const MAX_PER_PLUGIN: usize = 2;

/// Most plugin rows shown for one input, all plugins together.
pub const MAX_ROWS: usize = 3;

/// The text sent as live input for `input`, routed as `route` (`keyword::route`): the
/// whole input, when it is plain input (no plugin's keyword or prefix, no search
/// engine's keyword), typing is not `hidden` (a private or protected tab), it is not
/// blank, holds no credentials (`omnibox::has_credentials`) and does not start with
/// `shown`, the address of the active tab that the field shows on focus. `None`: no
/// plugin gets it.
pub fn live_text<'a>(input: &'a str, route: &Route, hidden: bool, shown: &str) -> Option<&'a str> {
    let plain = matches!(route, Route::Plain);
    let sendable = plain
        && !hidden
        && !input.trim().is_empty()
        && !omnibox::has_credentials(input)
        && (shown.is_empty() || !input.starts_with(shown));
    sendable.then_some(input)
}

/// Whether Enter, with no row selected, chooses a plugin's row for input routed as
/// `route`: only in a plugin's keyword or prefix mode, never for live input, where it
/// opens or searches what was typed.
pub fn enter_chooses_plugin_row(route: &Route) -> bool {
    matches!(route, Route::Plugin { .. })
}

/// Where an answer that came `elapsed` after its input goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// In the region right below the browser's first row.
    Region,
    /// At the end of the list.
    End,
    /// Nowhere: too late.
    Dropped,
}

/// Where an answer `elapsed` after its input goes: the region up to and including
/// [`REGION_WITHIN`], the end of the list up to and including [`DROP_AFTER`], nowhere
/// after that.
pub fn placement(elapsed: Duration) -> Placement {
    if elapsed <= REGION_WITHIN {
        Placement::Region
    } else if elapsed <= DROP_AFTER {
        Placement::End
    } else {
        Placement::Dropped
    }
}

/// A plugin's row as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The plugin's id.
    pub plugin: String,
    pub row: SuggestionRow,
}

/// The region once `plugin` answered with `rows` in time: the rows already there and
/// the plugin's best [`MAX_PER_PLUGIN`] by score, all ordered by score (rows already
/// there first among equal scores), at most [`MAX_ROWS`]. A plugin's rows already in
/// `region` are replaced.
pub fn region(region: &[Shown], plugin: &str, rows: Vec<SuggestionRow>) -> Vec<Shown> {
    let mut all: Vec<Shown> = region
        .iter()
        .filter(|s| s.plugin != plugin)
        .cloned()
        .chain(
            keyword::ordered(rows, MAX_PER_PLUGIN)
                .into_iter()
                .map(|row| Shown {
                    plugin: plugin.to_string(),
                    row,
                }),
        )
        .collect();
    // Stable: equal scores keep the order above.
    all.sort_by_key(|s| std::cmp::Reverse(s.row.score_or_default()));
    all.truncate(MAX_ROWS);
    all
}

/// The rows appended at the end of the list for `plugin`'s late answer `rows`, when
/// `shown` plugin rows are on screen already: its best rows by score, at most
/// [`MAX_PER_PLUGIN`] of its own and [`MAX_ROWS`] plugin rows in all.
pub fn appended(shown: &[Shown], plugin: &str, rows: Vec<SuggestionRow>) -> Vec<Shown> {
    let own = shown.iter().filter(|s| s.plugin == plugin).count();
    let room = MAX_ROWS
        .saturating_sub(shown.len())
        .min(MAX_PER_PLUGIN.saturating_sub(own));
    keyword::ordered(rows, room)
        .into_iter()
        .map(|row| Shown {
            plugin: plugin.to_string(),
            row,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::delivery::OmniboxMode;

    fn row(title: &str, score: Option<u8>) -> SuggestionRow {
        serde_json::from_value(serde_json::json!({
            "title": title,
            "key": "run",
            "score": score,
        }))
        .unwrap()
    }

    fn titles(shown: &[Shown]) -> Vec<(String, String)> {
        shown
            .iter()
            .map(|s| (s.plugin.clone(), s.row.title.as_str().to_string()))
            .collect()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect()
    }

    #[test]
    fn only_plain_typed_input_without_credentials_goes_out_live() {
        let shown = "https://example.org/account?token=abc";
        let plugin = Route::Plugin {
            plugin: "org.example.p",
            text: "2+2",
            mode: OmniboxMode::Prefix,
        };
        let cases: [(&str, &Route, bool, Option<&str>); 14] = [
            ("15% of 240", &Route::Plain, false, Some("15% of 240")),
            ("rust lang", &Route::Plain, false, Some("rust lang")),
            ("example.org", &Route::Plain, false, Some("example.org")),
            // Private and protected tabs: nothing, whatever the plugin holds.
            ("rust lang", &Route::Plain, true, None),
            // Another mode, or a search engine's keyword: nothing.
            ("=2+2", &plugin, false, None),
            ("ddg rust", &Route::Engine, false, None),
            // Blank input.
            ("", &Route::Plain, false, None),
            ("   ", &Route::Plain, false, None),
            // Credentials, which are neither opened nor searched either.
            ("user:pass@example.org", &Route::Plain, false, None),
            ("https://user@example.org/", &Route::Plain, false, None),
            ("log in as alice:hunter2@mail", &Route::Plain, false, None),
            // The shown address, as it is or with more typed after it.
            (shown, &Route::Plain, false, None),
            (
                "https://example.org/account?token=abc&x",
                &Route::Plain,
                false,
                None,
            ),
            // Other input that shares its start is typed text.
            (
                "https://example.org/",
                &Route::Plain,
                false,
                Some("https://example.org/"),
            ),
        ];
        for (input, route, hidden, expected) in cases {
            assert_eq!(
                live_text(input, route, hidden, shown),
                expected,
                "{input:?}"
            );
        }
        // With no address shown (a blank tab), anything plain may go.
        assert_eq!(live_text("a", &Route::Plain, false, ""), Some("a"));
    }

    #[test]
    fn enter_chooses_a_plugin_row_only_in_keyword_or_prefix_mode() {
        for mode in [OmniboxMode::Keyword, OmniboxMode::Prefix] {
            let route = Route::Plugin {
                plugin: "org.example.p",
                text: "x",
                mode,
            };
            assert!(enter_chooses_plugin_row(&route), "{mode:?}");
        }
        assert!(!enter_chooses_plugin_row(&Route::Plain));
        assert!(!enter_chooses_plugin_row(&Route::Engine));
        // Live input is plain input by construction: whatever plugins answered, Enter
        // opens or searches the typed text.
        let routed = keyword::route("15% of 240", &[], &[], &[]);
        assert!(live_text("15% of 240", &routed, false, "").is_some());
        assert!(!enter_chooses_plugin_row(&routed));
    }

    #[test]
    fn answers_go_in_the_region_then_at_the_end_then_nowhere() {
        let ms = Duration::from_millis;
        assert_eq!(placement(ms(0)), Placement::Region);
        assert_eq!(placement(ms(150)), Placement::Region);
        assert_eq!(placement(ms(151)), Placement::End);
        assert_eq!(placement(ms(2000)), Placement::End);
        assert_eq!(placement(ms(2001)), Placement::Dropped);
        assert_eq!(placement(Duration::from_secs(60)), Placement::Dropped);
    }

    #[test]
    fn the_region_holds_two_rows_a_plugin_and_three_in_all_by_score() {
        let a = region(
            &[],
            "a",
            vec![
                row("a1", Some(40)),
                row("a2", Some(90)),
                row("a3", Some(80)),
            ],
        );
        // The plugin's best two, highest first.
        assert_eq!(titles(&a), pairs(&[("a", "a2"), ("a", "a3")]));
        // A second plugin's rows join by score; the lowest falls out of three.
        let ab = region(&a, "b", vec![row("b1", Some(85)), row("b2", None)]);
        assert_eq!(titles(&ab), pairs(&[("a", "a2"), ("b", "b1"), ("a", "a3")]));
        // Equal scores: the rows already there stay first.
        let tie = region(&a, "c", vec![row("c1", Some(90))]);
        assert_eq!(
            titles(&tie),
            pairs(&[("a", "a2"), ("c", "c1"), ("a", "a3")])
        );
        // Nothing to show changes nothing.
        assert_eq!(region(&ab, "d", Vec::new()), ab);
    }

    #[test]
    fn late_rows_keep_the_limits_of_the_rows_already_shown() {
        let shown = region(&[], "a", vec![row("a1", Some(60)), row("a2", Some(50))]);
        // One more row fits in three, the late plugin's best.
        let late = appended(&shown, "b", vec![row("b1", Some(10)), row("b2", Some(70))]);
        assert_eq!(titles(&late), pairs(&[("b", "b2")]));
        let mut all = shown.clone();
        all.extend(late);
        // Three shown: a later answer adds nothing.
        assert!(appended(&all, "c", vec![row("c1", Some(100))]).is_empty());
        // A plugin with two rows shown gets no third, even with room.
        let two = region(&[], "a", vec![row("a1", None), row("a2", None)]);
        assert!(appended(&two[..2], "a", vec![row("a3", None)]).is_empty());
        // Nothing shown: at most two of one plugin.
        assert_eq!(
            titles(&appended(
                &[],
                "b",
                vec![row("b1", None), row("b2", None), row("b3", None)]
            )),
            pairs(&[("b", "b1"), ("b", "b2")])
        );
    }
}
