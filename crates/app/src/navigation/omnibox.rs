//! Turns what the user typed in the address bar into a URL to load.

use crate::navigation::search::{self, CustomEngine, Template};
use serde::{Deserialize, Serialize};

/// The search engines that come with the browser. Users can add their own
/// (`search::CustomEngine`); these stay available whatever the profile says.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    /// DuckDuckGo's HTML results page in the browser's look, with a card of other
    /// sources beside it (`navigation::search_skin`, ADR 0068).
    Search,
    Brave,
    Startpage,
    Ecosia,
    Google,
    Bing,
}

impl SearchEngine {
    /// Every engine, so rules over all of them are tested for each and the importer
    /// can match another browser's engine against them.
    #[cfg(any(test, target_os = "linux"))]
    pub const ALL: [SearchEngine; 7] = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Search,
        SearchEngine::Brave,
        SearchEngine::Startpage,
        SearchEngine::Ecosia,
        SearchEngine::Google,
        SearchEngine::Bing,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "DuckDuckGo",
            SearchEngine::Search => "Search",
            SearchEngine::Brave => "Brave Search",
            SearchEngine::Startpage => "Startpage",
            SearchEngine::Ecosia => "Ecosia",
            SearchEngine::Google => "Google",
            SearchEngine::Bing => "Bing",
        }
    }

    /// Search URL template (see `search::Template`).
    pub fn template(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q=%s",
            // The HTML endpoint: its whole page, results included, is one document
            // without scripts (results/search-ddg-page-2026-12-06). `kd=-1` (DuckDuckGo's
            // documented "Redirect" setting off) links results straight to their
            // targets instead of through its click redirect. No other parameter: colours
            // or a theme in the address would set the user's searches apart, and the
            // look comes from the skin.
            SearchEngine::Search => "https://html.duckduckgo.com/html/?kd=-1&q=%s",
            SearchEngine::Brave => "https://search.brave.com/search?q=%s",
            SearchEngine::Startpage => "https://www.startpage.com/do/search?q=%s",
            SearchEngine::Ecosia => "https://www.ecosia.org/search?q=%s",
            SearchEngine::Google => "https://www.google.com/search?q=%s",
            SearchEngine::Bing => "https://www.bing.com/search?q=%s",
        }
    }

    /// Template of the engine's suggestion endpoint, which answers in the OpenSearch
    /// suggestions format (`[query, [suggestions...]]`). Used only when the user turns
    /// remote suggestions on (see `suggest`). Each one answered in that format when
    /// checked on 2026-11-29.
    pub fn suggest_template(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo | SearchEngine::Search => {
                "https://duckduckgo.com/ac/?q=%s&type=list"
            }
            SearchEngine::Brave => "https://search.brave.com/api/suggest?q=%s",
            SearchEngine::Startpage => "https://www.startpage.com/osuggestions?q=%s",
            SearchEngine::Ecosia => "https://ac.ecosia.org/autocomplete?q=%s&type=list",
            SearchEngine::Google => {
                "https://suggestqueries.google.com/complete/search?client=firefox&q=%s"
            }
            SearchEngine::Bing => "https://api.bing.com/osjson.aspx?query=%s",
        }
    }

    /// Start page, opened by the home button.
    pub fn home_url(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/",
            SearchEngine::Search => "https://html.duckduckgo.com/html/",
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

/// Address-bar input that holds a user name and password, or a name before `@` in a web
/// address, which is neither opened nor searched (see [`has_credentials`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialsRefused;

impl std::fmt::Display for CredentialsRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "addresses with a user name or password before @ are not opened or searched: \
             a search would send them to the search engine, and a name before @ can hide \
             the real site; type the address with https:// if the @ belongs to its path",
        )
    }
}

/// Whether `input` holds credentials the address bar must not pass on: in an `http` or
/// `https` address (also inside `view-source:`), anything before `@` in the host part;
/// otherwise any word with a `name:password@` part (`user:pass@host`, `user:p/ss@host`,
/// `ftp://user:pass@host`), where the `@` is the last one in the word. `mailto:` and
/// e-mail addresses (`alice@example.org`) are not credentials. Errs on the side of
/// refusing: `example.org/a:b@c` without a scheme is refused too.
pub fn has_credentials(input: &str) -> bool {
    let input = input.trim();
    let inner = input
        .get(..12)
        .filter(|p| p.eq_ignore_ascii_case("view-source:"))
        .map_or(input, |_| &input[12..]);
    if let Some((scheme, rest)) = inner.split_once(':')
        && ALLOWED_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str())
    {
        let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
        let Some(rest) = rest.strip_prefix("//").filter(|_| web) else {
            // `file:` and `about:` addresses carry no credentials.
            return false;
        };
        // Chromium reads a backslash as a slash, so it also ends the host part.
        let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or(rest);
        return authority.contains('@');
    }
    input.split_whitespace().any(|word| {
        word.rsplit_once('@')
            .and_then(|(userinfo, _)| userinfo.split_once(':'))
            .is_some_and(|(user, _)| !user.eq_ignore_ascii_case("mailto"))
    })
}

/// Resolves address-bar input to a URL; `Ok(None)` when the input is empty. `keyword
/// query` searches the custom engine with that keyword; other input that is not an
/// address is searched with `default`. Input with credentials is refused
/// ([`has_credentials`]), also as a keyword's query.
pub fn resolve(
    input: &str,
    default: Template<'_>,
    custom: &[CustomEngine],
) -> Result<Option<String>, CredentialsRefused> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    if has_credentials(input) {
        return Err(CredentialsRefused);
    }
    // Custom engines are validated when loaded and when saved, so their templates parse.
    if let Some((engine, query)) = search::by_keyword(input, custom)
        && let Ok(template) = Template::parse(engine.search_url)
    {
        return Ok(Some(template.expand(query)));
    }
    if has_allowed_scheme(input) {
        return Ok(Some(input.to_string()));
    }
    if !input.contains(char::is_whitespace) && looks_like_host(input) {
        let host = input.split(['/', '?', '#']).next().unwrap_or(input);
        let scheme = if is_local_host(host) { "http" } else { "https" };
        return Ok(Some(format!("{scheme}://{input}")));
    }
    Ok(Some(default.expand(input)))
}

/// Whether `resolve` loads the trimmed `input` as an address instead of searching it
/// (keywords aside).
pub fn is_address(input: &str) -> bool {
    let input = input.trim();
    has_allowed_scheme(input) || (!input.contains(char::is_whitespace) && looks_like_host(input))
}

fn has_allowed_scheme(input: &str) -> bool {
    input
        .split_once(':')
        .is_some_and(|(scheme, _)| ALLOWED_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()))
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

/// The address that shows the source of the page at `url`: `view-source:` before an
/// `http`, `https` or `file` address, the schemes whose source Chromium shows. `None` for
/// anything else: the browser's own `data:` pages, `about:` pages, an address that
/// already shows a source.
pub fn view_source(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    ["http", "https", "file"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
        .then(|| format!("view-source:{url}"))
}

/// The search results URL for `text`, whatever it looks like: searching for selected
/// text never navigates to it.
pub fn search(text: &str, engine: Template) -> String {
    engine.expand(text.trim())
}

/// `example.org`, `example.org/path`, `localhost:8080`, `192.168.1.10`, `[::1]:3000`.
pub fn looks_like_host(input: &str) -> bool {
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

/// `localhost`, an IPv4 address or `::1`, with or without a port.
pub fn is_local_host(host: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH_URL: &str = "https://duckduckgo.com/?q=";

    fn ddg() -> Template<'static> {
        Template::parse(SearchEngine::DuckDuckGo.template()).unwrap()
    }

    fn resolve_ddg(input: &str) -> Option<String> {
        resolve(input, ddg(), &[]).expect("not refused")
    }

    #[test]
    fn view_source_of_web_and_file_pages_only() {
        for url in [
            "https://x.test/a?b#c",
            "http://x.test",
            "file:///tmp/a.html",
            "HTTPS://x.test/",
        ] {
            assert_eq!(
                view_source(url),
                Some(format!("view-source:{url}")),
                "{url}"
            );
        }
        for url in [
            "view-source:https://x.test/",
            "data:text/html;base64,PCFkb2N0eXBl",
            "about:blank",
            "javascript:alert(1)",
            "chrome://settings",
            "blob:https://x.test/uuid",
            "httpsx://x.test/",
            "x.test",
            "",
        ] {
            assert_eq!(view_source(url), None, "{url}");
        }
    }

    #[test]
    fn search_never_turns_text_into_an_address() {
        let template = |e: SearchEngine| Template::parse(e.template()).unwrap();
        assert_eq!(
            search(" example.org ", template(SearchEngine::DuckDuckGo)),
            "https://duckduckgo.com/?q=example.org"
        );
        assert_eq!(
            search("javascript:alert(1)", template(SearchEngine::Bing)),
            "https://www.bing.com/search?q=javascript%3Aalert%281%29"
        );
    }

    #[test]
    fn empty_input_is_ignored() {
        assert_eq!(resolve_ddg("   "), None);
    }

    #[test]
    fn every_engine_searches_below_its_start_page_over_https() {
        for engine in SearchEngine::ALL {
            let home = engine.home_url();
            assert!(engine.template().starts_with(home), "{engine:?}");
            assert!(home.starts_with("https://"), "{engine:?}");
            let template = Template::parse(engine.template()).unwrap();
            assert_eq!(resolve(home, template, &[]).unwrap().as_deref(), Some(home));
            let url = resolve("a b", template, &[]).unwrap().unwrap();
            let prefix = engine.template().trim_end_matches("%s");
            assert_eq!(url, format!("{prefix}a+b"));
        }
    }

    #[test]
    fn every_suggestion_endpoint_is_a_valid_template() {
        for engine in SearchEngine::ALL {
            let template = Template::parse(engine.suggest_template());
            assert!(template.is_ok(), "{engine:?}: {template:?}");
        }
    }

    #[test]
    fn credentials_are_neither_opened_nor_searched() {
        let custom = [CustomEngine {
            id: 1,
            name: "Wiki".into(),
            search_url: "https://wiki.example/wiki/%s".into(),
            suggest_url: None,
            keyword: Some("w".into()),
        }];
        for input in [
            "user:pass@example.org",
            "USER:Pass@Example.ORG",
            " user:pass@example.org ",
            "user:pass@example.org:8443",
            "user:pass@example.org/path?q=1#top",
            "user:p@ss@example.org",
            "user:pa/ss@example.org",
            "user:@example.org",
            "admin:secret@router",
            "admin:admin@192.168.1.1",
            "user:pass@[::1]:3000/x",
            "user:pass@[2001:db8::1]",
            "https://user:pass@example.org/",
            "HTTPS://user:pass@example.org",
            "http://bank.test@evil.test/",
            "https://user@example.org:8443/a",
            "https://user:pass@[::1]:3000/",
            "view-source:https://user:pass@example.org/",
            "VIEW-SOURCE:http://a:b@example.org",
            "ftp://user:pass@example.org/",
            "my login is user:hunter2@example.org",
            "w user:pass@example.org",
        ] {
            assert_eq!(
                resolve(input, ddg(), &custom),
                Err(CredentialsRefused),
                "{input:?}"
            );
            assert!(has_credentials(input), "{input:?}");
        }
        // E-mail addresses, `mailto:` and an `@` after the host are not credentials.
        for input in [
            "alice@example.org",
            "mailto:alice@example.org",
            "https://example.org/a@b",
            "https://example.org/?u=a:b@c",
            "https://example.org#a:b@c",
            "example.org",
            "a:b c@d",
            "file:///tmp/a:b@c",
            "about:blank",
        ] {
            assert!(!has_credentials(input), "{input:?}");
            assert!(resolve(input, ddg(), &custom).is_ok(), "{input:?}");
        }
        assert_eq!(
            resolve_ddg("alice@example.org").as_deref(),
            Some("https://duckduckgo.com/?q=alice%40example.org")
        );
    }

    #[test]
    fn full_urls_are_kept() {
        assert_eq!(
            resolve_ddg("https://example.org/a?b=c").as_deref(),
            Some("https://example.org/a?b=c")
        );
        assert_eq!(resolve_ddg("about:blank").as_deref(), Some("about:blank"));
        assert!(is_address("HTTPS://example.org"));
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(
            resolve_ddg("example.org").as_deref(),
            Some("https://example.org")
        );
        assert_eq!(
            resolve_ddg("docs.rs/cef").as_deref(),
            Some("https://docs.rs/cef")
        );
        assert!(is_address(" docs.rs/cef "));
    }

    #[test]
    fn local_hosts_get_http() {
        assert_eq!(
            resolve_ddg("localhost:8080").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            resolve_ddg("192.168.1.10/admin").as_deref(),
            Some("http://192.168.1.10/admin")
        );
    }

    #[test]
    fn dangerous_schemes_become_searches() {
        let url = resolve_ddg("javascript:alert(1)").unwrap();
        assert!(url.starts_with(SEARCH_URL), "{url}");
        let url = resolve_ddg("data:text/html,<h1>x</h1>").unwrap();
        assert!(url.starts_with(SEARCH_URL), "{url}");
        assert!(!is_address("javascript:alert(1)"));
    }

    #[test]
    fn words_become_searches() {
        assert_eq!(
            resolve_ddg("rust cef bindings").as_deref(),
            Some("https://duckduckgo.com/?q=rust+cef+bindings")
        );
        assert_eq!(
            resolve_ddg("hello").as_deref(),
            Some("https://duckduckgo.com/?q=hello")
        );
        assert!(!is_address("rust cef bindings"));
    }

    #[test]
    fn search_queries_are_percent_encoded() {
        assert_eq!(
            resolve_ddg("a&b=c?").as_deref(),
            Some("https://duckduckgo.com/?q=a%26b%3Dc%3F")
        );
    }

    #[test]
    fn version_numbers_are_not_domains() {
        assert!(resolve_ddg("1.2").unwrap().starts_with(SEARCH_URL));
    }

    #[test]
    fn keywords_search_their_engine_before_anything_else() {
        let custom = [CustomEngine {
            id: 1,
            name: "Wiki".to_string(),
            search_url: "https://wiki.example/wiki/%s".to_string(),
            suggest_url: None,
            keyword: Some("w".to_string()),
        }];
        assert_eq!(
            resolve("w rust lang", ddg(), &custom).unwrap().as_deref(),
            Some("https://wiki.example/wiki/rust%20lang")
        );
        // The rest is searched even when it looks like an address.
        assert_eq!(
            resolve("w example.org", ddg(), &custom).unwrap().as_deref(),
            Some("https://wiki.example/wiki/example.org")
        );
        // Without a query the keyword is an ordinary search, and other input is unchanged.
        assert_eq!(
            resolve("w", ddg(), &custom).unwrap().as_deref(),
            Some("https://duckduckgo.com/?q=w")
        );
        assert_eq!(
            resolve("example.org", ddg(), &custom).unwrap().as_deref(),
            Some("https://example.org")
        );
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
