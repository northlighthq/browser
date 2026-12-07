//! Search's skin (ADR 0068): the browser's look and motion on DuckDuckGo's HTML results
//! page, which the "Search" engine opens in the tab like any site.
//!
//! The skin is a stylesheet and a script that `shell::search_skin` registers in an
//! isolated world of the tab, never the page's main world, so the page's scripts can
//! neither reach nor change it. What decides where it runs and what it is made of lives
//! here, without CEF: which addresses are Search's results pages, and the source text
//! registered for the world, in which the theme's colours and the stylesheet travel as
//! JSON data, never spliced into code.

pub mod veil;

use serde_json::Value;
use theme::{Colour, Look, Variant};

/// The one host whose pages get the skin.
pub const HOST: &str = "html.duckduckgo.com";

/// The skin's script; a function of the stylesheet text and the binding's name.
const SCRIPT: &str = include_str!("skin.js");
/// The skin's stylesheet, after the theme's tokens.
const STYLESHEET: &str = include_str!("skin.css");

/// Whether `url` is a results page of DuckDuckGo's HTML endpoint, where the skin
/// applies: `https://html.duckduckgo.com/html` or `/html/`, with any query. The host
/// is compared exactly (no other port, no user name), so no other site's page gets it.
pub fn is_results_page(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    if !authority.eq_ignore_ascii_case(HOST) {
        return false;
    }
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    path == "/html" || path == "/html/"
}

/// The query of results page `url` (its `q` parameter, decoded and trimmed), as the
/// address bar wrote it; `None` for other pages and for an empty or undecodable query.
pub fn query_of(url: &str) -> Option<String> {
    if !is_results_page(url) {
        return None;
    }
    let query = url.split_once('?')?.1;
    let query = &query[..query.find('#').unwrap_or(query.len())];
    let raw = query.split('&').find_map(|pair| pair.strip_prefix("q="))?;
    let decoded = metasearch::link::percent_decode(raw)?;
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// The theme's tokens the stylesheet reads, as one CSS rule on the root: every colour
/// as `--nl-<name>`, the motion curve, the font and the colour scheme. Every value is
/// written from a typed value (`ui::theme::properties`), so none can close the rule.
pub fn tokens_rule(look: &Look) -> String {
    let mut rule = String::from(":root{");
    for colour in Colour::ALL {
        rule.push_str(&format!("--nl-{}:{};", colour.name(), look.colour(colour)));
    }
    for (name, value) in crate::ui::theme::properties(look) {
        if name == "--spring" || name == "--font" {
            rule.push_str(&format!("--nl-{}:{value};", &name[2..]));
        }
    }
    let scheme = match look.variant {
        Variant::Dark => "dark",
        Variant::Light => "light",
    };
    rule.push_str(&format!("--nl-scheme:{scheme};}}\n"));
    rule
}

/// The source registered for the skin's world: the script, called with the stylesheet
/// (the tokens of `look`, then the skin's rules) and the binding's name as JSON values.
pub fn world_source(look: &Look, binding: &str) -> String {
    let sheet = Value::from(format!("{}{STYLESHEET}", tokens_rule(look)));
    let binding = Value::from(binding);
    format!("({})({sheet}, {binding});\n", SCRIPT.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_html_endpoints_results_pages_get_the_skin() {
        for url in [
            "https://html.duckduckgo.com/html/?q=rust",
            "https://html.duckduckgo.com/html?q=rust",
            "https://HTML.DuckDuckGo.com/html/",
            "https://html.duckduckgo.com/html/#top",
        ] {
            assert!(is_results_page(url), "{url}");
        }
        for url in [
            "http://html.duckduckgo.com/html/?q=rust",
            "https://duckduckgo.com/?q=rust",
            "https://html.duckduckgo.com/",
            "https://html.duckduckgo.com/html/x",
            "https://html.duckduckgo.com:8443/html/",
            "https://user@html.duckduckgo.com/html/",
            "https://html.duckduckgo.com.evil.test/html/",
            "https://evil.test/html/?u=https://html.duckduckgo.com/html/",
            "",
        ] {
            assert!(!is_results_page(url), "{url}");
        }
    }

    #[test]
    fn the_search_engine_opens_a_page_the_skin_applies_to() {
        let url = crate::navigation::omnibox::SearchEngine::Search
            .template()
            .replace("%s", "a+b");
        assert!(is_results_page(&url));
    }

    #[test]
    fn the_query_is_read_from_the_results_pages_address_only() {
        let at = |q: &str| format!("https://html.duckduckgo.com/html/?kd=-1&q={q}");
        assert_eq!(query_of(&at("rust+%26+c%23")).as_deref(), Some("rust & c#"));
        assert_eq!(query_of(&at("+caf%C3%A9+")).as_deref(), Some("café"));
        assert_eq!(query_of(&format!("{}#frag", at("a"))).as_deref(), Some("a"));
        // The first `q` counts; `kq` is another parameter.
        assert_eq!(
            query_of("https://html.duckduckgo.com/html?kq=x&q=one&q=two").as_deref(),
            Some("one")
        );
        for url in [
            at(""),
            at("+++"),
            at("%FF"),
            "https://html.duckduckgo.com/html/".to_string(),
            "https://evil.example/html/?q=rust".to_string(),
            "https://duckduckgo.com/?q=rust".to_string(),
        ] {
            assert_eq!(query_of(&url), None, "{url}");
        }
    }

    #[test]
    fn tokens_name_every_colour_and_nothing_else_escapes_the_rule() {
        let look = theme::builtin::default_look(Variant::Dark);
        let rule = tokens_rule(&look);
        for colour in Colour::ALL {
            assert!(
                rule.contains(&format!("--nl-{}:#", colour.name())),
                "{rule}"
            );
        }
        assert!(rule.contains("--nl-spring:cubic-bezier("));
        assert!(rule.contains("--nl-scheme:dark;"));
        assert_eq!(rule.matches('{').count(), 1);
        assert_eq!(rule.matches('}').count(), 1);
        let light = tokens_rule(&theme::builtin::default_look(Variant::Light));
        assert!(light.contains("--nl-scheme:light;"));
    }

    #[test]
    fn the_sources_data_is_json_not_code() {
        let look = theme::builtin::default_look(Variant::Dark);
        let source = world_source(&look, "b\"); alert(1); (\"");
        // The binding's name arrives as one string argument, escaped.
        assert!(
            source.ends_with(", \"b\\\"); alert(1); (\\\"\");\n"),
            "{}",
            &source[source.len() - 80..]
        );
        assert!(source.starts_with("(// The browser's look"));
    }
}
