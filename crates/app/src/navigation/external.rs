//! Links to other programs: `mailto:`, `tel:` and any scheme Chromium does not load
//! itself (`zoommtg:`, `magnet:`).
//!
//! Chromium in Alloy style has no dialog for these: such a link replaced the page with
//! an error document, losing what was typed into it. The browser cancels the navigation
//! before it starts and asks in the page's tab whether to hand the address to the
//! desktop's handler for it. Handing addresses to other programs is a known attack
//! surface (protocol handler abuse), so the address is checked here first: schemes whose
//! programs have opened remote files or run code from a link are refused by default
//! ([`REFUSED`]), a one-character scheme (a drive letter: `c:/…/evil.exe`) is always
//! refused, and the user sees the address before anything is opened.
//!
//! The user may move any scheme between "ask" and "refuse" ([`Overrides`], ADR 0080).
//! Only those changes are kept, so a default changed in a later release reaches
//! everyone who left the scheme alone.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Schemes Chromium loads itself, which are never handed to another program. Anything
/// else is external.
const INTERNAL: &[&str] = &[
    "http",
    "https",
    "file",
    "data",
    "blob",
    "filesystem",
    "about",
    "javascript",
    "view-source",
    "ws",
    "wss",
    // Chromium's own pages, its error pages, extensions (the PDF viewer) and DevTools.
    "chrome",
    "chrome-error",
    "chrome-extension",
    "chrome-untrusted",
    "devtools",
];

/// What the browser does with links to a scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum SchemePolicy {
    /// The tab asks; nothing opens until the user chooses Open.
    Ask,
    /// Never handed to another program; the tab says why.
    Refuse,
}

/// A scheme refused by default, and why: the reason the settings and the refusal show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct RefusedScheme {
    pub scheme: &'static str,
    pub reason: &'static str,
}

const fn refused(scheme: &'static str, reason: &'static str) -> RefusedScheme {
    RefusedScheme { scheme, reason }
}

/// Office's schemes: `ofe|u|https://…` makes Word, Excel or PowerPoint open a document
/// from a server the page names, outside the browser's download checks.
const OFFICE: &str = "Opens a document from a server the page chooses in an Office program";
/// Compiled HTML help (`.chm`) runs script with the user's local rights.
const HTML_HELP: &str = "Opens compiled HTML help, which can run script with your rights";
/// Network file systems: `xdg-open` hands them to a file manager, which mounts the share
/// the page names and shows its files as local ones.
const NETWORK_FILES: &str =
    "Mounts a network share the page chooses and shows its files as if they were yours";

/// Schemes refused by default, the same on every platform (a scheme no program handles
/// is refused harmlessly). Each has had its programs used against the user from a
/// link; the reason says how. Every other external scheme is asked about.
pub const REFUSED: &[RefusedScheme] = &[
    // CVE-2022-30190 ("Follina"): the diagnostics tool ran code from a link.
    refused(
        "ms-msdt",
        "The Windows diagnostics tool has run code from a link (CVE-2022-30190)",
    ),
    // Windows Search pointed at a remote share, used to deliver malware.
    refused(
        "search-ms",
        "Shows files from a remote share the page chooses as a Windows search",
    ),
    refused(
        "search",
        "Shows files from a remote share the page chooses as a Windows search",
    ),
    // Office's launcher took arguments from the link (CVE-2021-42294 class).
    refused(
        "ms-officecmd",
        "Starts Office with arguments the page chooses",
    ),
    refused("vbscript", "Runs a script"),
    // Explorer's shell folders.
    refused("shell", "Opens Explorer's shell folders"),
    refused("ms-word", OFFICE),
    refused("ms-excel", OFFICE),
    refused("ms-powerpoint", OFFICE),
    // App Installer installed packages from the web; Microsoft turned the handler off
    // by default in December 2023 after it was used to deliver malware.
    refused(
        "ms-appinstaller",
        "Installs an app package from a server the page chooses",
    ),
    // Opens the address in Edge, outside this browser's protections.
    refused(
        "microsoft-edge",
        "Opens the page in another browser, outside this one's protections",
    ),
    // Help and Support Center (CVE-2010-1885).
    refused(
        "hcp",
        "Windows Help and Support Center has run code from a link (CVE-2010-1885)",
    ),
    refused("ms-its", HTML_HELP),
    refused("mk", HTML_HELP),
    refused("its", HTML_HELP),
    // Java Web Start downloads and runs an application.
    refused("jnlp", "Downloads and runs a Java application"),
    // Directory lookups at a server the page names, which can send Windows credentials.
    refused("ldap", "Connects to a directory server the page chooses"),
    // Windows' account setup screens.
    refused(
        "ms-cxh",
        "Opens Windows account setup screens, which a page could use to pose as Windows",
    ),
    refused(
        "ms-settings",
        "Opens the system's settings at a page the page chooses",
    ),
    // `steam://run/<app>//<arguments>` hands the page's arguments to a game, which has
    // run code from a link (ReVuln, "Steam Browser Protocol Insecurity", 2012).
    refused(
        "steam",
        "Starts games with arguments the page chooses, which has run code from a link",
    ),
    refused("smb", NETWORK_FILES),
    refused("cifs", NETWORK_FILES),
    refused("nfs", NETWORK_FILES),
    refused("sftp", NETWORK_FILES),
    refused("afp", NETWORK_FILES),
    refused("dav", NETWORK_FILES),
    refused("davs", NETWORK_FILES),
    // GNOME's help viewer (yelp) has read local files for a page from a `ghelp:` link
    // (CVE-2025-3155).
    refused(
        "ghelp",
        "The help viewer has read your files for a page (CVE-2025-3155)",
    ),
    refused(
        "help",
        "The help viewer has read your files for a page (CVE-2025-3155)",
    ),
];

/// The user's changes to the default policies, by lowercase scheme. Only a policy that
/// differs from the default is kept ([`set`]).
pub type Overrides = BTreeMap<String, SchemePolicy>;

/// Why scheme `scheme` (lowercase) is refused by default, if it is.
pub fn refused_by_default(scheme: &str) -> Option<&'static RefusedScheme> {
    REFUSED.iter().find(|r| r.scheme == scheme)
}

/// The default policy for `scheme` (lowercase).
pub fn default_policy(scheme: &str) -> SchemePolicy {
    match refused_by_default(scheme) {
        Some(_) => SchemePolicy::Refuse,
        None => SchemePolicy::Ask,
    }
}

/// The policy for `scheme` (lowercase) under the user's `overrides`.
pub fn policy(scheme: &str, overrides: &Overrides) -> SchemePolicy {
    overrides
        .get(scheme)
        .copied()
        .unwrap_or_else(|| default_policy(scheme))
}

/// `scheme` as a key of [`Overrides`]: an external scheme of two characters or more,
/// lowercase. Refuses anything else, saying why: an internal scheme, a drive letter, or
/// text that is no scheme.
fn overridable(scheme: &str) -> Result<String, String> {
    // Shown cut: it may come from a file anyone could write.
    let shown: String = scheme.chars().take(64).collect();
    match external_scheme(&format!("{scheme}:")) {
        Some(lower) if lower == scheme && scheme.len() > 1 => Ok(lower),
        Some(lower) if lower != scheme => Err(format!("{shown:?} is not written in lowercase")),
        Some(_) => Err(format!(
            "{shown:?} is one character, a drive letter: such links are always refused"
        )),
        None => Err(format!(
            "{shown:?} is not the scheme of a link to another program"
        )),
    }
}

/// Sets the user's policy for `scheme`, or puts it back to the default (`None`). A
/// policy equal to the default is not kept, so a default changed later applies.
/// Refuses a scheme that cannot have a policy of its own (see [`overridable`]).
pub fn set(
    overrides: &mut Overrides,
    scheme: &str,
    policy: Option<SchemePolicy>,
) -> Result<(), String> {
    let scheme = overridable(scheme)?;
    match policy.filter(|p| *p != default_policy(&scheme)) {
        Some(policy) => overrides.insert(scheme, policy),
        None => overrides.remove(&scheme),
    };
    Ok(())
}

/// The overrides kept from `saved` (the `external_schemes` field of `settings.json`),
/// and a warning for each one dropped: a name that is not an overridable scheme
/// ([`overridable`]) is dropped alone. An entry equal to today's default is kept: it is
/// the user's choice if a later default changes.
pub fn restore(saved: &Overrides) -> (Overrides, Vec<String>) {
    let mut kept = Overrides::new();
    let mut warnings = Vec::new();
    for (scheme, policy) in saved {
        match overridable(scheme) {
            Ok(scheme) => {
                kept.insert(scheme, *policy);
            }
            Err(why) => warnings.push(format!(
                "ignoring a policy for links to other programs: {why}"
            )),
        }
    }
    (kept, warnings)
}

/// Longest address handed to another program; longer ones are refused. Real `mailto:`
/// links with a body stay far below it.
const MAX_LEN: usize = 2048;

/// Longest part of the address the question shows; the rest is cut with an ellipsis.
const SHOWN_LEN: usize = 120;

/// The scheme of `url`, lowercased, when it is one Chromium does not load itself (see
/// [`INTERNAL`]); `None` for internal schemes and for text without a valid scheme.
pub fn external_scheme(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !valid {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    (!INTERNAL.contains(&scheme.as_str())).then_some(scheme)
}

/// Why an external address is not offered to another program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Refused by default: the scheme's programs have been used against the user from a
    /// link (see [`REFUSED`]).
    Dangerous(&'static RefusedScheme),
    /// The user chose to refuse links to this scheme.
    RefusedByUser(String),
    /// A one-character scheme: a drive letter (`c:/…/evil.exe`), which Windows would
    /// open as a file. Refused whatever the settings say.
    DriveLetter,
    /// Longer than [`MAX_LEN`].
    TooLong(usize),
    /// Holds control characters or spaces, which a handler's command line could split.
    Malformed,
    /// Asked by a frame inside the page that is not of the page's origin (an
    /// advertisement, say), named as [`asking_origin`] shows it.
    ForeignFrame(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Dangerous(refused) => write!(
                f,
                "links to {}: are refused by default. {}. Settings › Advanced › Links to other programs can let the browser ask instead",
                refused.scheme,
                refused.reason
            ),
            Refusal::RefusedByUser(scheme) => write!(
                f,
                "links to {scheme}: are refused in Settings › Advanced › Links to other programs"
            ),
            Refusal::DriveLetter => f.write_str(
                "the link names a file on a drive, not another program; such links are never opened",
            ),
            Refusal::TooLong(len) => write!(
                f,
                "the link is {len} characters long; links to other programs are opened up to {MAX_LEN}"
            ),
            Refusal::Malformed => f.write_str("the link holds spaces or control characters"),
            Refusal::ForeignFrame(frame) => write!(
                f,
                "a frame of {frame} inside this page asked to open a link in another program; links from frames of other sites are never opened"
            ),
        }
    }
}

/// Checks external address `url` (one [`external_scheme`] accepted) before it may be
/// offered to the desktop's handler, under the user's `overrides`.
pub fn check(url: &str, overrides: &Overrides) -> Result<(), Refusal> {
    let scheme = external_scheme(url).unwrap_or_default();
    if scheme.len() == 1 {
        return Err(Refusal::DriveLetter);
    }
    if url.len() > MAX_LEN {
        return Err(Refusal::TooLong(url.len()));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Refusal::Malformed);
    }
    match (policy(&scheme, overrides), refused_by_default(&scheme)) {
        (SchemePolicy::Ask, _) => Ok(()),
        (SchemePolicy::Refuse, Some(refused)) => Err(Refusal::Dangerous(refused)),
        (SchemePolicy::Refuse, None) => Err(Refusal::RefusedByUser(scheme)),
    }
}

/// The origin of web address `url` (`scheme://host[:port]`, the scheme lowercased),
/// without a user name or password, which could pose as a host (`https://bank.example@
/// evil.example`); `None` for anything but http and https.
pub fn web_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// What a question names for a page at `url`: its origin, or the address itself when
/// it has none (a local file, `about:blank`).
pub fn shown_origin(url: &str) -> String {
    web_origin(url).unwrap_or_else(|| url.to_string())
}

/// Who asks to open a link to another program: the origin of the frame whose
/// navigation it is (`frame`, that frame's address), not the tab's page, whose name a
/// frame of another site (an advertisement) would otherwise borrow. `page` is the
/// tab's page address when the frame is one inside it, `None` when the frame is the
/// page itself. A frame inside the page is asked about only when it has the page's own
/// http(s) origin; any other frame is refused without a question, including frames
/// whose address says nothing of the origin they act for (`about:blank`, `about:srcdoc`,
/// `data:`, `blob:`).
pub fn asking_origin(frame: &str, page: Option<&str>) -> Result<String, Refusal> {
    let Some(page) = page else {
        return Ok(shown_origin(frame));
    };
    match (web_origin(frame), web_origin(page)) {
        (Some(frame), Some(page)) if frame == page => Ok(frame),
        (Some(frame), _) => Err(Refusal::ForeignFrame(frame)),
        // Named by its scheme alone (`about:`, `data:`): the rest is the page's to write.
        (None, _) => Err(Refusal::ForeignFrame(match frame.split_once(':') {
            Some((scheme, _)) if !scheme.is_empty() => format!("{scheme}:"),
            _ => "an unknown address".to_string(),
        })),
    }
}

/// What the question about `url` names: the address for an e-mail, the number for a
/// call, otherwise the address itself, each cut to [`SHOWN_LEN`] characters.
pub fn describe(url: &str) -> String {
    let scheme = external_scheme(url).unwrap_or_default();
    let rest = url.split_once(':').map_or(url, |(_, rest)| rest);
    let what = match scheme.as_str() {
        "mailto" => {
            let to = rest.split('?').next().unwrap_or_default();
            if to.is_empty() {
                "a new e-mail".to_string()
            } else {
                format!("an e-mail to {}", percent_decoded(to))
            }
        }
        "tel" | "callto" => format!("a call to {}", percent_decoded(rest)),
        "sms" => format!(
            "a message to {}",
            percent_decoded(rest.split('?').next().unwrap_or(""))
        ),
        _ => url.to_string(),
    };
    cut(&what, SHOWN_LEN)
}

/// `text` with `%XX` escapes of printable ASCII decoded, so an address reads as typed;
/// anything else (control characters, bytes above ASCII) stays escaped.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .filter(|b| b.is_ascii_graphic() || *b == b' ');
        match decoded {
            Some(b) => {
                out.push(char::from(b));
                i += 3;
            }
            None => {
                let ch = text[i..].chars().next().unwrap_or_default();
                out.push(ch);
                i += ch.len_utf8().max(1);
            }
        }
    }
    out
}

fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_schemes_are_never_external_whatever_their_case() {
        for scheme in INTERNAL {
            assert_eq!(external_scheme(&format!("{scheme}:x")), None, "{scheme}");
            let upper = scheme.to_ascii_uppercase();
            assert_eq!(external_scheme(&format!("{upper}:x")), None, "{upper}");
        }
    }

    #[test]
    fn other_schemes_are_external_and_lowercased() {
        assert_eq!(
            external_scheme("mailto:a@b.test").as_deref(),
            Some("mailto")
        );
        assert_eq!(external_scheme("TEL:+34600").as_deref(), Some("tel"));
        assert_eq!(external_scheme("web+app:x").as_deref(), Some("web+app"));
    }

    #[test]
    fn text_without_a_valid_scheme_is_not_external() {
        for text in [
            "",
            "no scheme",
            ":x",
            "1abc:x",
            "a b:x",
            "ma%69lto:x",
            "example.org",
        ] {
            assert_eq!(external_scheme(text), None, "{text:?}");
        }
    }

    /// `text` with every other ASCII letter in upper case.
    fn mixed_case(text: &str) -> String {
        text.chars()
            .enumerate()
            .map(|(i, c)| {
                if i % 2 == 0 {
                    c.to_ascii_uppercase()
                } else {
                    c
                }
            })
            .collect()
    }

    #[test]
    fn every_dangerous_scheme_is_refused_in_any_case() {
        let none = Overrides::new();
        for refused in REFUSED {
            for scheme in [
                refused.scheme.to_string(),
                refused.scheme.to_ascii_uppercase(),
                mixed_case(refused.scheme),
            ] {
                let url = format!("{scheme}:x");
                assert_eq!(
                    check(&url, &none),
                    Err(Refusal::Dangerous(refused)),
                    "{url}"
                );
            }
        }
    }

    #[test]
    fn refused_schemes_are_unique_valid_lowercase_and_explained() {
        for (i, refused) in REFUSED.iter().enumerate() {
            assert_eq!(overridable(refused.scheme), Ok(refused.scheme.to_string()));
            assert!(!refused.reason.is_empty() && !refused.reason.ends_with('.'));
            assert!(
                REFUSED[i + 1..].iter().all(|r| r.scheme != refused.scheme),
                "{}",
                refused.scheme
            );
        }
    }

    #[test]
    fn drive_letters_are_refused_whatever_the_settings() {
        let mut every = Overrides::new();
        for letter in ['c', 'z'] {
            // Not even a file written by another program can let them through.
            every.insert(letter.to_string(), SchemePolicy::Ask);
        }
        for url in [
            "c:/x/evil.exe",
            "C:\\x",
            "C:/Users/Public/Downloads/evil.exe",
            "z:x",
            "c:",
        ] {
            assert_eq!(check(url, &every), Err(Refusal::DriveLetter), "{url}");
            assert_eq!(
                check(url, &Overrides::new()),
                Err(Refusal::DriveLetter),
                "{url}"
            );
        }
        assert!(set(&mut Overrides::new(), "c", Some(SchemePolicy::Ask)).is_err());
    }

    #[test]
    fn other_schemes_are_asked_about_by_default() {
        for url in [
            "mailto:a@b.test",
            "zoommtg://zoom.us/join",
            "magnet:?xt=urn:x",
            "tel:1",
        ] {
            assert_eq!(check(url, &Overrides::new()), Ok(()), "{url}");
        }
    }

    #[test]
    fn the_user_can_ask_about_a_refused_scheme_or_refuse_another() {
        let mut overrides = Overrides::new();
        set(&mut overrides, "steam", Some(SchemePolicy::Ask)).unwrap();
        set(&mut overrides, "zoommtg", Some(SchemePolicy::Refuse)).unwrap();
        assert_eq!(check("steam://run/1", &overrides), Ok(()));
        assert_eq!(
            check("ZoomMtg://zoom.us/join", &overrides),
            Err(Refusal::RefusedByUser("zoommtg".into()))
        );
    }

    #[test]
    fn an_override_is_kept_only_while_it_differs_from_the_default() {
        let mut overrides = Overrides::new();
        for refused in REFUSED {
            set(&mut overrides, refused.scheme, Some(SchemePolicy::Refuse)).unwrap();
        }
        set(&mut overrides, "mailto", Some(SchemePolicy::Ask)).unwrap();
        assert!(overrides.is_empty(), "{overrides:?}");
        set(&mut overrides, "ms-word", Some(SchemePolicy::Ask)).unwrap();
        set(&mut overrides, "magnet", Some(SchemePolicy::Refuse)).unwrap();
        assert_eq!(overrides.len(), 2);
        set(&mut overrides, "ms-word", Some(SchemePolicy::Refuse)).unwrap();
        set(&mut overrides, "magnet", None).unwrap();
        assert!(overrides.is_empty(), "{overrides:?}");
    }

    #[test]
    fn only_lowercase_external_schemes_can_be_overridden() {
        for scheme in [
            "",
            "c",
            "http",
            "HTTPS",
            "javascript",
            "Steam",
            "a b",
            "1x",
            "mailto:",
        ] {
            let mut overrides = Overrides::new();
            assert!(
                set(&mut overrides, scheme, Some(SchemePolicy::Refuse)).is_err(),
                "{scheme:?}"
            );
            assert!(overrides.is_empty());
        }
        assert!(set(&mut Overrides::new(), "web+app", Some(SchemePolicy::Refuse)).is_ok());
    }

    #[test]
    fn ill_formed_overrides_in_the_file_are_dropped_alone_with_a_warning() {
        let saved: Overrides = [
            ("steam", SchemePolicy::Ask),
            ("c", SchemePolicy::Ask),
            ("http", SchemePolicy::Refuse),
            ("MS-MSDT", SchemePolicy::Ask),
            ("zoommtg", SchemePolicy::Refuse),
            ("mailto", SchemePolicy::Ask),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let (kept, warnings) = restore(&saved);
        let expected: Overrides = [
            ("steam", SchemePolicy::Ask),
            ("zoommtg", SchemePolicy::Refuse),
            ("mailto", SchemePolicy::Ask),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        assert_eq!(kept, expected);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("drive letter")));
        assert!(warnings.iter().any(|w| w.contains("lowercase")));
    }

    #[test]
    fn long_or_split_addresses_are_refused() {
        let long = format!("mailto:{}", "a".repeat(MAX_LEN));
        assert_eq!(
            check(&long, &Overrides::new()),
            Err(Refusal::TooLong(long.len()))
        );
        for url in [
            "mailto:a@b.test --x",
            "mailto:a\n@b.test",
            "tel:\u{0}1",
            "tel:1\u{a0}2",
        ] {
            assert_eq!(
                check(url, &Overrides::new()),
                Err(Refusal::Malformed),
                "{url:?}"
            );
        }
        assert_eq!(
            check("mailto:a@b.test?subject=Hi%20there", &Overrides::new()),
            Ok(())
        );
    }

    #[test]
    fn describes_mail_calls_and_messages_by_their_recipient() {
        assert_eq!(
            describe("mailto:ana%40b.test?subject=x"),
            "an e-mail to ana@b.test"
        );
        assert_eq!(describe("mailto:?body=x"), "a new e-mail");
        assert_eq!(describe("tel:+34%20600"), "a call to +34 600");
        assert_eq!(describe("sms:+34600?body=hi"), "a message to +34600");
        assert_eq!(describe("zoommtg://zoom.us/join"), "zoommtg://zoom.us/join");
    }

    #[test]
    fn escapes_of_control_characters_and_non_ascii_stay_escaped() {
        assert_eq!(describe("mailto:a%0Ab%C3%A9"), "an e-mail to a%0Ab%C3%A9");
        assert_eq!(describe("mailto:%"), "an e-mail to %");
        assert_eq!(describe("mailto:é%4"), "an e-mail to é%4");
    }

    #[test]
    fn long_descriptions_are_cut() {
        let shown = describe(&format!("magnet:?xt={}", "a".repeat(300)));
        assert_eq!(shown.chars().count(), SHOWN_LEN + 1);
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn the_page_itself_is_named_by_its_origin_without_user_information() {
        assert_eq!(
            asking_origin("https://bank.example/account?x=1", None),
            Ok("https://bank.example".to_string())
        );
        assert_eq!(
            asking_origin("HTTPS://bank.example@evil.example:8443/x", None),
            Ok("https://evil.example:8443".to_string())
        );
        assert_eq!(
            asking_origin("file:///home/a/page.html", None),
            Ok("file:///home/a/page.html".to_string())
        );
    }

    #[test]
    fn a_frame_of_the_page_s_origin_is_named_by_its_own_origin() {
        assert_eq!(
            asking_origin(
                "https://bank.example/frame.html",
                Some("https://bank.example/")
            ),
            Ok("https://bank.example".to_string())
        );
    }

    #[test]
    fn a_frame_of_another_origin_is_refused_and_named() {
        for frame in [
            "https://ads.example/banner",
            "https://bank.example.evil.example/",
            "http://bank.example/",
            "https://bank.example:444/",
            "https://bank.example@ads.example/",
        ] {
            let refused = asking_origin(frame, Some("https://bank.example/home"));
            let Err(Refusal::ForeignFrame(named)) = &refused else {
                panic!("{frame}: {refused:?}");
            };
            assert_ne!(named, "https://bank.example", "{frame}");
        }
        assert_eq!(
            asking_origin("https://ads.example/x", Some("https://bank.example/")),
            Err(Refusal::ForeignFrame("https://ads.example".to_string()))
        );
    }

    #[test]
    fn a_frame_whose_address_hides_its_origin_is_refused() {
        for frame in [
            "about:blank",
            "about:srcdoc",
            "data:text/html,<a href=tel:1>x</a>",
            "blob:https://bank.example/0b1c",
            "",
        ] {
            assert!(
                matches!(
                    asking_origin(frame, Some("https://bank.example/")),
                    Err(Refusal::ForeignFrame(_))
                ),
                "{frame:?}"
            );
        }
    }
}
