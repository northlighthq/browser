//! Declarative request rules of plugins (`page.rules`, `page.redirect`; ADR 0035, tier
//! 2): rule files in the package, in a subset of the shape of Chrome's
//! `declarativeNetRequest` rules, parsed and checked when the plugin is loaded, and
//! matched by the browser for every request without any round trip to the plugin.
//!
//! A rule file is hostile input: bounded in size and count, refused whole at the first
//! problem (which the error names), unknown fields refused. What a rule may do is the
//! ADR's list and nothing more: block, allow (an exception to the same plugin's rules
//! only), upgrade to `https`, redirect to one fixed address, and change a short list of
//! request headers. Nothing from the request is ever copied into a redirect target (no
//! regular-expression substitution, no transform), so a plugin cannot hand the page's
//! address to a host of its choice without seeing it; a redirect to another host than
//! the request's site needs `page.redirect` and `net:<host>` for the target.
//!
//! Matching is pure: the caller passes what it knows about a request ([`Request`]) and
//! a site comparison, and gets one [`Verdict`] for all enabled rule sets of all
//! plugins. Each plugin's rules are decided on their own, as Chrome decides one
//! extension's rules (highest priority first; at equal priority allow, then block,
//! then upgrade, then redirect); the verdicts of the plugins are then combined so that
//! a block of any plugin wins, and one plugin's allow never lifts another's block.

// This module reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

use serde::Deserialize;
use std::fmt;

/// Largest rule file, in bytes.
pub const MAX_FILE: usize = 1024 * 1024;
/// Most rules in one file.
pub const MAX_RULES: usize = 5_000;
/// Longest `urlFilter`, in bytes.
pub const MAX_URL_FILTER: usize = 512;
/// Most domains in one domain list of a condition.
pub const MAX_DOMAINS: usize = 256;
/// Most header changes in one rule.
pub const MAX_HEADER_OPS: usize = 16;
/// Longest header value a rule sets, in bytes.
pub const MAX_HEADER_VALUE: usize = 1024;
/// Longest redirect target, in bytes.
pub const MAX_REDIRECT_URL: usize = 2048;
/// Largest priority, as Chrome bounds it (a positive 32-bit integer).
pub const MAX_PRIORITY: u32 = i32::MAX as u32;

/// Request headers a rule may set; every other header can only be removed, and some
/// not even that ([`NEVER_CHANGED`]). Plugins may also set headers they name
/// themselves, starting with `x-`.
pub const SETTABLE: &[&str] = &[
    // What the user prefers to read; a translation or language plugin sets it.
    "accept-language",
    // Do Not Track and Global Privacy Control: privacy signals.
    "dnt",
    "sec-gpc",
    // The user agent a site sees; a compatibility plugin sets it.
    "user-agent",
];

/// Request headers no rule changes, not even by removing them: they carry the user's
/// credentials, say where a request comes from, or are set by the browser's network
/// stack for the server's protection. `referer` may be removed (that only reveals
/// less) and `sec-gpc` set; both are handled before this list is consulted.
pub const NEVER_CHANGED: &[&str] = &[
    "cookie",
    "authorization",
    "proxy-authorization",
    "origin",
    "host",
    "referer",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
];

/// The resource types of Chrome's rules, as the browser classifies requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceType {
    MainFrame,
    SubFrame,
    Stylesheet,
    Script,
    Image,
    Font,
    Object,
    Xmlhttprequest,
    Ping,
    Media,
    Websocket,
    Other,
}

impl ResourceType {
    /// Every type, so rules over all of them are tested for each.
    pub const ALL: [ResourceType; 12] = [
        ResourceType::MainFrame,
        ResourceType::SubFrame,
        ResourceType::Stylesheet,
        ResourceType::Script,
        ResourceType::Image,
        ResourceType::Font,
        ResourceType::Object,
        ResourceType::Xmlhttprequest,
        ResourceType::Ping,
        ResourceType::Media,
        ResourceType::Websocket,
        ResourceType::Other,
    ];
}

/// Why a rule file is refused: where, and what is wrong. Untrusted text is never
/// repeated in it beyond the field's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleError {
    pub at: String,
    pub problem: String,
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.at.is_empty() {
            write!(f, "{}", self.problem)
        } else {
            write!(f, "{}: {}", self.at, self.problem)
        }
    }
}

impl std::error::Error for RuleError {}

fn refuse(at: impl Into<String>, problem: impl Into<String>) -> RuleError {
    RuleError {
        at: at.into(),
        problem: problem.into(),
    }
}

/// What a plugin holds that its rules may use.
#[derive(Debug, Clone, Default)]
pub struct Allowance {
    /// It holds `page.redirect`: redirects to another site are allowed, to hosts below.
    pub redirect: bool,
    /// Hosts of its `net:<host>` capabilities, lowercase, without a port.
    pub net_hosts: Vec<String>,
}

/// One checked rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: u32,
    pub priority: u32,
    pub action: Action,
    pub condition: Condition,
}

/// What a rule does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Block,
    /// An exception to the same plugin's other rules.
    Allow,
    /// `http` to `https`.
    UpgradeScheme,
    /// To this fixed address. `cross_site` targets a host the plugin holds `net:` for
    /// (needs `page.redirect`); otherwise the redirect applies only to requests of the
    /// target's own site.
    Redirect {
        url: String,
        cross_site: bool,
    },
    /// Changes to request headers, applied in order.
    ModifyHeaders {
        request_headers: Vec<HeaderOp>,
    },
}

/// One change to a request header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderOp {
    /// Lowercase.
    pub header: String,
    /// `Some`: set to this value; `None`: removed.
    pub value: Option<String>,
}

/// Which requests a rule applies to. Empty lists mean "any".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Condition {
    pub url_filter: Option<UrlFilter>,
    pub request_domains: Vec<String>,
    pub excluded_request_domains: Vec<String>,
    pub initiator_domains: Vec<String>,
    pub excluded_initiator_domains: Vec<String>,
    /// Chrome's default when no type is named: every type except `main_frame`.
    pub resource_types: Vec<ResourceType>,
    pub excluded_resource_types: Vec<ResourceType>,
    /// Lowercase method names.
    pub request_methods: Vec<String>,
    pub domain_type: Option<DomainType>,
}

/// Whether the request goes to the site of the document that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DomainType {
    FirstParty,
    ThirdParty,
}

/// A checked rule set: the rules of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
}

mod raw {
    use super::{DomainType, ResourceType};
    use serde::{Deserialize, Deserializer};

    fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> Result<Option<T>, D::Error> {
        T::deserialize(d).map(Some)
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Rule {
        pub id: u32,
        #[serde(default, deserialize_with = "present")]
        pub priority: Option<u32>,
        pub action: Action,
        pub condition: Condition,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Action {
        #[serde(rename = "type")]
        pub kind: String,
        #[serde(default, deserialize_with = "present")]
        pub redirect: Option<Redirect>,
        #[serde(default, rename = "requestHeaders", deserialize_with = "present")]
        pub request_headers: Option<Vec<Header>>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Redirect {
        pub url: String,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Header {
        pub header: String,
        pub operation: String,
        #[serde(default, deserialize_with = "present")]
        pub value: Option<String>,
    }

    #[derive(Deserialize, Default)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    pub struct Condition {
        #[serde(default, deserialize_with = "present")]
        pub url_filter: Option<String>,
        #[serde(default)]
        pub request_domains: Vec<String>,
        #[serde(default)]
        pub excluded_request_domains: Vec<String>,
        #[serde(default)]
        pub initiator_domains: Vec<String>,
        #[serde(default)]
        pub excluded_initiator_domains: Vec<String>,
        #[serde(default, deserialize_with = "present")]
        pub resource_types: Option<Vec<ResourceType>>,
        #[serde(default)]
        pub excluded_resource_types: Vec<ResourceType>,
        #[serde(default, deserialize_with = "present")]
        pub request_methods: Option<Vec<String>>,
        #[serde(default, deserialize_with = "present")]
        pub domain_type: Option<DomainType>,
    }
}

/// Fields of Chrome's rules this browser refuses, each with the reason given.
const REFUSED_FIELDS: &[(&str, &str)] = &[
    (
        "regexFilter",
        "regular expressions are not accepted; use urlFilter",
    ),
    (
        "regexSubstitution",
        "a redirect cannot copy the request into its target",
    ),
    (
        "transform",
        "a redirect cannot copy the request into its target",
    ),
    (
        "extensionPath",
        "a redirect goes to one fixed address, not into the package",
    ),
    (
        "responseHeaders",
        "response headers protect the user and are never changed by plugins",
    ),
    ("tabIds", "rules from files apply to every tab"),
    ("excludedTabIds", "rules from files apply to every tab"),
    (
        "isUrlFilterCaseSensitive",
        "urlFilter is matched without regard to case",
    ),
    (
        "domains",
        "deprecated in Chrome; use initiatorDomains instead",
    ),
    (
        "excludedDomains",
        "deprecated in Chrome; use excludedInitiatorDomains instead",
    ),
    (
        "requestMethods",
        "not accepted inside an action; name methods in the condition",
    ),
];

/// Parses and checks one rule file for a plugin holding `allowance`.
pub fn parse(bytes: &[u8], allowance: &Allowance) -> Result<RuleSet, RuleError> {
    if bytes.len() > MAX_FILE {
        return Err(refuse(
            "",
            format!("the file is larger than {MAX_FILE} bytes"),
        ));
    }
    let tree: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| refuse("", format!("is not JSON: line {}", e.line())))?;
    let Some(list) = tree.as_array() else {
        return Err(refuse("", "is not a list of rules"));
    };
    if list.len() > MAX_RULES {
        return Err(refuse("", format!("has more than {MAX_RULES} rules")));
    }
    let mut ids = std::collections::HashSet::new();
    let mut rules = Vec::with_capacity(list.len());
    for (i, value) in list.iter().enumerate() {
        let at = format!("rule {i}");
        refused_fields(value, &at)?;
        let raw: raw::Rule = serde_json::from_value(value.clone())
            .map_err(|e| refuse(&at, shape_problem(&e.to_string())))?;
        if raw.id == 0 {
            return Err(refuse(&at, "id is 0; ids start at 1"));
        }
        if !ids.insert(raw.id) {
            return Err(refuse(&at, "id is used by another rule"));
        }
        let priority = raw.priority.unwrap_or(1);
        if priority == 0 || priority > MAX_PRIORITY {
            return Err(refuse(&at, format!("priority is not 1 to {MAX_PRIORITY}")));
        }
        let condition = condition(&raw.condition, &at)?;
        let action = action(&raw.action, &at, allowance)?;
        rules.push(Rule {
            id: raw.id,
            priority,
            action,
            condition,
        });
    }
    Ok(RuleSet { rules })
}

/// A serde error without the untrusted values it may quote.
fn shape_problem(error: &str) -> String {
    for known in [
        "unknown field",
        "missing field",
        "unknown variant",
        "invalid type",
    ] {
        if error.contains(known) {
            // Field and variant names are quoted with backticks; the names are ours or
            // short ASCII from the file, cut below.
            let cut: String = error.chars().take(160).collect();
            return cut.replace(|c: char| c.is_control(), " ");
        }
    }
    "has the wrong shape".to_string()
}

/// Refuses the fields of Chrome's rules this browser does not accept, anywhere in a
/// rule, with the reason, before the shape check would call them unknown.
fn refused_fields(value: &serde_json::Value, at: &str) -> Result<(), RuleError> {
    fn walk(value: &serde_json::Value, at: &str, path: &str) -> Result<(), RuleError> {
        if let Some(map) = value.as_object() {
            for (key, inner) in map {
                let here = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                if let Some((_, why)) = REFUSED_FIELDS.iter().find(|(name, _)| name == key) {
                    // `requestMethods` belongs in a condition only.
                    let in_condition = path == "condition";
                    if !(*key == "requestMethods" && in_condition) {
                        return Err(refuse(at, format!("{key}: {why}")));
                    }
                }
                if key.len() <= 32 && key.is_ascii() {
                    walk(inner, at, &here)?;
                }
            }
        }
        Ok(())
    }
    walk(value, at, "")
}

fn condition(raw: &raw::Condition, at: &str) -> Result<Condition, RuleError> {
    let url_filter = raw
        .url_filter
        .as_deref()
        .map(|f| UrlFilter::parse(f).map_err(|e| refuse(at, format!("urlFilter {e}"))))
        .transpose()?;
    let domains = |name: &str, list: &[String]| -> Result<Vec<String>, RuleError> {
        if list.len() > MAX_DOMAINS {
            return Err(refuse(at, format!("{name} lists more than {MAX_DOMAINS}")));
        }
        list.iter()
            .map(|d| {
                check_domain(d)
                    .map(|()| d.clone())
                    .map_err(|e| refuse(at, format!("{name}: {e}")))
            })
            .collect()
    };
    let resource_types = match &raw.resource_types {
        Some(types) if types.is_empty() => {
            return Err(refuse(at, "resourceTypes is empty; leave it out for any"));
        }
        Some(types) => types.clone(),
        None => ResourceType::ALL
            .into_iter()
            .filter(|t| *t != ResourceType::MainFrame && !raw.excluded_resource_types.contains(t))
            .collect(),
    };
    let request_methods = match &raw.request_methods {
        Some(methods) if methods.is_empty() => {
            return Err(refuse(at, "requestMethods is empty; leave it out for any"));
        }
        Some(methods) => methods
            .iter()
            .map(|m| {
                const METHODS: &[&str] = &[
                    "connect", "delete", "get", "head", "options", "patch", "post", "put",
                ];
                if METHODS.contains(&m.as_str()) {
                    Ok(m.clone())
                } else {
                    Err(refuse(
                        at,
                        "requestMethods names a method Chrome's rules do not",
                    ))
                }
            })
            .collect::<Result<_, _>>()?,
        None => Vec::new(),
    };
    Ok(Condition {
        url_filter,
        request_domains: domains("requestDomains", &raw.request_domains)?,
        excluded_request_domains: domains("excludedRequestDomains", &raw.excluded_request_domains)?,
        initiator_domains: domains("initiatorDomains", &raw.initiator_domains)?,
        excluded_initiator_domains: domains(
            "excludedInitiatorDomains",
            &raw.excluded_initiator_domains,
        )?,
        resource_types,
        excluded_resource_types: raw.excluded_resource_types.clone(),
        request_methods,
        domain_type: raw.domain_type,
    })
}

fn action(raw: &raw::Action, at: &str, allowance: &Allowance) -> Result<Action, RuleError> {
    let extra = |what: &str| refuse(at, format!("a {} action has no {what}", raw.kind));
    match raw.kind.as_str() {
        "block" | "allow" | "upgradeScheme" => {
            if raw.redirect.is_some() {
                return Err(extra("redirect"));
            }
            if raw.request_headers.is_some() {
                return Err(extra("requestHeaders"));
            }
            Ok(match raw.kind.as_str() {
                "block" => Action::Block,
                "allow" => Action::Allow,
                _ => Action::UpgradeScheme,
            })
        }
        "redirect" => {
            if raw.request_headers.is_some() {
                return Err(extra("requestHeaders"));
            }
            let Some(redirect) = &raw.redirect else {
                return Err(refuse(at, "a redirect action needs redirect.url"));
            };
            let host = redirect_host(&redirect.url).map_err(|e| refuse(at, e))?;
            let cross_site = allowance.net_hosts.contains(&host);
            if cross_site && !allowance.redirect {
                // A host it holds `net:` for, without `page.redirect`: still only a
                // redirect within the request's own site.
                return Ok(Action::Redirect {
                    url: redirect.url.clone(),
                    cross_site: false,
                });
            }
            Ok(Action::Redirect {
                url: redirect.url.clone(),
                cross_site,
            })
        }
        "modifyHeaders" => {
            if raw.redirect.is_some() {
                return Err(extra("redirect"));
            }
            let Some(headers) = raw.request_headers.as_ref().filter(|h| !h.is_empty()) else {
                return Err(refuse(at, "a modifyHeaders action needs requestHeaders"));
            };
            if headers.len() > MAX_HEADER_OPS {
                return Err(refuse(
                    at,
                    format!("requestHeaders lists more than {MAX_HEADER_OPS}"),
                ));
            }
            let request_headers = headers
                .iter()
                .map(|h| header_op(h).map_err(|e| refuse(at, format!("requestHeaders: {e}"))))
                .collect::<Result<_, _>>()?;
            Ok(Action::ModifyHeaders { request_headers })
        }
        "allowAllRequests" => Err(refuse(
            at,
            "allowAllRequests is not accepted; use allow for the requests it should exempt",
        )),
        _ => Err(refuse(
            at,
            "action type is not one of block, allow, upgradeScheme, redirect, modifyHeaders",
        )),
    }
}

/// The lowercase host of a redirect target: an `https` address without user
/// information, within [`MAX_REDIRECT_URL`].
fn redirect_host(url: &str) -> Result<String, String> {
    if url.len() > MAX_REDIRECT_URL {
        return Err(format!(
            "redirect.url is longer than {MAX_REDIRECT_URL} bytes"
        ));
    }
    // Never `http`: a redirect to it would take a page off TLS (`upgradeScheme` goes
    // the other way).
    let rest = url
        .strip_prefix("https://")
        .ok_or("redirect.url is not an https address")?;
    if url
        .bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\' || !b.is_ascii())
    {
        return Err("redirect.url has spaces, backslashes, control or non-ASCII characters".into());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("redirect.url has user information".into());
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return Err("redirect.url has a malformed port".into()),
        None => authority,
    };
    check_domain(host).map_err(|e| format!("redirect.url: {e}"))?;
    Ok(host.to_string())
}

fn header_op(raw: &raw::Header) -> Result<HeaderOp, String> {
    let header = raw.header.to_ascii_lowercase();
    let token = !header.is_empty()
        && header.len() <= 64
        && header
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !token {
        return Err("a header name is not a lowercase token of at most 64 characters".into());
    }
    match raw.operation.as_str() {
        "remove" => {
            if raw.value.is_some() {
                return Err("remove takes no value".into());
            }
            if header != "referer" && is_protected(&header) {
                return Err(format!("{header} is never changed by plugins"));
            }
            Ok(HeaderOp {
                header,
                value: None,
            })
        }
        "set" => {
            let settable = SETTABLE.contains(&header.as_str()) || header.starts_with("x-");
            if !settable || is_protected(&header) && header != "sec-gpc" {
                return Err(format!(
                    "{header} cannot be set; only {}, sec-gpc and x- headers",
                    SETTABLE.join(", ")
                ));
            }
            let Some(value) = &raw.value else {
                return Err("set needs a value".into());
            };
            let clean = value.len() <= MAX_HEADER_VALUE
                && value
                    .bytes()
                    .all(|b| (0x20..0x7f).contains(&b) || b == b'\t');
            if !clean {
                return Err(format!(
                    "a header value is longer than {MAX_HEADER_VALUE} bytes or not printable ASCII"
                ));
            }
            Ok(HeaderOp {
                header,
                value: Some(value.clone()),
            })
        }
        "append" => Err("append is not accepted; use set".into()),
        _ => Err("operation is not remove or set".into()),
    }
}

/// Headers in [`NEVER_CHANGED`] and every `sec-` header.
fn is_protected(header: &str) -> bool {
    NEVER_CHANGED.contains(&header) || header.starts_with("sec-") || header.starts_with("proxy-")
}

/// A domain of a condition or a redirect target: lowercase ASCII labels (internationalized
/// names as A-labels, `xn--`), letters, digits and hyphens, not starting or ending with a
/// hyphen, at most 253 bytes, at least one label; or an IPv4 address.
pub fn check_domain(domain: &str) -> Result<(), String> {
    if domain.is_empty() || domain.len() > 253 {
        return Err("a domain is empty or longer than 253 bytes".into());
    }
    if !domain.is_ascii() {
        return Err(
            "a domain is not ASCII; write internationalized names as A-labels (xn--)".into(),
        );
    }
    for label in domain.split('.') {
        let ok = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return Err("a domain has a label that is empty, too long, uppercase or has characters other than a-z, 0-9 and -".into());
        }
    }
    Ok(())
}

/// A `urlFilter` of Chrome's rules: `||` anchors at the host or a label boundary in
/// it, `|` at the start or the end of the address, `*` matches anything, `^` a
/// separator (anything but a letter, a digit or one of `_-.%`) or the end. Matched
/// without regard to ASCII case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlFilter {
    domain_anchor: bool,
    start_anchor: bool,
    end_anchor: bool,
    /// The pattern between the anchors, lowercase.
    body: Vec<u8>,
}

impl UrlFilter {
    /// Parses a filter: printable ASCII, at most [`MAX_URL_FILTER`] bytes, not empty,
    /// and not starting with `||*` (Chrome refuses it too).
    pub fn parse(text: &str) -> Result<UrlFilter, String> {
        if text.is_empty() || text.len() > MAX_URL_FILTER {
            return Err(format!("is empty or longer than {MAX_URL_FILTER} bytes"));
        }
        if !text.bytes().all(|b| (0x21..0x7f).contains(&b)) {
            return Err("has spaces, control or non-ASCII characters".into());
        }
        let (domain_anchor, rest) = match text.strip_prefix("||") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        if domain_anchor && rest.starts_with('*') {
            return Err("starts with ||*, which Chrome refuses; leave out the ||".into());
        }
        let (start_anchor, rest) = match (domain_anchor, rest.strip_prefix('|')) {
            (false, Some(rest)) => (true, rest),
            _ => (false, rest),
        };
        let (end_anchor, rest) = match rest.strip_suffix('|') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        if rest.contains('|') {
            return Err("has | other than as an anchor".into());
        }
        Ok(UrlFilter {
            domain_anchor,
            start_anchor,
            end_anchor,
            body: rest.to_ascii_lowercase().into_bytes(),
        })
    }

    /// Whether the filter matches `url` (lowercased by the caller), whose host starts at
    /// byte `host_start` and ends before `host_end`.
    pub fn matches(&self, url: &[u8], host_start: usize, host_end: usize) -> bool {
        if self.domain_anchor {
            // The host itself or a subdomain boundary inside it.
            let Some(host) = url.get(host_start..host_end) else {
                return false;
            };
            let starts = std::iter::once(host_start).chain(
                host.iter()
                    .enumerate()
                    .filter(|&(_, &b)| b == b'.')
                    .map(|(i, _)| host_start + i + 1),
            );
            for start in starts {
                if url
                    .get(start..)
                    .is_some_and(|rest| glob(&self.body, rest, self.end_anchor))
                {
                    return true;
                }
            }
            return false;
        }
        if self.start_anchor {
            return glob(&self.body, url, self.end_anchor);
        }
        (0..=url.len()).any(|start| {
            url.get(start..)
                .is_some_and(|rest| glob(&self.body, rest, self.end_anchor))
        })
    }
}

/// A separator for `^`.
fn separator(b: u8) -> bool {
    !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'%'))
}

/// Matches `pattern` (with `*` and `^`) at the start of `text`: the whole of `text`
/// when `to_end`, otherwise any prefix. Iterative, backtracking only to the last `*`,
/// so its time is bounded by the product of the lengths. A `^` may also match the end
/// of `text`, consuming nothing.
fn glob(pattern: &[u8], text: &[u8], to_end: bool) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    loop {
        if p == pattern.len() && (!to_end || t == text.len()) {
            return true;
        }
        if let Some(&c) = pattern.get(p) {
            if c == b'*' {
                star = Some((p, t));
                p += 1;
                continue;
            }
            if let Some(&b) = text.get(t) {
                let ok = if c == b'^' { separator(b) } else { c == b };
                if ok {
                    p += 1;
                    t += 1;
                    continue;
                }
            } else if c == b'^' {
                // The end of the address counts as a separator.
                p += 1;
                continue;
            }
        }
        match star {
            Some((sp, st)) if st < text.len() => {
                star = Some((sp, st + 1));
                p = sp + 1;
                t = st + 1;
            }
            _ => return false,
        }
    }
}

/// What the browser knows about a request when it asks for a verdict.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// The full address.
    pub url: &'a str,
    /// Lowercase host of the address.
    pub host: &'a str,
    /// Lowercase host of the document that made the request; empty for a navigation
    /// the user started.
    pub initiator_host: &'a str,
    /// Lowercase host of the tab's top-level page, for the plugins' site scopes.
    pub top_host: &'a str,
    pub resource_type: ResourceType,
    /// Lowercase.
    pub method: &'a str,
    /// The request goes to the site of the document that made it.
    pub first_party: bool,
}

/// One plugin's enabled rule sets, with the sites they apply on.
#[derive(Debug, Clone)]
pub struct PluginRules {
    pub plugin: String,
    /// `None`: every site; otherwise the top-level page's host must be one of these or
    /// under one of the `*.` ones (stored without `*.`, `true` for under).
    pub sites: Option<Vec<(String, bool)>>,
    /// Sites where cross-site redirects apply (`page.redirect`); never every site.
    pub redirect_sites: Vec<(String, bool)>,
    pub sets: Vec<RuleSet>,
}

/// What the request becomes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    pub block: bool,
    /// The new address, for an upgrade or a redirect.
    pub redirect: Option<String>,
    /// Header changes, in order; the first plugin to change a header decides it.
    pub headers: Vec<HeaderOp>,
    /// The plugins whose rules matched, for their counts (no address is kept).
    pub matched: Vec<(String, u32)>,
}

fn in_sites(host: &str, sites: &[(String, bool)]) -> bool {
    sites.iter().any(|(site, under)| {
        if *under {
            host.strip_suffix(site.as_str())
                .is_some_and(|rest| rest.ends_with('.'))
        } else {
            host == site
        }
    })
}

/// The host or a subdomain of one of `domains`.
fn in_domains(host: &str, domains: &[String]) -> bool {
    domains.iter().any(|d| {
        host == d
            || host
                .strip_suffix(d.as_str())
                .is_some_and(|rest| rest.ends_with('.'))
    })
}

impl Condition {
    fn matches(&self, request: &Request, lower: &[u8], host_range: (usize, usize)) -> bool {
        if !self.resource_types.contains(&request.resource_type)
            || self
                .excluded_resource_types
                .contains(&request.resource_type)
        {
            return false;
        }
        if !self.request_methods.is_empty()
            && !self.request_methods.iter().any(|m| m == request.method)
        {
            return false;
        }
        match self.domain_type {
            Some(DomainType::FirstParty) if !request.first_party => return false,
            Some(DomainType::ThirdParty) if request.first_party => return false,
            _ => {}
        }
        if !self.request_domains.is_empty() && !in_domains(request.host, &self.request_domains) {
            return false;
        }
        if in_domains(request.host, &self.excluded_request_domains) {
            return false;
        }
        if !self.initiator_domains.is_empty()
            && !in_domains(request.initiator_host, &self.initiator_domains)
        {
            return false;
        }
        if in_domains(request.initiator_host, &self.excluded_initiator_domains) {
            return false;
        }
        match &self.url_filter {
            Some(filter) => filter.matches(lower, host_range.0, host_range.1),
            None => true,
        }
    }
}

/// Where the host is in `url` (`scheme://[userinfo@]host[:port]...`), by byte offsets.
fn host_range(url: &[u8]) -> Option<(usize, usize)> {
    let scheme_end = url.windows(3).position(|w| w == b"://")?;
    let start = scheme_end + 3;
    let end = url
        .get(start..)?
        .iter()
        .position(|&b| matches!(b, b'/' | b'?' | b'#'))
        .map_or(url.len(), |i| start + i);
    let authority = url.get(start..end)?;
    let host_start = authority
        .iter()
        .rposition(|&b| b == b'@')
        .map_or(start, |i| start + i + 1);
    let host_end = url
        .get(host_start..end)?
        .iter()
        .position(|&b| b == b':')
        .map_or(end, |i| host_start + i);
    Some((host_start, host_end))
}

/// The verdict of every plugin's enabled rules for `request`. `same_site(a, b)` says
/// whether two hosts belong to one site (the browser's registrable-domain rule).
/// Only `http`, `https`, `ws` and `wss` requests are ever matched.
pub fn verdict<'a>(
    plugins: impl IntoIterator<Item = &'a PluginRules>,
    request: &Request,
    same_site: &dyn Fn(&str, &str) -> bool,
) -> Verdict {
    let mut out = Verdict::default();
    let lower = request.url.to_ascii_lowercase().into_bytes();
    let web = ["http://", "https://", "ws://", "wss://"]
        .iter()
        .any(|s| lower.starts_with(s.as_bytes()));
    let Some(range) = host_range(&lower).filter(|_| web) else {
        return out;
    };
    for plugin in plugins {
        if let Some(sites) = &plugin.sites
            && !in_sites(request.top_host, sites)
        {
            continue;
        }
        // The plugin's own decision: the highest priority wins; at equal priority
        // allow, then block, then upgrade, then redirect (Chrome's order).
        let rank = |a: &Action| match a {
            Action::Allow => 4,
            Action::Block => 3,
            Action::UpgradeScheme => 2,
            Action::Redirect { .. } => 1,
            Action::ModifyHeaders { .. } => 0,
        };
        let mut best: Option<&Rule> = None;
        let mut headers: Vec<&Rule> = Vec::new();
        for rule in plugin.sets.iter().flat_map(|s| &s.rules) {
            if !rule.condition.matches(request, &lower, range) {
                continue;
            }
            // A redirect that does not apply here is not a match at all.
            if let Action::Redirect { url, cross_site } = &rule.action {
                let lower_url = url.to_ascii_lowercase();
                let target =
                    host_range(lower_url.as_bytes()).and_then(|(s, e)| lower_url.get(s..e));
                let applies = match target {
                    Some(target) => {
                        if *cross_site {
                            in_sites(request.top_host, &plugin.redirect_sites)
                                || same_site(target, request.host)
                        } else {
                            same_site(target, request.host)
                        }
                    }
                    None => false,
                };
                // Never redirect a request to the address it already has.
                if !applies || url.eq_ignore_ascii_case(request.url) {
                    continue;
                }
            }
            if let Action::UpgradeScheme = rule.action
                && !(lower.starts_with(b"http://") || lower.starts_with(b"ws://"))
            {
                continue;
            }
            if matches!(rule.action, Action::ModifyHeaders { .. }) {
                headers.push(rule);
                continue;
            }
            let better = match best {
                None => true,
                Some(b) => (rule.priority, rank(&rule.action)) > (b.priority, rank(&b.action)),
            };
            if better {
                best = Some(rule);
            }
        }
        if let Some(rule) = best {
            out.matched.push((plugin.plugin.clone(), rule.id));
            match &rule.action {
                Action::Block => out.block = true,
                Action::UpgradeScheme => {
                    if out.redirect.is_none() {
                        out.redirect = Some(upgraded(request.url));
                    }
                }
                Action::Redirect { url, .. } => {
                    if out.redirect.is_none() {
                        out.redirect = Some(url.clone());
                    }
                }
                Action::Allow | Action::ModifyHeaders { .. } => {}
            }
        }
        // Header changes apply unless an allow of higher or equal priority matched.
        let floor = match best {
            Some(rule) if rule.action == Action::Allow => Some(rule.priority),
            _ => None,
        };
        for rule in headers {
            if floor.is_some_and(|f| rule.priority <= f) {
                continue;
            }
            out.matched.push((plugin.plugin.clone(), rule.id));
            if let Action::ModifyHeaders { request_headers } = &rule.action {
                for op in request_headers {
                    if !out.headers.iter().any(|h| h.header == op.header) {
                        out.headers.push(op.clone());
                    }
                }
            }
        }
    }
    if out.block {
        out.redirect = None;
        out.headers.clear();
    }
    out
}

/// `url` with `http` turned into `https` (and `ws` into `wss`).
fn upgraded(url: &str) -> String {
    for (from, to) in [("http://", "https://"), ("ws://", "wss://")] {
        if let Some((scheme, rest)) = url.split_at_checked(from.len())
            && scheme.eq_ignore_ascii_case(from)
        {
            return format!("{to}{rest}");
        }
    }
    url.to_string()
}

#[cfg(test)]
mod tests;
