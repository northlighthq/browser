//! Downloads, like the browser's update check: plain GET requests over HTTPS with no
//! cookie, user agent, referrer or proxy, and a bound on every body.
//!
//! The manifest and its signature are taken only from their own address: a redirect
//! is refused, so the host the maintainers chose is the only one that can serve them.
//! A release file follows at most [`MAX_FILE_REDIRECTS`] redirects, each to an
//! absolute `https://` address ([`redirect_target`]), because the project's files are
//! on GitHub, whose downloads always redirect to its asset host. That is safe because
//! the file is trusted for nothing but matching the size and SHA-256 the signed
//! manifest lists, which the caller checks before reading anything else of it
//! (ADR 0068).

use std::io::Write;
use std::time::Duration;

/// Fetching, injected so that tests need no network.
pub trait Net {
    /// The body at `url`, at most `max` bytes; a redirect is an error.
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, String>;
    /// Writes the body at `url`, following at most [`MAX_FILE_REDIRECTS`] redirects,
    /// to `out`, at most `max` bytes; the number written.
    fn get_to(&self, url: &str, max: u64, out: &mut dyn Write) -> Result<u64, String>;
}

/// Most redirects a release file's download follows. GitHub's take one (from
/// `github.com` to its asset host); the rest is room for a change on its side.
pub const MAX_FILE_REDIRECTS: usize = 5;

/// Longest address a redirect may lead to. GitHub's asset addresses carry a signed
/// query of about a thousand characters.
const MAX_LOCATION: usize = 8 * 1024;

/// The scheme, host and port of `url`: all of a redirected address that messages
/// show, since the rest may carry a signed query.
pub fn origin_of(url: &str) -> &str {
    let Some((_, rest)) = url.split_once("://") else {
        return "";
    };
    let end = url.len() - rest.len() + rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &url[..end]
}

/// Where a redirect from `from` (an address already allowed) to `location` (its
/// `Location` header) leads, when `hops` redirects were followed before it: an
/// absolute address, `https://` (or `http://` from an `http://` address of a test
/// source, when `https_only` is off), with a host and no user name, of printable
/// ASCII. A relative `Location`, a downgrade from HTTPS and the
/// [`MAX_FILE_REDIRECTS`]th redirect after the first are refused.
pub fn redirect_target(
    from: &str,
    location: Option<&str>,
    hops: usize,
    https_only: bool,
) -> Result<String, String> {
    let shown = origin_of(from);
    if hops >= MAX_FILE_REDIRECTS {
        return Err(format!(
            "{shown} redirects more than {MAX_FILE_REDIRECTS} times"
        ));
    }
    let location = location.ok_or_else(|| format!("{shown} redirects without a Location"))?;
    if location.len() > MAX_LOCATION || !location.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(format!(
            "{shown} redirects to an address that is too long or not printable ASCII"
        ));
    }
    let plain_allowed = !https_only && from.starts_with("http://");
    let rest = if let Some(rest) = location.strip_prefix("https://") {
        rest
    } else if let Some(rest) = location.strip_prefix("http://") {
        if !plain_allowed {
            return Err(format!(
                "{shown} redirects to {}, which is not HTTPS",
                crate::quoted(origin_of(location))
            ));
        }
        rest
    } else {
        return Err(format!(
            "{shown} redirects to a relative or non-HTTPS address"
        ));
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.is_empty() || authority.contains(['@', '\\']) {
        return Err(format!(
            "{shown} redirects to an address without a host or with a user name"
        ));
    }
    Ok(location.to_string())
}

/// The network, through `ureq` with Rust's TLS and the Mozilla roots compiled in (the
/// system's certificate store is not read).
pub struct Http {
    agent: ureq::Agent,
    https_only: bool,
}

/// Longest a manifest fetch may take; a release file gets [`FILE_TIMEOUT`].
const TIMEOUT: Duration = Duration::from_secs(60);
const FILE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

impl Http {
    pub fn new(https_only: bool) -> Http {
        use ureq::config::AutoHeaderValue;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(FILE_TIMEOUT))
            .timeout_connect(Some(TIMEOUT))
            .https_only(https_only)
            // ureq follows no redirect and hands back the 3xx answer: `get` refuses
            // it, `get_to` checks and follows it itself.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .proxy(None)
            .user_agent(AutoHeaderValue::None)
            .accept(AutoHeaderValue::None)
            .accept_encoding(AutoHeaderValue::None)
            .build()
            .into();
        Http { agent, https_only }
    }

    /// GET `url`, named `shown` in messages.
    fn call(&self, url: &str, shown: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
        if self.https_only && !url.starts_with("https://") {
            return Err(format!("refusing {shown}: not HTTPS"));
        }
        self.agent
            .get(url)
            .call()
            .map_err(|e| format!("cannot download {shown}: {e}"))
    }
}

impl Net for Http {
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, String> {
        let mut response = self.call(url, url)?;
        if response.status().is_redirection() {
            return Err(format!(
                "refusing {url}: the server redirects ({}), and the release manifest and \
                 its signature are taken only from their own address",
                response.status()
            ));
        }
        response
            .body_mut()
            .with_config()
            .limit(max)
            .read_to_vec()
            .map_err(|e| format!("cannot read {url}: {e}"))
    }

    fn get_to(&self, url: &str, max: u64, out: &mut dyn Write) -> Result<u64, String> {
        let mut current = url.to_string();
        let mut hops = 0;
        let mut response = loop {
            let shown = if hops == 0 { url } else { origin_of(&current) };
            let response = self.call(&current, shown)?;
            if !response.status().is_redirection() {
                break response;
            }
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok());
            current = redirect_target(&current, location, hops, self.https_only)?;
            hops += 1;
        };
        let shown = if hops == 0 { url } else { origin_of(&current) };
        let mut reader = response.body_mut().with_config().limit(max).reader();
        std::io::copy(&mut reader, out).map_err(|e| format!("cannot download {shown}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GITHUB: &str = "https://github.com/o/r/releases/download/v1.0.0/b.AppImage";
    const ASSET: &str = "https://release-assets.githubusercontent.com/x/1?sig=abc&exp=1";

    #[test]
    fn a_release_file_follows_an_absolute_https_redirect() {
        assert_eq!(
            redirect_target(GITHUB, Some(ASSET), 0, true).unwrap(),
            ASSET
        );
        assert_eq!(
            redirect_target(ASSET, Some(GITHUB), MAX_FILE_REDIRECTS - 1, true).unwrap(),
            GITHUB
        );
    }

    #[test]
    fn a_redirect_to_plain_http_is_refused_even_for_a_test_source() {
        let plain = "http://release-assets.githubusercontent.com/x/1?sig=abc";
        for https_only in [true, false] {
            let err = redirect_target(GITHUB, Some(plain), 0, https_only).unwrap_err();
            assert!(err.contains("not HTTPS"), "{err}");
        }
        // A test source on plain HTTP may stay on plain HTTP, never with https_only.
        let local = "http://127.0.0.1:8000/a";
        assert!(redirect_target(local, Some("http://127.0.0.1:8000/b"), 0, false).is_ok());
        assert!(redirect_target(local, Some("http://127.0.0.1:8000/b"), 0, true).is_err());
        assert!(redirect_target(local, Some("https://example.org/b"), 0, false).is_ok());
    }

    #[test]
    fn redirects_are_capped() {
        for hops in 0..MAX_FILE_REDIRECTS {
            assert!(redirect_target(GITHUB, Some(ASSET), hops, true).is_ok());
        }
        let err = redirect_target(GITHUB, Some(ASSET), MAX_FILE_REDIRECTS, true).unwrap_err();
        assert!(err.contains("more than 5 times"), "{err}");
    }

    #[test]
    fn hostile_locations_are_refused() {
        for location in [
            None,
            Some(""),
            Some("/x/1"),
            Some("//evil.example/x"),
            Some("x/1"),
            Some("HTTPS://example.org/x"),
            Some("file:///etc/shadow"),
            Some("ftp://example.org/x"),
            Some("https://"),
            Some("https:///x"),
            Some("https://user@example.org/x"),
            Some("https://example.org\\@evil/x"),
            Some("https://example.org/a b"),
            Some("https://example.org/\u{e9}"),
            Some("https://example.org/a\r\nSet-Cookie: x"),
        ] {
            assert!(
                redirect_target(GITHUB, location, 0, false).is_err(),
                "{location:?}"
            );
        }
        let long = format!("https://example.org/{}", "a".repeat(MAX_LOCATION));
        assert!(redirect_target(GITHUB, Some(&long), 0, true).is_err());
    }

    #[test]
    fn messages_name_only_the_origin_of_a_redirected_address() {
        assert_eq!(
            origin_of(ASSET),
            "https://release-assets.githubusercontent.com"
        );
        assert_eq!(origin_of("http://127.0.0.1:8000"), "http://127.0.0.1:8000");
        let err = redirect_target(ASSET, Some("http://h/x?sig=1"), 0, true).unwrap_err();
        assert!(!err.contains("sig="), "{err}");
    }
}
