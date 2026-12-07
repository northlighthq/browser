//! Plugins' address-bar keywords and prefixes (`omnibox.keyword`): which plugin owns
//! each, and whether what the user typed is in a plugin's keyword or prefix mode.
//!
//! In keyword mode the user typed the keyword and a space, and only the text after that
//! space is sent (widgets, section 3.4); in prefix mode the input starts with the
//! plugin's prefix character, and only the text after it is sent (ADR 0075). Anything
//! else typed in the address bar reaches only plugins granted `omnibox.suggest`
//! (`navigation::live`). The user's own search engine keywords come first, so that
//! installing a plugin never changes where a search the user set up goes. Pure: the
//! caller passes the keywords, prefixes and engine keywords in.

use ipc::delivery::OmniboxMode;
use ipc::request::SuggestionRow;

/// A plugin's keyword that is in use: typing it and a space enters its keyword mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyword {
    pub keyword: String,
    /// The plugin's id.
    pub plugin: String,
}

/// A plugin whose keyword another owner has, so typing it does not reach the plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub plugin: String,
    pub keyword: String,
    /// "a search engine" or the id of the plugin that has it.
    pub by: String,
}

/// Which plugin gets each keyword of `plugins` (keyword, plugin id): none that a search
/// engine's keyword of `engines` already is (compared without case), and between
/// plugins the one with the lowest id, so the choice does not depend on load order.
/// Returns the keywords in use and the plugins that lost theirs.
pub fn assign(plugins: &[(&str, &str)], engines: &[&str]) -> (Vec<Keyword>, Vec<Taken>) {
    let mut sorted: Vec<(&str, &str)> = plugins.to_vec();
    sorted.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
    let mut used: Vec<Keyword> = Vec::new();
    let mut taken = Vec::new();
    for (keyword, plugin) in sorted {
        let by = if engines.iter().any(|e| e.eq_ignore_ascii_case(keyword)) {
            Some("a search engine".to_string())
        } else {
            used.iter()
                .find(|k| k.keyword.eq_ignore_ascii_case(keyword))
                .map(|k| k.plugin.clone())
        };
        match by {
            Some(by) => taken.push(Taken {
                plugin: plugin.to_string(),
                keyword: keyword.to_string(),
                by,
            }),
            None => used.push(Keyword {
                keyword: keyword.to_string(),
                plugin: plugin.to_string(),
            }),
        }
    }
    (used, taken)
}

/// The keyword in use and the text after it when `input` is a keyword (its letters in
/// any case), a space and anything; `None` otherwise, for the keyword alone or without
/// the space. Only the one separating space is taken off the text.
pub fn split<'a, 'k>(input: &'a str, keywords: &'k [Keyword]) -> Option<(&'k Keyword, &'a str)> {
    let (first, rest) = input.split_once(' ')?;
    let keyword = keywords
        .iter()
        .find(|k| k.keyword.eq_ignore_ascii_case(first))?;
    Some((keyword, rest))
}

/// Where address-bar input goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route<'k, 'a> {
    /// To one plugin only: `text`, in keyword or prefix mode.
    Plugin {
        plugin: &'k str,
        text: &'a str,
        mode: OmniboxMode,
    },
    /// To one of the user's search engines: its keyword and a space start the input.
    Engine,
    /// Opened or searched as typed.
    Plain,
}

/// Where `input` goes: to a search engine when it starts with one of `engines`'
/// keywords and whitespace (`engine_keyword_typed`); otherwise to the plugin whose
/// keyword of `keywords` it starts with, followed by a space (`split`); otherwise to
/// the plugin whose prefix of `prefixes` is its first character (the text after it as
/// it is, with no space needed); otherwise nowhere in particular. `keywords` and
/// `prefixes` are those `assign` kept.
pub fn route<'k, 'a>(
    input: &'a str,
    keywords: &'k [Keyword],
    prefixes: &'k [Keyword],
    engines: &[&str],
) -> Route<'k, 'a> {
    if engine_keyword_typed(input, engines) {
        return Route::Engine;
    }
    if let Some((keyword, text)) = split(input, keywords) {
        return Route::Plugin {
            plugin: &keyword.plugin,
            text,
            mode: OmniboxMode::Keyword,
        };
    }
    let Some(first) = input.chars().next() else {
        return Route::Plain;
    };
    let mut buffer = [0u8; 4];
    let first_str: &str = first.encode_utf8(&mut buffer);
    match prefixes.iter().find(|p| p.keyword == first_str) {
        Some(prefix) => Route::Plugin {
            plugin: &prefix.plugin,
            text: &input[first.len_utf8()..],
            mode: OmniboxMode::Prefix,
        },
        None => Route::Plain,
    }
}

/// Whether `input` starts with one of the search engine keywords `engines` (compared
/// without case, after leading whitespace) and whitespace: the user is typing a search
/// for that engine, even before anything follows the keyword.
pub fn engine_keyword_typed(input: &str, engines: &[&str]) -> bool {
    input
        .trim_start()
        .split_once(char::is_whitespace)
        .is_some_and(|(word, _)| {
            engines
                .iter()
                .any(|e| e.to_lowercase() == word.to_lowercase())
        })
}

/// A plugin's answer in keyword mode as it is shown: its rows ordered by score, highest
/// first (a row without one counts as `ipc::limits::DEFAULT_SUGGESTION_SCORE`), rows of
/// equal score in the plugin's order, and at most `max` of them (ADR 0075, section 4).
pub fn ordered(mut rows: Vec<SuggestionRow>, max: usize) -> Vec<SuggestionRow> {
    // `sort_by_key` is stable, so rows of equal score keep the plugin's order.
    rows.sort_by_key(|row| std::cmp::Reverse(row.score_or_default()));
    rows.truncate(max);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(pairs: &[(&str, &str)]) -> Vec<Keyword> {
        pairs
            .iter()
            .map(|(keyword, plugin)| Keyword {
                keyword: keyword.to_string(),
                plugin: plugin.to_string(),
            })
            .collect()
    }

    #[test]
    fn search_engines_win_then_the_lowest_plugin_id_whatever_the_order() {
        let plugins = [
            ("wp", "org.example.z"),
            ("g", "org.example.a"),
            ("wp", "org.example.b"),
            ("dict", "org.example.c"),
        ];
        let (keywords, taken) = assign(&plugins, &["G"]);
        assert_eq!(
            keywords,
            used(&[("wp", "org.example.b"), ("dict", "org.example.c")])
        );
        assert_eq!(
            taken,
            [
                Taken {
                    plugin: "org.example.a".into(),
                    keyword: "g".into(),
                    by: "a search engine".into(),
                },
                Taken {
                    plugin: "org.example.z".into(),
                    keyword: "wp".into(),
                    by: "org.example.b".into(),
                },
            ]
        );
        let mut reversed = plugins;
        reversed.reverse();
        assert_eq!(assign(&reversed, &["G"]), (keywords, taken));
    }

    #[test]
    fn only_the_keyword_and_a_space_enter_keyword_mode() {
        let keywords = used(&[("wp", "org.example.b")]);
        let cases = [
            ("wp rust", Some("rust")),
            ("WP rust lang", Some("rust lang")),
            ("wp ", Some("")),
            ("wp  two spaces", Some(" two spaces")),
            ("wp", None),
            ("wprust", None),
            ("rust wp x", None),
            (" wp rust", None),
            ("wp\trust", None),
            ("w p rust", None),
            ("https://wp rust", None),
            ("", None),
        ];
        for (input, text) in cases {
            assert_eq!(
                split(input, &keywords).map(|(k, t)| (k.plugin.as_str(), t)),
                text.map(|t| ("org.example.b", t)),
                "{input:?}"
            );
        }
        assert!(split("wp rust", &[]).is_none());
    }

    #[test]
    fn prefixes_go_to_the_lowest_plugin_id_whatever_the_order() {
        let plugins = [
            ("!", "org.example.z"),
            ("=", "org.example.c"),
            ("!", "org.example.b"),
        ];
        let (prefixes, taken) = assign(&plugins, &[]);
        assert_eq!(
            prefixes,
            used(&[("!", "org.example.b"), ("=", "org.example.c")])
        );
        assert_eq!(
            taken,
            [Taken {
                plugin: "org.example.z".into(),
                keyword: "!".into(),
                by: "org.example.b".into(),
            }]
        );
        let mut reversed = plugins;
        reversed.reverse();
        assert_eq!(assign(&reversed, &[]), (prefixes, taken));
    }

    #[test]
    fn input_goes_to_an_engine_then_a_keyword_then_a_prefix() {
        let keywords = used(&[("wp", "org.example.k")]);
        let prefixes = used(&[("!", "org.example.p"), ("=", "org.example.q")]);
        let engines = ["!g", "DDG"];
        let plugin = |plugin, text, mode| Route::Plugin { plugin, text, mode };
        let cases = [
            // The prefix needs no space, and the text after it goes as it is.
            (
                "!w berlin",
                plugin("org.example.p", "w berlin", OmniboxMode::Prefix),
            ),
            (
                "=15% of 240",
                plugin("org.example.q", "15% of 240", OmniboxMode::Prefix),
            ),
            (
                "= 2+2",
                plugin("org.example.q", " 2+2", OmniboxMode::Prefix),
            ),
            ("!", plugin("org.example.p", "", OmniboxMode::Prefix)),
            (
                "wp rust",
                plugin("org.example.k", "rust", OmniboxMode::Keyword),
            ),
            // An engine keyword that starts with a prefix character is the engine's,
            // from the moment the space after it is typed.
            ("!g rust", Route::Engine),
            ("!G ", Route::Engine),
            ("ddg rust", Route::Engine),
            ("  ddg\trust", Route::Engine),
            // Without the space it may still become a longer word: the prefix's.
            ("!g", plugin("org.example.p", "g", OmniboxMode::Prefix)),
            ("ddg", Route::Plain),
            // A prefix only counts as the first character.
            (" !w berlin", Route::Plain),
            ("w! berlin", Route::Plain),
            ("#tag", Route::Plain),
            ("example.org", Route::Plain),
            ("", Route::Plain),
        ];
        for (input, expected) in cases {
            assert_eq!(
                route(input, &keywords, &prefixes, &engines),
                expected,
                "{input:?}"
            );
        }
        // An engine with the plugin's keyword: the engine's (`assign` also leaves the
        // keyword out).
        assert_eq!(route("wp rust", &keywords, &[], &["wp"]), Route::Engine);
        assert_eq!(route("!w berlin", &[], &[], &[]), Route::Plain);
    }

    #[test]
    fn rows_are_shown_by_score_keeping_the_plugins_order_for_equal_scores() {
        let row = |title: &str, score: Option<u8>| -> SuggestionRow {
            serde_json::from_value(serde_json::json!({
                "title": title,
                "key": "run",
                "score": score,
            }))
            .unwrap()
        };
        let rows = vec![
            row("a", None),
            row("b", Some(90)),
            row("c", Some(50)),
            row("d", Some(10)),
            row("e", Some(100)),
            row("f", None),
            row("g", Some(50)),
        ];
        let titles = |rows: Vec<SuggestionRow>| -> Vec<String> {
            rows.iter().map(|r| r.title.as_str().to_string()).collect()
        };
        // No score counts as 50: "a", "c", "f" and "g" tie and keep their order; the
        // lowest, "d", is the one left out.
        assert_eq!(
            titles(ordered(rows.clone(), 6)),
            ["e", "b", "a", "c", "f", "g"]
        );
        assert_eq!(titles(ordered(rows.clone(), 2)), ["e", "b"]);
        assert_eq!(
            titles(ordered(rows, 10)),
            ["e", "b", "a", "c", "f", "g", "d"]
        );
        assert!(ordered(Vec::new(), 6).is_empty());
    }
}
