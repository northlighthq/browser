//! Site permissions: what a site may ask for, which answers the user chose to remember
//! for a site, and the file the remembered answers of the profile's own session and its
//! plain containers are kept in (`docs/adr/0038-remembered-site-permissions.md`).
//!
//! Design constraints:
//! - A remembered answer is keyed by session, origin and permission, never by site or
//!   by request: a request is allowed without asking only when every permission it asks
//!   for is remembered as allowed for that origin in that session, so a remembered
//!   "allow" never grants more than the user allowed. One remembered "block" among the
//!   permissions asked for denies the request without asking.
//! - Only answers the user gave are remembered. Requests the browser denies by itself
//!   (something it cannot describe or provide) never are.
//! - Which sites a user allowed is browsing data. Only the sessions whose site data is
//!   on disk in plain form anyway (the profile's own session, plain containers) keep
//!   their answers in the file; private sessions and protected containers keep them in
//!   memory, and they end with the session or when the container locks.
//! - The file is in the profile, where other programs can write: it is read like
//!   external input (bounded size and count, every entry checked, a broken entry
//!   dropped with a warning that does not name the site, a broken file ignored).
//! - Pure: no I/O and no CEF, so the rules and the format are tested here.

use crate::security::sitecard;
use crate::workspace::session::{ContainerId, Session};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// File name of the remembered site permissions, inside the profile root.
pub const FILE_NAME: &str = "site-permissions.json";

/// Version of the file format written by this browser.
pub const VERSION: u64 = 1;

/// Most remembered answers kept, over all sessions.
pub const MAX_DECISIONS: usize = 2000;

/// Largest file read, in bytes: [`MAX_DECISIONS`] entries with long origins fit.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;

/// Longest origin kept, in bytes.
pub const MAX_ORIGIN_LEN: usize = 300;

/// Something a site can ask for, by a stable name used in the file and the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Camera,
    Microphone,
    Location,
    Notifications,
    Clipboard,
    MultipleDownloads,
    PointerLock,
    Screen,
    SystemAudio,
    /// Pop-up windows and tabs a page opens without a click (`popup_blocker`).
    Popups,
}

impl Permission {
    /// Every permission, in the order prompts and cards list them.
    pub const ALL: [Permission; 10] = [
        Permission::Camera,
        Permission::Microphone,
        Permission::Screen,
        Permission::SystemAudio,
        Permission::Location,
        Permission::Notifications,
        Permission::Clipboard,
        Permission::MultipleDownloads,
        Permission::PointerLock,
        Permission::Popups,
    ];

    /// What the site asks for, as the prompt words it: "wants to use your camera".
    pub fn words(self) -> &'static str {
        match self {
            Permission::Camera => "use your camera",
            Permission::Microphone => "use your microphone",
            Permission::Location => "know your location",
            Permission::Notifications => "show notifications",
            Permission::Clipboard => "read your clipboard",
            Permission::MultipleDownloads => "download multiple files",
            Permission::PointerLock => "hide and lock the pointer",
            Permission::Screen => "see your screen",
            Permission::SystemAudio => "capture your system audio",
            Permission::Popups => "open pop-ups",
        }
    }

    /// Whether an answer may be remembered for a site. Screen and system audio capture
    /// are asked every time: the Screen Capture specification forbids keeping a grant
    /// of display capture, and the browser has no picker, so a grant is the whole
    /// screen. Pointer lock never reached the permission prompt when it was tried, so
    /// nothing says a remembered answer would work. Location cannot be provided at all
    /// (see [`Permission::unavailable`]).
    pub fn rememberable(self) -> bool {
        match self {
            Permission::Camera
            | Permission::Microphone
            | Permission::Notifications
            | Permission::Clipboard
            | Permission::MultipleDownloads
            | Permission::Popups => true,
            Permission::Location
            | Permission::PointerLock
            | Permission::Screen
            | Permission::SystemAudio => false,
        }
    }

    /// Why the browser cannot provide the permission, when it cannot: such a request
    /// is denied without asking, since an "Allow" would grant nothing. Chromium finds a
    /// position only through a network location service that needs an API key, which
    /// this browser does not have: every allowed request ended in "position
    /// unavailable".
    pub fn unavailable(self) -> Option<&'static str> {
        match self {
            Permission::Location => Some("this browser has no location service"),
            _ => None,
        }
    }

    /// Why the browser cannot provide the permission in this desktop session, when it
    /// cannot: what [`Permission::unavailable`] says, and in a Wayland session
    /// ([`wayland_session`]) the screen. There Chromium asks the desktop portal for the
    /// screen from the browser process, which keeps its memory closed to other programs
    /// (`guard::deny_ptrace`); the portal identifies its callers through that process's
    /// `/proc` files and so cannot, and the page would get a picture that ends at once
    /// (ADR 0064).
    pub fn unavailable_in(self, wayland_session: bool) -> Option<&'static str> {
        match self {
            Permission::Screen if wayland_session => Some(SCREEN_IN_WAYLAND),
            _ => self.unavailable(),
        }
    }
}

/// Why the screen cannot be shared in a Wayland session, as the lock card says it.
pub const SCREEN_IN_WAYLAND: &str = "screen sharing is not available in Wayland sessions yet";

/// Whether the browser runs in a Wayland session as Chromium's screen capture decides
/// it (`webrtc::DesktopCapturer::IsRunningUnderWayland`): `XDG_SESSION_TYPE` starts
/// with `wayland` and `WAYLAND_DISPLAY` is set, whatever its value and whichever
/// display platform the browser draws with (an X11 window on XWayland too). Chromium
/// then captures the screen only through the desktop portal. `env` looks up an
/// environment variable.
pub fn wayland_session(env: impl Fn(&str) -> Option<String>) -> bool {
    env("XDG_SESSION_TYPE").is_some_and(|t| t.starts_with("wayland"))
        && env("WAYLAND_DISPLAY").is_some()
}

/// The phrase of a request: `a`, `a and b`, `a, b and c`, without repeats.
pub fn sentence(permissions: &[Permission]) -> String {
    let mut words: Vec<&str> = Vec::with_capacity(permissions.len());
    for p in permissions {
        if !words.contains(&p.words()) {
            words.push(p.words());
        }
    }
    match words.as_slice() {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The origin a remembered answer is kept under: `scheme://host[:port]` of an http or
/// https address, without the trailing slash CEF adds. `None` for anything else (an
/// opaque or file origin, a malformed text, an overlong one): its answers are not
/// remembered.
pub fn site_origin(origin: &str) -> Option<String> {
    if origin.len() > MAX_ORIGIN_LEN {
        return None;
    }
    // Anything after the authority (a path other than "/", a query) or credentials in
    // it mean this is an address, not an origin; an origin from CEF has neither.
    let (_, after_scheme) = origin.split_once("://")?;
    let end = after_scheme
        .find(['/', '?', '#', '\\'])
        .unwrap_or(after_scheme.len());
    let (authority, rest) = after_scheme.split_at(end);
    if authority.contains('@') || !matches!(rest, "" | "/") {
        return None;
    }
    sitecard::site_address(origin)?.origin
}

/// A remembered answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub session: Session,
    /// The origin, as [`site_origin`] gives it.
    pub origin: String,
    pub permission: Permission,
    pub allowed: bool,
}

/// What to do with a request, from the remembered answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Every permission asked for is remembered as allowed.
    Allow,
    /// At least one permission asked for is remembered as blocked.
    Block,
    /// Ask the user.
    Ask,
}

/// The remembered answers of every session, in the order they were given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decisions {
    list: Vec<Decision>,
}

impl Decisions {
    /// What to do with a request of `origin` in `session` for `requested`. A request
    /// for nothing, or from an origin that answers are not remembered for, is asked.
    pub fn verdict(&self, session: Session, origin: &str, requested: &[Permission]) -> Verdict {
        let Some(origin) = site_origin(origin) else {
            return Verdict::Ask;
        };
        if requested.is_empty() {
            return Verdict::Ask;
        }
        let answer = |p: &Permission| {
            self.list
                .iter()
                .find(|d| d.session == session && d.origin == origin && d.permission == *p)
                .map(|d| d.allowed)
        };
        if requested.iter().any(|p| answer(p) == Some(false)) {
            Verdict::Block
        } else if requested.iter().all(|p| answer(p) == Some(true)) {
            Verdict::Allow
        } else {
            Verdict::Ask
        }
    }

    /// Remembers `allowed` for each of `permissions` of `origin` in `session`, replacing
    /// earlier answers. Refuses, changing nothing, when one of them may not be
    /// remembered, the origin is not one answers are kept for, or the list is full.
    pub fn remember(
        &mut self,
        session: Session,
        origin: &str,
        permissions: &[Permission],
        allowed: bool,
    ) -> Result<(), String> {
        let origin =
            site_origin(origin).ok_or("answers are remembered only for http and https sites")?;
        if let Some(p) = permissions.iter().find(|p| !p.rememberable()) {
            return Err(format!(
                "the answer to \"{}\" is never remembered",
                p.words()
            ));
        }
        let new = permissions
            .iter()
            .filter(|p| !self.contains(session, &origin, **p))
            .count();
        if self.list.len() + new > MAX_DECISIONS {
            return Err(format!(
                "at most {MAX_DECISIONS} answers are remembered; forget some in the sites' lock cards"
            ));
        }
        for &permission in permissions {
            self.list.retain(|d| {
                !(d.session == session && d.origin == origin && d.permission == permission)
            });
            self.list.push(Decision {
                session,
                origin: origin.clone(),
                permission,
                allowed,
            });
        }
        Ok(())
    }

    fn contains(&self, session: Session, origin: &str, permission: Permission) -> bool {
        self.list
            .iter()
            .any(|d| d.session == session && d.origin == origin && d.permission == permission)
    }

    /// Forgets the answer remembered for `permission` of `origin` in `session`.
    /// Returns whether there was one.
    pub fn forget(&mut self, session: Session, origin: &str, permission: Permission) -> bool {
        let Some(origin) = site_origin(origin) else {
            return false;
        };
        let before = self.list.len();
        self.list.retain(|d| {
            !(d.session == session && d.origin == origin && d.permission == permission)
        });
        self.list.len() != before
    }

    /// Forgets every answer of `session` (it ended, or its container locked or was
    /// deleted). Returns whether there was one.
    pub fn forget_session(&mut self, session: Session) -> bool {
        let before = self.list.len();
        self.list.retain(|d| d.session != session);
        self.list.len() != before
    }

    /// The answers remembered for `origin` in `session`, in [`Permission::ALL`] order.
    pub fn for_site(&self, session: Session, origin: &str) -> Vec<&Decision> {
        let Some(origin) = site_origin(origin) else {
            return Vec::new();
        };
        let mut found: Vec<&Decision> = self
            .list
            .iter()
            .filter(|d| d.session == session && d.origin == origin)
            .collect();
        found.sort_by_key(|d| Permission::ALL.iter().position(|p| *p == d.permission));
        found
    }

    /// The answers remembered in `session`, oldest first.
    pub fn of_session(&self, session: Session) -> impl Iterator<Item = &Decision> {
        self.list.iter().filter(move |d| d.session == session)
    }

    /// The file's text: the answers of the sessions `kept` says are kept on disk.
    pub fn to_file(&self, kept: impl Fn(Session) -> bool) -> String {
        let decisions: Vec<FileEntry> = self
            .list
            .iter()
            .filter_map(|d| {
                let container = match d.session {
                    Session::Default => None,
                    Session::Container { id } => Some(id),
                    Session::Private { .. } => return None,
                };
                kept(d.session).then(|| FileEntry {
                    container,
                    origin: d.origin.clone(),
                    permission: d.permission,
                    allowed: d.allowed,
                })
            })
            .collect();
        let file = File {
            version: VERSION,
            decisions,
        };
        // Plain strings, numbers and booleans always serialize.
        serde_json::to_string_pretty(&file).unwrap_or_default()
    }

    /// Reads the file's text. `kept` says which containers keep their answers on disk
    /// (defined, not protected); entries of other containers are dropped. Fails on
    /// malformed JSON, an unknown version or an oversized text; otherwise returns the
    /// answers and a warning for each entry dropped (no warning names a site).
    pub fn from_file(
        text: &str,
        kept: impl Fn(ContainerId) -> bool,
    ) -> Result<(Decisions, Vec<String>), String> {
        if text.len() > MAX_FILE_BYTES {
            return Err(format!(
                "it is larger than {MAX_FILE_BYTES} bytes, more than any file this browser writes"
            ));
        }
        let value: Value =
            serde_json::from_str(text).map_err(|e| format!("it is not valid JSON: {e}"))?;
        let fields = value.as_object().ok_or("it is not a JSON object")?;
        if let Some(key) = fields
            .keys()
            .find(|k| !matches!(k.as_str(), "version" | "decisions"))
        {
            return Err(format!("it has an unknown field {key:?}"));
        }
        match fields.get("version").and_then(Value::as_u64) {
            Some(VERSION) => {}
            Some(v) => return Err(format!("its version {v} is not one this browser reads")),
            None => return Err("it has no version".to_string()),
        }
        let entries = fields
            .get("decisions")
            .and_then(Value::as_array)
            .ok_or("it has no list of decisions")?;
        let mut decisions = Decisions::default();
        let mut warnings = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let problem = match serde_json::from_value::<FileEntry>(entry.clone()) {
                Err(e) => Some(format!("it is malformed ({e})")),
                Ok(entry) => decisions.restore(entry, &kept).err(),
            };
            if let Some(problem) = problem {
                warnings.push(format!(
                    "ignoring remembered site permission {}: {problem}",
                    index + 1
                ));
            }
        }
        Ok((decisions, warnings))
    }

    /// Adds an entry read from the file, or says why it is dropped.
    fn restore(
        &mut self,
        entry: FileEntry,
        kept: &impl Fn(ContainerId) -> bool,
    ) -> Result<(), String> {
        let session = match entry.container {
            None => Session::Default,
            Some(id) if kept(id) => Session::Container { id },
            Some(_) => {
                return Err("its container no longer exists or keeps nothing on disk".into());
            }
        };
        if !entry.permission.rememberable() {
            return Err(format!(
                "answers to \"{}\" are never remembered",
                entry.permission.words()
            ));
        }
        if site_origin(&entry.origin).as_deref() != Some(entry.origin.as_str()) {
            return Err("its origin is not an http or https origin".into());
        }
        if self.contains(session, &entry.origin, entry.permission) {
            return Err("it repeats an earlier entry".into());
        }
        if self.list.len() >= MAX_DECISIONS {
            return Err(format!("at most {MAX_DECISIONS} answers are kept"));
        }
        self.list.push(Decision {
            session,
            origin: entry.origin,
            permission: entry.permission,
            allowed: entry.allowed,
        });
        Ok(())
    }
}

/// The file: a version and the remembered answers.
#[derive(Serialize)]
struct File {
    version: u64,
    decisions: Vec<FileEntry>,
}

/// One remembered answer in the file. `container` is absent for the profile's own
/// session.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    container: Option<ContainerId>,
    origin: String,
    permission: Permission,
    allowed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "https://a.test";
    const PRIVATE: Session = Session::Private { id: 1 };
    const BOX: Session = Session::Container { id: 3 };

    fn remembered(list: &[(Session, &str, Permission, bool)]) -> Decisions {
        let mut d = Decisions::default();
        for &(session, origin, permission, allowed) in list {
            d.remember(session, origin, &[permission], allowed).unwrap();
        }
        d
    }

    #[test]
    fn origins_are_kept_without_the_trailing_slash_cef_adds() {
        assert_eq!(site_origin("https://a.test/").as_deref(), Some(A));
        assert_eq!(site_origin("https://A.Test").as_deref(), Some(A));
        assert_eq!(
            site_origin("http://127.0.0.1:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        // The default port is not part of the origin.
        assert_eq!(site_origin("https://a.test:443/").as_deref(), Some(A));
    }

    #[test]
    fn only_http_and_https_origins_are_remembered() {
        for odd in [
            "",
            "null",
            "file:///home/user/a.html",
            "data:text/html,x",
            "chrome://settings",
            "https://",
            "https://a.test/page",
            "https://a.test/?x=1",
            "https://user@a.test/",
            "https://a.test:99999/",
            "https://a b.test/",
            "javascript:alert(1)",
        ] {
            assert_eq!(site_origin(odd), None, "{odd:?}");
        }
        let long = format!("https://{}.test", "a".repeat(MAX_ORIGIN_LEN));
        assert_eq!(site_origin(&long), None);
    }

    #[test]
    fn a_request_is_allowed_only_when_every_permission_is_remembered_as_allowed() {
        let d = remembered(&[(Session::Default, A, Permission::Camera, true)]);
        assert_eq!(
            d.verdict(Session::Default, "https://a.test/", &[Permission::Camera]),
            Verdict::Allow
        );
        // The microphone was never allowed: asking for both asks.
        assert_eq!(
            d.verdict(
                Session::Default,
                A,
                &[Permission::Camera, Permission::Microphone]
            ),
            Verdict::Ask
        );
        assert_eq!(d.verdict(Session::Default, A, &[]), Verdict::Ask);
    }

    #[test]
    fn one_remembered_block_denies_the_whole_request() {
        let d = remembered(&[
            (Session::Default, A, Permission::Camera, true),
            (Session::Default, A, Permission::Microphone, false),
        ]);
        assert_eq!(
            d.verdict(
                Session::Default,
                A,
                &[Permission::Camera, Permission::Microphone]
            ),
            Verdict::Block
        );
        assert_eq!(
            d.verdict(
                Session::Default,
                A,
                &[Permission::Microphone, Permission::Notifications]
            ),
            Verdict::Block
        );
    }

    #[test]
    fn answers_belong_to_their_session_and_origin() {
        let d = remembered(&[(Session::Default, A, Permission::Camera, true)]);
        for (session, origin) in [
            (PRIVATE, A),
            (BOX, A),
            (Session::Default, "http://a.test"),
            (Session::Default, "https://a.test:8443"),
            (Session::Default, "https://b.a.test"),
            (Session::Default, "file:///a.test"),
        ] {
            assert_eq!(
                d.verdict(session, origin, &[Permission::Camera]),
                Verdict::Ask,
                "{session:?} {origin}"
            );
        }
    }

    #[test]
    fn the_latest_answer_replaces_the_earlier_one() {
        let mut d = remembered(&[(Session::Default, A, Permission::Camera, true)]);
        d.remember(Session::Default, A, &[Permission::Camera], false)
            .unwrap();
        assert_eq!(d.for_site(Session::Default, A).len(), 1);
        assert_eq!(
            d.verdict(Session::Default, A, &[Permission::Camera]),
            Verdict::Block
        );
    }

    #[test]
    fn answers_that_must_not_be_kept_are_refused() {
        let mut d = Decisions::default();
        for p in Permission::ALL.into_iter().filter(|p| !p.rememberable()) {
            assert!(d.remember(Session::Default, A, &[p], true).is_err());
            // Also when bundled with one that may be kept: nothing is remembered.
            assert!(
                d.remember(Session::Default, A, &[Permission::Camera, p], false)
                    .is_err()
            );
        }
        assert!(
            d.remember(Session::Default, "file:///x", &[Permission::Camera], true)
                .is_err()
        );
        assert_eq!(d, Decisions::default());
    }

    #[test]
    fn screen_capture_and_unavailable_permissions_are_never_remembered() {
        assert!(!Permission::Screen.rememberable());
        assert!(!Permission::SystemAudio.rememberable());
        for p in Permission::ALL {
            if p.unavailable().is_some() {
                assert!(!p.rememberable(), "{p:?}");
            }
        }
    }

    #[test]
    fn the_screen_is_unavailable_only_in_a_wayland_session() {
        for p in Permission::ALL {
            assert_eq!(p.unavailable_in(false), p.unavailable(), "{p:?}");
            if p == Permission::Screen {
                assert_eq!(p.unavailable_in(true), Some(SCREEN_IN_WAYLAND));
            } else {
                assert_eq!(p.unavailable_in(true), p.unavailable(), "{p:?}");
            }
        }
    }

    #[test]
    fn a_wayland_session_is_told_by_its_type_and_display_as_chromium_tells_it() {
        let session = |kind: Option<&str>, display: Option<&str>| {
            let (kind, display) = (kind.map(str::to_string), display.map(str::to_string));
            wayland_session(move |name| match name {
                "XDG_SESSION_TYPE" => kind.clone(),
                "WAYLAND_DISPLAY" => display.clone(),
                _ => None,
            })
        };
        assert!(session(Some("wayland"), Some("wayland-0")));
        // Chromium compares the first seven characters only, and any display value
        // counts, even an empty one.
        assert!(session(Some("wayland-something"), Some("")));
        assert!(!session(Some("wayland"), None));
        assert!(!session(None, Some("wayland-0")));
        assert!(!session(None, None));
        for kind in ["x11", "tty", "", "Wayland", "WAYLAND", " wayland", "waylan"] {
            assert!(!session(Some(kind), Some("wayland-0")), "{kind:?}");
        }
    }

    #[test]
    fn forgetting_restores_asking() {
        let mut d = remembered(&[
            (Session::Default, A, Permission::Camera, true),
            (Session::Default, A, Permission::Notifications, false),
        ]);
        assert!(d.forget(Session::Default, "https://a.test/", Permission::Camera));
        assert!(!d.forget(Session::Default, A, Permission::Camera));
        assert_eq!(
            d.verdict(Session::Default, A, &[Permission::Camera]),
            Verdict::Ask
        );
        assert_eq!(
            d.verdict(Session::Default, A, &[Permission::Notifications]),
            Verdict::Block
        );
    }

    #[test]
    fn a_session_is_forgotten_as_a_whole() {
        let mut d = remembered(&[
            (PRIVATE, A, Permission::Camera, true),
            (Session::Default, A, Permission::Camera, true),
        ]);
        assert!(d.forget_session(PRIVATE));
        assert_eq!(d.verdict(PRIVATE, A, &[Permission::Camera]), Verdict::Ask);
        assert_eq!(
            d.verdict(Session::Default, A, &[Permission::Camera]),
            Verdict::Allow
        );
    }

    #[test]
    fn the_list_is_bounded() {
        let mut d = Decisions::default();
        for i in 0..MAX_DECISIONS {
            d.remember(
                Session::Default,
                &format!("https://h{i}.test"),
                &[Permission::Camera],
                true,
            )
            .unwrap();
        }
        assert!(
            d.remember(Session::Default, A, &[Permission::Camera], true)
                .is_err()
        );
        // Replacing an answer adds nothing and is still possible.
        d.remember(
            Session::Default,
            "https://h0.test",
            &[Permission::Camera],
            false,
        )
        .unwrap();
    }

    #[test]
    fn the_file_keeps_only_sessions_on_disk_and_reads_back() {
        let d = remembered(&[
            (Session::Default, A, Permission::Camera, true),
            (BOX, "https://b.test", Permission::Notifications, false),
            (PRIVATE, A, Permission::Microphone, true),
            (Session::Container { id: 4 }, A, Permission::Camera, true),
        ]);
        let text = d.to_file(|s| s != Session::Container { id: 4 });
        assert!(!text.contains("microphone"));
        let (read, warnings) = Decisions::from_file(&text, |id| id == 3).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            read,
            remembered(&[
                (Session::Default, A, Permission::Camera, true),
                (BOX, "https://b.test", Permission::Notifications, false),
            ])
        );
    }

    #[test]
    fn the_file_format_is_the_documented_one() {
        let text = r#"{"version": 1, "decisions": [
            {"origin": "https://a.test", "permission": "camera", "allowed": true},
            {"container": 3, "origin": "http://b.test:8080", "permission": "multiple_downloads", "allowed": false}
        ]}"#;
        let (read, warnings) = Decisions::from_file(text, |id| id == 3).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            read.verdict(Session::Default, A, &[Permission::Camera]),
            Verdict::Allow
        );
        assert_eq!(
            read.verdict(BOX, "http://b.test:8080/", &[Permission::MultipleDownloads]),
            Verdict::Block
        );
    }

    #[test]
    fn a_broken_file_is_refused_as_a_whole() {
        for text in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"decisions": []}"#,
            r#"{"version": 2, "decisions": []}"#,
            r#"{"version": "1", "decisions": []}"#,
            r#"{"version": 1}"#,
            r#"{"version": 1, "decisions": {}}"#,
            r#"{"version": 1, "decisions": [], "extra": true}"#,
        ] {
            assert!(Decisions::from_file(text, |_| true).is_err(), "{text:?}");
        }
        let huge = format!(
            r#"{{"version": 1, "decisions": [], "pad": "{}"}}"#,
            "x".repeat(MAX_FILE_BYTES)
        );
        assert!(Decisions::from_file(&huge, |_| true).is_err());
    }

    #[test]
    fn broken_entries_are_dropped_with_a_warning_that_names_no_site() {
        let text = r#"{"version": 1, "decisions": [
            {"origin": "https://secret.test", "permission": "teleport", "allowed": true},
            {"origin": "https://secret.test", "permission": "screen", "allowed": true},
            {"origin": "https://secret.test", "permission": "location", "allowed": true},
            {"origin": "https://secret.test/page", "permission": "camera", "allowed": true},
            {"origin": "HTTPS://SECRET.TEST", "permission": "camera", "allowed": true},
            {"origin": "file:///secret", "permission": "camera", "allowed": true},
            {"origin": "https://secret.test", "permission": "camera", "allowed": "yes"},
            {"origin": "https://secret.test", "permission": "camera", "allowed": true, "why": 1},
            {"container": 9, "origin": "https://secret.test", "permission": "camera", "allowed": true},
            {"container": -1, "origin": "https://secret.test", "permission": "camera", "allowed": true},
            42,
            {"origin": "https://secret.test", "permission": "camera", "allowed": true},
            {"origin": "https://secret.test", "permission": "camera", "allowed": false}
        ]}"#;
        let (read, warnings) = Decisions::from_file(text, |id| id == 3).unwrap();
        assert_eq!(warnings.len(), 12, "{warnings:?}");
        assert!(
            warnings.iter().all(|w| !w.contains("secret")),
            "{warnings:?}"
        );
        // The first valid entry wins over its repeat.
        assert_eq!(
            read,
            remembered(&[(
                Session::Default,
                "https://secret.test",
                Permission::Camera,
                true
            )])
        );
    }

    #[test]
    fn entries_past_the_limit_are_dropped() {
        let entries: Vec<String> = (0..MAX_DECISIONS + 3)
            .map(|i| {
                format!(
                    r#"{{"origin": "https://h{i}.test", "permission": "camera", "allowed": true}}"#
                )
            })
            .collect();
        let text = format!(r#"{{"version": 1, "decisions": [{}]}}"#, entries.join(","));
        let (read, warnings) = Decisions::from_file(&text, |_| true).unwrap();
        assert_eq!(read.of_session(Session::Default).count(), MAX_DECISIONS);
        assert_eq!(warnings.len(), 3);
    }

    #[test]
    fn every_permission_has_a_stable_name_that_reads_back() {
        for p in Permission::ALL {
            let name = serde_json::to_string(&p).unwrap();
            assert_eq!(serde_json::from_str::<Permission>(&name).unwrap(), p);
            assert!(!p.words().is_empty());
        }
        assert_eq!(
            serde_json::to_string(&Permission::MultipleDownloads).unwrap(),
            "\"multiple_downloads\""
        );
    }

    #[test]
    fn requests_are_phrased_without_repeats() {
        assert_eq!(sentence(&[]), "");
        assert_eq!(sentence(&[Permission::Camera]), "use your camera");
        assert_eq!(
            sentence(&[
                Permission::Microphone,
                Permission::Camera,
                Permission::Camera
            ]),
            "use your microphone and use your camera"
        );
        assert_eq!(
            sentence(&[
                Permission::Camera,
                Permission::Microphone,
                Permission::Screen
            ]),
            "use your camera, use your microphone and see your screen"
        );
    }
}
