//! Search engines the user adds, and the URL templates every engine is reached through.
//!
//! A template is a search URL with `%s` where the query goes. Templates come from the
//! settings page and from `settings.json`, which other programs can write, so they are
//! validated strictly before use: https only, one placeholder after the host, no user
//! name or password, printable ASCII only (so an internationalized host cannot imitate
//! another), and a bounded length. Anything that writes `settings.json` can still point
//! searches at a server of its choosing; the settings page always shows where searches
//! go (see `docs/adr/0003-*`).

use crate::navigation::omnibox::SearchEngine;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Where the query goes in a template.
pub const PLACEHOLDER: &str = "%s";
/// Longest template accepted, in bytes; real search URLs are far shorter.
pub const MAX_TEMPLATE_LEN: usize = 2048;
/// Longest engine name, in characters; it is shown in a settings row.
pub const MAX_NAME_CHARS: usize = 64;
/// Longest keyword, in characters.
pub const MAX_KEYWORD_CHARS: usize = 32;
/// Most engines a user can add; bounds what a hostile `settings.json` can make the
/// settings page render.
pub const MAX_CUSTOM_ENGINES: usize = 32;

/// Characters RFC 3986 never allows in a URL, besides spaces and controls.
const FORBIDDEN_CHARS: &[char] = &['"', '<', '>', '\\', '^', '`', '{', '|', '}'];
/// Characters a keyword may contain besides letters and digits. No `.`, `:` or `/`, so
/// a keyword can never shadow a host name, a scheme or a path.
const KEYWORD_PUNCTUATION: &[char] = &['!', '@', '#', '-', '_', '+'];

/// Why a template was refused; shown to the user next to the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateError {
    TooLong,
    /// Spaces, controls, non-ASCII characters and those RFC 3986 forbids.
    Character(char),
    NotHttps,
    Credentials,
    Host,
    Port,
    /// `%` not followed by `s` or two hex digits.
    Escape,
    /// No placeholder, more than one, or one inside the host.
    Placeholder,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateError::TooLong => write!(f, "is longer than {MAX_TEMPLATE_LEN} characters"),
            TemplateError::Character(' ') => write!(f, "contains a space"),
            TemplateError::Character(c) if c.is_control() => {
                write!(f, "contains a control character")
            }
            TemplateError::Character(c) => write!(f, "contains {c:?}, which is not allowed"),
            TemplateError::NotHttps => write!(f, "must start with https://"),
            TemplateError::Credentials => write!(f, "must not contain a user name or password"),
            TemplateError::Host => write!(f, "has no valid host name"),
            TemplateError::Port => write!(f, "has an invalid port"),
            TemplateError::Escape => {
                write!(f, "has a % that is neither %s nor a percent escape")
            }
            TemplateError::Placeholder => {
                write!(f, "must contain %s exactly once, after the host name")
            }
        }
    }
}

/// Which part of the URL the placeholder is in; it decides how a space is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Path,
    Query,
    Fragment,
}

/// A validated search URL template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template<'a> {
    text: &'a str,
    /// Byte offset of `%s`.
    placeholder: usize,
    /// Byte length of `https://` plus the host and port.
    origin_len: usize,
    part: Part,
}

impl<'a> Template<'a> {
    /// Checks `text` and returns the template, or the first problem found.
    pub fn parse(text: &'a str) -> Result<Self, TemplateError> {
        if text.len() > MAX_TEMPLATE_LEN {
            return Err(TemplateError::TooLong);
        }
        if let Some(c) = text
            .chars()
            .find(|&c| !c.is_ascii_graphic() || FORBIDDEN_CHARS.contains(&c))
        {
            return Err(TemplateError::Character(c));
        }
        // ASCII only from here, so byte offsets are character boundaries.
        let scheme = "https://";
        if !text
            .get(..scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
        {
            return Err(TemplateError::NotHttps);
        }
        let rest = &text[scheme.len()..];
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        if authority.contains('@') {
            return Err(TemplateError::Credentials);
        }
        if authority.contains('%') {
            return Err(if authority.contains(PLACEHOLDER) {
                TemplateError::Placeholder
            } else {
                TemplateError::Host
            });
        }
        check_authority(authority)?;
        let origin_len = scheme.len() + authority.len();

        let bytes = text.as_bytes();
        let mut placeholder = None;
        let mut i = origin_len;
        while i < bytes.len() {
            if bytes[i] != b'%' {
                i += 1;
                continue;
            }
            match (bytes.get(i + 1), bytes.get(i + 2)) {
                (Some(b's'), _) => {
                    if placeholder.replace(i).is_some() {
                        return Err(TemplateError::Placeholder);
                    }
                    i += 2;
                }
                (Some(a), Some(b)) if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => i += 3,
                _ => return Err(TemplateError::Escape),
            }
        }
        let placeholder = placeholder.ok_or(TemplateError::Placeholder)?;
        let before = &text[origin_len..placeholder];
        let part = if before.contains('#') {
            Part::Fragment
        } else if before.contains('?') {
            Part::Query
        } else {
            Part::Path
        };
        Ok(Self {
            text,
            placeholder,
            origin_len,
            part,
        })
    }

    /// The template with `query` percent-encoded in place of `%s`. In the query string a
    /// space becomes `+` (form encoding, as search forms send it); elsewhere `%20`.
    pub fn expand(&self, query: &str) -> String {
        let mut out = String::with_capacity(self.text.len() + query.len() * 3);
        out.push_str(&self.text[..self.placeholder]);
        for byte in query.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    out.push(byte as char)
                }
                b' ' if self.part == Part::Query => out.push('+'),
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
        out.push_str(&self.text[self.placeholder + PLACEHOLDER.len()..]);
        out
    }

    /// `https://host[:port]`, without a trailing slash.
    pub fn origin(&self) -> &'a str {
        &self.text[..self.origin_len]
    }

    /// The template as a plain HTML search form, when one can express it: `%s` must be
    /// the whole value of one query parameter and the other parameters must need no
    /// decoding. `None` otherwise (for example a placeholder in the path).
    pub fn form(&self) -> Option<Form<'a>> {
        if self.part != Part::Query || self.text.contains('#') {
            return None;
        }
        let (action, query) = self.text.split_once('?')?;
        let mut param = None;
        let mut hidden = Vec::new();
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            if name.is_empty() || name.contains(['%', '+']) {
                return None;
            }
            if value == PLACEHOLDER {
                param = Some(name);
            } else if value.contains(['%', '+']) {
                // Either the placeholder inside a longer value, or an escape the form
                // would encode a second time.
                return None;
            } else {
                hidden.push((name, value));
            }
        }
        Some(Form {
            action,
            param: param?,
            hidden,
        })
    }
}

/// A search template as an HTML form: `action`, the query's parameter name, and fixed
/// parameters sent as hidden fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form<'a> {
    pub action: &'a str,
    pub param: &'a str,
    pub hidden: Vec<(&'a str, &'a str)>,
}

/// Checks `host[:port]`: a DNS name, an IPv4 address or a bracketed IPv6 address.
fn check_authority(authority: &str) -> Result<(), TemplateError> {
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (addr, after) = inner.split_once(']').ok_or(TemplateError::Host)?;
        addr.parse::<std::net::Ipv6Addr>()
            .map_err(|_| TemplateError::Host)?;
        match after {
            "" => (None, None),
            p => (None, Some(p.strip_prefix(':').ok_or(TemplateError::Port)?)),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (Some(host), Some(port)),
            None => (Some(authority), None),
        }
    };
    if let Some(port) = port
        && !(port.len() <= 5
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|p| p > 0))
    {
        return Err(TemplateError::Port);
    }
    if let Some(host) = host {
        let labels_ok = !host.is_empty()
            && host.len() <= 253
            && host.split('.').all(|l| {
                !l.is_empty()
                    && l.len() <= 63
                    && !l.starts_with('-')
                    && !l.ends_with('-')
                    && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
        if !labels_ok {
            return Err(TemplateError::Host);
        }
    }
    Ok(())
}

/// A search engine the user added in the settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct CustomEngine {
    /// Stable identifier, unique among the custom engines.
    pub id: u32,
    pub name: String,
    /// Search URL template (see [`Template`]).
    pub search_url: String,
    /// Template of an OpenSearch suggestions endpoint, used only when remote suggestions
    /// are on (see `suggest`).
    pub suggest_url: Option<String>,
    /// Typing `keyword query` in the address bar searches this engine.
    pub keyword: Option<String>,
}

impl CustomEngine {
    /// Checks every field, and that the keyword is not taken by one of `others` (the
    /// other engines, without this one). The error names the field and the problem.
    pub fn check(&self, others: &[CustomEngine]) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("the name is empty".to_string());
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!(
                "the name is longer than {MAX_NAME_CHARS} characters"
            ));
        }
        if name.chars().any(char::is_control) || name != self.name {
            return Err("the name contains control characters or surrounding spaces".to_string());
        }
        Template::parse(&self.search_url).map_err(|e| format!("the search URL {e}"))?;
        if let Some(url) = &self.suggest_url {
            Template::parse(url).map_err(|e| format!("the suggestion URL {e}"))?;
        }
        if let Some(keyword) = &self.keyword {
            check_keyword(keyword)?;
            if others.iter().any(|o| {
                o.id != self.id
                    && o.keyword
                        .as_deref()
                        .is_some_and(|k| k.to_lowercase() == keyword.to_lowercase())
            }) {
                return Err(format!(
                    "the keyword {keyword:?} is already used by another engine"
                ));
            }
        }
        Ok(())
    }
}

fn check_keyword(keyword: &str) -> Result<(), String> {
    if keyword.is_empty() {
        return Err("the keyword is empty".to_string());
    }
    if keyword.chars().count() > MAX_KEYWORD_CHARS {
        return Err(format!(
            "the keyword is longer than {MAX_KEYWORD_CHARS} characters"
        ));
    }
    if let Some(c) = keyword
        .chars()
        .find(|&c| !c.is_alphanumeric() && !KEYWORD_PUNCTUATION.contains(&c))
    {
        return Err(format!(
            "the keyword contains {c:?}; use letters, digits and {}",
            KEYWORD_PUNCTUATION.iter().collect::<String>()
        ));
    }
    Ok(())
}

/// A custom engine in [`EngineId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct CustomRef {
    pub custom: u32,
}

/// The default search engine: a built-in one, stored by name as before custom engines
/// existed (`"duck_duck_go"`), or a custom one by id (`{"custom": 3}`). A URL is never
/// an engine id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(untagged)]
pub enum EngineId {
    Builtin(SearchEngine),
    Custom(CustomRef),
}

impl Default for EngineId {
    fn default() -> Self {
        EngineId::Builtin(SearchEngine::default())
    }
}

/// What the address bar needs from an engine, built-in or custom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Engine<'a> {
    pub name: &'a str,
    pub search_url: &'a str,
    pub suggest_url: Option<&'a str>,
}

/// A built-in engine.
pub fn builtin(engine: SearchEngine) -> Engine<'static> {
    Engine {
        name: engine.name(),
        search_url: engine.template(),
        suggest_url: Some(engine.suggest_template()),
    }
}

/// The engine `id` refers to; `None` for a custom engine that does not exist.
pub fn engine(id: EngineId, custom: &[CustomEngine]) -> Option<Engine<'_>> {
    match id {
        EngineId::Builtin(e) => Some(builtin(e)),
        EngineId::Custom(CustomRef { custom: id }) => {
            custom.iter().find(|c| c.id == id).map(|c| Engine {
                name: &c.name,
                search_url: &c.search_url,
                suggest_url: c.suggest_url.as_deref(),
            })
        }
    }
}

/// The custom engines after adding one (`id` is `None`; it gets a new id) or changing
/// engine `id`, or why that is refused.
pub fn saved(
    engines: &[CustomEngine],
    id: Option<u32>,
    name: String,
    search_url: String,
    suggest_url: Option<String>,
    keyword: Option<String>,
) -> Result<Vec<CustomEngine>, String> {
    let id = match id {
        Some(id) if engines.iter().any(|e| e.id == id) => id,
        Some(id) => return Err(format!("there is no custom search engine {id}")),
        None if engines.len() >= MAX_CUSTOM_ENGINES => {
            return Err(format!(
                "there can be at most {MAX_CUSTOM_ENGINES} custom search engines"
            ));
        }
        None => engines
            .iter()
            .map(|e| e.id)
            .max()
            .map_or(Some(1), |max| max.checked_add(1))
            .ok_or("no search engine id is left")?,
    };
    let engine = CustomEngine {
        id,
        name,
        search_url,
        suggest_url,
        keyword,
    };
    engine.check(engines)?;
    let mut out = engines.to_vec();
    match out.iter_mut().find(|e| e.id == id) {
        Some(old) => *old = engine,
        None => out.push(engine),
    }
    Ok(out)
}

/// Splits `keyword query` input: the custom engine whose keyword is the first word
/// (ignoring case) and the rest of the input. `None` when the first word is no keyword
/// or nothing follows it.
pub fn by_keyword<'a>(input: &'a str, custom: &'a [CustomEngine]) -> Option<(Engine<'a>, &'a str)> {
    let input = input.trim_start();
    let (word, rest) = input.split_once(char::is_whitespace)?;
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let found = custom.iter().find(|c| {
        c.keyword
            .as_deref()
            .is_some_and(|k| k.to_lowercase() == word.to_lowercase())
    })?;
    Some((
        Engine {
            name: &found.name,
            search_url: &found.search_url,
            suggest_url: found.suggest_url.as_deref(),
        },
        rest,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_with(id: u32, keyword: Option<&str>) -> CustomEngine {
        CustomEngine {
            id,
            name: format!("Engine {id}"),
            search_url: "https://search.example/?q=%s".to_string(),
            suggest_url: None,
            keyword: keyword.map(str::to_string),
        }
    }

    #[test]
    fn accepts_usual_templates() {
        for t in [
            "https://search.example/?q=%s",
            "https://search.example/search?lang=en&q=%s&safe=1",
            "https://search.example/wiki/%s",
            "https://search.example/#q=%s",
            "https://search.example:8443/?q=%s",
            "https://192.0.2.7/?q=%s",
            "https://[2001:db8::1]:443/?q=%s",
            "https://searx/?q=%s",
            "https://xn--e1afmkfd.example/?q=%s",
            "HTTPS://Search.Example/?q=%s",
            "https://search.example/?q=%s&x=%2F",
        ] {
            assert!(Template::parse(t).is_ok(), "{t}: {:?}", Template::parse(t));
        }
    }

    #[test]
    fn refuses_other_schemes_whatever_their_case() {
        for t in [
            "http://search.example/?q=%s",
            "javascript:alert(%s)",
            "JavaScript:alert('%s')",
            "data:text/html,%s",
            "DATA:text/html;base64,%s",
            "file:///etc/%s",
            "ftp://search.example/%s",
            "https:/search.example/?q=%s",
            "//search.example/?q=%s",
            "search.example/?q=%s",
            "view-source:https://search.example/?q=%s",
            "",
        ] {
            assert_eq!(Template::parse(t), Err(TemplateError::NotHttps), "{t}");
        }
    }

    #[test]
    fn refuses_credentials_in_the_host_part() {
        for t in [
            "https://user:pass@search.example/?q=%s",
            "https://user@search.example/?q=%s",
            "https://search.example@evil.example/?q=%s",
        ] {
            assert_eq!(Template::parse(t), Err(TemplateError::Credentials), "{t}");
        }
    }

    #[test]
    fn requires_exactly_one_placeholder_after_the_host() {
        for t in [
            "https://search.example/?q=",
            "https://search.example/?q=%s&r=%s",
            "https://%s.example/",
            "https://search.example/?q=%S",
        ] {
            assert!(
                matches!(
                    Template::parse(t),
                    Err(TemplateError::Placeholder | TemplateError::Escape)
                ),
                "{t}: {:?}",
                Template::parse(t)
            );
        }
        assert_eq!(
            Template::parse("https://search.example/?q=%s&p=100%"),
            Err(TemplateError::Escape)
        );
        assert_eq!(
            Template::parse("https://search.example/?q=%%s"),
            Err(TemplateError::Escape)
        );
    }

    #[test]
    fn refuses_odd_characters_and_hosts() {
        for (t, err) in [
            (
                "https://search.example/?q=%s x",
                TemplateError::Character(' '),
            ),
            (
                "https://search.example/?q=%s\n",
                TemplateError::Character('\n'),
            ),
            (
                "https://search.example/\t?q=%s",
                TemplateError::Character('\t'),
            ),
            (
                "https://bücher.example/?q=%s",
                TemplateError::Character('ü'),
            ),
            (
                "https://search.example/?q=%s\u{202e}",
                TemplateError::Character('\u{202e}'),
            ),
            (
                "https://search.example/<script>?q=%s",
                TemplateError::Character('<'),
            ),
            (
                "https://search.example\\@evil/?q=%s",
                TemplateError::Character('\\'),
            ),
            ("https://-bad.example/?q=%s", TemplateError::Host),
            ("https://bad..example/?q=%s", TemplateError::Host),
            ("https:///?q=%s", TemplateError::Host),
            ("https://search.example:0/?q=%s", TemplateError::Port),
            ("https://search.example:99999/?q=%s", TemplateError::Port),
            ("https://search.example:+443/?q=%s", TemplateError::Port),
            ("https://[::1/?q=%s", TemplateError::Host),
            ("https://[not-ip]/?q=%s", TemplateError::Host),
        ] {
            assert_eq!(Template::parse(t), Err(err), "{t}");
        }
        let long = format!(
            "https://search.example/?q=%s&pad={}",
            "a".repeat(MAX_TEMPLATE_LEN)
        );
        assert_eq!(Template::parse(&long), Err(TemplateError::TooLong));
    }

    #[test]
    fn encodes_the_query_for_the_part_it_goes_in() {
        let query = Template::parse("https://s.example/?q=%s&n=1").unwrap();
        assert_eq!(
            query.expand("a b&c=d+e/ü#"),
            "https://s.example/?q=a+b%26c%3Dd%2Be%2F%C3%BC%23&n=1"
        );
        let path = Template::parse("https://s.example/wiki/%s").unwrap();
        assert_eq!(
            path.expand("a b/../c?"),
            "https://s.example/wiki/a%20b%2F..%2Fc%3F"
        );
        let fragment = Template::parse("https://s.example/?x=1#q=%s").unwrap();
        assert_eq!(fragment.expand("a b"), "https://s.example/?x=1#q=a%20b");
        // Unreserved characters stay as they are.
        assert_eq!(
            query.expand("A-z_0.9~"),
            "https://s.example/?q=A-z_0.9~&n=1"
        );
    }

    #[test]
    fn origin_is_scheme_host_and_port() {
        let t = Template::parse("https://s.example:8443/a?q=%s").unwrap();
        assert_eq!(t.origin(), "https://s.example:8443");
        let t = Template::parse("https://s.example?q=%s").unwrap();
        assert_eq!(t.origin(), "https://s.example");
    }

    #[test]
    fn forms_only_for_a_whole_query_value() {
        let t = Template::parse("https://s.example/search?lang=en&q=%s&safe").unwrap();
        assert_eq!(
            t.form(),
            Some(Form {
                action: "https://s.example/search",
                param: "q",
                hidden: vec![("lang", "en"), ("safe", "")],
            })
        );
        for t in [
            "https://s.example/wiki/%s",
            "https://s.example/?q=site:x+%s",
            "https://s.example/?q=%s#top",
            "https://s.example/?q=%s&x=%2F",
            "https://s.example/?x=1#q=%s",
        ] {
            assert_eq!(Template::parse(t).unwrap().form(), None, "{t}");
        }
    }

    #[test]
    fn checks_names_and_keywords() {
        let mut e = engine_with(1, Some("w"));
        assert_eq!(e.check(&[]), Ok(()));
        e.name = "  ".to_string();
        assert!(e.check(&[]).is_err());
        e.name = " padded ".to_string();
        assert!(e.check(&[]).is_err());
        e.name = "x".repeat(MAX_NAME_CHARS + 1);
        assert!(e.check(&[]).is_err());
        e.name = "Bell\u{7}".to_string();
        assert!(e.check(&[]).is_err());
        e.name = "Wikipedia".to_string();
        for keyword in [
            "",
            "a.b",
            "a:b",
            "a/b",
            "a b",
            "%s",
            &"k".repeat(MAX_KEYWORD_CHARS + 1),
        ] {
            e.keyword = Some(keyword.to_string());
            assert!(e.check(&[]).is_err(), "{keyword:?}");
        }
        for keyword in ["w", "@wiki", "!g", "wiki-en", "ö"] {
            e.keyword = Some(keyword.to_string());
            assert_eq!(e.check(&[]), Ok(()), "{keyword:?}");
        }
    }

    #[test]
    fn keywords_are_unique_ignoring_case() {
        let others = [engine_with(1, Some("Wiki")), engine_with(2, None)];
        assert!(engine_with(3, Some("wIKI")).check(&others).is_err());
        assert_eq!(engine_with(3, Some("w")).check(&others), Ok(()));
        // Editing an engine keeps its own keyword.
        assert_eq!(engine_with(1, Some("wiki")).check(&others), Ok(()));
    }

    #[test]
    fn checks_both_templates() {
        let mut e = engine_with(1, None);
        e.search_url = "http://s.example/?q=%s".to_string();
        assert!(e.check(&[]).unwrap_err().starts_with("the search URL"));
        e.search_url = "https://s.example/?q=%s".to_string();
        e.suggest_url = Some("javascript:%s".to_string());
        assert!(e.check(&[]).unwrap_err().starts_with("the suggestion URL"));
    }

    #[test]
    fn keyword_input_goes_to_that_engine() {
        let mut wiki = engine_with(4, Some("w"));
        wiki.name = "Wiki".to_string();
        let custom = [wiki];
        let (found, query) = by_keyword("W   rust lang ", &custom).unwrap();
        assert_eq!(found.name, "Wiki");
        assert_eq!(query, "rust lang");
        // A keyword alone, an unknown word or a keyword inside the text is no keyword search.
        assert_eq!(by_keyword("w", &custom), None);
        assert_eq!(by_keyword("w   ", &custom), None);
        assert_eq!(by_keyword("x rust", &custom), None);
        assert_eq!(by_keyword("rust w", &custom), None);
    }

    #[test]
    fn saving_adds_with_a_new_id_or_replaces_in_place() {
        let draft = |name: &str, keyword: Option<&str>| {
            (
                name.to_string(),
                "https://s.example/?q=%s".to_string(),
                None,
                keyword.map(str::to_string),
            )
        };
        let (n, u, s, k) = draft("A", Some("a"));
        let one = saved(&[], None, n, u, s, k).unwrap();
        assert_eq!(one[0].id, 1);
        let (n, u, s, k) = draft("B", None);
        let two = saved(&one, None, n, u, s, k).unwrap();
        assert_eq!(two.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2]);
        let (n, u, s, k) = draft("A2", Some("a"));
        let edited = saved(&two, Some(1), n, u, s, k).unwrap();
        assert_eq!(edited[0].name, "A2");
        assert_eq!(edited.len(), 2);
        // Refused: an unknown id, a taken keyword, an invalid template.
        let (n, u, s, k) = draft("C", None);
        assert!(saved(&two, Some(9), n, u, s, k).is_err());
        let (n, u, s, k) = draft("C", Some("A"));
        assert!(saved(&two, None, n, u, s, k).is_err());
        assert!(saved(&two, None, "C".into(), "data:%s".into(), None, None).is_err());
    }

    #[test]
    fn saving_respects_the_limit() {
        let full: Vec<CustomEngine> = (1..=MAX_CUSTOM_ENGINES as u32)
            .map(|id| engine_with(id, None))
            .collect();
        assert!(
            saved(
                &full,
                None,
                "X".into(),
                "https://x.example/?q=%s".into(),
                None,
                None
            )
            .is_err()
        );
        assert!(
            saved(
                &full,
                Some(1),
                "X".into(),
                "https://x.example/?q=%s".into(),
                None,
                None
            )
            .is_ok()
        );
    }

    #[test]
    fn engine_ids_keep_reading_built_in_names() {
        let id: EngineId = serde_json::from_str(r#""bing""#).unwrap();
        assert_eq!(id, EngineId::Builtin(SearchEngine::Bing));
        let id: EngineId = serde_json::from_str(r#"{"custom":3}"#).unwrap();
        assert_eq!(id, EngineId::Custom(CustomRef { custom: 3 }));
        for hostile in [
            r#""https://evil.test/?q=""#,
            r#"{"custom":3,"url":"https://evil.test/"}"#,
            r#"{"custom":-1}"#,
            r#"3"#,
        ] {
            assert!(
                serde_json::from_str::<EngineId>(hostile).is_err(),
                "{hostile}"
            );
        }
    }

    #[test]
    fn looks_up_engines_by_id() {
        let custom = [engine_with(7, None)];
        let found = engine(EngineId::Custom(CustomRef { custom: 7 }), &custom).unwrap();
        assert_eq!(found.name, "Engine 7");
        assert_eq!(
            engine(EngineId::Custom(CustomRef { custom: 8 }), &custom),
            None
        );
        let ddg = engine(EngineId::default(), &custom).unwrap();
        assert_eq!(ddg.search_url, SearchEngine::DuckDuckGo.template());
    }
}
