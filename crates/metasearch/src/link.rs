//! Result addresses: only http(s) addresses leave this module, with the source's own
//! redirect wrapper removed, the host in its ASCII form, and tracking parameters
//! removed by the caller's rules.

/// Longest result address kept, in bytes.
pub const MAX_URL: usize = 2048;

/// Rules the caller applies to an address that is otherwise clean: returns the
/// address without its tracking parameters, or `None` when nothing is removed (the
/// browser's `strip_tracking_parameters`).
pub type Strip<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The address a result links to, from `raw` as a source wrote it: `None` for anything
/// but an absolute http(s) address (`javascript:`, `data:`, relative paths), for
/// addresses with credentials or a malformed host, and for the source's ad links.
/// Protocol-relative addresses (`//host/`) are taken as https. DuckDuckGo's redirect
/// (`//duckduckgo.com/l/?uddg=<target>`) is replaced by its target.
pub fn clean(raw: &str, strip: Strip) -> Option<String> {
    let mut url = absolute(raw.trim())?;
    // A wrapper may wrap another; three levels are more than any source uses.
    for _ in 0..3 {
        match unwrap(&url) {
            Unwrapped::Target(target) => url = absolute(&target)?,
            Unwrapped::Ad => return None,
            Unwrapped::No => break,
        }
    }
    let url = normalized(&url)?;
    Some(strip(&url).unwrap_or(url))
}

/// `raw` as an absolute address: protocol-relative becomes https.
fn absolute(raw: &str) -> Option<String> {
    if raw.len() > MAX_URL {
        return None;
    }
    if let Some(rest) = raw.strip_prefix("//") {
        return Some(format!("https://{rest}"));
    }
    Some(raw.to_string())
}

enum Unwrapped {
    Target(String),
    Ad,
    No,
}

/// What a source's own redirect wraps.
fn unwrap(url: &str) -> Unwrapped {
    let Some((host, path, query)) = split(url) else {
        return Unwrapped::No;
    };
    let host = host.to_ascii_lowercase();
    if host == "duckduckgo.com" || host.ends_with(".duckduckgo.com") {
        if path == "/l/" || path == "/l" {
            return match param(query, "uddg") {
                Some(target) => Unwrapped::Target(target),
                None => Unwrapped::No,
            };
        }
        // Ad clicks: `/y.js?ad_domain=...`.
        if path == "/y.js" {
            return Unwrapped::Ad;
        }
    }
    Unwrapped::No
}

/// The host (with port), path and query of an http(s) address.
fn split(url: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(end);
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    Some((host, path, query))
}

/// The decoded value of `name` in a query string.
fn param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (n, v) = pair.split_once('=')?;
        (n == name).then(|| percent_decode(v)).flatten()
    })
}

/// Decodes `%XX` escapes and `+` as a space; `None` when the result is not UTF-8.
pub fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'%' => {
                let hex = raw.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Encodes `text` for a query string (`application/x-www-form-urlencoded`).
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(b))
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Encodes `text` for one path segment.
pub fn encode_path(text: &str) -> String {
    encode(text).replace('+', "%20")
}

/// `url` with a lowercase scheme and an ASCII lowercase host, or `None` when it is not
/// a well-formed http(s) address: no credentials, a host of letters, digits, `-` and
/// `.` (or a bracketed IPv6 address) with an optional port, nothing but printable ASCII
/// after it (the network sends nothing else).
fn normalized(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') || authority.is_empty() {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, _)) if !h.ends_with(']') && h.contains(':') => (authority, None),
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(p) = port
        && (p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let host = if host.starts_with('[') {
        if !host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .is_some_and(|inner| inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b':'))
        {
            return None;
        }
        host.to_string()
    } else {
        let ascii = idna::domain_to_ascii(host).ok()?;
        if ascii.is_empty()
            || ascii.starts_with('.')
            || !ascii
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        {
            return None;
        }
        ascii
    };
    if tail.bytes().any(|b| !b.is_ascii_graphic()) {
        return None;
    }
    let port = port.map(|p| format!(":{p}")).unwrap_or_default();
    let tail = if tail.is_empty() { "/" } else { tail };
    Some(format!("{scheme}://{host}{port}{tail}"))
}

/// What two results with the same target share: the host without `www.`, the path
/// without a trailing `/`, the query; not the scheme or the fragment.
pub fn key(url: &str) -> String {
    let Some((host, path, query)) = split(url) else {
        return url.to_string();
    };
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let path = path.trim_end_matches('/');
    if query.is_empty() {
        format!("{host}{path}")
    } else {
        format!("{host}{path}?{query}")
    }
}

/// The host of a clean address, without `www.`.
pub fn host(url: &str) -> String {
    let host = split(url)
        .map(|(h, _, _)| h.to_ascii_lowercase())
        .unwrap_or_default();
    host.strip_prefix("www.")
        .map(str::to_string)
        .unwrap_or(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keep(_: &str) -> Option<String> {
        None
    }

    fn c(raw: &str) -> Option<String> {
        clean(raw, &keep)
    }

    #[test]
    fn only_absolute_web_addresses_pass() {
        assert_eq!(
            c("https://Example.ORG"),
            Some("https://example.org/".into())
        );
        assert_eq!(
            c("HTTP://example.org/a?b#c"),
            Some("http://example.org/a?b#c".into())
        );
        assert_eq!(c("//example.org/x"), Some("https://example.org/x".into()));
        for bad in [
            "javascript:alert(1)",
            " JaVaScRiPt:alert(1)",
            "data:text/html,<b>x</b>",
            "vbscript:x",
            "file:///etc/passwd",
            "/relative/path",
            "example.org",
            "https://",
            "https://user:pw@example.org/",
            "https://example.org@evil.test/",
            "https://exa mple.org/",
            "https://example.org/a b",
            "https://example.org:99999999/",
            "https://example.org:/",
            "https://.example.org/",
            "https://ex<ample.org/",
        ] {
            assert_eq!(c(bad), None, "{bad}");
        }
        assert_eq!(
            c(&format!("https://example.org/{}", "a".repeat(MAX_URL))),
            None
        );
    }

    #[test]
    fn duckduckgo_redirects_become_their_target_and_ads_are_dropped() {
        assert_eq!(
            c("//duckduckgo.com/l/?uddg=https%3A%2F%2Frust%2Dlang.org%2F&rut=c49b"),
            Some("https://rust-lang.org/".into())
        );
        assert_eq!(
            c("//duckduckgo.com/l/?uddg=javascript%3Aalert(1)&rut=1"),
            None
        );
        assert_eq!(
            c(
                "//duckduckgo.com/l/?uddg=%2F%2Fduckduckgo.com%2Fl%2F%3Fuddg%3Dhttps%253A%252F%252Fa.test%252F"
            ),
            Some("https://a.test/".into())
        );
        assert_eq!(
            c("https://duckduckgo.com/y.js?ad_domain=udemy.com&u3=https%3A%2F%2Fwww.bing.com"),
            None
        );
    }

    #[test]
    fn hosts_become_ascii_so_look_alikes_show_as_punycode() {
        // Cyrillic letters that look like "paypal": shown in their punycode form.
        let lookalike = c("https://раураl.com/").unwrap();
        assert!(
            lookalike.starts_with("https://xn--") && lookalike.is_ascii(),
            "{lookalike}"
        );
        assert_eq!(
            c("https://BÜCHER.example/"),
            Some("https://xn--bcher-kva.example/".into())
        );
        assert_eq!(
            c("https://[::1]:8080/x"),
            Some("https://[::1]:8080/x".into())
        );
    }

    #[test]
    fn tracking_rules_of_the_caller_apply_last() {
        let strip = |u: &str| u.contains("utm_").then(|| u.replace("?utm_source=x", ""));
        assert_eq!(
            clean("https://a.test/p?utm_source=x", &strip),
            Some("https://a.test/p".into())
        );
        assert_eq!(
            clean(
                "//duckduckgo.com/l/?uddg=https%3A%2F%2Fa.test%2Fp%3Futm_source%3Dx",
                &strip
            ),
            Some("https://a.test/p".into())
        );
    }

    #[test]
    fn keys_ignore_scheme_www_trailing_slash_and_fragment() {
        assert_eq!(
            key("https://www.Example.org/a/#x"),
            key("http://example.org/a")
        );
        assert_ne!(
            key("https://example.org/a?x=1"),
            key("https://example.org/a?x=2")
        );
        assert_ne!(
            key("https://blog.example.org/"),
            key("https://example.org/")
        );
    }

    #[test]
    fn query_text_is_encoded_for_forms_and_paths() {
        assert_eq!(encode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
        assert_eq!(encode_path("a b"), "a%20b");
        assert_eq!(percent_decode("a+b%26%C3%A9").as_deref(), Some("a b&é"));
        assert_eq!(percent_decode("%zz"), None);
        assert_eq!(percent_decode("%C3"), None);
    }
}
