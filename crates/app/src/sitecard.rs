//! The two cards the address bar opens for the page in the active tab: the shield card
//! (what blocking did on this page) and the lock card (the connection, the certificate
//! and the data the site keeps). Both are drawn by the UI page on the surface over the
//! window, like the menus (`docs/adr/0006-context-menus.md`); the browser gathers what
//! they show and sends it as one message per change (`UiSiteCard`).
//!
//! What a card shows is browsing data: hosts a page talks to, cookie names, storage
//! use. It is kept in memory only while the card is open, never logged, and never
//! includes a cookie value (see `cookies`), a full URL of a blocked request, or a page's
//! query string. The assembly of what is shown is pure and tested here; reading it from
//! CEF is in `shell.rs`.

use crate::certificate::{self, AltNames, Validity};
use crate::cookies::CookieList;
use serde::{Deserialize, Serialize};

/// Which card is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    Shield,
    Lock,
}

/// The scheme, host and origin of a page, as the cards use them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteAddress {
    /// Lowercase, without `:`.
    pub scheme: String,
    /// Lowercase; IPv6 addresses keep their brackets. Empty for schemes without one.
    pub host: String,
    /// `scheme://host[:port]` for http and https, which have storage of their own.
    pub origin: Option<String>,
}

/// Longest address read; longer ones are not described.
const MAX_URL: usize = 8192;

/// Splits `url` into what the cards need. Only the part before the path is read, so
/// nothing of a path or query string is kept. `None` for what is not a URL.
pub fn site_address(url: &str) -> Option<SiteAddress> {
    if url.len() > MAX_URL {
        return None;
    }
    let (scheme, rest) = url.split_once(':')?;
    let valid_scheme = scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !valid_scheme {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Some(SiteAddress {
            scheme,
            host: String::new(),
            origin: None,
        });
    }
    let authority = rest.strip_prefix("//")?;
    let authority = authority
        .split(['/', '?', '#', '\\'])
        .next()
        .unwrap_or_default();
    // Credentials are never part of what is shown.
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = if let Some(v6) = host_port.strip_prefix('[') {
        let (inside, after) = v6.split_once(']')?;
        (format!("[{inside}]"), after.strip_prefix(':'))
    } else {
        match host_port.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (host_port.to_string(), None),
        }
    };
    let host = host.to_ascii_lowercase();
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ':'));
    let port = match port {
        None | Some("") => None,
        Some(p) => Some(p.parse::<u16>().ok()?),
    };
    if !host_ok {
        return None;
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let origin = match port {
        Some(p) if p != default_port => format!("{scheme}://{host}:{p}"),
        _ => format!("{scheme}://{host}"),
    };
    Some(SiteAddress {
        scheme,
        host,
        origin: Some(origin),
    })
}

/// Whether two origins name the same site for the permission answers: CEF reports a
/// requesting origin with a trailing slash.
pub fn same_origin(a: &str, b: &str) -> bool {
    match (site_address(a), site_address(b)) {
        (Some(a), Some(b)) => a.origin.is_some() && a.origin == b.origin,
        _ => false,
    }
}

/// Words for a storage type of DevTools' `Storage.getUsageAndQuota` breakdown; `None`
/// for types the card does not list.
pub fn storage_words(storage_type: &str) -> Option<&'static str> {
    Some(match storage_type {
        "local_storage" => "Local storage",
        "indexeddb" => "IndexedDB",
        "cache_storage" => "Cache storage",
        "service_workers" => "Service workers",
        "file_systems" => "File systems",
        "websql" => "Web SQL",
        "shared_storage" => "Shared storage",
        "storage_buckets" => "Storage buckets",
        "interest_groups" => "Interest groups",
        _ => return None,
    })
}

/// The session a tab belongs to, as the cards name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CardSession {
    Default,
    Private,
    Container { name: String },
}

/// A blocked host and its requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct BlockedHost {
    pub host: String,
    pub requests: u32,
    pub third_party: bool,
}

/// What the shield card shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct ShieldCard {
    /// Blocking is on in the settings.
    pub enabled: bool,
    /// Blocking is allowed (off) on this site for this session.
    pub allowed: bool,
    pub requests: u32,
    pub hosts: Vec<BlockedHost>,
    /// Requests to hosts beyond the ones listed.
    pub other_requests: u32,
    pub cosmetic_rules: u32,
    /// Names of the filter lists in use.
    pub lists: Vec<String>,
}

/// The shield card for a page's record.
pub fn shield_card(
    record: &crate::shield::PageRecord,
    enabled: bool,
    allowed: bool,
    lists: Vec<String>,
) -> ShieldCard {
    ShieldCard {
        enabled,
        allowed,
        requests: record.requests,
        hosts: record
            .by_count()
            .into_iter()
            .map(|(host, requests, third_party)| BlockedHost {
                host,
                requests,
                third_party,
            })
            .collect(),
        other_requests: record.other_requests,
        cosmetic_rules: record.cosmetic_rules,
        lists,
    }
}

/// How secure the connection is, in one word the card shows prominently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Security {
    /// https with a certificate Chromium accepts and nothing loaded over http.
    Secure,
    /// https, but parts of the page came over http.
    Mixed,
    /// https with a certificate error, or plain http.
    NotSecure,
    /// A page of the browser or a local file: no connection to describe.
    Local,
}

/// The connection of an https page, as CEF's `SslStatus` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SslFacts {
    pub secure_connection: bool,
    pub cert_status: u32,
    pub version: u32,
    pub content_status: u32,
}

/// The connection part of the lock card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub security: Security,
    /// One sentence saying what the state means.
    pub summary: String,
    pub scheme: String,
    /// `TLS 1.3`; `None` when not encrypted or unknown.
    pub protocol: Option<String>,
    /// The protocol is one browsers no longer consider secure.
    pub obsolete_protocol: bool,
    pub problems: Vec<CertProblem>,
    pub mixed_content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct CertProblem {
    pub text: String,
    pub minor: bool,
}

/// The connection part of the lock card for a page at `scheme`, with `ssl` when CEF
/// reported a status (https pages).
pub fn connection(scheme: &str, ssl: Option<SslFacts>) -> Connection {
    let problems: Vec<CertProblem> = ssl
        .map(|s| certificate::status_problems(s.cert_status))
        .unwrap_or_default()
        .into_iter()
        .map(|p| CertProblem {
            text: p.text,
            minor: p.minor,
        })
        .collect();
    let mixed_content = ssl.and_then(|s| certificate::mixed_content(s.content_status));
    let (security, summary) = match (scheme, ssl) {
        ("https", Some(s))
            if !s.secure_connection || certificate::has_major_error(s.cert_status) =>
        {
            (
                Security::NotSecure,
                "The certificate of this site has a problem, so others may be able to read or change what you send and receive.",
            )
        }
        ("https", Some(s)) if certificate::mixed_content(s.content_status).is_some() => (
            Security::Mixed,
            "The page is encrypted, but some of its content was loaded without encryption.",
        ),
        ("https", Some(_)) => (
            Security::Secure,
            "The connection to this site is encrypted and its certificate is valid.",
        ),
        ("https", None) => (
            Security::NotSecure,
            "The browser could not read the state of this connection.",
        ),
        ("http", _) => (
            Security::NotSecure,
            "This page is sent without encryption: others on the network can read or change it.",
        ),
        _ => (
            Security::Local,
            "This page does not come from a website over the network.",
        ),
    };
    let encrypted = scheme == "https" && ssl.is_some_and(|s| s.secure_connection);
    Connection {
        security,
        summary: summary.to_string(),
        scheme: certificate::plain(scheme, 32),
        protocol: ssl
            .filter(|_| encrypted)
            .and_then(|s| certificate::protocol_name(s.version))
            .map(str::to_string),
        obsolete_protocol: encrypted
            && ssl.is_some_and(|s| certificate::protocol_is_obsolete(s.version)),
        problems,
        mixed_content: mixed_content.map(str::to_string),
    }
}

/// What CEF reports of a certificate, as read in `shell.rs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CertFacts {
    pub subject: String,
    pub subject_org: Vec<String>,
    pub issuer: String,
    pub issuer_org: Vec<String>,
    /// Unix seconds.
    pub valid_from: Option<i64>,
    pub valid_until: Option<i64>,
    pub der: Vec<u8>,
    /// Certificates above it in the chain the server sent.
    pub issuers: usize,
}

/// The certificate part of the lock card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct Certificate {
    pub subject: String,
    pub issuer: String,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    /// `Valid for 89 more days`, `Expired`, ...
    pub validity: String,
    pub expired_or_not_yet: bool,
    pub names: Vec<String>,
    pub names_total: u32,
    /// Why the names could not be read, if they could not.
    pub names_error: Option<String>,
    pub sha256: String,
    /// Certificates in the chain, this one included.
    pub chain: u32,
}

/// Most organisation names shown for a subject or issuer.
const MAX_ORGS: usize = 3;

fn principal(name: &str, orgs: &[String]) -> String {
    let name = certificate::plain(name, certificate::MAX_TEXT);
    let orgs: Vec<String> = orgs
        .iter()
        .take(MAX_ORGS)
        .map(|o| certificate::plain(o, certificate::MAX_TEXT))
        .filter(|o| !o.is_empty() && *o != name)
        .collect();
    match (name.is_empty(), orgs.is_empty()) {
        (true, true) => "(no name)".to_string(),
        (true, false) => orgs.join(", "),
        (false, true) => name,
        (false, false) => format!("{name} ({})", orgs.join(", ")),
    }
}

/// The certificate part of the lock card, at `now` (Unix seconds).
pub fn certificate(facts: &CertFacts, now: i64) -> Certificate {
    let (names, names_error) = match certificate::alt_names(&facts.der) {
        Ok(names) => (names, None),
        Err(e) => (AltNames::default(), Some(e.to_string())),
    };
    let state = certificate::validity(now, facts.valid_from, facts.valid_until);
    let validity = match state {
        Validity::Valid { days_left: 0 } => "Valid, expires within a day".to_string(),
        Validity::Valid { days_left: 1 } => "Valid for 1 more day".to_string(),
        Validity::Valid { days_left } => format!("Valid for {days_left} more days"),
        Validity::Expired => "Expired".to_string(),
        Validity::NotYet => "Not valid yet".to_string(),
        Validity::Unknown => "Validity unknown".to_string(),
    };
    Certificate {
        subject: principal(&facts.subject, &facts.subject_org),
        issuer: principal(&facts.issuer, &facts.issuer_org),
        valid_from: facts.valid_from.and_then(certificate::format_utc),
        valid_until: facts.valid_until.and_then(certificate::format_utc),
        validity,
        expired_or_not_yet: matches!(state, Validity::Expired | Validity::NotYet),
        names_total: u32::try_from(names.total).unwrap_or(u32::MAX),
        names: names.names,
        names_error,
        sha256: certificate::sha256_fingerprint(&facts.der),
        chain: u32::try_from(facts.issuers.saturating_add(1)).unwrap_or(u32::MAX),
    }
}

/// A storage type's use, in bytes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct StoragePart {
    pub what: String,
    pub bytes: f64,
}

/// What a site stores, from `Storage.getUsageAndQuota`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct StorageUse {
    pub bytes: f64,
    pub quota: f64,
    /// The types in use, largest first.
    pub parts: Vec<StoragePart>,
}

/// Reads the result of `Storage.getUsageAndQuota`. Untrusted only in the sense that a
/// DevTools change could alter it: anything missing or out of range is an error.
pub fn storage_use(result: &serde_json::Value) -> Result<StorageUse, String> {
    let number = |v: &serde_json::Value| v.as_f64().filter(|n| n.is_finite() && *n >= 0.0);
    let bytes = number(&result["usage"]).ok_or("no usage in the answer")?;
    let quota = number(&result["quota"]).ok_or("no quota in the answer")?;
    let mut parts: Vec<StoragePart> = result["usageBreakdown"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|p| {
            let what = storage_words(p["storageType"].as_str()?)?;
            let bytes = number(&p["usage"]).filter(|b| *b > 0.0)?;
            Some(StoragePart {
                what: what.to_string(),
                bytes,
            })
        })
        .collect();
    parts.sort_by(|a, b| b.bytes.total_cmp(&a.bytes));
    Ok(StorageUse {
        bytes,
        quota,
        parts,
    })
}

/// A part of the lock card that arrives later.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "state", content = "value", rename_all = "snake_case")]
pub enum Pending<T> {
    Loading,
    Ready(T),
    /// Why it could not be read.
    Failed(String),
    /// Not for this page (no web origin).
    None,
}

/// An answer the user gave a permission request from this site, in this session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct PermissionAnswer {
    /// What was asked: `use your camera`.
    pub what: String,
    pub allowed: bool,
    /// Denied without asking: the browser cannot describe what was requested.
    pub automatic: bool,
}

/// What the lock card shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct LockCard {
    pub connection: Connection,
    pub certificate: Option<Certificate>,
    pub cookies: Pending<CookieList>,
    pub storage: Pending<StorageUse>,
    pub permissions: Vec<PermissionAnswer>,
    /// The site has an origin whose data can be cleared.
    pub can_clear: bool,
    /// The site's data was cleared while the card was open.
    pub cleared: bool,
    /// Why clearing it failed, if it did.
    pub clear_error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(url: &str) -> Option<(String, String, Option<String>)> {
        site_address(url).map(|a| (a.scheme, a.host, a.origin))
    }

    #[test]
    fn web_addresses_give_scheme_host_and_origin_only() {
        assert_eq!(
            address("https://Example.ORG/path?token=secret#x"),
            Some((
                "https".into(),
                "example.org".into(),
                Some("https://example.org".into())
            ))
        );
        assert_eq!(
            address("http://127.0.0.1:8080/a"),
            Some((
                "http".into(),
                "127.0.0.1".into(),
                Some("http://127.0.0.1:8080".into())
            ))
        );
        // Default ports are not part of the origin.
        assert_eq!(
            address("https://a.test:443/").unwrap().2.as_deref(),
            Some("https://a.test")
        );
        assert_eq!(
            address("https://[::1]:8443/").unwrap(),
            (
                "https".into(),
                "[::1]".into(),
                Some("https://[::1]:8443".into())
            )
        );
    }

    #[test]
    fn credentials_paths_and_queries_never_reach_the_address() {
        let a = site_address("https://user:pass@site.test/p?q=1").unwrap();
        assert_eq!(a.host, "site.test");
        assert_eq!(a.origin.as_deref(), Some("https://site.test"));
        let a = site_address("https://site.test?q=secret").unwrap();
        assert_eq!(a.origin.as_deref(), Some("https://site.test"));
        let a = site_address("https://site.test\\evil.test/").unwrap();
        assert_eq!(a.host, "site.test");
    }

    #[test]
    fn hostile_addresses_are_refused() {
        assert_eq!(site_address(""), None);
        assert_eq!(site_address("no scheme"), None);
        assert_eq!(site_address("https:/single"), None);
        assert_eq!(site_address("https://"), None);
        assert_eq!(site_address("https://a.test:99999/"), None);
        assert_eq!(site_address("https://a.test:x/"), None);
        assert_eq!(site_address("https://a b.test/"), None);
        assert_eq!(site_address("https://a\u{202e}b.test/"), None);
        assert_eq!(site_address("https://[::1/"), None);
        assert_eq!(
            site_address(&format!("https://{}.test/", "a".repeat(MAX_URL))),
            None
        );
        // Other schemes have no host or origin.
        assert_eq!(
            address("about:blank"),
            Some(("about".into(), String::new(), None))
        );
        assert_eq!(
            address("data:text/html,x"),
            Some(("data".into(), String::new(), None))
        );
        assert_eq!(address("FILE:///etc/passwd").unwrap().0, "file");
    }

    #[test]
    fn origins_compare_without_trailing_slash_or_case() {
        assert!(same_origin("https://a.test/", "https://A.test/page?x"));
        assert!(!same_origin("https://a.test/", "http://a.test/"));
        assert!(!same_origin("https://a.test/", "https://a.test:8443/"));
        assert!(!same_origin("about:blank", "about:blank"));
    }

    fn ssl(cert_status: u32, content_status: u32) -> Option<SslFacts> {
        Some(SslFacts {
            secure_connection: true,
            cert_status,
            version: 6,
            content_status,
        })
    }

    #[test]
    fn plain_http_is_not_secure() {
        let c = connection("http", None);
        assert_eq!(c.security, Security::NotSecure);
        assert!(c.summary.contains("without encryption"));
        assert_eq!(c.protocol, None);
    }

    #[test]
    fn https_states_follow_the_certificate_and_the_content() {
        let ok = connection("https", ssl(0, 0));
        assert_eq!(ok.security, Security::Secure);
        assert_eq!(ok.protocol.as_deref(), Some("TLS 1.3"));
        // A certificate error makes it not secure, whatever else holds.
        let bad = connection("https", ssl(4, 2));
        assert_eq!(bad.security, Security::NotSecure);
        assert_eq!(bad.problems.len(), 1);
        assert!(bad.mixed_content.is_some());
        // Minor revocation problems keep it secure, and are still listed.
        let minor = connection("https", ssl(32, 0));
        assert_eq!(minor.security, Security::Secure);
        assert!(minor.problems[0].minor);
        assert_eq!(connection("https", ssl(0, 1)).security, Security::Mixed);
        assert_eq!(connection("https", None).security, Security::NotSecure);
        // An unencrypted connection reports no protocol.
        let plain = connection(
            "https",
            Some(SslFacts {
                secure_connection: false,
                ..SslFacts::default()
            }),
        );
        assert_eq!(
            (plain.security, plain.protocol),
            (Security::NotSecure, None)
        );
        assert_eq!(connection("file", None).security, Security::Local);
    }

    #[test]
    fn certificates_are_described_with_dates_names_and_fingerprint() {
        let facts = CertFacts {
            subject: "example.org".into(),
            subject_org: vec!["Example".into()],
            issuer: "Test CA".into(),
            issuer_org: vec!["Test CA".into()],
            valid_from: Some(0),
            valid_until: Some(90 * 86_400),
            der: Vec::new(),
            issuers: 2,
        };
        let c = certificate(&facts, 30 * 86_400);
        assert_eq!(c.subject, "example.org (Example)");
        // An organisation equal to the name is not repeated.
        assert_eq!(c.issuer, "Test CA");
        assert_eq!(c.validity, "Valid for 60 more days");
        assert_eq!(c.valid_from.as_deref(), Some("1970-01-01 00:00 UTC"));
        assert_eq!(c.chain, 3);
        // Empty DER is not a certificate: the names are an error, not an empty list.
        assert!(c.names_error.is_some());
        assert_eq!(c.sha256.len(), 32 * 3 - 1);
        let expired = certificate(&facts, 91 * 86_400);
        assert!(expired.expired_or_not_yet);
        let undated = certificate(
            &CertFacts {
                valid_from: None,
                valid_until: None,
                ..facts
            },
            0,
        );
        assert_eq!(undated.validity, "Validity unknown");
        assert_eq!(undated.valid_until, None);
    }

    #[test]
    fn nameless_principals_say_so_and_huge_ones_are_cut() {
        assert_eq!(principal("", &[]), "(no name)");
        assert_eq!(principal("", &["Org".into()]), "Org");
        let many: Vec<String> = (0..50).map(|i| format!("O{i}")).collect();
        assert_eq!(principal("n", &many), "n (O0, O1, O2)");
        assert!(principal(&"x".repeat(10_000), &[]).chars().count() <= certificate::MAX_TEXT + 1);
    }

    #[test]
    fn storage_use_is_read_and_sorted() {
        let answer = serde_json::json!({
            "usage": 3000.0, "quota": 1e9,
            "usageBreakdown": [
                {"storageType": "local_storage", "usage": 1000.0},
                {"storageType": "indexeddb", "usage": 2000.0},
                {"storageType": "websql", "usage": 0.0},
                {"storageType": "something_new", "usage": 5.0},
            ]
        });
        let used = storage_use(&answer).unwrap();
        assert_eq!(used.bytes, 3000.0);
        let parts: Vec<&str> = used.parts.iter().map(|p| p.what.as_str()).collect();
        assert_eq!(parts, ["IndexedDB", "Local storage"]);
    }

    #[test]
    fn broken_storage_answers_are_errors() {
        assert!(storage_use(&serde_json::json!({})).is_err());
        assert!(storage_use(&serde_json::json!({"usage": -1.0, "quota": 1.0})).is_err());
        assert!(storage_use(&serde_json::json!({"usage": "a lot", "quota": 1.0})).is_err());
        // A broken breakdown leaves the total.
        let used =
            storage_use(&serde_json::json!({"usage": 1.0, "quota": 2.0, "usageBreakdown": "x"}))
                .unwrap();
        assert!(used.parts.is_empty());
    }

    #[test]
    fn the_shield_card_lists_hosts_most_blocked_first() {
        use crate::shield::{Blocked, PageRecord};
        let mut record = PageRecord::default();
        for host in ["t.test", "a.test", "t.test"] {
            record.add(&Blocked {
                host: host.into(),
                third_party: true,
            });
        }
        record.cosmetic_rules = 4;
        let card = shield_card(&record, true, false, vec!["EasyList".into()]);
        assert_eq!(card.requests, 3);
        assert_eq!(card.hosts[0].host, "t.test");
        assert_eq!(card.hosts[0].requests, 2);
        assert_eq!(card.cosmetic_rules, 4);
    }
}
