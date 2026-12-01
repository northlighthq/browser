//! Remote search suggestions: what may be sent to a search engine while the user types,
//! how the request is made, and how the answer is read.
//!
//! What is typed in the address bar stays private until the user presses Enter, so
//! remote suggestions are off unless the user turns them on, and even then input that
//! looks like an address, a path or a secret is never sent, nor anything typed in a
//! private session. Requests go through a request context of their own that keeps
//! nothing (no cookies, no cache, no credentials) and sends no referrer. The engine
//! still sees the user's IP address and the text;
//! `docs/adr/0010-private-search-suggestions.md` explains what that means and what
//! would remove it.
//!
//! The rules and the response parser are pure; the request itself (`fetch`) runs on the
//! CEF UI thread through CEF's asynchronous URL requests, so nothing blocks.

use crate::navigation::search::{self, CustomEngine, Engine, Template};
use cef::*;
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

/// Longest input sent, in characters. Longer text is more likely pasted than typed,
/// and pasted text is where addresses and secrets come from.
pub const MAX_INPUT_CHARS: usize = 80;
/// Longest word sent, in characters; longer unbroken strings are usually keys, tokens,
/// hashes or encoded data, not words.
const MAX_WORD_CHARS: usize = 32;
/// A word at least this long that mixes letters and digits is treated as a key or code.
const MIXED_WORD_CHARS: usize = 16;
/// Input with at least this many digits, more digits than letters, looks like a card,
/// phone or account number.
const MANY_DIGITS: usize = 9;
/// Largest response accepted, in bytes. OpenSearch answers are well under 4 KiB; a
/// larger body is cancelled while it arrives.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
/// Most remote suggestions kept from one answer.
pub const MAX_SUGGESTIONS: usize = 4;
/// Longest suggestion kept, in characters.
const MAX_SUGGESTION_CHARS: usize = 100;
/// Quiet time after a keystroke before a request is sent, so a word typed quickly
/// costs one request rather than one per letter.
pub const DEBOUNCE_MS: i64 = 200;
/// An answer slower than this is given up; suggestions after that are no use.
pub const TIMEOUT_MS: i64 = 2500;

/// Why input is not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withheld {
    /// Typed in a private tab or session.
    Private,
    Empty,
    TooLong,
    /// Control or invisible formatting characters.
    Unusual,
    /// A URL, host name, IP address, e-mail address or `user:password@`.
    Address,
    /// A local file path.
    Path,
    /// Looks like a password, key, token or long number.
    Secret,
}

/// Whether `input` may be sent to a search engine for suggestions. `private` is true
/// when it was typed in a private tab or session. Rules err on the side of not sending:
/// a missed suggestion costs little, a leaked address or secret cannot be taken back.
pub fn check(input: &str, private: bool) -> Result<(), Withheld> {
    if private {
        return Err(Withheld::Private);
    }
    let input = input.trim();
    if input.is_empty() {
        return Err(Withheld::Empty);
    }
    if input.chars().count() > MAX_INPUT_CHARS {
        return Err(Withheld::TooLong);
    }
    if input.chars().any(is_invisible) {
        return Err(Withheld::Unusual);
    }
    // Whatever the address bar would load as an address is never a query.
    if crate::navigation::omnibox::is_address(input) {
        return Err(Withheld::Address);
    }
    for word in input.split_whitespace() {
        if word.contains("://") || word.contains('@') || has_scheme_prefix(word) {
            return Err(Withheld::Address);
        }
        let host = word.split(['/', '?', '#']).next().unwrap_or(word);
        if crate::navigation::omnibox::is_local_host(host)
            || (word.contains('/') && crate::navigation::omnibox::looks_like_host(word))
        {
            return Err(Withheld::Address);
        }
        if word.starts_with(['/', '~', '\\']) || word.starts_with("./") || word.contains('\\') {
            return Err(Withheld::Path);
        }
        let chars = word.chars().count();
        let mixed =
            word.chars().any(char::is_alphabetic) && word.chars().any(|c| c.is_ascii_digit());
        if chars > MAX_WORD_CHARS || (chars >= MIXED_WORD_CHARS && mixed) {
            return Err(Withheld::Secret);
        }
        if let Some((name, value)) = word.split_once('=')
            && !name.is_empty()
            && !value.is_empty()
        {
            return Err(Withheld::Secret);
        }
    }
    let digits = input.chars().filter(char::is_ascii_digit).count();
    let letters = input.chars().filter(|c| c.is_alphabetic()).count();
    if digits >= MANY_DIGITS && digits > letters {
        return Err(Withheld::Secret);
    }
    Ok(())
}

/// `name:` followed by anything, where `name` could be a URL scheme: `mailto:x`,
/// `user:pass`, `host:8080`, `C:\`. A colon at the end of a word (`note:`) is fine.
fn has_scheme_prefix(word: &str) -> bool {
    let Some((name, rest)) = word.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// Controls and the invisible formatting characters that can reorder or hide text
/// (bidirectional overrides, zero-width characters, soft hyphen, byte order mark).
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// A suggestion request to make: the endpoint URL with the query in it, the query, and
/// the search template that suggestions open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request<'a> {
    pub url: String,
    pub query: &'a str,
    pub search_url: &'a str,
}

/// What to ask for suggestions about `input`, or `None` when nothing may be sent.
/// `keyword query` input asks that keyword's engine about the query alone, and only the
/// query is checked, since only it is sent; it never falls back to `default`, so an
/// engine without a suggestion URL gets nothing. Other input asks `default` about the
/// whole input.
pub fn request<'a>(
    input: &'a str,
    private: bool,
    default: Engine<'a>,
    custom: &'a [CustomEngine],
) -> Option<Request<'a>> {
    let (engine, query) =
        search::by_keyword(input, custom).unwrap_or_else(|| (default, input.trim()));
    check(query, private).ok()?;
    let template = Template::parse(engine.suggest_url?).ok()?;
    Some(Request {
        url: template.expand(query),
        query,
        search_url: engine.search_url,
    })
}

/// Reads an OpenSearch suggestions answer: a JSON array whose first element is a string
/// (the query) and whose second is an array of strings. Later elements (descriptions,
/// URLs, engine extensions) are ignored. Suggestions are cleaned (see [`clean`]),
/// duplicates and the typed `query` itself are dropped, and at most
/// [`MAX_SUGGESTIONS`] are kept. Anything else is an error.
pub fn parse(body: &[u8], query: &str) -> Result<Vec<String>, String> {
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(format!(
            "the answer is larger than {MAX_RESPONSE_BYTES} bytes"
        ));
    }
    let text = std::str::from_utf8(body).map_err(|_| "the answer is not UTF-8".to_string())?;
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("the answer is not JSON: {e}"))?;
    let shape = || "the answer is not in the OpenSearch suggestions format".to_string();
    let items = value.as_array().ok_or_else(shape)?;
    if !items.first().is_some_and(serde_json::Value::is_string) {
        return Err(shape());
    }
    let list = items
        .get(1)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(shape)?;
    let mut seen = vec![query.trim().to_lowercase()];
    let mut out = Vec::new();
    for item in list {
        let text = item.as_str().ok_or_else(shape)?;
        let Some(text) = clean(text) else { continue };
        let key = text.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if out.len() < MAX_SUGGESTIONS {
            out.push(text);
        }
    }
    Ok(out)
}

/// A suggestion fit to show: invisible characters removed, whitespace collapsed to
/// single spaces. `None` when nothing is left or it is longer than a query would be.
pub fn clean(text: &str) -> Option<String> {
    let visible: String = text
        .chars()
        .filter(|&c| !is_invisible(c) || c.is_whitespace())
        .collect();
    let words: Vec<&str> = visible.split_whitespace().collect();
    let joined = words.join(" ");
    if joined.is_empty() || joined.chars().count() > MAX_SUGGESTION_CHARS {
        return None;
    }
    Some(joined)
}

// ---------------------------------------------------------------------------
// The request (CEF UI thread)
// ---------------------------------------------------------------------------

thread_local! {
    /// The request context for suggestions, created on first use on the UI thread.
    static CONTEXT: RefCell<Option<RequestContext>> = const { RefCell::new(None) };
}

/// A request context that keeps nothing: with an empty cache path CEF keeps its state
/// in memory, and no scheme may store cookies. Being separate from the tabs' context,
/// it shares no connections or TLS sessions with them, so a suggestion request cannot
/// be tied to the search page through a reused connection. It still uses the system's
/// proxy settings, like the tabs.
fn context() -> Option<RequestContext> {
    CONTEXT.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            let settings = RequestContextSettings {
                cache_path: CefString::from(""),
                persist_session_cookies: 0,
                cookieable_schemes_list: CefString::from(""),
                cookieable_schemes_exclude_defaults: 1,
                ..Default::default()
            };
            *c = request_context_create_context(Some(&settings), None);
        }
        c.clone()
    })
}

/// How a suggestion request ended: the body, or why it failed.
pub type Outcome = Result<Vec<u8>, String>;

/// Starts a GET request for `url`, which must come from a validated https template.
/// Must run on the CEF UI thread; `done` is called there, once, with `generation` and
/// the outcome (an error too when the request is cancelled). The caller must not hold
/// state borrowed while calling this or `Urlrequest::cancel`, which can complete the
/// request at once.
///
/// The request carries no cookies, credentials or referrer, does not use or fill a
/// cache and does not follow redirects. Chromium adds its User-Agent (the same as the
/// tabs send, so it does not single the request out), `Accept-Language`,
/// `Accept-Encoding` and `Sec-Fetch-*`; nothing else is added.
pub fn fetch(url: &str, generation: u64, done: fn(u64, Outcome)) -> Result<Urlrequest, String> {
    let mut context = context().ok_or("cannot create the suggestion request context")?;
    let mut request = request_create().ok_or("cannot create a suggestion request")?;
    request.set_url(Some(&CefString::from(url)));
    request.set_method(Some(&CefString::from("GET")));
    request.set_referrer(Some(&CefString::from("")), ReferrerPolicy::NO_REFERRER);
    // Without UR_FLAG_ALLOW_STORED_CREDENTIALS no cookies or HTTP authentication are
    // sent or stored. A redirect could leave https or the engine, so it ends the request.
    let flags = sys::cef_urlrequest_flags_t::UR_FLAG_DISABLE_CACHE
        | sys::cef_urlrequest_flags_t::UR_FLAG_STOP_ON_REDIRECT
        | sys::cef_urlrequest_flags_t::UR_FLAG_NO_RETRY_ON_5XX;
    // The flags fit in 8 bits. Their type is u32 on Linux and i32 on Windows, where C
    // enums are `int`, so the cast does nothing there.
    #[allow(clippy::unnecessary_cast)]
    let flags = flags.0 as i32;
    request.set_flags(flags);
    request.set_header_by_name(
        Some(&CefString::from("Accept")),
        Some(&CefString::from(
            "application/x-suggestions+json, application/json",
        )),
        1,
    );
    let mut client = SuggestClient::new(Arc::new(Mutex::new(Some(Vec::new()))), done, generation);
    urlrequest_create(Some(&mut request), Some(&mut client), Some(&mut context))
        .ok_or_else(|| "cannot start a suggestion request".to_string())
}

wrap_urlrequest_client! {
    struct SuggestClient {
        // The body so far; `None` once it grew past `MAX_RESPONSE_BYTES`.
        body: Arc<Mutex<Option<Vec<u8>>>>,
        done: fn(u64, Outcome),
        generation: u64,
    }

    impl UrlrequestClient {
        fn on_download_data(&self, request: Option<&mut Urlrequest>, data: *const u8, data_length: usize) {
            if data.is_null() {
                return;
            }
            // SAFETY: CEF passes `data_length` readable bytes at `data`, valid for the
            // duration of this call.
            let chunk = unsafe { std::slice::from_raw_parts(data, data_length) };
            let too_large = match self.body.lock() {
                Ok(mut body) => match body.as_mut() {
                    Some(b) if b.len() + chunk.len() <= MAX_RESPONSE_BYTES => {
                        b.extend_from_slice(chunk);
                        false
                    }
                    Some(_) => {
                        *body = None;
                        true
                    }
                    None => false,
                },
                Err(_) => true,
            };
            // Cancelled outside the lock: cancelling can complete the request at once.
            if too_large && let Some(request) = request {
                request.cancel();
            }
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let body = match self.body.lock() {
                Ok(mut body) => body.take(),
                Err(_) => None,
            };
            let outcome = match request {
                None => Err("CEF reported no request".to_string()),
                Some(request) => {
                    let http = request.response().map_or(0, |r| r.status());
                    match body {
                        None => Err(format!("the answer is larger than {MAX_RESPONSE_BYTES} bytes")),
                        Some(_) if request.request_status() != UrlrequestStatus::SUCCESS => Err(format!(
                            "the request failed with network error {}",
                            request.request_error().get_raw()
                        )),
                        Some(_) if http != 200 => Err(format!("the engine answered with HTTP status {http}")),
                        Some(body) => Ok(body),
                    }
                }
            };
            (self.done)(self.generation, outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_ordinary_queries() {
        for input in [
            "rust",
            "rust cef bindings",
            "  weather tomorrow ",
            "node.js tutorial",
            "c++ templates",
            "note: buy milk",
            "iphone 15 pro",
            "año nuevo 2027",
            "what is 2+2",
            &"word ".repeat(15),
        ] {
            assert_eq!(check(input, false), Ok(()), "{input:?}");
        }
    }

    fn wiki(keyword: &str, suggest_url: Option<&str>) -> CustomEngine {
        CustomEngine {
            id: 1,
            name: "Wiki".to_string(),
            search_url: "https://wiki.example/w?q=%s".to_string(),
            suggest_url: suggest_url.map(str::to_string),
            keyword: Some(keyword.to_string()),
        }
    }

    #[test]
    fn keyword_input_asks_that_engine_about_the_query_only() {
        let ddg = search::builtin(crate::navigation::omnibox::SearchEngine::DuckDuckGo);
        let custom = [wiki("@wiki", Some("https://wiki.example/s?q=%s"))];
        // The keyword itself would fail the checks (`@`); only the query is sent.
        assert_eq!(
            request("@wiki rust lang", false, ddg, &custom),
            Some(Request {
                url: "https://wiki.example/s?q=rust+lang".to_string(),
                query: "rust lang",
                search_url: "https://wiki.example/w?q=%s",
            })
        );
        assert_eq!(request("@wiki example.org", false, ddg, &custom), None);
        assert_eq!(request("@wiki rust", true, ddg, &custom), None);
        // An engine without a suggestion URL gets nothing, and the default is not asked.
        let silent = [wiki("w", None)];
        assert_eq!(request("w rust", false, ddg, &silent), None);
    }

    #[test]
    fn other_input_asks_the_default_engine_about_all_of_it() {
        let ddg = search::builtin(crate::navigation::omnibox::SearchEngine::DuckDuckGo);
        let custom = [wiki("w", Some("https://wiki.example/s?q=%s"))];
        let found = request("  x rust ", false, ddg, &custom).unwrap();
        assert_eq!(found.url, "https://duckduckgo.com/ac/?q=x+rust&type=list");
        assert_eq!(found.query, "x rust");
        assert_eq!(found.search_url, "https://duckduckgo.com/?q=%s");
        assert_eq!(request("x alice@example.org", false, ddg, &custom), None);
        assert_eq!(request("w", false, ddg, &custom).unwrap().query, "w");
        let mut no_suggestions = ddg;
        no_suggestions.suggest_url = None;
        assert_eq!(request("rust", false, no_suggestions, &custom), None);
    }

    #[test]
    fn never_sends_in_private_sessions() {
        assert_eq!(check("rust", true), Err(Withheld::Private));
    }

    #[test]
    fn withholds_empty_long_and_unusual_input() {
        assert_eq!(check("   ", false), Err(Withheld::Empty));
        let long = "a ".repeat(MAX_INPUT_CHARS);
        assert_eq!(check(&long, false), Err(Withheld::TooLong));
        for input in ["rust\u{202e}tsur", "a\u{200b}b", "tab\there", "bell\u{7}"] {
            assert_eq!(check(input, false), Err(Withheld::Unusual), "{input:?}");
        }
    }

    #[test]
    fn withholds_addresses_in_any_case() {
        for input in [
            "example.org",
            "Example.ORG/private/path",
            "https://example.org/?token=abc",
            "HTTPS://example.org",
            "hTtP://intranet",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,x",
            "mailto:someone",
            "file:///home/u/secret.txt",
            "view-source:https://x.test",
            "ftp://files.example",
            "user:hunter2@example.org",
            "user:hunter2",
            "alice@example.org",
            "write to alice@example.org",
            "@handle",
            "localhost:8080",
            "ping 192.168.1.20",
            "open 10.0.0.1:8443/admin",
            "[::1]:3000",
            "see intranet.corp/secret",
            "about:config",
            "chrome://settings",
        ] {
            assert_eq!(check(input, false), Err(Withheld::Address), "{input:?}");
        }
    }

    #[test]
    fn withholds_local_paths() {
        for input in [
            "/etc/shadow",
            "~/Documents/taxes.pdf",
            "./build.sh",
            "\\\\server\\share",
            "open ..\\secret.txt",
        ] {
            assert_eq!(check(input, false), Err(Withheld::Path), "{input:?}");
        }
        // A drive letter is a scheme-like prefix and withheld as an address.
        assert!(check("C:\\Users\\me", false).is_err());
    }

    #[test]
    fn withholds_secrets_and_numbers() {
        for input in [
            "password=hunter2",
            "my key=abc",
            "ghp_16C7e42F292c6912E7710c838347Ae178B4a",
            "AKIAIOSFODNN7EXAMPLE",
            "d41d8cd98f00b204e9800998ecf8427e",
            &"x".repeat(MAX_WORD_CHARS + 1),
            "4111 1111 1111 1111",
            "4111-1111-1111-1111",
            "+34 612 345 678",
            "IBAN ES9121000418450200051332",
        ] {
            assert_eq!(check(input, false), Err(Withheld::Secret), "{input:?}");
        }
    }

    #[test]
    fn parses_opensearch_answers() {
        let body = br#"["rust",["rust game","Rust","rust lang","  rust   book "],[],{"google:suggestsubtypes":[[512]]}]"#;
        assert_eq!(
            parse(body, "rust").unwrap(),
            ["rust game", "rust lang", "rust book"]
        );
        assert_eq!(parse(br#"["q",[]]"#, "q").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn keeps_at_most_the_limit() {
        let body = br#"["q",["a","b","c","d","e","f"]]"#;
        assert_eq!(parse(body, "q").unwrap().len(), MAX_SUGGESTIONS);
    }

    #[test]
    fn rejects_other_shapes() {
        for body in [
            &b""[..],
            b"null",
            b"{}",
            br#"{"q":["a"]}"#,
            b"[]",
            br#"["q"]"#,
            br#"[1,["a"]]"#,
            br#"["q","a"]"#,
            br#"["q",["a",1]]"#,
            br#"["q",["a",null]]"#,
            br#"["q",[["nested"]]]"#,
            br#"["q",["a"]"#,
            b")]}'\n[\"q\",[\"a\"]]",
            b"[\"q\",[\"\xff\"]]",
        ] {
            assert!(
                parse(body, "q").is_err(),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
        let mut big = br#"["q",[""#.to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_RESPONSE_BYTES));
        big.extend_from_slice(br#""]]"#);
        assert!(parse(&big, "q").is_err());
    }

    #[test]
    fn cleans_suggestions_before_they_reach_the_ui() {
        assert_eq!(
            clean("  a\u{202e}b\u{200b}c\n d\t"),
            Some("abc d".to_string())
        );
        assert_eq!(clean("\u{202e}\u{200b}"), None);
        assert_eq!(clean("   "), None);
        assert_eq!(clean(&"a".repeat(MAX_SUGGESTION_CHARS + 1)), None);
        // Markup is shown as text by the UI, never interpreted; it is kept verbatim.
        assert_eq!(clean("<b>x</b>"), Some("<b>x</b>".to_string()));
        let body = "[\"q\",[\"\u{202e}evil\",\"evil\",\"\\u0000\"]]".as_bytes();
        assert_eq!(parse(body, "q").unwrap(), ["evil"]);
    }
}
