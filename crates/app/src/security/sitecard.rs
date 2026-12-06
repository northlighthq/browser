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
//! CEF is in `shell/site_cards/`.

use crate::security::certificate::{self, AltNames, Validity};
use crate::security::cookies::CookieList;
use crate::security::permissions::Permission;
use plugins::components::{
    ComponentError, Direction, Gap, ListItem, Node, Owner, Section, Sections, SiteFacts, SiteField,
    TextSize, Tone, facts_for, validate,
};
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

/// What the shield card shows: a summary the card draws itself (it is the security
/// indicator), and sections drawn from component trees (`components`), registered
/// through the shield card's contribution point like a plugin's will be.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct ShieldCard {
    /// Blocking is on in the settings.
    pub enabled: bool,
    /// Blocking is allowed (off) on this site for this session.
    pub allowed: bool,
    /// Page elements are not hidden on this site for this session.
    pub hiding_off: bool,
    pub requests: u32,
    /// Distinct blocked hosts, and how many of them are third-party.
    pub hosts: u32,
    pub third_party_hosts: u32,
    pub sections: Vec<UiSection>,
}

/// A section of the shield card as the UI page draws it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct UiSection {
    pub id: String,
    pub title: String,
    /// The plugin's name for its frame; `None` for the browser's own sections.
    pub plugin: Option<String>,
    /// Shown folded until the user opens it.
    pub folded: bool,
    pub node: Node,
}

/// Section ids of the shield card's own sections.
pub const SECTION_SITE: &str = "browser.site";
pub const SECTION_HOSTS: &str = "browser.hosts";
pub const SECTION_TYPES: &str = "browser.types";
pub const SECTION_FILTERS: &str = "browser.filters";
/// Keys of the site section's switches.
pub const KEY_BLOCK: &str = "block";
pub const KEY_HIDE: &str = "hide";
/// Remove tracking parameters from links to the site (see `privacy`).
pub const KEY_PARAMETERS: &str = "parameters";

/// The shield card's sections: the browser's own, registered as a plugin's are.
pub fn shield_sections() -> Sections {
    let mut sections = Sections::default();
    let own = [
        (SECTION_SITE, "This site", 0, vec![SiteField::Host], false),
        (
            SECTION_HOSTS,
            "Blocked hosts",
            1,
            vec![SiteField::BlockedHosts],
            false,
        ),
        (
            SECTION_TYPES,
            "What was blocked",
            2,
            vec![SiteField::BlockedCounts],
            true,
        ),
        (SECTION_FILTERS, "Filter lists", 3, Vec::new(), true),
    ];
    for (id, title, order, receives, folded) in own {
        let section = Section {
            id: id.to_string(),
            owner: Owner::Browser,
            title: title.to_string(),
            order,
            receives,
            folded,
        };
        if let Err(e) = sections.register(section, &[]) {
            // The browser's own registrations are constants; a failure is a bug, shown
            // in the log and leaving the section out.
            eprintln!("error: cannot register the shield card's section {id}: {e}");
        }
    }
    sections
}

/// Words for a request type of `shield::REQUEST_KINDS`.
fn kind_words(kind: &str) -> &'static str {
    match kind {
        "script" => "Scripts",
        "image" => "Images",
        "stylesheet" => "Styles",
        "subdocument" => "Frames",
        "xmlhttprequest" => "Data requests",
        "ping" => "Pings",
        "media" => "Media",
        "font" => "Fonts",
        "object" => "Plugins",
        _ => "Other",
    }
}

/// What the browser knows about blocking on the page, for the shield card.
pub struct ShieldState<'a> {
    pub record: &'a crate::security::shield::PageRecord,
    pub enabled: bool,
    pub allowed: bool,
    pub hiding_off: bool,
    pub lists: Vec<String>,
    /// Tracking parameters are removed from links (a setting).
    pub strip_tracking: bool,
    /// This site keeps its tracking parameters for this session.
    pub parameters_kept: bool,
}

fn text(t: impl Into<String>, tone: Tone, size: TextSize) -> Node {
    Node::Text {
        text: t.into(),
        tone,
        size,
    }
}

fn column(gap: Gap, children: Vec<Node>) -> Node {
    Node::Stack {
        direction: Direction::Column,
        gap,
        children,
    }
}

/// The tree of one of the shield card's own sections, from what it receives (`facts`)
/// and, for the switches, the site's exceptions.
fn own_section(id: &str, state: &ShieldState, facts: &SiteFacts) -> Option<Node> {
    let plural = |n: u32, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    Some(match id {
        SECTION_SITE => column(
            Gap::Small,
            vec![
                Node::Toggle {
                    key: KEY_BLOCK.into(),
                    label: "Block ads and trackers".into(),
                    note: if !state.enabled {
                        "Blocking is turned off in the settings.".into()
                    } else if state.allowed {
                        format!(
                            "Allowed on {} in every tab until the browser closes.",
                            facts.host
                        )
                    } else {
                        "Turning it off reloads the page.".into()
                    },
                    on: state.enabled && !state.allowed,
                    enabled: state.enabled,
                },
                Node::Toggle {
                    key: KEY_HIDE.into(),
                    label: "Hide ad elements".into(),
                    note: "Turn off if the page looks broken. Requests stay blocked.".into(),
                    on: state.enabled && !state.allowed && !state.hiding_off,
                    enabled: state.enabled && !state.allowed,
                },
                Node::Toggle {
                    key: KEY_PARAMETERS.into(),
                    label: "Remove tracking parameters".into(),
                    note: if !state.strip_tracking {
                        "Turned off in the settings.".into()
                    } else if state.parameters_kept {
                        format!(
                            "Links to {} keep them until the browser closes.",
                            facts.host
                        )
                    } else {
                        "From links to this site from other sites. Turn off if such a link stops working.".into()
                    },
                    on: state.strip_tracking && !state.parameters_kept,
                    enabled: state.strip_tracking,
                },
            ],
        ),
        SECTION_HOSTS => {
            if facts.hosts.is_empty() {
                return Some(text(
                    "Nothing was blocked on this page.",
                    Tone::Neutral,
                    TextSize::Small,
                ));
            }
            let max = facts.hosts.iter().map(|h| h.1).max().unwrap_or(1).max(1);
            let detail = |host: &str| state.record.hosts.iter().find(|h| h.host == host);
            let mut items: Vec<ListItem> = facts
                .hosts
                .iter()
                .enumerate()
                .map(|(i, (host, requests))| {
                    let record = detail(host);
                    let third = record.is_some_and(|h| h.third_party);
                    let mut tags = Vec::new();
                    if third {
                        tags.push("third-party".to_string());
                    }
                    tags.extend(
                        record
                            .map(|h| crate::security::shield::kind_names(h.kinds))
                            .unwrap_or_default()
                            .into_iter()
                            .map(|k| kind_words(k).to_lowercase()),
                    );
                    ListItem {
                        key: format!("host-{i}"),
                        children: vec![Node::Meter {
                            label: host.clone(),
                            value: f64::from(*requests),
                            max: f64::from(max),
                            tone: if third { Tone::Warning } else { Tone::Accent },
                            tags,
                        }],
                    }
                })
                .collect();
            if state.record.other_requests > 0 {
                items.push(ListItem {
                    key: "others".into(),
                    children: vec![text(
                        format!(
                            "and {} to other hosts",
                            plural(state.record.other_requests, "request", "requests")
                        ),
                        Tone::Neutral,
                        TextSize::Small,
                    )],
                });
            }
            Node::List { items }
        }
        SECTION_TYPES => {
            if facts.kinds.is_empty() {
                return None;
            }
            Node::Stack {
                direction: Direction::Row,
                gap: Gap::Small,
                children: facts
                    .kinds
                    .iter()
                    .map(|(kind, n)| Node::Badge {
                        text: format!("{} {n}", kind_words(kind)),
                        tone: Tone::Neutral,
                    })
                    .collect(),
            }
        }
        SECTION_FILTERS => {
            let mut children = vec![text(
                if state.lists.is_empty() {
                    "No filter list is loaded.".to_string()
                } else {
                    state.lists.join(" · ")
                },
                Tone::Neutral,
                TextSize::Body,
            )];
            children.push(text(
                format!(
                    "{} sent to this page's frames.",
                    plural(state.record.cosmetic_rules, "hiding rule", "hiding rules")
                ),
                Tone::Neutral,
                TextSize::Small,
            ));
            column(Gap::Small, children)
        }
        _ => return None,
    })
}

/// The shield card for a page: the summary and every registered section whose tree is
/// valid. A section whose tree fails validation is left out, with an error in the log.
pub fn shield_card(state: &ShieldState, host: &str, sections: &Sections) -> ShieldCard {
    let record = state.record;
    let facts = SiteFacts {
        host: host.to_string(),
        blocked: record.requests,
        kinds: crate::security::shield::REQUEST_KINDS
            .iter()
            .zip(record.kinds)
            .filter(|(_, n)| *n > 0)
            .map(|(k, n)| ((*k).to_string(), n))
            .collect(),
        hosts: record
            .by_count()
            .into_iter()
            .map(|h| (h.host, h.requests))
            .collect(),
    };
    let mut drawn = Vec::new();
    for section in sections.ordered() {
        let given = facts_for(section, &facts);
        let node = match &section.owner {
            Owner::Browser => own_section(&section.id, state, &given),
            // No plugin runtime yet (ADR 0005): nothing can fill a plugin's section.
            Owner::Plugin { .. } => None,
        };
        let Some(node) = node else { continue };
        if let Err(e) = validate(&node) {
            eprintln!(
                "error: the shield card's section {} is invalid: {e}",
                section.id
            );
            continue;
        }
        drawn.push(UiSection {
            id: section.id.clone(),
            title: section.title.clone(),
            plugin: match &section.owner {
                Owner::Plugin { name, .. } => Some(name.clone()),
                Owner::Browser => None,
            },
            folded: section.folded,
            node,
        });
    }
    ShieldCard {
        enabled: state.enabled,
        allowed: state.allowed,
        hiding_off: state.hiding_off,
        requests: record.requests,
        hosts: u32::try_from(record.hosts.len()).unwrap_or(u32::MAX),
        third_party_hosts: u32::try_from(record.hosts.iter().filter(|h| h.third_party).count())
            .unwrap_or(u32::MAX),
        sections: drawn,
    }
}

/// Whether `key` names a switch or button of section `id` as last drawn in `card`: the
/// only actions the UI page can ask for.
pub fn card_action_allowed(card: &ShieldCard, id: &str, key: &str) -> Result<(), ComponentError> {
    let section = card.sections.iter().find(|s| s.id == id).ok_or_else(|| {
        ComponentError::BadId(id.chars().take(plugins::components::MAX_KEY).collect())
    })?;
    if section.plugin.is_some() {
        return Err(ComponentError::NoPluginRuntime);
    }
    let keys = validate(&section.node)?;
    if keys.contains(key) {
        Ok(())
    } else {
        Err(ComponentError::NotInteractive(
            key.chars().take(plugins::components::MAX_KEY).collect(),
        ))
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

/// What CEF reports of a certificate, as read in `shell/site_cards/lock.rs`.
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
    /// The DER encodings of the certificates above it in the chain the server sent.
    pub issuers: Vec<Vec<u8>>,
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
    /// The chain as the server sent it, this certificate first.
    pub chain_certs: Vec<ChainCert>,
}

/// One certificate of a chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct ChainCert {
    pub subject: String,
    pub issuer: String,
    pub sha256: String,
}

/// The chain entries for DER-encoded certificates, the site's first; a certificate
/// whose names cannot be read is listed by its fingerprint alone.
pub fn chain(ders: &[Vec<u8>]) -> Vec<ChainCert> {
    ders.iter()
        .take(MAX_CHAIN)
        .map(|der| {
            let (subject, issuer) = certificate::subject_and_issuer(der)
                .unwrap_or_else(|| ("(unreadable)".to_string(), "(unreadable)".to_string()));
            ChainCert {
                subject,
                issuer,
                sha256: certificate::sha256_fingerprint(der),
            }
        })
        .collect()
}

/// Most certificates of a chain listed; real chains have two to four.
pub const MAX_CHAIN: usize = 8;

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
        chain: u32::try_from(facts.issuers.len().saturating_add(1)).unwrap_or(u32::MAX),
        chain_certs: chain(
            &std::iter::once(facts.der.clone())
                .chain(facts.issuers.iter().cloned())
                .collect::<Vec<_>>(),
        ),
    }
}

/// A storage type's use, in bytes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct StoragePart {
    /// DevTools' storage type, which clears just this part (`StorageType`).
    pub storage_type: StorageType,
    pub what: String,
    pub bytes: f64,
}

/// A storage type of DevTools' `Storage` domain that the card can clear on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum StorageType {
    LocalStorage,
    Indexeddb,
    CacheStorage,
    ServiceWorkers,
    FileSystems,
    Websql,
    SharedStorage,
    StorageBuckets,
    InterestGroups,
}

impl StorageType {
    pub const ALL: [StorageType; 9] = [
        Self::LocalStorage,
        Self::Indexeddb,
        Self::CacheStorage,
        Self::ServiceWorkers,
        Self::FileSystems,
        Self::Websql,
        Self::SharedStorage,
        Self::StorageBuckets,
        Self::InterestGroups,
    ];

    /// The name DevTools uses (`Storage.clearDataForOrigin`'s `storageTypes`).
    pub fn devtools_name(self) -> &'static str {
        match self {
            Self::LocalStorage => "local_storage",
            Self::Indexeddb => "indexeddb",
            Self::CacheStorage => "cache_storage",
            Self::ServiceWorkers => "service_workers",
            Self::FileSystems => "file_systems",
            Self::Websql => "websql",
            Self::SharedStorage => "shared_storage",
            Self::StorageBuckets => "storage_buckets",
            Self::InterestGroups => "interest_groups",
        }
    }

    fn of(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.devtools_name() == name)
    }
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
            let name = p["storageType"].as_str()?;
            let storage_type = StorageType::of(name)?;
            let what = storage_words(name)?;
            let bytes = number(&p["usage"]).filter(|b| *b > 0.0)?;
            Some(StoragePart {
                storage_type,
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

/// An answer to a permission request from this site, in this session: one the user
/// remembered for the site, or one given while the browser runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct PermissionAnswer {
    /// What was asked: `use your camera`.
    pub what: String,
    pub allowed: bool,
    /// Denied without asking: the browser cannot describe or provide what was
    /// requested.
    pub automatic: bool,
    /// Why it was denied without asking, when the browser cannot provide it.
    pub reason: Option<String>,
    /// The permission, when the answer is remembered for the site and can be forgotten
    /// (`Command::ForgetPermission`).
    pub remembered: Option<Permission>,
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
    /// The plugins changing the page, then those the user paused on its site
    /// ([`plugins_on_page`]); in a private tab only those granted `tabs.private`.
    pub plugins: Vec<PluginOnPage>,
    /// Another program handed the tab's address to the browser (`shell::program_links`).
    pub from_program: bool,
    /// A plugin can be paused on the site or resumed from the card: not in a private
    /// tab, since a pause keeps the site in the settings.
    pub pausable: bool,
}

/// A plugin that changes the page in the tab, or that the user paused on its site, as
/// the lock card lists it with "Pause on this site" or "Resume".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct PluginOnPage {
    pub plugin: String,
    pub name: String,
    /// Its content scripts run in the page's top document.
    pub scripts: bool,
    /// Its style sheets apply to the page's top document.
    pub styles: bool,
    /// Requests of the page its filter lists blocked or its request rules matched.
    pub requests: u32,
    /// The user paused it on the page's site: from each page's next load it changes
    /// nothing there, so nothing else is shown of it.
    pub paused: bool,
}

/// What the browser knows of one loaded plugin in a page: its id and name, whether its
/// scripts or styles apply to the page's top document, the page's requests it blocked
/// or changed, and whether it is paused on the page's site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginFacts {
    pub plugin: String,
    pub name: String,
    pub scripts: bool,
    pub styles: bool,
    pub requests: u32,
    pub paused: bool,
}

/// The plugins the lock card lists: those whose scripts or styles apply or whose lists
/// or rules acted on a request, by name, then those paused on the site, by name. A
/// plugin that does nothing in the page and is not paused is left out.
pub fn plugins_on_page(facts: Vec<PluginFacts>) -> Vec<PluginOnPage> {
    let mut listed: Vec<PluginOnPage> = facts
        .into_iter()
        .filter(|f| f.paused || f.scripts || f.styles || f.requests > 0)
        .map(|f| PluginOnPage {
            scripts: f.scripts && !f.paused,
            styles: f.styles && !f.paused,
            requests: if f.paused { 0 } else { f.requests },
            plugin: f.plugin,
            name: f.name,
            paused: f.paused,
        })
        .collect();
    listed.sort_by(|a, b| {
        (a.paused, a.name.to_lowercase(), &a.plugin).cmp(&(
            b.paused,
            b.name.to_lowercase(),
            &b.plugin,
        ))
    });
    listed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(url: &str) -> Option<(String, String, Option<String>)> {
        site_address(url).map(|a| (a.scheme, a.host, a.origin))
    }

    fn facts(
        plugin: &str,
        name: &str,
        scripts: bool,
        styles: bool,
        requests: u32,
        paused: bool,
    ) -> PluginFacts {
        PluginFacts {
            plugin: plugin.to_string(),
            name: name.to_string(),
            scripts,
            styles,
            requests,
            paused,
        }
    }

    #[test]
    fn the_lock_card_lists_plugins_acting_on_the_page_then_those_paused() {
        let listed = plugins_on_page(vec![
            facts("org.example.idle", "Idle", false, false, 0, false),
            facts("org.example.z", "zebra", false, true, 0, false),
            facts("org.example.p", "Paused one", true, true, 7, true),
            facts("org.example.a", "Alpha", true, false, 0, false),
            facts("org.example.r", "Rules", false, false, 3, false),
        ]);
        let order: Vec<(&str, bool)> = listed
            .iter()
            .map(|p| (p.plugin.as_str(), p.paused))
            .collect();
        assert_eq!(
            order,
            [
                ("org.example.a", false),
                ("org.example.r", false),
                ("org.example.z", false),
                ("org.example.p", true),
            ]
        );
        assert_eq!(listed[1].requests, 3);
        // A paused plugin is said to do nothing on the site.
        let paused = &listed[3];
        assert!(!paused.scripts && !paused.styles && paused.requests == 0);
        assert!(plugins_on_page(Vec::new()).is_empty());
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
            issuers: vec![Vec::new(), Vec::new()],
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

    fn record(hosts: &[(&str, bool, &'static str)]) -> crate::security::shield::PageRecord {
        let mut record = crate::security::shield::PageRecord::default();
        for (host, third_party, kind) in hosts {
            record.add(&crate::security::shield::Blocked {
                host: (*host).into(),
                third_party: *third_party,
                kind,
                plugin: None,
            });
        }
        record
    }

    fn state(record: &crate::security::shield::PageRecord) -> ShieldState<'_> {
        ShieldState {
            record,
            enabled: true,
            allowed: false,
            hiding_off: false,
            lists: vec!["EasyList".into()],
            strip_tracking: true,
            parameters_kept: false,
        }
    }

    #[test]
    fn the_shield_card_draws_its_own_sections_in_order() {
        let r = record(&[
            ("t.test", true, "script"),
            ("a.test", false, "image"),
            ("t.test", true, "ping"),
        ]);
        let card = shield_card(&state(&r), "site.test", &shield_sections());
        let ids: Vec<&str> = card.sections.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [SECTION_SITE, SECTION_HOSTS, SECTION_TYPES, SECTION_FILTERS]
        );
        assert_eq!(
            (card.requests, card.hosts, card.third_party_hosts),
            (3, 2, 1)
        );
        // The most blocked host first, as a bar at full length, with its tags.
        let Node::List { items } = &card.sections[1].node else {
            panic!("not a list")
        };
        let Node::Meter {
            label,
            value,
            max,
            tags,
            ..
        } = &items[0].children[0]
        else {
            panic!("not a meter")
        };
        assert_eq!((label.as_str(), *value, *max), ("t.test", 2.0, 2.0));
        assert_eq!(tags, &["third-party", "scripts", "pings"]);
    }

    #[test]
    fn only_drawn_switches_can_be_used() {
        let r = record(&[]);
        let card = shield_card(&state(&r), "site.test", &shield_sections());
        assert!(card_action_allowed(&card, SECTION_SITE, KEY_BLOCK).is_ok());
        assert!(card_action_allowed(&card, SECTION_SITE, KEY_HIDE).is_ok());
        assert!(card_action_allowed(&card, SECTION_SITE, KEY_PARAMETERS).is_ok());
        assert!(card_action_allowed(&card, SECTION_SITE, "host-0").is_err());
        assert!(card_action_allowed(&card, SECTION_HOSTS, KEY_BLOCK).is_err());
        assert!(card_action_allowed(&card, "evil.section", KEY_BLOCK).is_err());
        // Nothing blocked: no types section, and a plain note for the hosts.
        assert!(!card.sections.iter().any(|s| s.id == SECTION_TYPES));
    }

    #[test]
    fn hostile_page_records_still_give_valid_sections() {
        // Hundreds of hosts (bounded by the record), odd names and huge counts.
        let mut r = crate::security::shield::PageRecord::default();
        for i in 0..5_000 {
            r.add(&crate::security::shield::Blocked {
                host: format!("h{}.test", i % 300),
                third_party: i % 2 == 0,
                kind: "script",
                plugin: None,
            });
        }
        r.add(&crate::security::shield::Blocked {
            host: "x".repeat(10_000),
            third_party: true,
            kind: "nonsense",
            plugin: None,
        });
        r.cosmetic_rules = u32::MAX;
        let card = shield_card(&state(&r), "site.test", &shield_sections());
        for section in &card.sections {
            assert!(validate(&section.node).is_ok(), "{}", section.id);
        }
        assert!(card.sections.iter().any(|s| s.id == SECTION_HOSTS));
    }

    #[test]
    fn switches_follow_the_site_exceptions() {
        let r = record(&[]);
        let mut st = state(&r);
        st.allowed = true;
        let card = shield_card(&st, "site.test", &shield_sections());
        let Node::Stack { children, .. } = &card.sections[0].node else {
            panic!()
        };
        let Node::Toggle { on, .. } = &children[0] else {
            panic!()
        };
        let Node::Toggle {
            enabled: hide_enabled,
            ..
        } = &children[1]
        else {
            panic!()
        };
        assert!(!on && !hide_enabled);
    }

    #[test]
    fn chains_list_each_certificate_or_its_fingerprint() {
        let entries = chain(&vec![b"not a certificate".to_vec(); 20]);
        assert_eq!(entries.len(), MAX_CHAIN);
        assert_eq!(entries[0].subject, "(unreadable)");
        assert_eq!(entries[0].sha256.len(), 95);
    }
}
