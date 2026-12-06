//! Plugins' address-bar keywords (`omnibox.keyword`): which plugin owns each keyword,
//! and whether what the user typed is in a plugin's keyword mode.
//!
//! Keyword mode is the only way typing reaches a plugin: the user types the keyword and
//! a space, and only the text after that space is sent (widgets, section 3.4). Anything
//! else typed in the address bar stays in the browser. The user's own search engine
//! keywords come first, so that installing a plugin never changes where a search the
//! user set up goes. Pure: the caller passes the keywords in.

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
}
