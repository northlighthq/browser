//! Links from other programs: what a second start of the browser on a profile in use
//! hands to the running browser, and what the running browser does with it.
//!
//! Chromium's process singleton passes the second start's whole command line to the
//! running browser (`CefBrowserProcessHandler::OnAlreadyRunningAppRelaunch`). Any
//! program of the user's account can start the browser, so that command line is hostile
//! input from another process: it may name any address, carry any switch, and arrive
//! many times a second. The rules, all pure and tested here:
//!
//! - Switches never apply to the running browser: its switches, profile and windows
//!   were fixed when it started. The names of switches the browser's own start would not
//!   add are reported, cleaned, so that a warning can say they were ignored; their values
//!   never are (they may hold addresses).
//! - Only absolute `http` and `https` addresses are opened, at most
//!   [`MAX_LINKS_PER_START`] per start, each at most [`MAX_URL_LEN`] bytes, without user
//!   information (`https://bank.example@evil.example/` names `evil.example`), spaces,
//!   control characters or percent-encoding in the host. `file:` is refused too: its
//!   path would be read against another process's directory, and a page that program
//!   wrote would open with no reputation check ever having seen it.
//! - At most the user's number of links a minute ([`Rate`]) are opened or asked about;
//!   the rest are refused and counted, never queued, so a program cannot flood the
//!   window with tabs or questions.
//! - What is opened is decided by the "Links from other programs" setting
//!   ([`ProgramLinks`]): ask first (the default), open, or refuse.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Most addresses one start may hand over; the others are refused. A program that
/// opens a link passes one, and "open these in the browser" from a file manager rarely
/// more than a few.
pub const MAX_LINKS_PER_START: usize = 5;

/// Longest address opened, in bytes: the longest a tab keeps across restarts
/// (`saved_session::MAX_URL_LEN`).
pub const MAX_URL_LEN: usize = crate::workspace::saved_session::MAX_URL_LEN;

/// The default of "at most N links a minute". A person following links from a mail
/// client or a chat opens a few a minute; ten leaves room for a burst ("open all") and
/// keeps a program that starts the browser in a loop to ten tabs or questions a minute.
pub const DEFAULT_PER_MINUTE: u32 = 10;
/// The range the setting may take. Zero would be "Refuse"; above sixty a program could
/// open a tab a second, which no person following links does.
pub const MIN_PER_MINUTE: u32 = 1;
pub const MAX_PER_MINUTE: u32 = 60;

/// The window the rate is counted over.
pub const RATE_WINDOW: Duration = Duration::from_secs(60);

/// Most questions waiting for an answer at once: past it, links are refused like links
/// over the rate, so that questions left unanswered do not pile up over minutes.
pub const MAX_WAITING: usize = 10;

/// The name of the group the tabs opened for other programs go into.
pub const GROUP_NAME: &str = "From other apps";

/// Most switch names one warning lists, and the longest name it prints.
const MAX_SWITCH_NAMES: usize = 10;
const MAX_SWITCH_NAME_LEN: usize = 64;

/// Switches every start of the browser has that are not the browser's own lists:
/// the profile (the second start names the same one, or it would not have been handed
/// over), CEF's locale and sign-in promotion switches, Chromium's Wayland activation
/// token (`--xdg-activation-token`, copied from the second start's environment), and the
/// feature lists the browser merges its own into.
pub const STARTUP_SWITCHES: &[&str] = &[
    "user-data-dir",
    "lang",
    "disable-signin-promo-on-avatar-pill-for-testing",
    "xdg-activation-token",
    "enable-features",
    "disable-features",
];

/// The "Links from other programs" setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum ProgramLinks {
    /// A card in the window names the site and asks before anything opens.
    #[default]
    Ask,
    /// The link opens in a tab, marked as opened by another program.
    Open,
    /// Nothing opens; a notice says a link was refused.
    Refuse,
}

/// Why a link from another program was not opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Not an absolute `http` or `https` address.
    Scheme,
    /// Spaces, control characters, no host, a bad port or an encoded host.
    Malformed,
    /// A user name or password before the host.
    Credentials,
    /// Longer than [`MAX_URL_LEN`].
    TooLong,
    /// More than [`MAX_LINKS_PER_START`] in one start.
    TooMany,
    /// More than the user's number a minute, or [`MAX_WAITING`] questions wait.
    Rate,
    /// The setting is "Refuse".
    Setting,
    /// The window cannot hold one more group ([`crate::workspace::spaces::MAX_GROUPS`]).
    NoGroup,
    /// No window is open to show it in.
    NoWindow,
    /// Its tab could not be opened.
    Failed,
}

/// What one start handed over: the addresses that may be opened (cleaned, in order),
/// the refused ones by reason, and the names of the switches the browser's own start
/// would not have added.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Handed {
    pub links: Vec<String>,
    pub refused: Vec<Refusal>,
    pub switches: Vec<String>,
}

/// Reads the command line `argv` of a start handed over (its first entry is the
/// program). Positional arguments are addresses to open; switches are ignored and those
/// not in `own` (names without dashes: the switches the browser's own start adds) are
/// listed by name. As in Chromium's `base::CommandLine`, an argument starting with `-`
/// is a switch until a bare `--`, after which every argument is positional.
pub fn read(argv: &[String], own: &[&str]) -> Handed {
    let mut handed = Handed::default();
    let mut positional = false;
    for arg in argv.iter().skip(1) {
        if !positional && arg == "--" {
            positional = true;
            continue;
        }
        if !positional && arg.len() > 1 && arg.starts_with('-') {
            let name = switch_name(arg);
            if !own.iter().any(|o| *o == name)
                && !STARTUP_SWITCHES.contains(&name.as_str())
                && !handed.switches.contains(&name)
                && handed.switches.len() < MAX_SWITCH_NAMES
            {
                handed.switches.push(name);
            }
            continue;
        }
        if handed.links.len() + handed.refused.len() >= MAX_LINKS_PER_START {
            handed.refused.push(Refusal::TooMany);
            continue;
        }
        match check_link(arg) {
            Ok(url) => handed.links.push(url),
            Err(why) => handed.refused.push(why),
        }
    }
    handed
}

/// A switch's name as a warning may print it: without its dashes and value, lower
/// case, only letters, digits, `-` and `_` (anything else becomes `?`), cut to
/// [`MAX_SWITCH_NAME_LEN`] characters. A program could otherwise write terminal escapes
/// or an address into the browser's log.
fn switch_name(arg: &str) -> String {
    let body = arg.trim_start_matches('-');
    let name = body.split('=').next().unwrap_or(body);
    name.chars()
        .take(MAX_SWITCH_NAME_LEN)
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// Checks one address handed over and returns it with its scheme in lower case; see
/// the module documentation for what is refused. Hosts are read as Chromium reads the
/// address: the authority ends at the first `/`, `\`, `?` or `#`.
pub fn check_link(arg: &str) -> Result<String, Refusal> {
    if arg.len() > MAX_URL_LEN {
        return Err(Refusal::TooLong);
    }
    if arg.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Refusal::Malformed);
    }
    let (scheme, rest) = arg.split_once("://").ok_or(Refusal::Scheme)?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(Refusal::Scheme);
    }
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err(Refusal::Credentials);
    }
    let (host, port) = match authority.strip_prefix('[') {
        // An IPv6 address: `[...]`, then the port if any.
        Some(inner) => {
            let (address, after) = inner.split_once(']').ok_or(Refusal::Malformed)?;
            if address.is_empty()
                || !address
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
            {
                return Err(Refusal::Malformed);
            }
            match after {
                "" => (address, None),
                _ => (
                    address,
                    Some(after.strip_prefix(':').ok_or(Refusal::Malformed)?),
                ),
            }
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    if host.is_empty() || host.contains('%') {
        return Err(Refusal::Malformed);
    }
    if let Some(port) = port
        && (port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(Refusal::Malformed);
    }
    Ok(format!("{scheme}://{rest}"))
}

/// The site a card names for a checked address: its registrable domain in ASCII
/// (an internationalized name in its `xn--` form, so that a lookalike made of other
/// scripts shows as what it is), or its host when it has none (an IP address,
/// `localhost`).
pub fn site(url: &str) -> String {
    crate::security::sites::site_of(url)
        .unwrap_or_else(|| crate::navigation::history::host_of(url).to_ascii_lowercase())
}

/// The links of the last minute that were opened or asked about.
#[derive(Debug, Default)]
pub struct Rate {
    arrivals: VecDeque<Instant>,
}

impl Rate {
    /// Counts a link arriving at `now` if fewer than `per_minute` arrived in the
    /// [`RATE_WINDOW`] before it, and says whether it was counted. Refused links do not
    /// count, so a flood does not keep later links out once it stops.
    pub fn admit(&mut self, now: Instant, per_minute: u32) -> bool {
        while self
            .arrivals
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_WINDOW)
        {
            self.arrivals.pop_front();
        }
        let room = usize::try_from(per_minute).unwrap_or(usize::MAX);
        if self.arrivals.len() >= room {
            return false;
        }
        self.arrivals.push_back(now);
        true
    }
}

/// What happens to one checked link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Open,
    Ask,
    Refuse(Refusal),
}

/// Decides what happens to a checked link arriving at `now` under `mode`, with
/// `waiting` questions unanswered; counts it in `rate` when it is opened or asked
/// about. The setting comes first: "Refuse" refuses without counting.
pub fn decide(
    mode: ProgramLinks,
    per_minute: u32,
    waiting: usize,
    rate: &mut Rate,
    now: Instant,
) -> Decision {
    match mode {
        ProgramLinks::Refuse => Decision::Refuse(Refusal::Setting),
        ProgramLinks::Ask if waiting >= MAX_WAITING => Decision::Refuse(Refusal::Rate),
        _ if !rate.admit(now, per_minute) => Decision::Refuse(Refusal::Rate),
        ProgramLinks::Ask => Decision::Ask,
        ProgramLinks::Open => Decision::Open,
    }
}

/// The setting's value read from a profile file, kept within
/// [`MIN_PER_MINUTE`]..=[`MAX_PER_MINUTE`]; outside it, the default and a warning.
pub fn per_minute(stored: u32) -> (u32, Option<String>) {
    if (MIN_PER_MINUTE..=MAX_PER_MINUTE).contains(&stored) {
        (stored, None)
    } else {
        (
            DEFAULT_PER_MINUTE,
            Some(format!(
                "ignoring {stored} links from other programs a minute: it must be between {MIN_PER_MINUTE} and {MAX_PER_MINUTE}; using {DEFAULT_PER_MINUTE}"
            )),
        )
    }
}

/// The links refused since the user last dismissed the notice that says so, by reason.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    pub setting: u32,
    pub rate: u32,
    pub address: u32,
    pub too_many: u32,
    pub no_group: u32,
    pub no_window: u32,
    pub failed: u32,
}

impl Refused {
    /// Counts one refusal.
    pub fn add(&mut self, why: Refusal) {
        let count = match why {
            Refusal::Setting => &mut self.setting,
            Refusal::Rate => &mut self.rate,
            Refusal::TooMany => &mut self.too_many,
            Refusal::NoGroup => &mut self.no_group,
            Refusal::NoWindow => &mut self.no_window,
            Refusal::Failed => &mut self.failed,
            Refusal::Scheme | Refusal::Malformed | Refusal::Credentials | Refusal::TooLong => {
                &mut self.address
            }
        };
        *count = count.saturating_add(1);
    }

    pub fn total(&self) -> u32 {
        [
            self.setting,
            self.rate,
            self.address,
            self.too_many,
            self.no_group,
            self.no_window,
            self.failed,
        ]
        .iter()
        .fold(0u32, |sum, n| sum.saturating_add(*n))
    }

    /// The notice's text: how many links were refused, then why, each reason once.
    pub fn text(&self, per_minute: u32) -> String {
        let total = self.total();
        let head = if total == 1 {
            "A link from another program was refused".to_string()
        } else {
            format!("{total} links from other programs were refused")
        };
        let mut why = Vec::new();
        if self.setting > 0 {
            why.push(
                "Settings, General, Tabs & memory is set to refuse links from other programs"
                    .to_string(),
            );
        }
        if self.rate > 0 {
            why.push(format!(
                "more arrived than the limit of {per_minute} a minute, or too many questions waited for an answer"
            ));
        }
        if self.too_many > 0 {
            why.push(format!("more than {MAX_LINKS_PER_START} came in one start"));
        }
        if self.address > 0 {
            why.push(
                "only http and https addresses without a user name or password are opened"
                    .to_string(),
            );
        }
        if self.no_group > 0 {
            why.push("the window has no room for one more group".to_string());
        }
        if self.no_window > 0 {
            why.push("no window was open".to_string());
        }
        if self.failed > 0 {
            why.push("a tab could not be opened".to_string());
        }
        format!("{head}: {}.", why.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(args: &[&str]) -> Vec<String> {
        std::iter::once("browser")
            .chain(args.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn web_addresses_are_kept_with_their_scheme_in_lower_case() {
        for (given, kept) in [
            ("https://example.org/", "https://example.org/"),
            ("http://example.org", "http://example.org"),
            (
                "HTTPS://Example.ORG/Path?q=A#F",
                "https://Example.ORG/Path?q=A#F",
            ),
            ("hTtP://127.0.0.1:8080/x", "http://127.0.0.1:8080/x"),
            ("https://[::1]:8443/", "https://[::1]:8443/"),
            ("https://[2001:db8::1]/", "https://[2001:db8::1]/"),
            ("https://localhost/a@b", "https://localhost/a@b"),
            (
                "https://example.org?next=https://a@b",
                "https://example.org?next=https://a@b",
            ),
            ("https://bücher.example/", "https://bücher.example/"),
        ] {
            assert_eq!(check_link(given), Ok(kept.to_string()), "{given}");
        }
    }

    #[test]
    fn other_schemes_are_refused() {
        for url in [
            "javascript:alert(1)",
            "JavaScript://%0aalert(1)",
            "data:text/html,<script>alert(1)</script>",
            "data://text/html,x",
            "file:///etc/passwd",
            "file://localhost/etc/passwd",
            "chrome://settings",
            "chrome-untrusted://new-tab-page/",
            "devtools://devtools/bundled/inspector.html",
            "view-source:https://example.org/",
            "view-source://example.org/",
            "about:blank",
            "blob:https://example.org/uuid",
            "filesystem:https://example.org/temporary/x",
            "ftp://example.org/",
            "ws://example.org/",
            "example.org",
            "//example.org/",
            "https:example.org",
            "https:/example.org",
            "https:/\\example.org",
            "",
            "-",
            "ｈttps://example.org/",
        ] {
            assert_eq!(check_link(url), Err(Refusal::Scheme), "{url}");
        }
    }

    #[test]
    fn credentials_in_the_address_are_refused() {
        for url in [
            "https://bank.example@evil.example/",
            "https://user:pass@example.org/",
            "https://@example.org/",
            "http://a:b@127.0.0.1/",
            "https://bank.example%40x@evil.example/",
        ] {
            assert_eq!(check_link(url), Err(Refusal::Credentials), "{url}");
        }
        // A backslash ends the authority as it does in Chromium: no user information.
        assert_eq!(
            check_link("https://good.example\\@evil.example/"),
            Ok("https://good.example\\@evil.example/".to_string())
        );
    }

    #[test]
    fn malformed_addresses_are_refused() {
        for url in [
            "https://",
            "https:///path",
            "https://:443/",
            "https://example.org:/",
            "https://example.org:http/",
            "https://example.org:123456/",
            "https://example.org:-1/",
            "https://[::1/",
            "https://[]/",
            "https://[::1]x/",
            "https://[evil.example]/",
            "https://exa%6dple.org/",
            "https://example.org/ space",
            "https://example.org/\ttab",
            "https://example.org/\nline",
            "https://example.org/\u{0}nul",
            "https://example.org/\u{1b}[31m",
            "https://example.org/\u{2028}",
            " https://example.org/",
        ] {
            assert_eq!(check_link(url), Err(Refusal::Malformed), "{url:?}");
        }
    }

    #[test]
    fn very_long_addresses_are_refused() {
        let at_limit = format!("https://example.org/{}", "a".repeat(MAX_URL_LEN - 20));
        assert_eq!(at_limit.len(), MAX_URL_LEN);
        assert!(check_link(&at_limit).is_ok());
        let over = format!("{at_limit}a");
        assert_eq!(check_link(&over), Err(Refusal::TooLong));
        // Counted in bytes: multibyte characters do not stretch the limit.
        let wide = format!("https://example.org/{}", "é".repeat(MAX_URL_LEN / 2));
        assert_eq!(check_link(&wide), Err(Refusal::TooLong));
    }

    #[test]
    fn positional_arguments_are_links_and_switches_are_only_named() {
        let handed = read(
            &argv(&[
                "--user-data-dir=/tmp/p",
                "--Remote-Debugging-Port=9222",
                "https://a.example/",
                "--load-extension=/x",
                "-incognito",
                "--remote-debugging-port=1",
                "--no-experiments",
                "http://b.example/",
            ]),
            &["no-experiments"],
        );
        assert_eq!(handed.links, ["https://a.example/", "http://b.example/"]);
        assert!(handed.refused.is_empty());
        // Named once each, in lower case; the browser's own and the startup ones are not.
        assert_eq!(
            handed.switches,
            ["remote-debugging-port", "load-extension", "incognito"]
        );
    }

    #[test]
    fn after_a_double_dash_everything_is_an_address_to_check() {
        let handed = read(
            &argv(&[
                "--x",
                "--",
                "--remote-debugging-port=9222",
                "-weird",
                "https://a.example/",
                "--",
            ]),
            &[],
        );
        assert_eq!(handed.links, ["https://a.example/"]);
        assert_eq!(
            handed.refused,
            [Refusal::Scheme, Refusal::Scheme, Refusal::Scheme]
        );
        assert_eq!(handed.switches, ["x"]);
    }

    #[test]
    fn at_most_five_addresses_count_per_start() {
        let many: Vec<String> = (0..9).map(|i| format!("https://{i}.example/")).collect();
        let mut args: Vec<&str> = vec!["javascript:x"];
        args.extend(many.iter().map(String::as_str));
        let handed = read(&argv(&args), &[]);
        // The refused address counts among the five.
        assert_eq!(handed.links.len(), 4);
        assert_eq!(handed.refused.len(), 6);
        assert_eq!(handed.refused[0], Refusal::Scheme);
        assert!(handed.refused[1..].iter().all(|r| *r == Refusal::TooMany));
    }

    #[test]
    fn switch_names_cannot_write_escapes_or_addresses_into_the_log() {
        let long = format!("--{}", "a".repeat(500));
        let handed = read(
            &argv(&["--evil\u{1b}[2J=x", "--https://evil.example/=1", &long]),
            &[],
        );
        assert_eq!(handed.switches[0], "evil??2j");
        assert_eq!(handed.switches[1], "https???evil?example?");
        assert_eq!(handed.switches[2].len(), MAX_SWITCH_NAME_LEN);
        // At most ten names, however many switches.
        let many: Vec<String> = (0..50).map(|i| format!("--s{i}")).collect();
        let args: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(read(&argv(&args), &[]).switches.len(), MAX_SWITCH_NAMES);
    }

    #[test]
    fn the_first_argument_is_the_program_and_never_a_link() {
        let handed = read(&["https://a.example/".to_string()], &[]);
        assert_eq!(handed, Handed::default());
    }

    #[test]
    fn the_site_shown_is_the_registrable_domain_in_ascii() {
        assert_eq!(site("https://login.bank.example.co.uk/x"), "example.co.uk");
        assert_eq!(site("https://WWW.Example.ORG/"), "example.org");
        assert_eq!(site("https://bücher.example/"), "xn--bcher-kva.example");
        // A Cyrillic "а" in place of the Latin one shows as what it is.
        assert_eq!(site("https://pаypal.com/"), "xn--pypal-4ve.com");
        assert_eq!(site("http://127.0.0.1:8080/"), "127.0.0.1");
        assert_eq!(site("http://localhost:8080/"), "localhost");
    }

    #[test]
    fn the_rate_counts_links_of_the_last_minute() {
        let start = Instant::now();
        let mut rate = Rate::default();
        for i in 0..3 {
            assert!(rate.admit(start + Duration::from_secs(i), 3), "{i}");
        }
        assert!(!rate.admit(start + Duration::from_secs(10), 3));
        assert!(!rate.admit(start + Duration::from_secs(59), 3));
        // A minute after the first, one place is free again.
        assert!(rate.admit(start + Duration::from_secs(60), 3));
        assert!(!rate.admit(start + Duration::from_secs(60), 3));
        assert!(rate.admit(start + Duration::from_secs(61), 3));
    }

    #[test]
    fn refused_links_do_not_use_up_the_rate() {
        let now = Instant::now();
        let mut rate = Rate::default();
        assert!(rate.admit(now, 1));
        for _ in 0..100 {
            assert!(!rate.admit(now, 1));
        }
        assert!(rate.admit(now + RATE_WINDOW, 1));
    }

    #[test]
    fn the_setting_decides_then_the_rate() {
        let now = Instant::now();
        let mut rate = Rate::default();
        assert_eq!(
            decide(ProgramLinks::Refuse, 10, 0, &mut rate, now),
            Decision::Refuse(Refusal::Setting)
        );
        assert_eq!(
            decide(ProgramLinks::Ask, 2, 0, &mut rate, now),
            Decision::Ask
        );
        assert_eq!(
            decide(ProgramLinks::Open, 2, 0, &mut rate, now),
            Decision::Open
        );
        // Two counted (the refusal was not): the third is over the rate.
        assert_eq!(
            decide(ProgramLinks::Open, 2, 0, &mut rate, now),
            Decision::Refuse(Refusal::Rate)
        );
        assert_eq!(
            decide(ProgramLinks::Ask, 2, 0, &mut rate, now),
            Decision::Refuse(Refusal::Rate)
        );
    }

    #[test]
    fn questions_waiting_are_bounded() {
        let now = Instant::now();
        let mut rate = Rate::default();
        assert_eq!(
            decide(ProgramLinks::Ask, 60, MAX_WAITING - 1, &mut rate, now),
            Decision::Ask
        );
        assert_eq!(
            decide(ProgramLinks::Ask, 60, MAX_WAITING, &mut rate, now),
            Decision::Refuse(Refusal::Rate)
        );
        // Opening directly leaves nothing waiting.
        assert_eq!(
            decide(ProgramLinks::Open, 60, MAX_WAITING, &mut rate, now),
            Decision::Open
        );
    }

    #[test]
    fn the_rate_setting_is_kept_within_its_range() {
        assert_eq!(per_minute(10), (10, None));
        assert_eq!(per_minute(MIN_PER_MINUTE), (MIN_PER_MINUTE, None));
        assert_eq!(per_minute(MAX_PER_MINUTE), (MAX_PER_MINUTE, None));
        for bad in [0, MAX_PER_MINUTE + 1, u32::MAX] {
            let (value, warning) = per_minute(bad);
            assert_eq!(value, DEFAULT_PER_MINUTE, "{bad}");
            assert!(warning.is_some(), "{bad}");
        }
    }

    #[test]
    fn the_notice_counts_refused_links_and_names_each_reason_once() {
        let mut refused = Refused::default();
        refused.add(Refusal::Setting);
        assert_eq!(
            refused.text(10),
            "A link from another program was refused: Settings, General, Tabs & memory is set to refuse links from other programs."
        );
        refused.add(Refusal::Setting);
        refused.add(Refusal::Rate);
        refused.add(Refusal::Scheme);
        refused.add(Refusal::Credentials);
        assert_eq!(refused.total(), 5);
        assert_eq!(
            refused.text(10),
            "5 links from other programs were refused: Settings, General, Tabs & memory is set to refuse links from other programs; more arrived than the limit of 10 a minute, or too many questions waited for an answer; only http and https addresses without a user name or password are opened."
        );
    }
}
