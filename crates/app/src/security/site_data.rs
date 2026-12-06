//! The sites a session keeps data for, as the "Sites" settings show them: every site
//! with cookies, storage or remembered permissions, grouped by registrable domain, and
//! one site in detail (its cookies, each origin's storage and permissions).
//!
//! Design constraints:
//! - Never a cookie value. What is gathered is [`CookieFields`] (which has no value)
//!   and the cookie's last access; the UI page gets names and attributes only, like the
//!   lock card (`cookies`).
//! - Chromium has no API that lists the origins a context stores data for (neither CEF
//!   nor DevTools; `docs/spikes/site-data-sealing.md`). Storage is measured per origin
//!   with `Storage.getUsageAndQuota`, for the origins the browser can name: cookie hosts,
//!   remembered permissions, open tabs, pages visited, and, for contexts on disk, the
//!   buckets of Chromium's quota database ([`parse_storage_key`]) and its IndexedDB
//!   directories ([`indexeddb_origin`]). A site whose only data is local storage under
//!   an origin none of these name is not listed: local storage has no bucket and
//!   Chromium does not report its size.
//! - Permissions are remembered per origin, never per site
//!   (`docs/adr/0038-remembered-site-permissions.md`): the detail lists each origin
//!   with its own answers, so a choice made in the list never grants more than the
//!   origin it names.
//! - Private sessions are never listed: their sites leave no trace in the settings, and
//!   their data ends with the session (the lock card of a private tab shows and clears
//!   it). Protected containers are listed only while their context is open; a locked
//!   one's cookies and site data are sealed and are never read here
//!   (`docs/adr/0026-sealed-site-data-of-protected-containers.md`).
//! - Pure: CEF, DevTools and the disk are at the edge (`shell::sites`), so grouping,
//!   merging and the permission rules are tested here with hostile input.

use crate::security::cookies::{self, CookieFields, CookieList};
use crate::security::permissions::{self, Permission};
use crate::security::sitecard::{self, StorageType, StorageUse};
use crate::security::sites;
use crate::workspace::session::{Container, ContainerId, Protection, Session};
use crate::workspace::spaces::Color;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Most cookies read from one context's jar; the rest are not listed.
pub const MAX_COOKIES_READ: usize = 20_000;

/// Most origins measured in one listing. Each costs one DevTools call.
pub const MAX_ORIGINS: usize = 2_000;

/// Longest host accepted, in bytes (a DNS name has at most 253).
const MAX_HOST: usize = 253;

/// A context whose sites can be listed, as commands name it. Private sessions have no
/// variant: they are never listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SiteContext {
    /// The profile's own session.
    Default,
    Container {
        id: ContainerId,
    },
}

impl SiteContext {
    pub fn session(self) -> Session {
        match self {
            SiteContext::Default => Session::Default,
            SiteContext::Container { id } => Session::Container { id },
        }
    }

    /// The context of `session`; `None` for a private session.
    pub fn of(session: Session) -> Option<SiteContext> {
        match session {
            Session::Default => Some(SiteContext::Default),
            Session::Container { id } => Some(SiteContext::Container { id }),
            Session::Private { .. } => None,
        }
    }
}

/// Whether a context's sites can be read now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum ContextState {
    /// Its context is open: its sites are listed.
    Open,
    /// A plain container whose context is not open yet; listing it opens it.
    Closed,
    /// A protected container that is locked or has no open tab: its cookies and site
    /// data are sealed (or gone, for those kept in memory only) and are not read.
    Sealed,
}

/// A context in the list the settings choose from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct ListedContext {
    pub context: SiteContext,
    pub name: String,
    pub color: Option<Color>,
    pub protection: Option<Protection>,
    pub state: ContextState,
}

/// The contexts the settings list, the profile's own first: every container, in the
/// profile's order. `open` says whether a session's context is open and ready. Private
/// sessions are not among them.
pub fn listed_contexts(
    containers: &[Container],
    open: impl Fn(Session) -> bool,
) -> Vec<ListedContext> {
    let mut listed = vec![ListedContext {
        context: SiteContext::Default,
        name: "This profile".to_string(),
        color: None,
        protection: None,
        state: ContextState::Open,
    }];
    for c in containers {
        let session = Session::Container { id: c.id };
        let state = match (open(session), c.protection()) {
            (true, _) => ContextState::Open,
            (false, None) => ContextState::Closed,
            (false, Some(_)) => ContextState::Sealed,
        };
        listed.push(ListedContext {
            context: SiteContext::Container { id: c.id },
            name: c.name.clone(),
            color: Some(c.color),
            protection: c.protection(),
            state,
        });
    }
    listed
}

/// The site of `host` (a cookie's domain or an origin's host): its registrable domain
/// under the public suffix list, lower case and in ASCII (punycode) form; an IP address
/// and a single label (`localhost`) are their own site. A cookie domain's leading dot
/// and a trailing dot are ignored. `None` for what is not a host name.
pub fn site_of_host(host: &str) -> Option<String> {
    let host = host.strip_prefix('.').unwrap_or(host);
    let host = host.trim_end_matches('.');
    if host.is_empty() || host.len() > MAX_HOST {
        return None;
    }
    // Anything that would end the host in an address, or that no host name has.
    if host.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#' | '@' | '\\' | '%')
    }) {
        return None;
    }
    if host.starts_with('[') {
        let v6 = host.strip_prefix('[')?.strip_suffix(']')?;
        return v6
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|ip| format!("[{ip}]"));
    }
    if host.contains(':') {
        // An IPv6 address without brackets, as cookie domains give it, or a host with a
        // port, which no cookie domain or origin host has.
        return host
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|ip| format!("[{ip}]"));
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return Some(ip.to_string());
    }
    sites::site_of(&format!("https://{host}/"))
}

/// The host of an http or https origin, as [`permissions::site_origin`] keeps it.
fn origin_host(origin: &str) -> Option<String> {
    let address = sitecard::site_address(origin)?;
    address.origin.as_ref()?;
    Some(address.host)
}

/// The site of an http or https origin.
pub fn site_of_origin(origin: &str) -> Option<String> {
    site_of_host(&origin_host(origin)?)
}

/// The origin named by a directory of Chromium's IndexedDB folder
/// (`https_example.org_0.indexeddb.leveldb`: scheme, host and port, 0 for the default
/// one). The names are read from the profile, where other programs can write: anything
/// that is not exactly that form, for http or https, is ignored. IPv6 hosts are
/// ignored too (their colons are escaped ambiguously).
pub fn indexeddb_origin(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".indexeddb.leveldb")?;
    let (scheme, rest) = stem.split_once('_')?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let (host, port) = rest.rsplit_once('_')?;
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        || port.is_empty()
        || port.len() > 5
        || !port.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    let origin = if port == 0 {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{port}")
    };
    permissions::site_origin(&origin)
}

/// Seconds between 1601-01-01 (the epoch of Chromium's `base::Time`) and 1970-01-01.
const WINDOWS_TO_UNIX_SECONDS: i64 = 11_644_473_600;

/// A bucket of Chromium's quota database (`WebStorage/QuotaManager`, table `buckets`):
/// every storage key that keeps IndexedDB, Cache Storage, service workers or private
/// files has one. Local storage has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    /// The storage key as Chromium wrote it; passed back only to
    /// `Storage.clearDataForStorageKey`, and only once [`parse_storage_key`] read it.
    pub key: String,
    /// The origin whose storage it is.
    pub origin: String,
    /// The site it was stored under when the origin was embedded in another site's
    /// page (third-party storage, partitioned by top-level site).
    pub top_level_site: Option<String>,
    /// When it was last used, in Unix seconds.
    pub last_used: Option<i64>,
}

/// Reads a storage key of the quota database: `https://a.test/` for an origin's own
/// storage, `https://a.test/^0https://b.test` for its storage while embedded in
/// `b.test` (Chromium's `StorageKey::Serialize`). Keys with a nonce (an opaque
/// partition: `^1`, `^2`) or anything else are ignored. The database is in the profile,
/// where other programs can write: every part is checked.
pub fn parse_storage_key(key: &str) -> Option<(String, Option<String>)> {
    if key.len() > permissions::MAX_ORIGIN_LEN * 2 {
        return None;
    }
    let (origin, rest) = key
        .split_once('^')
        .map_or((key, None), |(o, r)| (o, Some(r)));
    let origin = origin.strip_suffix('/')?;
    let origin = permissions::site_origin(origin)?;
    let top_level_site = match rest {
        None => None,
        Some(rest) => {
            let mut top = None;
            for part in rest.split('^') {
                let (tag, value) = part.split_at_checked(1)?;
                match tag {
                    "0" => top = Some(site_of_origin(value)?),
                    // The cross-site ancestor bit: still the origin's own storage when
                    // no top-level site is named.
                    "3" if matches!(value, "0" | "1") => {}
                    _ => return None,
                }
            }
            top
        }
    };
    Some((origin, top_level_site))
}

/// A bucket's time (`last_accessed`, microseconds since 1601) in Unix seconds; `None`
/// for a time before 1970 or out of range.
pub fn bucket_time(micros: i64) -> Option<i64> {
    let seconds = micros
        .checked_div(1_000_000)?
        .checked_sub(WINDOWS_TO_UNIX_SECONDS)?;
    (seconds > 0).then_some(seconds)
}

/// The origins a cookie host may keep storage under: its https and http origins on the
/// default ports.
pub fn cookie_host_origins(domain: &str) -> Vec<String> {
    let host = domain.strip_prefix('.').unwrap_or(domain);
    ["https", "http"]
        .iter()
        .filter_map(|scheme| permissions::site_origin(&format!("{scheme}://{host}")))
        .collect()
}

/// The origins to measure, each once and in a stable order, at most [`MAX_ORIGINS`]:
/// those of `named` first (remembered, open, visited, found on disk), then those of the
/// cookie hosts. Returns them and how many were left out.
pub fn origins_to_measure<'a>(
    named: impl IntoIterator<Item = &'a str>,
    cookies: &[CookieRecord],
) -> (Vec<String>, usize) {
    let mut seen = BTreeSet::new();
    let mut list = Vec::new();
    let from_cookies = cookies
        .iter()
        .flat_map(|c| cookie_host_origins(&c.fields.domain));
    let named = named
        .into_iter()
        .filter_map(permissions::site_origin)
        .chain(from_cookies);
    let mut left_out = 0;
    for origin in named {
        if !seen.insert(origin.clone()) {
            continue;
        }
        if list.len() < MAX_ORIGINS {
            list.push(origin);
        } else {
            left_out += 1;
        }
    }
    (list, left_out)
}

/// A cookie as the jar gave it: its fields (no value) and when it was last sent or
/// read, in Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieRecord {
    pub fields: CookieFields,
    pub last_access: Option<i64>,
}

/// Everything read about one context.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gathered {
    pub cookies: Vec<CookieRecord>,
    /// Storage use by origin; origins that use nothing are left out.
    pub storage: BTreeMap<String, StorageUse>,
    /// The remembered answers: origin, permission, allowed.
    pub remembered: Vec<(String, Permission, bool)>,
    /// Origins the context's tabs show, once per tab.
    pub open: Vec<String>,
    /// The buckets of Chromium's quota database, for contexts on disk.
    pub buckets: Vec<Bucket>,
}

/// One site in the list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct SiteSummary {
    /// The registrable domain, in ASCII.
    pub site: String,
    pub cookies: u32,
    /// Storage use over the site's origins, in bytes.
    pub bytes: f64,
    /// The storage types in use, in [`StorageType::ALL`] order.
    pub kinds: Vec<StorageType>,
    /// Remembered permission answers.
    pub permissions: u32,
    /// The latest use of the site's cookies or storage, in Unix seconds.
    #[cfg_attr(test, ts(type = "number | null"))]
    pub last_used: Option<i64>,
    /// Tabs of the context showing the site.
    pub open_tabs: u32,
}

/// The sites of `g` that have cookies, storage or remembered answers, by name. A site
/// that is only open in a tab is not listed.
pub fn summarize(g: &Gathered) -> Vec<SiteSummary> {
    let mut by_site: BTreeMap<String, SiteSummary> = BTreeMap::new();
    for c in &g.cookies {
        let Some(site) = site_of_host(&c.fields.domain) else {
            continue;
        };
        let s = summary(&mut by_site, site);
        s.cookies = s.cookies.saturating_add(1);
        s.last_used = s.last_used.max(c.last_access);
    }
    for (origin, used) in &g.storage {
        let Some(site) = site_of_origin(origin) else {
            continue;
        };
        if used.bytes <= 0.0 && used.parts.is_empty() {
            continue;
        }
        let s = summary(&mut by_site, site);
        s.bytes += used.bytes;
        for part in &used.parts {
            if !s.kinds.contains(&part.storage_type) {
                s.kinds.push(part.storage_type);
            }
        }
    }
    for (origin, _, _) in &g.remembered {
        let Some(site) = site_of_origin(origin) else {
            continue;
        };
        let s = summary(&mut by_site, site);
        s.permissions = s.permissions.saturating_add(1);
    }
    // A bucket says when its storage was last used; only listed sites get the date.
    for b in g.buckets.iter().filter(|b| b.top_level_site.is_none()) {
        if let Some(s) = site_of_origin(&b.origin).and_then(|site| by_site.get_mut(&site)) {
            s.last_used = s.last_used.max(b.last_used);
        }
    }
    for origin in &g.open {
        if let Some(s) = site_of_origin(origin).and_then(|site| by_site.get_mut(&site)) {
            s.open_tabs = s.open_tabs.saturating_add(1);
        }
    }
    let mut list: Vec<SiteSummary> = by_site.into_values().collect();
    for s in &mut list {
        s.kinds
            .sort_by_key(|k| StorageType::ALL.iter().position(|t| t == k));
    }
    list
}

fn summary(by_site: &mut BTreeMap<String, SiteSummary>, site: String) -> &mut SiteSummary {
    by_site.entry(site.clone()).or_insert_with(|| SiteSummary {
        site,
        cookies: 0,
        bytes: 0.0,
        kinds: Vec::new(),
        permissions: 0,
        last_used: None,
        open_tabs: 0,
    })
}

/// What a permission is called in the settings.
pub fn permission_name(p: Permission) -> &'static str {
    match p {
        Permission::Camera => "Camera",
        Permission::Microphone => "Microphone",
        Permission::Screen => "Screen sharing",
        Permission::SystemAudio => "System audio",
        Permission::Location => "Location",
        Permission::Notifications => "Notifications",
        Permission::Clipboard => "Clipboard",
        Permission::MultipleDownloads => "Automatic downloads",
        Permission::PointerLock => "Pointer lock",
        Permission::Popups => "Pop-ups",
    }
}

/// The permissions that can be blocked for every site at once. Pop-ups are blocked by
/// default already (a notice offers to open them, `docs/adr/0040-blocked-popup-notice.md`)
/// and location can never be allowed ([`Permission::unavailable`]).
pub const DEFAULTABLE: [Permission; 8] = [
    Permission::Camera,
    Permission::Microphone,
    Permission::Screen,
    Permission::SystemAudio,
    Permission::Notifications,
    Permission::Clipboard,
    Permission::MultipleDownloads,
    Permission::PointerLock,
];

/// The answer a site gets for a permission without being asked again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    /// Nothing remembered: the site is asked (or blocked, when the default says so).
    Ask,
    Allow,
    Block,
}

/// One permission of an origin, as the detail shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct PermissionRow {
    pub permission: Permission,
    pub name: &'static str,
    pub state: PermissionState,
    /// The user blocked this permission for every site: "Ask" blocks without asking.
    pub blocked_by_default: bool,
    /// Why it cannot be chosen for a site, when it cannot: it is asked every time or
    /// cannot be provided at all.
    pub fixed: Option<&'static str>,
}

/// Why a permission's answer is never kept for a site, in the settings' words; `None`
/// for those it can be.
pub fn fixed_reason(p: Permission) -> Option<&'static str> {
    if p.unavailable().is_some() {
        return Some("Never allowed: this browser has no location service");
    }
    if p.rememberable() {
        return None;
    }
    Some(match p {
        Permission::Screen | Permission::SystemAudio => {
            "Asked every time: a grant to capture the screen is never kept"
        }
        _ => "Asked every time",
    })
}

/// The rows of an origin: every permission in [`Permission::ALL`] order, with the
/// answers remembered for it (`remembered`: permission, allowed) and the permissions
/// the user blocks for every site.
pub fn permission_rows(
    remembered: &[(Permission, bool)],
    blocked: &[Permission],
) -> Vec<PermissionRow> {
    Permission::ALL
        .iter()
        .map(|&p| {
            let fixed = fixed_reason(p);
            let state = match remembered.iter().find(|(r, _)| *r == p) {
                Some((_, true)) if fixed.is_none() => PermissionState::Allow,
                Some((_, false)) if fixed.is_none() => PermissionState::Block,
                _ => PermissionState::Ask,
            };
            PermissionRow {
                permission: p,
                name: permission_name(p),
                state,
                blocked_by_default: blocked.contains(&p) && DEFAULTABLE.contains(&p),
                fixed,
            }
        })
        .collect()
}

/// What choosing `wanted` for a permission remembered as `current` (allowed or not)
/// does to the remembered answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Remember(bool),
    Forget,
    Nothing,
}

/// The change from `current` to `wanted` for `permission`; refused for a permission
/// whose answer is never kept.
pub fn change(
    permission: Permission,
    current: Option<bool>,
    wanted: PermissionState,
) -> Result<Change, String> {
    if let Some(why) = fixed_reason(permission) {
        return Err(format!("{}: {why}", permission_name(permission)));
    }
    Ok(match (current, wanted) {
        (None, PermissionState::Ask) => Change::Nothing,
        (Some(_), PermissionState::Ask) => Change::Forget,
        (Some(true), PermissionState::Allow) | (Some(false), PermissionState::Block) => {
            Change::Nothing
        }
        (_, PermissionState::Allow) => Change::Remember(true),
        (_, PermissionState::Block) => Change::Remember(false),
    })
}

/// Whether the permissions the user blocks for every site deny a request for
/// `requested` without asking: one of them is blocked.
pub fn blocked_by_default(blocked: &[Permission], requested: &[Permission]) -> bool {
    requested
        .iter()
        .any(|p| DEFAULTABLE.contains(p) && blocked.contains(p))
}

/// The permissions blocked for every site as kept in `settings.json`: only those in
/// [`DEFAULTABLE`], each once, in that order. Unknown names are dropped where the
/// settings are read; this drops the rest.
pub fn sanitized_blocked(blocked: &[Permission]) -> Vec<Permission> {
    DEFAULTABLE
        .iter()
        .copied()
        .filter(|p| blocked.contains(p))
        .collect()
}

/// The permissions blocked for every site, from their names in `settings.json`
/// (`"camera"`), with a warning for each name dropped: unknown, repeated, or one that
/// cannot be blocked for every site. A name dropped only makes the browser ask where
/// it would have blocked, never allow.
pub fn blocked_from_names(names: &[String]) -> (Vec<Permission>, Vec<String>) {
    let mut blocked = Vec::new();
    let mut warnings = Vec::new();
    for name in names {
        let shown: String = name.chars().take(40).collect();
        match serde_json::from_value::<Permission>(serde_json::Value::String(name.clone())) {
            Ok(p) if !DEFAULTABLE.contains(&p) => warnings.push(format!(
                "ignoring the permission {shown:?} blocked for every site: it cannot be"
            )),
            Ok(p) if blocked.contains(&p) => {}
            Ok(p) => blocked.push(p),
            Err(_) => warnings.push(format!(
                "ignoring the permission {shown:?} blocked for every site: it is not one this browser knows"
            )),
        }
    }
    (sanitized_blocked(&blocked), warnings)
}

/// The names `settings.json` keeps the permissions blocked for every site under.
pub fn blocked_names(blocked: &[Permission]) -> Vec<String> {
    sanitized_blocked(blocked)
        .iter()
        .filter_map(|p| serde_json::to_value(p).ok()?.as_str().map(str::to_string))
        .collect()
}

/// One origin of a site in the detail.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct OriginDetail {
    pub origin: String,
    /// What it stores; `None` when nothing could be measured.
    pub storage: Option<StorageUse>,
    pub permissions: Vec<PermissionRow>,
    /// Tabs of the context showing it.
    pub open_tabs: u32,
}

/// One site in detail.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct SiteDetail {
    pub site: String,
    /// Its cookies by name; entry `i` names cookie `i` of the list kept for deletion.
    pub cookies: CookieList,
    pub origins: Vec<OriginDetail>,
    /// Tabs of the context showing the site.
    pub open_tabs: u32,
}

/// The origins of `site` the detail lists: those with storage, remembered answers or an
/// open tab, in order; and the site's own https origin when it is a domain, so that a
/// permission can be chosen for it before it is visited.
pub fn site_origins(g: &Gathered, site: &str) -> Vec<String> {
    let mut origins = BTreeSet::new();
    let mine = |o: &str| site_of_origin(o).as_deref() == Some(site);
    origins.extend(g.storage.keys().filter(|o| mine(o)).cloned());
    origins.extend(
        g.remembered
            .iter()
            .filter(|(o, _, _)| mine(o))
            .map(|(o, _, _)| o.clone()),
    );
    origins.extend(g.open.iter().filter(|o| mine(o)).cloned());
    let is_domain = !site.starts_with('[') && site.parse::<std::net::Ipv4Addr>().is_err();
    if is_domain && let Some(own) = permissions::site_origin(&format!("https://{site}")) {
        origins.insert(own);
    }
    origins.into_iter().collect()
}

/// The detail of `site` in `g`, and the cookies it lists (entry `i` of its cookie list
/// is entry `i` here), which is how a cookie is chosen for deletion. `blocked` are the
/// permissions blocked for every site. `None` when `g` has nothing of `site`.
pub fn detail(
    g: &Gathered,
    site: &str,
    blocked: &[Permission],
) -> Option<(SiteDetail, Vec<CookieFields>)> {
    let mut fields: Vec<CookieFields> = g
        .cookies
        .iter()
        .filter(|c| site_of_host(&c.fields.domain).as_deref() == Some(site))
        .map(|c| c.fields.clone())
        .collect();
    let origins = site_origins(g, site);
    let has_data = !fields.is_empty()
        || origins
            .iter()
            .any(|o| g.storage.contains_key(o) || g.remembered.iter().any(|(r, _, _)| r == o));
    if !has_data {
        return None;
    }
    let cookies = cookies::list(&mut fields);
    let origins = origins
        .into_iter()
        .map(|origin| {
            let remembered: Vec<(Permission, bool)> = g
                .remembered
                .iter()
                .filter(|(o, _, _)| *o == origin)
                .map(|(_, p, allowed)| (*p, *allowed))
                .collect();
            OriginDetail {
                storage: g.storage.get(&origin).cloned(),
                permissions: permission_rows(&remembered, blocked),
                open_tabs: u32::try_from(g.open.iter().filter(|o| **o == origin).count())
                    .unwrap_or(u32::MAX),
                origin,
            }
        })
        .collect::<Vec<_>>();
    let open_tabs = u32::try_from(
        g.open
            .iter()
            .filter(|o| site_of_origin(o).as_deref() == Some(site))
            .count(),
    )
    .unwrap_or(u32::MAX);
    Some((
        SiteDetail {
            site: site.to_string(),
            cookies,
            origins,
            open_tabs,
        },
        fields,
    ))
}

/// Whether a cookie of `domain` belongs to `site` (deleting a site's cookies deletes
/// these).
pub fn cookie_of_site(domain: &str, site: &str) -> bool {
    site_of_host(domain).as_deref() == Some(site)
}

/// The partitioned storage keys clearing `site` clears: the site's storage while
/// embedded in other sites, and other sites' storage while embedded in it.
pub fn keys_to_clear(g: &Gathered, site: &str) -> Vec<String> {
    g.buckets
        .iter()
        .filter(|b| {
            b.top_level_site.as_deref().is_some_and(|top| {
                top == site || site_of_origin(&b.origin).as_deref() == Some(site)
            })
        })
        .map(|b| b.key.clone())
        .collect()
}

/// The origins whose storage clearing `site` clears: the measured or named ones of the
/// site, and the https and http origins of every host its cookies name.
pub fn origins_to_clear(g: &Gathered, site: &str) -> Vec<String> {
    let mut origins: BTreeSet<String> = site_origins(g, site).into_iter().collect();
    for c in &g.cookies {
        if cookie_of_site(&c.fields.domain, site) {
            origins.extend(cookie_host_origins(&c.fields.domain));
        }
    }
    origins.into_iter().collect()
}

#[cfg(test)]
mod tests;
