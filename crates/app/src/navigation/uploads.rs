//! The upload menu's decisions (`shell::upload_menu`): which files a page's chooser
//! accepts, which recent downloads the menu offers, and which links the browser fetches
//! for a page and under which name it hands the file over, and which of the user's
//! files on the sync connection's storage it shows and hands over (ADR 0057).
//!
//! A page's `accept` list is a hint in HTML, which the system's chooser shows as a
//! filter with "All files" beside it. The menu is stricter: it offers only downloads the
//! page accepts and refuses a fetched file it does not, so that nothing the page did not
//! ask for reaches it without the user choosing it in the system's chooser. Everything
//! here is pure; the menu does the I/O.

use crate::syncing::storage::Entry;
use crate::ui::surface::Area;
use crate::workspace::session::Session;
use std::fmt;
use std::path::{Path, PathBuf};

/// How many recent downloads the menu offers.
pub const RECENT_DOWNLOADS: usize = 4;

/// The largest file fetched from a link, in bytes.
pub const MAX_LINK_BYTES: u64 = 100 * 1024 * 1024;

/// Redirects followed for a link; each must stay `https`.
pub const MAX_LINK_REDIRECTS: usize = 5;

/// The longest link accepted, in bytes.
const MAX_LINK_LENGTH: usize = 2048;

/// One entry of a page's `accept` list: a MIME type (`image/*`, `text/plain`) with the
/// extensions Chromium expands it to, or an extension (`.png`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Filter {
    mime: Option<String>,
    /// Lower-case, each with its leading dot.
    extensions: Vec<String>,
}

/// What a page's chooser accepts. Empty: anything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Accept {
    filters: Vec<Filter>,
}

impl Accept {
    /// Builds the accepted types from CEF's lists: `accept` holds lower-cased MIME types
    /// and extensions, `extensions` per entry the MIME type's `;`-separated extensions.
    /// Entries that are neither a MIME type nor an extension are left out.
    pub fn new(accept: &[String], extensions: &[String]) -> Accept {
        let mut filters = Vec::new();
        for (i, entry) in accept.iter().enumerate() {
            let entry = entry.trim().to_ascii_lowercase();
            if let Some(extension) = clean_extension(&entry) {
                filters.push(Filter {
                    mime: None,
                    extensions: vec![extension],
                });
            } else if is_mime_pattern(&entry) {
                let expanded = extensions.get(i).map(String::as_str).unwrap_or_default();
                filters.push(Filter {
                    mime: Some(entry),
                    extensions: expanded
                        .split(';')
                        .filter_map(|e| clean_extension(&e.trim().to_ascii_lowercase()))
                        .collect(),
                });
            }
        }
        Accept { filters }
    }

    /// Whether the page accepts any file.
    pub fn any(&self) -> bool {
        self.filters.is_empty()
    }

    /// Whether the page accepts a file named `name` (by its extension, in any case) or
    /// of type `mime` (a MIME type, parameters allowed).
    pub fn accepts(&self, name: &str, mime: Option<&str>) -> bool {
        if self.any() {
            return true;
        }
        let name = name.to_lowercase();
        self.filters.iter().any(|f| {
            f.extensions.iter().any(|e| has_extension(&name, e))
                || f.mime
                    .as_deref()
                    .zip(mime)
                    .is_some_and(|(pattern, mime)| mime_matches(pattern, mime))
        })
    }

    /// The extension to give a file of type `mime` so that the page sees that type:
    /// Chromium derives a file's type from its extension. The first extension of the
    /// first accepted MIME type that matches; `None` when none does.
    pub fn extension_for(&self, mime: &str) -> Option<&str> {
        self.filters
            .iter()
            .filter(|f| f.mime.as_deref().is_some_and(|p| mime_matches(p, mime)))
            .find_map(|f| f.extensions.first())
            .map(String::as_str)
    }

    /// The accepted types as the page wrote them, for the menu to show.
    pub fn labels(&self) -> Vec<String> {
        self.filters
            .iter()
            .map(|f| f.mime.clone().unwrap_or_else(|| f.extensions.join(", ")))
            .collect()
    }
}

/// `ext` (lower case) as `.ext`, if it is an extension: a dot, then letters, digits,
/// `.`, `-`, `_` or `+`.
fn clean_extension(ext: &str) -> Option<String> {
    let bare = ext.strip_prefix('.')?;
    let allowed = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '+');
    (!bare.is_empty() && bare.chars().all(allowed)).then(|| ext.to_string())
}

/// Whether `entry` is a MIME type or a `type/*` pattern.
fn is_mime_pattern(entry: &str) -> bool {
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    match entry.split_once('/') {
        Some((kind, "*")) => token(kind),
        Some((kind, sub)) => token(kind) && token(sub),
        None => false,
    }
}

/// Whether lower-case file name `name` ends in extension `ext` (with its dot), with a
/// non-empty name before it.
fn has_extension(name: &str, ext: &str) -> bool {
    name.len() > ext.len() && name.ends_with(ext)
}

/// Whether MIME type `mime` (any case, parameters allowed) matches `pattern`: the same
/// type, `type/*` for any subtype of `type`, or `*/*`.
pub fn mime_matches(pattern: &str, mime: &str) -> bool {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let pattern = pattern.trim().to_ascii_lowercase();
    let Some((kind, _)) = mime.split_once('/') else {
        return false;
    };
    match pattern.split_once('/') {
        Some(("*", "*")) => true,
        Some((p_kind, "*")) => p_kind == kind,
        _ => pattern == mime,
    }
}

/// A finished download the menu may offer, as the downloads list holds it.
pub struct Finished<'a> {
    pub id: u32,
    pub name: &'a str,
    pub path: &'a Path,
    /// The session of the tab it came from; `None`: not known.
    pub session: Option<Session>,
}

/// The downloads the menu offers a tab of `session`, newest first: at most
/// [`RECENT_DOWNLOADS`] of `finished` (oldest first) that came from that very session,
/// that the page accepts and whose file still `exists`. A private session's downloads
/// are offered only to its own tabs, and other sessions' never to it; a download of an
/// unknown session is never offered.
pub fn recent_downloads(
    finished: &[Finished],
    session: Session,
    accept: &Accept,
    exists: impl Fn(&Path) -> bool,
) -> Vec<(u32, PathBuf)> {
    finished
        .iter()
        .rev()
        .filter(|f| f.session == Some(session) && accept.accepts(f.name, None))
        .filter(|f| exists(f.path))
        .take(RECENT_DOWNLOADS)
        .map(|f| (f.id, f.path.to_path_buf()))
        .collect()
}

/// Why a link is not fetched, or why its file is not handed to the page. The text is
/// shown in the menu; it never repeats the address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkProblem {
    Empty,
    TooLong,
    /// Not `https`, at the start or at a redirect.
    NotHttps,
    /// Not an address the browser can read without guessing.
    Invalid,
    Credentials,
    /// This computer or the local network (`is_local_host`), at the start or at a
    /// redirect: the page would get what only the user's network can reach.
    LocalNetwork,
    TooManyRedirects,
    /// The server says the file is larger than [`MAX_LINK_BYTES`], or it grew past it.
    TooLarge,
    /// The page does not accept the file's type; the accepted types.
    NotAccepted(Vec<String>),
    /// The server answered with an error status.
    Status(i32),
    /// The request failed: the network error, or why.
    Failed(String),
}

impl fmt::Display for LinkProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Type or paste a link to a file"),
            Self::TooLong => f.write_str("The link is too long"),
            Self::NotHttps => f.write_str("Only https links can be used"),
            Self::Invalid => f.write_str("This is not a link the browser can use"),
            Self::Credentials => f.write_str("Links with a user name or password cannot be used"),
            Self::LocalNetwork => {
                f.write_str("Links to this computer or the local network cannot be used")
            }
            Self::TooManyRedirects => f.write_str("The link redirects too many times"),
            Self::TooLarge => write!(
                f,
                "The file is larger than {} MB",
                MAX_LINK_BYTES / (1024 * 1024)
            ),
            Self::NotAccepted(types) => write!(f, "The page accepts only {}", types.join(", ")),
            Self::Status(code) => write!(f, "The server answered with error {code}"),
            Self::Failed(why) => write!(f, "The file could not be fetched: {why}"),
        }
    }
}

/// Most entries of a folder on remote storage the menu lists; the others are counted.
pub const MAX_REMOTE_ROWS: usize = 500;

/// A folder of the user's files on remote storage as the menu lists it: its folders,
/// then the files the page accepts, each sorted by name in any case, without hidden
/// entries (a name starting with a dot), at most [`MAX_REMOTE_ROWS`]; and how many
/// shown entries were left out past that.
pub fn remote_rows(entries: Vec<Entry>, accept: &Accept) -> (Vec<Entry>, usize) {
    let mut rows: Vec<Entry> = entries
        .into_iter()
        .filter(|e| !e.name.starts_with('.'))
        .filter(|e| e.directory || accept.accepts(&e.name, None))
        .collect();
    rows.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    let more = rows.len().saturating_sub(MAX_REMOTE_ROWS);
    rows.truncate(MAX_REMOTE_ROWS);
    (rows, more)
}

/// The name a file of the user's remote storage is handed to the page under, or why
/// it is not: the remote name made one safe file name (`downloads::sanitize`), which
/// the page must accept, of at most [`MAX_LINK_BYTES`] when its size is known (the
/// copy stops there too).
pub fn remote_choice(entry: &Entry, accept: &Accept) -> Result<String, LinkProblem> {
    if entry.directory {
        return Err(LinkProblem::Invalid);
    }
    if entry.size.is_some_and(|size| size > MAX_LINK_BYTES) {
        return Err(LinkProblem::TooLarge);
    }
    let name = super::downloads::sanitize(&entry.name);
    if !accept.accepts(&name, None) {
        return Err(LinkProblem::NotAccepted(accept.labels()));
    }
    Ok(name)
}

/// The address to fetch for what the user typed: `https` only, with a host, no user
/// name or password, printable ASCII. The scheme and host may be in any case.
pub fn check_link(input: &str) -> Result<String, LinkProblem> {
    let input = input.trim();
    if input.is_empty() {
        return Err(LinkProblem::Empty);
    }
    if input.len() > MAX_LINK_LENGTH {
        return Err(LinkProblem::TooLong);
    }
    // Scheme and host in lower case, as the strict parser wants them; the path keeps
    // its case.
    let (scheme, rest) = input.split_once("://").ok_or(LinkProblem::Invalid)?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let link = format!(
        "{}://{}{}",
        scheme.to_ascii_lowercase(),
        rest[..authority_end].to_ascii_lowercase(),
        &rest[authority_end..]
    );
    let parsed = ipc::url::parse_web_url(&link).map_err(|e| match e {
        ipc::url::UrlProblem::Credentials => LinkProblem::Credentials,
        ipc::url::UrlProblem::TooLong => LinkProblem::TooLong,
        ipc::url::UrlProblem::Scheme => LinkProblem::NotHttps,
        _ => LinkProblem::Invalid,
    })?;
    if parsed.scheme != "https" {
        return Err(LinkProblem::NotHttps);
    }
    if is_local_host(parsed.host, parsed.host_is_ip()) {
        return Err(LinkProblem::LocalNetwork);
    }
    Ok(link)
}

/// Host-name suffixes that name this computer or the local network: `.localhost`
/// (RFC 6761), `.local` (multicast DNS, RFC 6762), `.home.arpa` (RFC 8375),
/// `.internal` (reserved for private use by ICANN) and `.lan` (common on home routers).
const LOCAL_SUFFIXES: &[&str] = &[".localhost", ".local", ".home.arpa", ".internal", ".lan"];

/// Whether `host` (lower case, as `parse_web_url` accepted it) names this computer or
/// the local network: an IP address that is not public (`plugins::net::is_public`),
/// an IP address in a form `std` does not parse (`127.1`, `0x7f.1`: refused rather
/// than interpreted), `localhost`, a name of one label (an intranet name resolved
/// through the search domain) or a name under [`LOCAL_SUFFIXES`]. A public name that
/// resolves to a private address is not caught here: Chromium resolves it.
fn is_local_host(host: &str, is_ip: bool) -> bool {
    if is_ip {
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        return bare
            .parse::<std::net::IpAddr>()
            .map_or(true, |ip| !plugins::net::is_public(ip));
    }
    let host = host.trim_end_matches('.');
    host == "localhost"
        || !host.contains('.')
        || LOCAL_SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
}

/// The address a redirect from `base` (a checked link) to `location` leads to, checked
/// as the first one; `hops` redirects were followed before this one.
pub fn redirect(base: &str, location: &str, hops: usize) -> Result<String, LinkProblem> {
    if hops >= MAX_LINK_REDIRECTS {
        return Err(LinkProblem::TooManyRedirects);
    }
    let target = resolve_location(base, location).ok_or(LinkProblem::Invalid)?;
    check_link(&target)
}

/// The absolute address `location` names relative to `base`: absolute addresses,
/// scheme-relative ones, absolute paths, queries and relative paths. `None` for a
/// control character or backslash, which no well-formed redirect has.
fn resolve_location(base: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() || location.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    if location.contains("://") {
        return Some(location.to_string());
    }
    let (scheme, rest) = base.split_once("://")?;
    if let Some(after) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{after}"));
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let origin = format!("{scheme}://{}", &rest[..authority_end]);
    let path = rest[authority_end..].split(['?', '#']).next().unwrap_or("");
    if location.starts_with('/') {
        return Some(format!("{origin}{location}"));
    }
    if location.starts_with('?') {
        return Some(format!("{origin}{path}{location}"));
    }
    let directory = path.rfind('/').map_or("/", |i| &path[..=i]);
    Some(format!("{origin}{directory}{location}"))
}

/// The scheme, host and port of a checked link: all of it the browser ever logs.
pub fn origin_of(link: &str) -> &str {
    let Some((_, rest)) = link.split_once("://") else {
        return "";
    };
    let end = link.len() - rest.len() + rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &link[..end]
}

/// Refuses a file the server says is larger than [`MAX_LINK_BYTES`].
pub fn check_size(declared: Option<u64>) -> Result<(), LinkProblem> {
    match declared {
        Some(size) if size > MAX_LINK_BYTES => Err(LinkProblem::TooLarge),
        _ => Ok(()),
    }
}

/// The name a fetched file is handed to the page under, or why the page does not get
/// it: the name the server gives (`Content-Disposition`), else the link's last path
/// segment, made one safe file name (`downloads::sanitize`). When the page accepts the
/// server's type (`content_type`) but not the name's extension, the extension of that
/// type is added, since Chromium tells the page a file's type from its extension.
pub fn file_name(
    link: &str,
    disposition: Option<&str>,
    content_type: Option<&str>,
    accept: &Accept,
) -> Result<String, LinkProblem> {
    let given = disposition
        .and_then(disposition_name)
        .or_else(|| last_segment(link))
        .unwrap_or_default();
    let name = super::downloads::sanitize(&given);
    if accept.accepts(&name, None) {
        return Ok(name);
    }
    let mime = content_type.filter(|t| accept.accepts("", Some(t)));
    match mime.and_then(|t| accept.extension_for(t)) {
        Some(ext) => Ok(super::downloads::sanitize(&format!("{name}{ext}"))),
        None => Err(LinkProblem::NotAccepted(accept.labels())),
    }
}

/// The file name a `Content-Disposition` header gives: `filename*` (RFC 6266, UTF-8,
/// percent-encoded) before `filename`.
fn disposition_name(header: &str) -> Option<String> {
    let params: Vec<(String, &str)> = header
        .split(';')
        .skip(1)
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim()))
        .collect();
    let extended = params
        .iter()
        .find(|(k, _)| k == "filename*")
        .and_then(|(_, v)| {
            let (charset, rest) = v.split_once('\'')?;
            let (_, encoded) = rest.split_once('\'')?;
            charset
                .eq_ignore_ascii_case("utf-8")
                .then(|| percent_decode(encoded))
                .flatten()
        });
    extended
        .or_else(|| {
            params
                .iter()
                .find(|(k, _)| k == "filename")
                .map(|(_, v)| v.trim_matches('"').to_string())
        })
        .filter(|n| !n.is_empty())
}

/// The last segment of a link's path, percent-decoded.
fn last_segment(link: &str) -> Option<String> {
    let (_, rest) = link.split_once("://")?;
    let path = &rest[rest.find('/')?..];
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let segment = path.rsplit('/').next().filter(|s| !s.is_empty())?;
    percent_decode(segment)
}

/// `text` with `%XX` sequences decoded; `None` when the result is not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Name of the isolated world the menu asks a page in, where the page's own scripts
/// can neither see the question nor change what it reads.
pub const ANCHOR_WORLD: &str = "upload-menu";

/// The rectangle of the element with the focus (the file input the user clicked, or the
/// button whose click opened the chooser) in device pixels, and the device pixel ratio;
/// `null` when the focus is on no element of its own.
const ANCHOR_EXPRESSION: &str = "(() => {
  const e = document.activeElement;
  if (!e || e === document.body || e === document.documentElement) return null;
  const r = e.getBoundingClientRect();
  const k = devicePixelRatio;
  return [r.left * k, r.top * k, r.width * k, r.height * k, k];
})()";

/// Parameters of `Page.createIsolatedWorld` for frame `frame_id`, without universal
/// access.
pub fn anchor_world_params(frame_id: &str) -> String {
    serde_json::json!({ "frameId": frame_id, "worldName": ANCHOR_WORLD, "grantUniveralAccess": false })
        .to_string()
}

/// Parameters of the `Runtime.evaluate` that asks for the anchor in context `context`.
pub fn anchor_params(context: i64) -> String {
    serde_json::json!({
        "expression": ANCHOR_EXPRESSION,
        "contextId": context,
        "returnByValue": true,
        "silent": true,
    })
    .to_string()
}

/// The anchor's rectangle in device pixels and the device pixel ratio, from the
/// `Runtime.evaluate` result; `None` for no element, an element without a size, an
/// exception or any other shape. The values are the page's word: the caller keeps the
/// menu inside the tab whatever they say.
pub fn anchor_rect(result: &serde_json::Value) -> Option<([f64; 4], f64)> {
    if result.get("exceptionDetails").is_some() {
        return None;
    }
    let values: Vec<f64> = result["result"]["value"]
        .as_array()?
        .iter()
        .map(serde_json::Value::as_f64)
        .collect::<Option<_>>()?;
    let [x, y, width, height, ratio] = values.as_slice() else {
        return None;
    };
    (*width > 0.0 || *height > 0.0).then_some(([*x, *y, *width, *height], *ratio))
}

/// How long the menu must be on screen before a click on it hands a file over, in ms:
/// it opens at the element the user just clicked, so a double click, or a page that
/// opens the chooser when the button is pressed, could otherwise land the next click on
/// a row the user never saw.
pub const ARMING_MS: u64 = 350;

/// Whether the menu takes a choice, having been on screen for `on_screen` (`None`: not
/// on screen yet).
pub fn armed(on_screen: Option<std::time::Duration>) -> bool {
    on_screen.is_some_and(|d| d >= std::time::Duration::from_millis(ARMING_MS))
}

/// About half the menu's width, in DIP: a menu without an anchor is centred on the page
/// by this much.
const HALF_MENU_WIDTH: i32 = 160;

/// Where the menu hangs from, in window coordinates (DIP): the page's anchor `rect`
/// clipped to the tab's `page` area, or, without one inside it, the top of the page's
/// middle. A page cannot place the menu outside its own tab.
pub fn anchor_in(page: Area, rect: Option<Area>) -> Area {
    let clipped = rect.and_then(|r| {
        // A line (no height or width) still marks a place.
        let solid = Area {
            width: r.width.max(1),
            height: r.height.max(1),
            ..r
        };
        solid.intersect(&page)
    });
    clipped.unwrap_or(Area {
        x: page.x + (page.width / 2 - HALF_MENU_WIDTH).max(0),
        y: page.y,
        width: 0,
        height: 0,
    })
}

#[cfg(test)]
mod tests;
