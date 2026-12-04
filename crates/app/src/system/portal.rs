//! File selection through the XDG desktop portal's file chooser
//! (`org.freedesktop.portal.FileChooser`, ADR 0041).
//!
//! CEF's Alloy style has no file dialog of its own on Linux: without a dialog handler,
//! `<input type=file>` is cancelled at once and `showOpenFilePicker()` fails. The portal
//! draws the desktop's own chooser in another process and hands back only what the
//! user picked, as `file://` URIs. Those URIs come from another program over D-Bus, so
//! they are checked strictly before a page gets them: one wrong path would give a page
//! a file the user never chose.
//!
//! A request blocks until the user answers, which can take minutes: [`choose`] runs on
//! a worker thread, with a connection of its own, never on a CEF thread. Without a
//! session bus or a portal with a file chooser the request fails as
//! [`Outcome::Unavailable`]; there is no fallback dialog.
//!
//! Nothing is remembered between requests: no last folder, so private tabs and
//! protected containers leave no trace here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// The portal's bus name and object, and the interfaces used.
const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FILE_CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.portal.Request";

/// The `handle_token` of every request. Each request has a connection of its own, so
/// the request's object path (which also holds the connection's unique name) is unique.
const HANDLE_TOKEN: &str = "browser";

/// Longest wait for the portal to accept a request (D-Bus activation of the portal
/// included), not for the user's answer, which has no limit.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// First version of the file chooser with the `directory` option.
const DIRECTORY_VERSION: u32 = 3;

/// Glob of the filter that shows every file.
const ALL_FILES: &str = "*";

/// The bus address given by `--portal-bus` (throwaway profiles only, see `guard`); the
/// session bus otherwise.
static BUS: OnceLock<String> = OnceLock::new();

/// Sends portal requests to the bus at `address` instead of the session bus, for tests.
/// Set once at startup; a later call changes nothing and says so.
pub fn use_bus(address: String) {
    if BUS.set(address).is_err() {
        eprintln!("warning: the portal bus was already chosen; keeping it");
    }
}

/// What the user is asked to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One existing file.
    Open,
    /// One or more existing files.
    OpenMultiple,
    /// One folder.
    Folder,
    /// A file to write, new or existing.
    Save,
}

/// One entry of the chooser's file type list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<Pattern>,
}

/// How a filter matches a file: by a shell-style glob of its name, or by its MIME type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pattern {
    Glob(String),
    Mime(String),
}

/// A request for the file chooser.
#[derive(Debug, Clone)]
pub struct Request {
    pub kind: Kind,
    /// The dialog's title; empty for the portal's default.
    pub title: String,
    pub filters: Vec<Filter>,
    /// CEF's default path: a folder, a file name, or both.
    pub default_path: String,
}

/// How a request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The paths the user chose, checked (see [`path_of_uri`]); never empty.
    Chosen(Vec<String>),
    /// The user closed the chooser without choosing.
    Cancelled,
    /// No portal file chooser can be reached; says why.
    Unavailable(String),
    /// The portal answered with something the browser does not accept, or failed.
    Failed(String),
}

/// The chooser's filters for CEF's accept lists: one filter per accepted type, a first
/// one with all of them when there are several, and one with every file. Empty when
/// nothing usable was accepted.
///
/// `accept` holds lower-cased MIME types (`image/*`) and extensions (`.png`);
/// `extensions` and `descriptions` are, per entry, the MIME type's `;`-separated
/// extensions and its description, or empty. A MIME type is passed as such (the portal
/// matches MIME types itself) and its extensions as globs too. Entries the page made
/// up that are no valid MIME type or extension are left out: the list only narrows
/// what the chooser shows, and "All files" stays.
pub fn filters(accept: &[String], extensions: &[String], descriptions: &[String]) -> Vec<Filter> {
    let mut list: Vec<Filter> = Vec::new();
    for (i, entry) in accept.iter().enumerate() {
        let entry = entry.trim();
        let mut patterns = Vec::new();
        if entry.starts_with('.') {
            patterns.extend(glob_of_extension(entry).map(Pattern::Glob));
        } else if is_mime_type(entry) {
            patterns.push(Pattern::Mime(entry.to_string()));
            let expanded = extensions.get(i).map(String::as_str).unwrap_or_default();
            patterns.extend(
                expanded
                    .split(';')
                    .filter_map(|e| glob_of_extension(e.trim()))
                    .map(Pattern::Glob),
            );
        }
        if patterns.is_empty() {
            continue;
        }
        let description = descriptions.get(i).map(|d| d.trim()).unwrap_or_default();
        let name = if description.is_empty() {
            entry.to_string()
        } else {
            description.to_string()
        };
        list.push(Filter { name, patterns });
    }
    if list.is_empty() {
        return list;
    }
    if list.len() > 1 {
        let mut all: Vec<Pattern> = Vec::new();
        for pattern in list.iter().flat_map(|f| &f.patterns) {
            if !all.contains(pattern) {
                all.push(pattern.clone());
            }
        }
        list.insert(
            0,
            Filter {
                name: "Accepted files".to_string(),
                patterns: all,
            },
        );
    }
    list.push(Filter {
        name: "All files".to_string(),
        patterns: vec![Pattern::Glob(ALL_FILES.to_string())],
    });
    list
}

/// `*.<ext>` for an extension like `.png`, matching either case of each letter
/// (`*.[pP][nN][gG]`): globs are case-sensitive and files are often named
/// `PHOTO.JPG`. `None` for an empty extension or one with characters other than
/// letters, digits, `.`, `-`, `_` and `+`, which could be glob syntax.
fn glob_of_extension(extension: &str) -> Option<String> {
    let bare = extension.strip_prefix('.')?;
    let allowed = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '+');
    if bare.is_empty() || !bare.chars().all(allowed) {
        return None;
    }
    let mut glob = String::from("*.");
    for c in bare.chars() {
        let mut lower = c.to_lowercase();
        let mut upper = c.to_uppercase();
        match (lower.next(), lower.next(), upper.next(), upper.next()) {
            (Some(l), None, Some(u), None) if l != u => {
                glob.push('[');
                glob.push(l);
                glob.push(u);
                glob.push(']');
            }
            _ => glob.push(c),
        }
    }
    Some(glob)
}

/// A lower-case `type/subtype` made of RFC 6838 name characters; the subtype may be `*`.
fn is_mime_type(text: &str) -> bool {
    let name = |s: &str| {
        !s.is_empty()
            && s.len() <= 127
            && s.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(
                        b,
                        b'!' | b'#' | b'$' | b'&' | b'-' | b'^' | b'_' | b'.' | b'+'
                    )
            })
    };
    match text.split_once('/') {
        Some((kind, sub)) => name(kind) && (sub == "*" || name(sub)),
        None => false,
    }
}

/// Where the chooser starts: its folder and, for saving, the suggested name, from
/// CEF's default path. A folder is only given when it is absolute and `is_dir` says
/// it exists; for opening, a default path naming a file starts in its folder.
pub fn start_location(
    kind: Kind,
    default_path: &str,
    is_dir: impl Fn(&Path) -> bool,
) -> (Option<PathBuf>, Option<String>) {
    if default_path.is_empty() {
        return (None, None);
    }
    let path = Path::new(default_path);
    let parent = path
        .parent()
        .filter(|p| p.is_absolute() && is_dir(p))
        .map(Path::to_path_buf);
    match kind {
        Kind::Save => {
            let name = path
                .file_name()
                .map(|n| crate::navigation::downloads::sanitize(&n.to_string_lossy()));
            (parent, name)
        }
        Kind::Open | Kind::OpenMultiple | Kind::Folder => {
            if path.is_absolute() && is_dir(path) {
                (Some(path.to_path_buf()), None)
            } else {
                (parent, None)
            }
        }
    }
}

/// The local path a `file://` URI from the portal names, or why it is refused.
///
/// Only `file://` with an empty host or `localhost`, an absolute path, no query or
/// fragment, and well-formed percent escapes are accepted. The decoded path must not
/// contain NUL, an encoded `/`, or `.` and `..` segments, and must be UTF-8: CEF takes
/// paths as text, and a lossy conversion would name another file. Messages never
/// quote the URI, which names the user's files.
pub fn path_of_uri(uri: &str) -> Result<String, String> {
    let rest = uri
        .strip_prefix("file://")
        .ok_or("the portal returned a URI that is not a file:// URI")?;
    let slash = rest
        .find('/')
        .ok_or("the portal returned a file:// URI without a path")?;
    let (host, path) = rest.split_at(slash);
    if !(host.is_empty() || host == "localhost") {
        return Err("the portal returned a file:// URI of another host".to_string());
    }
    if path.contains(['?', '#']) || path.chars().any(char::is_control) {
        return Err(
            "the portal returned a file:// URI with a query, fragment or control character"
                .to_string(),
        );
    }
    let bytes = percent_decoded(path)?;
    if bytes.contains(&0) {
        return Err("the portal returned a file:// URI with a NUL character".to_string());
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        "the chosen path is not valid UTF-8, which the browser cannot pass to the page".to_string()
    })?;
    if text
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err("the portal returned a file:// URI with . or .. segments".to_string());
    }
    Ok(text)
}

/// The bytes `text` percent-encodes. A `%` must be followed by two hex digits, and an
/// encoded `/` (which no file name holds) is refused.
fn percent_decoded(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b != b'%' {
            out.push(b);
            i += 1;
            continue;
        }
        let hex = |at: usize| {
            bytes
                .get(at)
                .and_then(|h| char::from(*h).to_digit(16))
                .ok_or("the portal returned a file:// URI with a malformed percent escape")
        };
        // Two hex digits make at most 0xff.
        let value = u8::try_from(hex(i + 1)? * 16 + hex(i + 2)?)
            .map_err(|_| "the portal returned a file:// URI with a malformed percent escape")?;
        if value == b'/' {
            return Err("the portal returned a file:// URI with an encoded /".to_string());
        }
        out.push(value);
        i += 3;
    }
    Ok(out)
}

/// The outcome of the portal's `Response`: `response` 0 with `uris` is a choice, which
/// must hold as many paths as `kind` allows, every one accepted by [`path_of_uri`].
fn outcome_of(kind: Kind, response: u32, uris: Vec<String>) -> Outcome {
    match response {
        0 => {}
        1 => return Outcome::Cancelled,
        other => {
            eprintln!("warning: the file chooser ended without a choice (portal response {other})");
            return Outcome::Cancelled;
        }
    }
    if uris.is_empty() {
        return Outcome::Cancelled;
    }
    if kind != Kind::OpenMultiple && uris.len() != 1 {
        return Outcome::Failed(format!(
            "the portal returned {} files where one was asked for",
            uris.len()
        ));
    }
    match uris.iter().map(|u| path_of_uri(u)).collect() {
        Ok(paths) => Outcome::Chosen(paths),
        Err(e) => Outcome::Failed(e),
    }
}

/// The object path of the portal request made with `token` by the connection named
/// `unique_name` (`:1.42` → `.../request/1_42/<token>`), known before the call so the
/// answer can be awaited from the start.
fn request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("{PORTAL_PATH}/request/{sender}/{token}")
}

/// `path` as the portal's `ay` paths: its bytes and a NUL.
fn nul_terminated(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// Asks the portal's file chooser and waits for the user's answer. Blocks for as long
/// as the chooser is open: run it on a worker thread.
pub fn choose(request: &Request) -> Outcome {
    zbus::block_on(ask(request))
}

/// Whether a failed call means that there is no portal file chooser to ask.
/// `reading_property`: the call read a property, which GDBus-based portals refuse with
/// `InvalidArgs` ("No such interface") when the file chooser is missing.
fn is_missing(error: &zbus::Error, reading_property: bool) -> bool {
    use zbus::fdo::Error as Fdo;
    match error {
        zbus::Error::FDO(e) => match **e {
            Fdo::ServiceUnknown(_)
            | Fdo::NameHasNoOwner(_)
            | Fdo::UnknownInterface(_)
            | Fdo::UnknownMethod(_)
            | Fdo::UnknownObject(_)
            | Fdo::UnknownProperty(_) => true,
            Fdo::InvalidArgs(_) => reading_property,
            _ => false,
        },
        zbus::Error::InterfaceNotFound => true,
        _ => false,
    }
}

async fn ask(request: &Request) -> Outcome {
    use zbus::wire::{OwnedVariant, Variant};

    let builder = match BUS.get() {
        Some(address) => zbus::connection::Builder::address(address.as_str()),
        None => zbus::connection::Builder::session(),
    };
    let connection = builder.method_timeout(CALL_TIMEOUT).build().await;
    let connection = match connection {
        Ok(c) => c,
        Err(e) => return Outcome::Unavailable(format!("no session bus: {e}")),
    };

    // An older file chooser would ignore `directory` and let the user pick a file.
    let version = connection
        .call_method(
            Some(PORTAL_NAME),
            PORTAL_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(FILE_CHOOSER, "version"),
        )
        .await
        .and_then(|reply| reply.body().deserialize::<OwnedVariant>())
        .and_then(u32::try_from);
    let version = match version {
        Ok(v) => v,
        Err(e) if is_missing(&e, true) => {
            return Outcome::Unavailable(format!("no portal file chooser on the bus: {e}"));
        }
        Err(e) => return Outcome::Failed(format!("cannot ask the portal's file chooser: {e}")),
    };
    if request.kind == Kind::Folder && version < DIRECTORY_VERSION {
        return Outcome::Failed(format!(
            "the portal's file chooser (version {version}) cannot choose folders; \
             version {DIRECTORY_VERSION} or later is needed"
        ));
    }

    let Some(unique_name) = connection.unique_name().map(|n| n.as_str().to_string()) else {
        return Outcome::Failed("the session bus gave the browser no name".to_string());
    };
    let expected = request_path(&unique_name, HANDLE_TOKEN);
    // Subscribed before the call: the portal may answer before the call returns.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(PORTAL_NAME)
        .interface(REQUEST)
        .member("Response")
        .build();
    let stream = match rule {
        Ok(rule) => zbus::MessageStream::for_match_rule(rule, &connection, None).await,
        Err(e) => Err(e),
    };
    let mut stream = match stream {
        Ok(s) => s,
        Err(e) => return Outcome::Failed(format!("cannot wait for the file chooser: {e}")),
    };

    let (start_folder, start_name) =
        start_location(request.kind, &request.default_path, Path::is_dir);
    let mut options: HashMap<&str, Variant<'_>> = HashMap::new();
    options.insert("handle_token", Variant::from(HANDLE_TOKEN));
    options.insert("modal", Variant::from(true));
    if !request.filters.is_empty() {
        let filters: Vec<(String, Vec<(u32, String)>)> = request
            .filters
            .iter()
            .map(|f| {
                let patterns = f
                    .patterns
                    .iter()
                    .map(|p| match p {
                        Pattern::Glob(g) => (0, g.clone()),
                        Pattern::Mime(m) => (1, m.clone()),
                    })
                    .collect();
                (f.name.clone(), patterns)
            })
            .collect();
        options.insert("filters", Variant::from(filters));
    }
    if let Some(folder) = &start_folder {
        options.insert("current_folder", Variant::from(nul_terminated(folder)));
    }
    let method = match request.kind {
        Kind::Save => {
            if let Some(name) = &start_name {
                options.insert("current_name", Variant::from(name.as_str()));
            }
            "SaveFile"
        }
        Kind::Open => "OpenFile",
        Kind::OpenMultiple => {
            options.insert("multiple", Variant::from(true));
            "OpenFile"
        }
        Kind::Folder => {
            options.insert("directory", Variant::from(true));
            "OpenFile"
        }
    };
    // The portal takes a parent window to place the chooser above it; X11 window ids
    // and Wayland exported handles are not available to the browser here.
    let handle = connection
        .call_method(
            Some(PORTAL_NAME),
            PORTAL_PATH,
            Some(FILE_CHOOSER),
            method,
            &("", request.title.as_str(), options),
        )
        .await
        .and_then(|reply| reply.body().deserialize::<zbus::wire::OwnedObjectPath>());
    let handle = match handle {
        Ok(h) => h.as_str().to_string(),
        Err(e) if is_missing(&e, false) => {
            return Outcome::Unavailable(format!("no portal file chooser on the bus: {e}"));
        }
        Err(e) => return Outcome::Failed(format!("the portal's file chooser failed: {e}")),
    };
    // Portals before version 0.9 chose the path themselves; the answer comes there.
    if handle != expected {
        eprintln!("warning: the portal answers file chooser requests at an unexpected path");
    }

    loop {
        let next = std::future::poll_fn(|cx| {
            use zbus::export::futures_core::Stream;
            std::pin::Pin::new(&mut stream).poll_next(cx)
        })
        .await;
        let message = match next {
            Some(Ok(m)) => m,
            Some(Err(e)) => {
                return Outcome::Failed(format!("cannot read the file chooser's answer: {e}"));
            }
            None => {
                return Outcome::Failed(
                    "the session bus closed before the file chooser answered".to_string(),
                );
            }
        };
        if message.header().path().map(|p| p.as_str()) != Some(handle.as_str()) {
            continue;
        }
        let body = message
            .body()
            .deserialize::<(u32, HashMap<String, OwnedVariant>)>();
        let (response, mut results) = match body {
            Ok(b) => b,
            Err(e) => {
                return Outcome::Failed(format!("the file chooser's answer is malformed: {e}"));
            }
        };
        let uris = match results.remove("uris").map(Vec::<String>::try_from) {
            None => Vec::new(),
            Some(Ok(uris)) => uris,
            Some(Err(e)) => {
                return Outcome::Failed(format!("the file chooser's answer is malformed: {e}"));
            }
        };
        return outcome_of(request.kind, response, uris);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn glob(g: &str) -> Pattern {
        Pattern::Glob(g.to_string())
    }

    fn mime(m: &str) -> Pattern {
        Pattern::Mime(m.to_string())
    }

    fn all_files() -> Filter {
        Filter {
            name: "All files".to_string(),
            patterns: vec![glob("*")],
        }
    }

    #[test]
    fn no_accept_list_means_no_filters() {
        assert_eq!(filters(&[], &[], &[]), vec![]);
    }

    #[test]
    fn one_extension_gets_its_filter_and_all_files() {
        assert_eq!(
            filters(&strings(&[".txt"]), &strings(&[""]), &strings(&[""])),
            vec![
                Filter {
                    name: ".txt".to_string(),
                    patterns: vec![glob("*.[tT][xX][tT]")],
                },
                all_files(),
            ]
        );
    }

    #[test]
    fn mime_type_is_passed_with_its_extensions_and_description() {
        assert_eq!(
            filters(
                &strings(&["image/*"]),
                &strings(&[".png;.jpg"]),
                &strings(&["Image Files"])
            ),
            vec![
                Filter {
                    name: "Image Files".to_string(),
                    patterns: vec![
                        mime("image/*"),
                        glob("*.[pP][nN][gG]"),
                        glob("*.[jJ][pP][gG]")
                    ],
                },
                all_files(),
            ]
        );
    }

    #[test]
    fn mime_type_without_expansion_is_still_a_filter() {
        // CEF may ask before it expanded MIME types into extensions; the lists are then
        // empty, or missing altogether.
        assert_eq!(
            filters(&strings(&["text/plain"]), &[], &[]),
            vec![
                Filter {
                    name: "text/plain".to_string(),
                    patterns: vec![mime("text/plain")],
                },
                all_files(),
            ]
        );
    }

    #[test]
    fn several_types_get_a_first_filter_with_all_of_them() {
        let list = filters(
            &strings(&[".txt", "image/png"]),
            &strings(&["", ".png"]),
            &strings(&["", ""]),
        );
        assert_eq!(
            list.first(),
            Some(&Filter {
                name: "Accepted files".to_string(),
                patterns: vec![
                    glob("*.[tT][xX][tT]"),
                    mime("image/png"),
                    glob("*.[pP][nN][gG]")
                ],
            })
        );
        assert_eq!(list.len(), 4);
        assert_eq!(list.last(), Some(&all_files()));
    }

    #[test]
    fn patterns_shared_by_types_appear_once_in_the_first_filter() {
        let list = filters(
            &strings(&[".png", "image/png"]),
            &strings(&["", ".png"]),
            &[],
        );
        let first = list.first().map(|f| f.patterns.clone()).unwrap_or_default();
        assert_eq!(first, vec![glob("*.[pP][nN][gG]"), mime("image/png")]);
    }

    #[test]
    fn glob_syntax_and_invalid_types_from_the_page_are_left_out() {
        for hostile in [
            ".*",
            ".[ab]",
            ".t?t",
            ".a/b",
            ".",
            ".a b",
            ".a\0b",
            "text",
            "Text/Plain",
            "text/",
            "/plain",
            "*/*x",
            "text/plain;charset=utf-8",
            "",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                filters(&strings(&[hostile]), &[], &[]),
                vec![],
                "{hostile:?}"
            );
        }
    }

    #[test]
    fn hostile_expansions_of_a_mime_type_are_left_out() {
        assert_eq!(
            filters(
                &strings(&["image/png"]),
                &strings(&[".png;*;.[x]; .jpeg "]),
                &[]
            ),
            vec![
                Filter {
                    name: "image/png".to_string(),
                    patterns: vec![
                        mime("image/png"),
                        glob("*.[pP][nN][gG]"),
                        glob("*.[jJ][pP][eE][gG]")
                    ],
                },
                all_files(),
            ]
        );
    }

    #[test]
    fn extension_globs_keep_digits_and_symbols_and_fold_letters() {
        assert_eq!(
            glob_of_extension(".tar.gz").as_deref(),
            Some("*.[tT][aA][rR].[gG][zZ]")
        );
        assert_eq!(glob_of_extension(".mp3").as_deref(), Some("*.[mM][pP]3"));
        assert_eq!(glob_of_extension(".c++").as_deref(), Some("*.[cC]++"));
        // A letter whose case changes length (ß → SS) is kept as it is.
        assert_eq!(glob_of_extension(".ß").as_deref(), Some("*.ß"));
        assert_eq!(glob_of_extension("png"), None);
    }

    #[test]
    fn save_starts_with_the_sanitized_name_in_an_existing_folder() {
        let dirs = |p: &Path| p == Path::new("/home/u/Downloads");
        assert_eq!(
            start_location(Kind::Save, "/home/u/Downloads/report.pdf", dirs),
            (
                Some(PathBuf::from("/home/u/Downloads")),
                Some("report.pdf".to_string())
            )
        );
        assert_eq!(
            start_location(Kind::Save, "report.pdf", dirs),
            (None, Some("report.pdf".to_string()))
        );
        assert_eq!(
            start_location(Kind::Save, "/gone/report.pdf", dirs),
            (None, Some("report.pdf".to_string()))
        );
    }

    #[test]
    fn open_starts_in_the_default_folder_or_the_folder_of_the_default_file() {
        let dirs = |p: &Path| p == Path::new("/home/u") || p == Path::new("/home/u/Pictures");
        for kind in [Kind::Open, Kind::OpenMultiple, Kind::Folder] {
            assert_eq!(
                start_location(kind, "/home/u/Pictures", dirs),
                (Some(PathBuf::from("/home/u/Pictures")), None)
            );
            assert_eq!(
                start_location(kind, "/home/u/notes.txt", dirs),
                (Some(PathBuf::from("/home/u")), None)
            );
            assert_eq!(start_location(kind, "notes.txt", dirs), (None, None));
            assert_eq!(start_location(kind, "", dirs), (None, None));
        }
    }

    #[test]
    fn file_uris_become_decoded_paths() {
        assert_eq!(
            path_of_uri("file:///home/u/a.txt").as_deref(),
            Ok("/home/u/a.txt")
        );
        assert_eq!(
            path_of_uri("file:///home/u/picked%20file%20%C3%BC.txt").as_deref(),
            Ok("/home/u/picked file ü.txt")
        );
        assert_eq!(
            path_of_uri("file://localhost/tmp/x").as_deref(),
            Ok("/tmp/x")
        );
        // Lower- and upper-case hex digits; an escaped % stays a %.
        assert_eq!(
            path_of_uri("file:///tmp/%2a%2A%25").as_deref(),
            Ok("/tmp/**%")
        );
        assert_eq!(path_of_uri("file:///").as_deref(), Ok("/"));
    }

    #[test]
    fn other_schemes_and_hosts_are_refused() {
        for uri in [
            "http://example.org/a.txt",
            "https:///a.txt",
            "FILE:///etc/passwd",
            "file:/etc/passwd",
            "file:etc/passwd",
            "file://",
            "file://example.org/etc/passwd",
            "file://localhost.example.org/etc/passwd",
            "file://user@localhost/etc/passwd",
            "document:///etc/passwd",
            "/etc/passwd",
            "etc/passwd",
            "",
        ] {
            assert!(path_of_uri(uri).is_err(), "{uri:?}");
        }
    }

    #[test]
    fn traversal_and_hidden_structure_are_refused() {
        for uri in [
            "file:///home/u/../../etc/passwd",
            "file:///home/u/..",
            "file:///home/./u",
            "file:///home/u/%2E%2E/x",
            "file:///home/u/%2e%2e%2fetc",
            "file:///home/u/a%2Fb",
            "file:///home/u/a%2fb",
            "file:///tmp/a?b",
            "file:///tmp/a#b",
            "file:///tmp/a\nb",
            "file:///tmp/a\u{7f}b",
        ] {
            assert!(path_of_uri(uri).is_err(), "{uri:?}");
        }
        // Dots inside a name are a name.
        assert_eq!(
            path_of_uri("file:///tmp/..a/b..").as_deref(),
            Ok("/tmp/..a/b..")
        );
    }

    #[test]
    fn nul_and_malformed_escapes_are_refused() {
        for uri in [
            "file:///tmp/a%00b",
            "file:///tmp/a%",
            "file:///tmp/a%4",
            "file:///tmp/a%zz",
            "file:///tmp/a%+1",
            "file:///tmp/a%-1",
            "file:///tmp/a% 1",
            "file:///tmp/%%41",
        ] {
            assert!(path_of_uri(uri).is_err(), "{uri:?}");
        }
    }

    #[test]
    fn paths_that_are_not_utf8_are_refused() {
        for uri in [
            "file:///tmp/%FF",
            "file:///tmp/%C3",
            "file:///tmp/%C3%28",
            "file:///tmp/%ED%A0%80",
        ] {
            let refused = path_of_uri(uri);
            assert!(
                refused.as_ref().is_err_and(|e| e.contains("UTF-8")),
                "{uri:?}: {refused:?}"
            );
        }
    }

    #[test]
    fn responses_become_outcomes() {
        let one = strings(&["file:///tmp/a"]);
        let two = strings(&["file:///tmp/a", "file:///tmp/b%20c"]);
        assert_eq!(
            outcome_of(Kind::Open, 0, one.clone()),
            Outcome::Chosen(strings(&["/tmp/a"]))
        );
        assert_eq!(
            outcome_of(Kind::OpenMultiple, 0, two.clone()),
            Outcome::Chosen(strings(&["/tmp/a", "/tmp/b c"]))
        );
        assert_eq!(outcome_of(Kind::Open, 1, one.clone()), Outcome::Cancelled);
        assert_eq!(outcome_of(Kind::Save, 2, one.clone()), Outcome::Cancelled);
        assert_eq!(outcome_of(Kind::Open, 0, vec![]), Outcome::Cancelled);
        for kind in [Kind::Open, Kind::Folder, Kind::Save] {
            assert!(
                matches!(outcome_of(kind, 0, two.clone()), Outcome::Failed(_)),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn one_refused_uri_refuses_the_whole_choice() {
        let mixed = strings(&["file:///tmp/a", "http://example.org/b"]);
        assert!(matches!(
            outcome_of(Kind::OpenMultiple, 0, mixed),
            Outcome::Failed(_)
        ));
    }

    #[test]
    fn request_path_follows_the_unique_name() {
        assert_eq!(
            request_path(":1.42", "browser"),
            "/org/freedesktop/portal/desktop/request/1_42/browser"
        );
    }

    #[test]
    fn folders_are_sent_nul_terminated() {
        assert_eq!(
            nul_terminated(Path::new("/tmp/ü")),
            b"/tmp/\xc3\xbc\0".to_vec()
        );
    }
}
