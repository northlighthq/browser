//! Links to other programs: `mailto:`, `tel:` and any scheme Chromium does not load
//! itself (`zoommtg:`, `magnet:`, `steam:`).
//!
//! Chromium in Alloy style has no dialog for these: such a link replaced the page with
//! an error document, losing what was typed into it. The browser cancels the navigation
//! before it starts and asks in the page's tab whether to hand the address to the
//! desktop's handler for it. Handing addresses to other programs is a known attack
//! surface (protocol handler abuse), so the address is checked here first: a few schemes
//! that have been used to run code from a link are refused outright, and the user sees
//! the address before anything is opened.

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

/// Schemes refused even when the user would agree, because their handlers have run code
/// or searched the disk from a link: `ms-msdt` (CVE-2022-30190), `search-ms` and `search`
/// (Windows Search pointed at a remote share, used to deliver malware), `ms-officecmd`
/// (CVE-2021-42294 class, launches Office with arguments), `vbscript` (script), and
/// `shell` (Explorer's shell folders).
const REFUSED: &[&str] = &[
    "ms-msdt",
    "search-ms",
    "search",
    "ms-officecmd",
    "vbscript",
    "shell",
];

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
    /// The scheme's handlers have run code from links (see [`REFUSED`]).
    Dangerous(String),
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
            Refusal::Dangerous(scheme) => write!(
                f,
                "links to {scheme}: are never opened: their programs have been used to run code from a link"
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
/// offered to the desktop's handler.
pub fn check(url: &str) -> Result<(), Refusal> {
    if url.len() > MAX_LEN {
        return Err(Refusal::TooLong(url.len()));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Refusal::Malformed);
    }
    match external_scheme(url) {
        Some(scheme) if REFUSED.contains(&scheme.as_str()) => Err(Refusal::Dangerous(scheme)),
        _ => Ok(()),
    }
}

/// The origin of web address `url` (`scheme://host[:port]`, the scheme lowercased),
/// without a user name or password, which could pose as a host (`https://bank.example@
/// evil.example`); `None` for anything but http and https.
fn web_origin(url: &str) -> Option<String> {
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

    #[test]
    fn every_dangerous_scheme_is_refused_in_any_case() {
        for scheme in REFUSED {
            let url = format!("{}:x", scheme.to_ascii_uppercase());
            assert_eq!(
                check(&url),
                Err(Refusal::Dangerous(scheme.to_string())),
                "{url}"
            );
        }
    }

    #[test]
    fn long_or_split_addresses_are_refused() {
        let long = format!("mailto:{}", "a".repeat(MAX_LEN));
        assert_eq!(check(&long), Err(Refusal::TooLong(long.len())));
        for url in [
            "mailto:a@b.test --x",
            "mailto:a\n@b.test",
            "tel:\u{0}1",
            "tel:1\u{a0}2",
        ] {
            assert_eq!(check(url), Err(Refusal::Malformed), "{url:?}");
        }
        assert_eq!(check("mailto:a@b.test?subject=Hi%20there"), Ok(()));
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
