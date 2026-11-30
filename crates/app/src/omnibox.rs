//! Turns what the user typed in the address bar into a URL to load.

use serde::{Deserialize, Serialize};

/// Search engines the address bar can send non-URL input to. A fixed list: a search
/// URL taken from a profile file could send every query somewhere else.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Brave,
    Startpage,
    Ecosia,
    Google,
    Bing,
}

impl SearchEngine {
    /// Every engine, so rules over all of them are tested for each.
    #[cfg(test)]
    pub const ALL: [SearchEngine; 6] = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Brave,
        SearchEngine::Startpage,
        SearchEngine::Ecosia,
        SearchEngine::Google,
        SearchEngine::Bing,
    ];

    /// Search endpoint; the query is appended percent-encoded.
    pub fn search_url(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q=",
            SearchEngine::Brave => "https://search.brave.com/search?q=",
            SearchEngine::Startpage => "https://www.startpage.com/do/search?q=",
            SearchEngine::Ecosia => "https://www.ecosia.org/search?q=",
            SearchEngine::Google => "https://www.google.com/search?q=",
            SearchEngine::Bing => "https://www.bing.com/search?q=",
        }
    }

    /// The engine's name, as menus show it.
    pub fn name(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "DuckDuckGo",
            SearchEngine::Brave => "Brave",
            SearchEngine::Startpage => "Startpage",
            SearchEngine::Ecosia => "Ecosia",
            SearchEngine::Google => "Google",
            SearchEngine::Bing => "Bing",
        }
    }

    /// Start page, opened by the home button.
    pub fn home_url(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/",
            SearchEngine::Brave => "https://search.brave.com/",
            SearchEngine::Startpage => "https://www.startpage.com/",
            SearchEngine::Ecosia => "https://www.ecosia.org/",
            SearchEngine::Google => "https://www.google.com/",
            SearchEngine::Bing => "https://www.bing.com/",
        }
    }
}

/// Schemes accepted verbatim from the address bar. `javascript:` and `data:` are
/// deliberately absent: typing or pasting them is a common social-engineering vector.
const ALLOWED_SCHEMES: &[&str] = &["http", "https", "file", "about", "view-source"];

/// Resolves address-bar input to a URL, searching with `engine` when it is not one;
/// `None` when the input is empty.
pub fn resolve(input: &str, engine: SearchEngine) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    if let Some((scheme, _)) = input.split_once(':') {
        let scheme = scheme.to_ascii_lowercase();
        if ALLOWED_SCHEMES.contains(&scheme.as_str()) {
            return Some(input.to_string());
        }
    }

    if !input.contains(char::is_whitespace) && looks_like_host(input) {
        let host = input.split(['/', '?', '#']).next().unwrap_or(input);
        let scheme = if is_local_host(host) { "http" } else { "https" };
        return Some(format!("{scheme}://{input}"));
    }

    Some(format!("{}{}", engine.search_url(), percent_encode(input)))
}

/// The search results URL for `text`, whatever it looks like: searching for selected
/// text never navigates to it.
pub fn search(text: &str, engine: SearchEngine) -> String {
    format!("{}{}", engine.search_url(), percent_encode(text.trim()))
}

/// `example.org`, `example.org/path`, `localhost:8080`, `192.168.1.10`, `[::1]:3000`.
fn looks_like_host(input: &str) -> bool {
    let host = input.split(['/', '?', '#']).next().unwrap_or(input);
    if host.is_empty() {
        return false;
    }
    if is_local_host(host) {
        return true;
    }
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-'))
        && labels
            .last()
            .is_some_and(|tld| tld.chars().any(|c| c.is_alphabetic()) || is_ipv4(name))
}

fn is_local_host(host: &str) -> bool {
    let name = if host.starts_with('[') {
        host.split(']').next().map(|h| &h[1..]).unwrap_or(host)
    } else {
        host.rsplit_once(':').map_or(host, |(name, _)| name)
    };
    name.eq_ignore_ascii_case("localhost") || is_ipv4(name) || name == "::1"
}

fn is_ipv4(name: &str) -> bool {
    name.parse::<std::net::Ipv4Addr>().is_ok()
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DDG: SearchEngine = SearchEngine::DuckDuckGo;
    const SEARCH_URL: &str = "https://duckduckgo.com/?q=";

    #[test]
    fn search_never_turns_text_into_an_address() {
        assert_eq!(
            search(" example.org ", SearchEngine::DuckDuckGo),
            "https://duckduckgo.com/?q=example.org"
        );
        assert_eq!(
            search("javascript:alert(1)", SearchEngine::Bing),
            "https://www.bing.com/search?q=javascript%3Aalert%281%29"
        );
    }

    #[test]
    fn empty_input_is_ignored() {
        assert_eq!(resolve("   ", DDG), None);
    }

    #[test]
    fn every_engine_searches_below_its_start_page_over_https() {
        for engine in SearchEngine::ALL {
            let home = engine.home_url();
            assert!(engine.search_url().starts_with(home), "{engine:?}");
            assert!(home.starts_with("https://"), "{engine:?}");
            assert_eq!(resolve(home, engine).as_deref(), Some(home));
            let url = resolve("a b", engine).unwrap();
            assert_eq!(url, format!("{}a+b", engine.search_url()));
        }
    }

    #[test]
    fn full_urls_are_kept() {
        assert_eq!(
            resolve("https://example.org/a?b=c", DDG).as_deref(),
            Some("https://example.org/a?b=c")
        );
        assert_eq!(resolve("about:blank", DDG).as_deref(), Some("about:blank"));
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(
            resolve("example.org", DDG).as_deref(),
            Some("https://example.org")
        );
        assert_eq!(
            resolve("docs.rs/cef", DDG).as_deref(),
            Some("https://docs.rs/cef")
        );
    }

    #[test]
    fn local_hosts_get_http() {
        assert_eq!(
            resolve("localhost:8080", DDG).as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            resolve("192.168.1.10/admin", DDG).as_deref(),
            Some("http://192.168.1.10/admin")
        );
    }

    #[test]
    fn dangerous_schemes_become_searches() {
        let url = resolve("javascript:alert(1)", DDG).unwrap();
        assert!(url.starts_with(SEARCH_URL), "{url}");
        let url = resolve("data:text/html,<h1>x</h1>", DDG).unwrap();
        assert!(url.starts_with(SEARCH_URL), "{url}");
    }

    #[test]
    fn words_become_searches() {
        assert_eq!(
            resolve("rust cef bindings", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=rust+cef+bindings")
        );
        assert_eq!(
            resolve("hello", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=hello")
        );
    }

    #[test]
    fn search_queries_are_percent_encoded() {
        assert_eq!(
            resolve("a&b=c?", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=a%26b%3Dc%3F")
        );
    }

    #[test]
    fn version_numbers_are_not_domains() {
        assert!(resolve("1.2", DDG).unwrap().starts_with(SEARCH_URL));
    }
}
