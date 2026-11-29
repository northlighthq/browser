//! Turns what the user typed in the address bar into a URL to load.

/// Search endpoint used for non-URL input. The query is appended percent-encoded.
pub const SEARCH_URL: &str = "https://duckduckgo.com/?q=";

/// Start page of the same search engine, opened by the home button.
pub const HOME_URL: &str = "https://duckduckgo.com/";

/// Schemes accepted verbatim from the address bar. `javascript:` and `data:` are
/// deliberately absent: typing or pasting them is a common social-engineering vector.
const ALLOWED_SCHEMES: &[&str] = &["http", "https", "file", "about", "view-source"];

/// Resolves address-bar input to a URL, or `None` when the input is empty.
pub fn resolve(input: &str) -> Option<String> {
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

    Some(format!("{SEARCH_URL}{}", percent_encode(input)))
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

    #[test]
    fn empty_input_is_ignored() {
        assert_eq!(resolve("   "), None);
    }

    #[test]
    fn home_is_the_search_engine_start_page() {
        assert!(SEARCH_URL.starts_with(HOME_URL));
        assert_eq!(resolve(HOME_URL).as_deref(), Some(HOME_URL));
    }

    #[test]
    fn full_urls_are_kept() {
        assert_eq!(
            resolve("https://example.org/a?b=c").as_deref(),
            Some("https://example.org/a?b=c")
        );
        assert_eq!(resolve("about:blank").as_deref(), Some("about:blank"));
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(
            resolve("example.org").as_deref(),
            Some("https://example.org")
        );
        assert_eq!(
            resolve("docs.rs/cef").as_deref(),
            Some("https://docs.rs/cef")
        );
    }

    #[test]
    fn local_hosts_get_http() {
        assert_eq!(
            resolve("localhost:8080").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            resolve("192.168.1.10/admin").as_deref(),
            Some("http://192.168.1.10/admin")
        );
    }

    #[test]
    fn dangerous_schemes_become_searches() {
        let url = resolve("javascript:alert(1)").unwrap();
        assert!(url.starts_with(SEARCH_URL), "{url}");
        let url = resolve("data:text/html,<h1>x</h1>").unwrap();
        assert!(url.starts_with(SEARCH_URL), "{url}");
    }

    #[test]
    fn words_become_searches() {
        assert_eq!(
            resolve("rust cef bindings").as_deref(),
            Some("https://duckduckgo.com/?q=rust+cef+bindings")
        );
        assert_eq!(
            resolve("hello").as_deref(),
            Some("https://duckduckgo.com/?q=hello")
        );
    }

    #[test]
    fn search_queries_are_percent_encoded() {
        assert_eq!(
            resolve("a&b=c?").as_deref(),
            Some("https://duckduckgo.com/?q=a%26b%3Dc%3F")
        );
    }

    #[test]
    fn version_numbers_are_not_domains() {
        assert!(resolve("1.2").unwrap().starts_with(SEARCH_URL));
    }
}
