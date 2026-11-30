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

/// Longest clipboard text taken as an address. Longer text is not opened, whatever it
/// holds.
pub const MAX_CLIPBOARD_URL: usize = 8 * 1024;

/// The clipboard's text as an address to open, only if it is one absolute `http` or
/// `https` URL: no other scheme (`javascript:`, `file:`, `data:` ...), no credentials
/// in the address (`https://bank.test@evil.test/` hides its real host), a host of
/// ASCII letters, digits, dots and hyphens (or a bracketed IPv6 address) with an
/// optional port, and no whitespace, control or bidirectional formatting characters
/// anywhere. Surrounding whitespace is ignored. Anything else is `None`: unlike the
/// address bar, clipboard text is never turned into a search.
pub fn clipboard_url(text: &str) -> Option<String> {
    if text.len() > MAX_CLIPBOARD_URL {
        return None;
    }
    let url = text.trim();
    let forbidden = |c: char| {
        c.is_whitespace()
            || c.is_control()
            || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    if url.chars().any(forbidden) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // Chromium's parser treats a backslash as a slash, so one would move the host.
    if authority.contains(['@', '\\']) {
        return None;
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(bracketed) => {
            let (address, after) = bracketed.split_once(']')?;
            address.parse::<std::net::Ipv6Addr>().ok()?;
            match after {
                "" => (address, None),
                _ => (address, Some(after.strip_prefix(':')?)),
            }
        }
        None => {
            let (host, port) = match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            };
            let labels_ok = !host.is_empty()
                && host.split('.').enumerate().all(|(i, label)| {
                    // A trailing dot (`example.org.`) is a valid absolute name.
                    (!label.is_empty() || (i > 0 && host.ends_with('.') && host.len() > 1))
                        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                });
            if !labels_ok || host.contains("..") {
                return None;
            }
            (host, port)
        }
    };
    let port_ok = port.is_none_or(|p| {
        !p.is_empty()
            && p.len() <= 5
            && p.chars().all(|c| c.is_ascii_digit())
            && p.parse::<u32>().is_ok_and(|n| n <= 65535)
    });
    (!host.is_empty() && port_ok).then(|| url.to_string())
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

    #[test]
    fn clipboard_web_addresses_are_opened_as_they_are() {
        for url in [
            "https://example.org",
            "https://example.org/",
            "http://example.org/a/b?c=d&e=f#g",
            "HTTPS://Example.ORG/Path",
            "https://sub.example-site.org:8443/x",
            "http://127.0.0.1:8080/admin",
            "http://localhost/",
            "https://[::1]:3000/x",
            "https://[2001:db8::1]/",
            "https://example.org./",
            "https://example.org/caf%C3%A9",
            "https://example.org/café",
            "https://example.org/a@b",
            "https://example.org?q=a:b",
        ] {
            assert_eq!(clipboard_url(url).as_deref(), Some(url), "{url}");
        }
        assert_eq!(
            clipboard_url("  https://example.org/x \n").as_deref(),
            Some("https://example.org/x")
        );
    }

    #[test]
    fn clipboard_text_that_is_not_one_web_address_is_refused() {
        for text in [
            "",
            "   ",
            "example.org",
            "hello world",
            "javascript:alert(1)",
            "JavaScript://example.org/%0Aalert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "ftp://example.org/",
            "about:blank",
            "chrome://settings",
            "view-source:https://example.org",
            "blob:https://example.org/uuid",
            "https:example.org",
            "https:/example.org",
            "https://",
            "https:///path",
            "https://:443/",
            "https://user:pw@example.org/",
            "https://bank.test@evil.test/",
            "https://example.org\\@evil.test/",
            "https://exa mple.org",
            "https://example.org/a b",
            "https://example.org/\nhttps://evil.test",
            "https://example.org\thttps://evil.test",
            "https://example.org/\u{0}",
            "https://example.org/\u{202E}gro.live",
            "https://example.org\u{2066}/",
            "https://exämple.org/",
            "https://example..org/",
            "https://.example.org/",
            "https://example.org:/",
            "https://example.org:99999/",
            "https://example.org:8a/",
            "https://example.org:123456/",
            "https://[::1/",
            "https://[not-ipv6]/",
            "https://[::1]x/",
            "https://exa_mple.org/",
            "https://example.org https://other.org",
        ] {
            assert_eq!(clipboard_url(text), None, "{text:?}");
        }
    }

    #[test]
    fn oversized_clipboard_text_is_refused_unread() {
        let long = format!("https://example.org/{}", "a".repeat(MAX_CLIPBOARD_URL));
        assert_eq!(clipboard_url(&long), None);
        let fits = format!(
            "https://example.org/{}",
            "a".repeat(MAX_CLIPBOARD_URL - 100)
        );
        assert!(clipboard_url(&fits).is_some());
    }
}
