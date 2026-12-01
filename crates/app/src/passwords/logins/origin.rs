//! Which site a saved login belongs to, and where it may be offered.
//!
//! A saved password is offered only on exactly the origin it was saved on: same scheme,
//! same host, same port. No "same site" or subdomain matching: a login saved on
//! `accounts.example.com` is not offered on `evil.example.com`, which may be run by
//! someone else, and a page on `example.com.attacker.test` is a different host.
//!
//! Design constraints:
//! - The origin always comes from the URL the browser process committed for the frame,
//!   never from what a renderer says; this module only parses and compares.
//! - Only secure contexts take part (W3C Secure Contexts, "potentially trustworthy"
//!   origins): `https`, and `http` on loopback hosts (`localhost`, `*.localhost`,
//!   `127.0.0.0/8`, `[::1]`), which never leave the machine. Plain `http` elsewhere is
//!   refused rather than filled with a warning: anyone on the network can rewrite such
//!   a page and add a hidden login form, and a warning would only move that decision to
//!   a user who cannot see the form. `file:`, `data:`, `blob:` and every other scheme
//!   have no origin a login can belong to.
//! - Hosts are compared in the ASCII form Chromium commits (internationalized names in
//!   punycode, lowercase). A host with any other character is refused, so a lookalike
//!   in Unicode can never equal a saved punycode host by normalization here.

use std::fmt;

/// Longest URL looked at; longer ones are refused.
pub const MAX_URL_LEN: usize = 8192;

/// Longest host accepted (DNS names are at most 253 characters, plus a trailing dot).
const MAX_HOST_LEN: usize = 254;

/// The scheme of an origin that may hold logins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scheme {
    Https,
    /// Only on loopback hosts.
    Http,
}

/// A secure web origin: scheme, host, and port when it is not the scheme's default.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Origin {
    scheme: Scheme,
    host: String,
    port: Option<u16>,
}

/// Why a URL has no origin logins may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Not an `http` or `https` URL (`file:`, `data:`, `blob:`, `about:` ...).
    Scheme,
    /// `http` on a host that is not loopback.
    NotSecure,
    /// The URL is malformed, too long, carries a user name or password, or has a host
    /// with characters other than ASCII letters, digits, `-`, `_`, `.` (or an IPv6
    /// address in brackets).
    Malformed,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refusal::Scheme => "passwords are only saved and filled on web pages",
            Refusal::NotSecure => {
                "passwords are not saved or filled on pages loaded without encryption (http)"
            }
            Refusal::Malformed => "the page's address cannot be used for passwords",
        })
    }
}

impl Origin {
    /// The origin of `url`, if logins may be saved and filled there.
    ///
    /// # Errors
    /// See [`Refusal`].
    pub fn from_url(url: &str) -> Result<Origin, Refusal> {
        if url.len() > MAX_URL_LEN {
            return Err(Refusal::Malformed);
        }
        let (scheme, rest) = url.split_once("://").ok_or(Refusal::Scheme)?;
        let scheme = match scheme {
            "https" => Scheme::Https,
            "http" => Scheme::Http,
            _ => return Err(Refusal::Scheme),
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..end];
        if authority.contains(['@', '\\']) {
            return Err(Refusal::Malformed);
        }
        let (host, port) = split_port(authority)?;
        let host = canonical_host(host)?;
        let default = match scheme {
            Scheme::Https => 443,
            Scheme::Http => 80,
        };
        let port = port.filter(|&p| p != default);
        let origin = Origin { scheme, host, port };
        if scheme == Scheme::Http && !origin.is_loopback() {
            return Err(Refusal::NotSecure);
        }
        Ok(origin)
    }

    /// Parses an origin as [`Origin::to_string`] writes it, and only that spelling: the
    /// form stored in the saved-logins file.
    ///
    /// # Errors
    /// The refusals of [`Origin::from_url`], and [`Refusal::Malformed`] for any other
    /// spelling (a path, a default port, uppercase).
    pub fn parse_canonical(text: &str) -> Result<Origin, Refusal> {
        let origin = Origin::from_url(text)?;
        if origin.to_string() == text {
            Ok(origin)
        } else {
            Err(Refusal::Malformed)
        }
    }

    /// The host, for display: `accounts.example.com`.
    pub fn host(&self) -> &str {
        &self.host
    }

    fn is_loopback(&self) -> bool {
        let host = self.host.as_str();
        host == "localhost"
            || host == "localhost."
            || host.ends_with(".localhost")
            || host.ends_with(".localhost.")
            || host == "[::1]"
            || ipv4(host).is_some_and(|octets| octets[0] == 127)
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = match self.scheme {
            Scheme::Https => "https",
            Scheme::Http => "http",
        };
        match self.port {
            Some(port) => write!(f, "{scheme}://{}:{port}", self.host),
            None => write!(f, "{scheme}://{}", self.host),
        }
    }
}

/// Splits `host[:port]` (IPv6 hosts in brackets). An empty port is refused, as Chromium
/// never commits one.
fn split_port(authority: &str) -> Result<(&str, Option<u16>), Refusal> {
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']').ok_or(Refusal::Malformed)?;
        let (host, rest) = authority.split_at(close + 1);
        match rest {
            "" => (host, None),
            _ => (
                host,
                Some(rest.strip_prefix(':').ok_or(Refusal::Malformed)?),
            ),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port = match port {
        None => None,
        Some(digits) => {
            if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(Refusal::Malformed);
            }
            let port: u16 = digits.parse().map_err(|_| Refusal::Malformed)?;
            if port == 0 {
                return Err(Refusal::Malformed);
            }
            Some(port)
        }
    };
    Ok((host, port))
}

/// The host as stored: lowercase ASCII only. Uppercase letters are lowered (hosts are
/// case-insensitive); anything outside letters, digits, `-`, `_` and `.` is refused, as are
/// empty labels other than one trailing dot (`example.com.` is a different host from
/// `example.com` in browsers, and stays one here).
fn canonical_host(host: &str) -> Result<String, Refusal> {
    if host.is_empty() || host.len() > MAX_HOST_LEN {
        return Err(Refusal::Malformed);
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        let ok = !inner.is_empty()
            && inner.contains(':')
            && inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.');
        return if ok {
            Ok(format!("[{}]", inner.to_ascii_lowercase()))
        } else {
            Err(Refusal::Malformed)
        };
    }
    // Chromium accepts `_` in host names (common in internal names); it allows no
    // lookalike, so it is kept.
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
    {
        return Err(Refusal::Malformed);
    }
    let labels = host.strip_suffix('.').unwrap_or(host);
    if labels.split('.').any(str::is_empty) {
        return Err(Refusal::Malformed);
    }
    Ok(host.to_ascii_lowercase())
}

/// The octets of a dotted-quad IPv4 address in canonical form (as Chromium commits it).
fn ipv4(host: &str) -> Option<[u8; 4]> {
    let mut octets = [0u8; 4];
    let mut parts = host.split('.');
    for octet in &mut octets {
        let part = parts.next()?;
        if part.is_empty() || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        *octet = part.parse().ok()?;
    }
    parts.next().is_none().then_some(octets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(url: &str) -> String {
        Origin::from_url(url).unwrap().to_string()
    }

    #[test]
    fn the_origin_is_scheme_host_and_a_non_default_port() {
        assert_eq!(
            origin("https://example.com/login?next=/"),
            "https://example.com"
        );
        assert_eq!(origin("https://Example.COM:443/"), "https://example.com");
        assert_eq!(
            origin("https://example.com:8443/a#b"),
            "https://example.com:8443"
        );
        assert_eq!(origin("https://example.com?x"), "https://example.com");
        assert_eq!(
            origin("https://[2001:DB8::1]:444/"),
            "https://[2001:db8::1]:444"
        );
        assert_eq!(origin("http://localhost:8080/"), "http://localhost:8080");
        assert_eq!(origin("http://127.0.0.1:3000/x"), "http://127.0.0.1:3000");
        assert_eq!(origin("http://app.localhost/"), "http://app.localhost");
        assert_eq!(origin("http://[::1]:9/"), "http://[::1]:9");
        assert_eq!(origin("http://127.255.0.1/"), "http://127.255.0.1");
    }

    #[test]
    fn origins_differ_by_scheme_host_and_port_and_never_match_by_site() {
        let a = Origin::from_url("https://accounts.example.com/").unwrap();
        for other in [
            "https://example.com/",
            "https://evil.example.com/",
            "https://accounts.example.com.evil.test/",
            "https://accounts.example.com:8443/",
            "http://accounts.example.com/",
            "https://accounts.example.com./",
            "https://xn--accounts-example-com.test/",
        ] {
            assert_ne!(Origin::from_url(other).ok(), Some(a.clone()), "{other}");
        }
        assert_eq!(
            Origin::from_url("https://ACCOUNTS.example.com:443/other/path").unwrap(),
            a
        );
    }

    #[test]
    fn only_https_and_loopback_http_are_accepted() {
        for url in [
            "file:///home/u/login.html",
            "data:text/html,<form>",
            "blob:https://example.com/3f1c",
            "about:blank",
            "javascript:alert(1)",
            "chrome://settings",
            "ftp://example.com/",
            "view-source:https://example.com/",
            "HTTPS://example.com/",
            "",
            "example.com",
        ] {
            assert_eq!(Origin::from_url(url), Err(Refusal::Scheme), "{url:?}");
        }
        for url in [
            "http://example.com/",
            "http://localhost.example.com/",
            "http://127.0.0.1.nip.io/",
            "http://128.0.0.1/",
            "http://[::2]/",
            "http://0177.0.0.1/",
            "http://localhostx/",
        ] {
            assert_eq!(Origin::from_url(url), Err(Refusal::NotSecure), "{url:?}");
        }
    }

    #[test]
    fn hostile_hosts_ports_and_userinfo_are_refused() {
        for url in [
            "https://user:pass@example.com/",
            "https://user@example.com/",
            "https://example.com@evil.test/",
            "https://evil.test\\@example.com/",
            "https://exam ple.com/",
            "https://exämple.com/",
            "https://example.com%2e/",
            "https://example..com/",
            "https://.example.com/",
            "https://example.com../",
            "https:///path",
            "https://:443/",
            "https://example.com:/",
            "https://example.com:0/",
            "https://example.com:65536/",
            "https://example.com:+443/",
            "https://example.com:44 3/",
            "https://example.com:443:443/",
            "https://[::1/",
            "https://[]/",
            "https://[::1]x/",
            "https://[example.com]/",
        ] {
            assert_eq!(Origin::from_url(url), Err(Refusal::Malformed), "{url:?}");
        }
        let long = format!("https://{}.com/", "a".repeat(300));
        assert_eq!(Origin::from_url(&long), Err(Refusal::Malformed));
        let huge = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert_eq!(Origin::from_url(&huge), Err(Refusal::Malformed));
    }

    #[test]
    fn punycode_is_kept_as_committed_and_unicode_is_refused() {
        // Chromium commits internationalized hosts in punycode; that is what is stored
        // and compared, so a Unicode lookalike can never be normalized into a match.
        assert_eq!(
            origin("https://xn--bcher-kva.example/"),
            "https://xn--bcher-kva.example"
        );
        assert_eq!(
            Origin::from_url("https://bücher.example/"),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            Origin::from_url("https://аpple.com/"),
            Err(Refusal::Malformed),
            "Cyrillic a"
        );
    }

    #[test]
    fn the_stored_spelling_is_the_only_one_parsed_back() {
        for text in [
            "https://example.com",
            "https://example.com:8443",
            "http://localhost:8080",
            "https://[2001:db8::1]",
        ] {
            assert_eq!(Origin::parse_canonical(text).unwrap().to_string(), text);
        }
        for text in [
            "https://example.com/",
            "https://example.com:443",
            "https://EXAMPLE.com",
            "https://example.com/path",
            "http://example.com",
        ] {
            assert!(Origin::parse_canonical(text).is_err(), "{text}");
        }
    }
}
