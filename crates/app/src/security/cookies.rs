//! What the lock card shows about a site's cookies: their names and attributes, never
//! their values.
//!
//! A cookie's value is a credential an infostealer wants: a session cookie on screen
//! can be read by anything that can read the screen or the UI page. The browser reads
//! cookies of the tab's own request context (so a private or container tab shows its
//! own jar) and keeps only the fields of [`CookieFields`], which has no value; the UI
//! page never receives one. Everything here is pure and tested without CEF.

use serde::Serialize;

/// Most cookies listed for one site; the rest are counted.
pub const MAX_COOKIES: usize = 200;
/// Longest cookie name, domain or path shown, in characters.
pub const MAX_FIELD: usize = 128;

/// The attributes of a cookie that are shown. There is deliberately no value field:
/// what is not read cannot be shown or sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieFields {
    pub name: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Unix seconds; `None` for a session cookie.
    pub expires: Option<i64>,
    /// `cef_cookie_same_site_t`: 0 unspecified, 1 None, 2 Lax, 3 Strict.
    pub same_site: i32,
}

/// One cookie as the card lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct CookieInfo {
    pub name: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// When it expires (`2026-11-30 14:05 UTC`), or `None` when it ends with the
    /// session.
    pub expires: Option<String>,
    pub same_site: &'static str,
}

/// The cookies of a site: the first [`MAX_COOKIES`], sorted by name, and how many
/// there are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct CookieList {
    pub cookies: Vec<CookieInfo>,
    pub total: u32,
}

/// The card's view of a cookie.
pub fn project(fields: &CookieFields) -> CookieInfo {
    use crate::security::certificate::{format_utc, plain};
    CookieInfo {
        name: plain(&fields.name, MAX_FIELD),
        domain: plain(&fields.domain, MAX_FIELD),
        path: plain(&fields.path, MAX_FIELD),
        secure: fields.secure,
        http_only: fields.http_only,
        expires: fields.expires.and_then(format_utc),
        same_site: match fields.same_site {
            1 => "None",
            2 => "Lax",
            3 => "Strict",
            _ => "Unspecified",
        },
    }
}

/// The list the card shows for `all`, the cookies of a site in any order. `all` is
/// sorted and cut to the cookies listed, in the same order, so that entry `i` of the
/// list names cookie `all[i]` (which is how a cookie is chosen for deletion).
pub fn list(all: &mut Vec<CookieFields>) -> CookieList {
    all.sort_by(|a, b| (&a.name, &a.domain, &a.path).cmp(&(&b.name, &b.domain, &b.path)));
    let total = u32::try_from(all.len()).unwrap_or(u32::MAX);
    all.truncate(MAX_COOKIES);
    CookieList {
        cookies: all.iter().map(project).collect(),
        total,
    }
}

/// Whether a cookie of `domain` is sent to `host` (RFC 6265, section 5.1.3): the same
/// name, or `host` is a subdomain of it. A leading dot marks a domain cookie and is
/// ignored, case does not matter, and IP addresses match only themselves.
pub fn belongs_to(domain: &str, host: &str) -> bool {
    let domain = domain
        .strip_prefix('.')
        .unwrap_or(domain)
        .to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    if domain.is_empty() || host.is_empty() {
        return false;
    }
    if domain == host {
        return true;
    }
    let is_ip = host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[');
    !is_ip
        && host
            .strip_suffix(domain.as_str())
            .is_some_and(|prefix| prefix.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, domain: &str) -> CookieFields {
        CookieFields {
            name: name.to_string(),
            domain: domain.to_string(),
            path: "/".to_string(),
            secure: true,
            http_only: true,
            expires: Some(0),
            same_site: 3,
        }
    }

    #[test]
    fn what_reaches_the_ui_page_is_attributes_and_never_a_value() {
        let info = project(&cookie("sid", ".example.org"));
        assert_eq!(info.name, "sid");
        assert_eq!(info.expires.as_deref(), Some("1970-01-01 00:00 UTC"));
        assert_eq!(info.same_site, "Strict");
        // What reaches the UI page: exactly these keys, none of them a value.
        let json = serde_json::to_value(&info).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "domain", "expires", "httpOnly", "name", "path", "sameSite", "secure"
            ]
        );
    }

    #[test]
    fn session_cookies_and_unreadable_dates_have_no_expiry() {
        let mut c = cookie("a", "a.test");
        c.expires = None;
        assert_eq!(project(&c).expires, None);
        c.expires = Some(i64::MAX);
        assert_eq!(project(&c).expires, None);
        c.same_site = 99;
        assert_eq!(project(&c).same_site, "Unspecified");
    }

    #[test]
    fn huge_jars_are_cut_and_counted_in_name_order() {
        let all: Vec<CookieFields> = (0..1000)
            .rev()
            .map(|i| cookie(&format!("c{i:04}"), "a.test"))
            .collect();
        let mut all = all;
        let shown = list(&mut all);
        // Entry i of the list is cookie i of what is kept.
        assert_eq!(all.len(), MAX_COOKIES);
        assert_eq!(all[7].name, shown.cookies[7].name);
        assert_eq!(shown.total, 1000);
        assert_eq!(shown.cookies.len(), MAX_COOKIES);
        assert_eq!(shown.cookies[0].name, "c0000");
    }

    #[test]
    fn odd_names_are_shown_as_plain_cut_text() {
        let c = cookie(&format!("a\u{202e}b\n{}", "x".repeat(500)), "a.test");
        let info = project(&c);
        assert!(info.name.starts_with("abx"));
        assert_eq!(info.name.chars().count(), MAX_FIELD + 1);
    }

    #[test]
    fn domain_cookies_belong_to_the_domain_and_its_subdomains_only() {
        assert!(belongs_to("example.org", "example.org"));
        assert!(belongs_to(".example.org", "example.org"));
        assert!(belongs_to(".Example.ORG", "www.example.org"));
        assert!(belongs_to("example.org", "a.b.example.org"));
        // Not a suffix on a label boundary.
        assert!(!belongs_to("example.org", "evil-example.org"));
        assert!(!belongs_to("example.org", "example.org.evil.test"));
        // A subdomain's cookie is not the parent's.
        assert!(!belongs_to("www.example.org", "example.org"));
        assert!(!belongs_to("", "example.org"));
        assert!(!belongs_to(".", "example.org"));
        assert!(!belongs_to("example.org", ""));
    }

    #[test]
    fn ip_hosts_match_only_themselves() {
        assert!(belongs_to("127.0.0.1", "127.0.0.1"));
        assert!(!belongs_to("0.0.1", "127.0.0.1"));
        assert!(!belongs_to(".0.1", "127.0.0.1"));
        assert!(belongs_to("[::1]", "[::1]"));
        assert!(!belongs_to(":1]", "[::1]"));
    }
}
