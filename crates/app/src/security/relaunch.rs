//! Links from other programs: the addresses a start of the browser names, both a second
//! start on a profile in use, which Chromium hands to the running browser, and the
//! browser's own first start; and what the browser does with them.
//!
//! Chromium's process singleton passes the second start's whole command line to the
//! running browser (`CefBrowserProcessHandler::OnAlreadyRunningAppRelaunch`); a first
//! start is how a link clicked in a mail client arrives while the browser is closed.
//! Any program of the user's account can start the browser, so those addresses are
//! hostile input from another process: they may name anything, come with any switch,
//! and arrive many times a second. The rules, all pure and tested here:
//!
//! - Switches never apply to the running browser: its switches, profile and windows
//!   were fixed when it started. The names of switches the browser's own start would not
//!   add are reported, cleaned, so that a warning can say they were ignored; their values
//!   never are (they may hold addresses).
//! - Only absolute `http` and `https` addresses are opened, at most
//!   [`MAX_LINKS_PER_START`] per start, each at most [`MAX_URL_LEN`] bytes, without user
//!   information (`https://bank.example@evil.example/` names `evil.example`), spaces,
//!   control characters or percent-encoding in the host.
//! - On Linux, local pages too: an absolute `file://` URL (no host but `localhost`)
//!   naming an `.html` or `.htm` file, because the desktop entry registers the browser
//!   for HTML files and a file manager's "Open with" passes them so. The path is decoded
//!   strictly (`navigation::file_urls`), and on a worker thread it must resolve, every
//!   symbolic link followed, to a regular `.html` or `.htm` file outside the profile
//!   ([`judge_file`]); the tab opens that resolved file. Such a page is always asked
//!   about, whatever the setting says ("Refuse" still refuses): a program could have
//!   written it a moment before, and no reputation check has ever seen it.
//! - At most the user's number of links a minute ([`Rate`]) are opened or asked about;
//!   the rest are refused and counted, never queued, so a program cannot flood the
//!   window with tabs or questions.
//! - What is opened is decided by the "Links from other programs" setting
//!   ([`ProgramLinks`]): ask first (the default), open, or refuse.
//! - A first start's addresses follow the same rules ([`first_start`]), with one
//!   exception: a start that opens a DevTools port (allowed on throwaway profiles only,
//!   `guard`) opens its first address in its first tab as given, if it is an `http` or
//!   `https` address these rules accept. Whoever holds that port can open any page
//!   without a question anyway (DevTools' `/json/new`), so asking would protect nothing
//!   and would only stop the test and benchmark tools that start the browser so.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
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

/// A link from another program, checked; its kind decides what the setting does with
/// it ([`decide`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// An `http` or `https` address, its scheme in lower case.
    Web(String),
    /// The absolute path a `file://` URL names, decoded, of an `.html` or `.htm` file;
    /// not yet looked at on disk ([`judge_file`]).
    File(String),
}

/// Why a link from another program was not opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Not an absolute `http` or `https` address, nor (on Linux) a `file://` URL.
    Scheme,
    /// Spaces, control characters, no host, a bad port or an encoded host.
    Malformed,
    /// A user name or password before the host.
    Credentials,
    /// Longer than [`MAX_URL_LEN`].
    TooLong,
    /// More than [`MAX_LINKS_PER_START`] in one start.
    TooMany,
    /// A local file that is not an `.html` or `.htm` file, is missing, is not a regular
    /// file, or is inside the browser's profile.
    File,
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

/// What one start handed over: the links that may be opened (checked, in order), the
/// refused ones by reason, and the names of the switches the browser's own start would
/// not have added.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Handed {
    pub links: Vec<Link>,
    pub refused: Vec<Refusal>,
    pub switches: Vec<String>,
}

/// What the browser's own start opens: the address of its first tab when the start
/// gave one that opens without the rules ([`first_start`]), and the links that follow
/// them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FirstStart {
    /// `None`: the first tab shows what a start without an address shows.
    pub first_tab: Option<String>,
    pub handed: Handed,
}

/// Reads the command line `argv` of a start handed over (its first entry is the
/// program). Positional arguments are addresses to open; switches are ignored and those
/// not in `own` (names without dashes: the switches the browser's own start adds) are
/// listed by name. As in Chromium's `base::CommandLine`, an argument starting with `-`
/// is a switch until a bare `--`, after which every argument is positional.
pub fn read(argv: &[String], own: &[&str]) -> Handed {
    let (switches, addresses) = split(argv);
    let mut handed = check_all(&addresses);
    for arg in switches {
        let name = switch_name(arg);
        if !own.iter().any(|o| *o == name)
            && !STARTUP_SWITCHES.contains(&name.as_str())
            && !handed.switches.contains(&name)
            && handed.switches.len() < MAX_SWITCH_NAMES
        {
            handed.switches.push(name);
        }
    }
    handed
}

/// Reads the addresses of the browser's own start `argv` (its first entry is the
/// program): links from whichever program started the browser, which follow the rules
/// of [`read`]. Its switches are the browser's own and are not listed. `devtools`: the
/// start opens a DevTools port ([`opens_devtools`]); then its first address, if it is
/// an `http` or `https` address [`check_link`] accepts, is the first tab's, outside the
/// rules, and the others follow them.
pub fn first_start(argv: &[String], devtools: bool) -> FirstStart {
    let (_, addresses) = split(argv);
    let first_tab = addresses
        .first()
        .filter(|_| devtools)
        .and_then(|a| check_link(a).ok());
    let rest = if first_tab.is_some() {
        &addresses[1..]
    } else {
        &addresses[..]
    };
    FirstStart {
        first_tab,
        handed: check_all(rest),
    }
}

/// Whether the browser's switches open DevTools' port: the last `--remote-debugging-port`
/// (Chromium keeps the last value) with a port Chromium accepts, 0 (any free port) to
/// 65534. Anything else (no value, a sign, spaces, a larger number, another spelling)
/// counts as no port, so that [`first_start`] makes no exception for a start whose
/// DevTools would not listen. `guard` refuses the switch on the real profile.
pub fn opens_devtools(switches: &[crate::security::guard::Switch]) -> bool {
    switches
        .iter()
        .rev()
        .find(|s| s.name == "remote-debugging-port")
        .and_then(|s| s.value.as_deref())
        .filter(|v| (1..=5).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u32>().ok())
        .is_some_and(|port| port < 65535)
}

/// The switches and the positional arguments of the command line `argv` (its first
/// entry is the program). As in Chromium's `base::CommandLine`, an argument starting
/// with `-` is a switch until a bare `--`, after which every argument is positional.
fn split(argv: &[String]) -> (Vec<&str>, Vec<&str>) {
    let mut switches = Vec::new();
    let mut addresses = Vec::new();
    let mut positional = false;
    for arg in argv.iter().skip(1) {
        if !positional && arg == "--" {
            positional = true;
        } else if !positional && arg.len() > 1 && arg.starts_with('-') {
            switches.push(arg.as_str());
        } else {
            addresses.push(arg.as_str());
        }
    }
    (switches, addresses)
}

/// Checks the addresses of one start: at most [`MAX_LINKS_PER_START`], refused ones
/// included; the others are refused as too many.
fn check_all(addresses: &[&str]) -> Handed {
    let mut handed = Handed::default();
    for (i, arg) in addresses.iter().enumerate() {
        if i >= MAX_LINKS_PER_START {
            handed.refused.push(Refusal::TooMany);
            continue;
        }
        match check_any(arg) {
            Ok(link) => handed.links.push(link),
            Err(why) => handed.refused.push(why),
        }
    }
    handed
}

/// Checks one address handed over: a `file:` URL as a local page ([`check_file_link`]),
/// anything else as a web address ([`check_link`]).
pub fn check_any(arg: &str) -> Result<Link, Refusal> {
    let is_file = arg
        .split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("file"));
    if is_file {
        check_file_link(arg).map(Link::File)
    } else {
        check_link(arg).map(Link::Web)
    }
}

/// Characters that hide or reorder what a path shows: bidirectional marks and overrides,
/// which could make `evil.html` read as something else on the card that names it.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Whether `path` names an `.html` or `.htm` file, in any case.
fn is_page(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

/// Checks a `file:` URL handed over and returns the absolute path it names, decoded:
/// `file://` (the scheme in any case) with no host but `localhost`, the rules of
/// `navigation::file_urls`, no hidden character, and an `.html` or `.htm` name.
/// Elsewhere than Linux file URLs are refused like any other scheme.
#[cfg(target_os = "linux")]
pub fn check_file_link(arg: &str) -> Result<String, Refusal> {
    if arg.len() > MAX_URL_LEN {
        return Err(Refusal::TooLong);
    }
    if arg.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Refusal::Malformed);
    }
    // `file:` is ASCII, so the scheme ends at byte 5.
    let rest = arg.get(5..).ok_or(Refusal::Malformed)?;
    let path = crate::navigation::file_urls::path_of(&format!("file:{rest}"))
        .map_err(|_| Refusal::Malformed)?;
    if path.chars().any(is_hidden) {
        return Err(Refusal::Malformed);
    }
    if path.ends_with('/') || !is_page(Path::new(&path)) {
        return Err(Refusal::File);
    }
    Ok(path)
}

#[cfg(not(target_os = "linux"))]
pub fn check_file_link(_arg: &str) -> Result<String, Refusal> {
    Err(Refusal::Scheme)
}

/// Where a local page `path` ([`Link::File`]) leads on disk, or why it is refused:
/// `resolve` gives a path with every symbolic link followed (`std::fs::canonicalize`),
/// `is_file` whether a path is a regular file. The file must resolve to a regular
/// `.html` or `.htm` file, outside `profile` (resolved too; a profile that cannot be
/// resolved refuses every file), in UTF-8 without hidden characters. The resolved path
/// is what opens, so a link changed after the check leads nowhere else. Run on a
/// worker thread: it reads the disk.
pub fn judge_file(
    path: &str,
    profile: &Path,
    resolve: impl Fn(&Path) -> std::io::Result<PathBuf>,
    is_file: impl Fn(&Path) -> bool,
) -> Result<String, Refusal> {
    let real = resolve(Path::new(path)).map_err(|_| Refusal::File)?;
    let profile = resolve(profile).map_err(|_| Refusal::File)?;
    if real.starts_with(&profile) || !is_file(&real) || !is_page(&real) {
        return Err(Refusal::File);
    }
    let text = real.to_str().ok_or(Refusal::Malformed)?;
    if text.chars().any(is_hidden) {
        return Err(Refusal::Malformed);
    }
    Ok(text.to_string())
}

/// The page a start without an address of its own opens in its first tab. It is never
/// a link (`about:` is refused), so a first tab showing it was not opened for a link.
pub const BLANK_START: &str = "about:blank";

/// The first window's initial tab as it is when a link from another program opens
/// ([`initial_tab_gives_way`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitialTab {
    /// The address it shows now.
    pub url: String,
    /// It has a page to go back or forward to.
    pub navigated: bool,
    /// The user typed into its page or into the window's address bar.
    pub typed: bool,
    /// It is in the window and workspace the link opened in.
    pub beside: bool,
}

/// Whether the first window's initial tab closes for the tab of a link from another
/// program that just opened (asked and answered Open, or opened by the setting), so
/// that a link that started the browser does not leave an empty tab behind. Only a tab
/// nothing happened in gives way: still [`BLANK_START`], never navigated, never typed
/// in, next to the link's tab. `None`: the tab is gone. A link declined or refused
/// opens no tab, so the initial one stays and the window always has a tab.
pub fn initial_tab_gives_way(tab: Option<&InitialTab>) -> bool {
    tab.is_some_and(|t| t.url == BLANK_START && !t.navigated && !t.typed && t.beside)
}

/// The name a card shows for the local page at `path`: its file name.
pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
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

/// Decides what happens to `link`, checked, arriving at `now` under `mode`, with
/// `waiting` questions unanswered (or files being looked at for one); counts it in
/// `rate` when it is opened or asked about. The setting comes first: "Refuse" refuses
/// without counting. A local page is always asked about.
pub fn decide(
    mode: ProgramLinks,
    link: &Link,
    per_minute: u32,
    waiting: usize,
    rate: &mut Rate,
    now: Instant,
) -> Decision {
    let ask = mode == ProgramLinks::Ask || matches!(link, Link::File(_));
    match mode {
        ProgramLinks::Refuse => Decision::Refuse(Refusal::Setting),
        _ if ask && waiting >= MAX_WAITING => Decision::Refuse(Refusal::Rate),
        _ if !rate.admit(now, per_minute) => Decision::Refuse(Refusal::Rate),
        _ if ask => Decision::Ask,
        ProgramLinks::Open | ProgramLinks::Ask => Decision::Open,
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
    pub file: u32,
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
            Refusal::File => &mut self.file,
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
            self.file,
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
                "only http and https addresses without a user name or password, and local HTML files, are opened"
                    .to_string(),
            );
        }
        if self.file > 0 {
            why.push(
                "a local file opens only if it is an .html or .htm file that exists outside the browser's profile"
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

    #[test]
    fn only_an_untouched_blank_first_tab_gives_way_to_an_opened_link() {
        let untouched = InitialTab {
            url: BLANK_START.to_string(),
            navigated: false,
            typed: false,
            beside: true,
        };
        assert!(initial_tab_gives_way(Some(&untouched)));
        // Anything the user did there keeps it.
        let touched = [
            InitialTab {
                url: "https://example.org/".to_string(),
                ..untouched.clone()
            },
            InitialTab {
                navigated: true,
                ..untouched.clone()
            },
            InitialTab {
                typed: true,
                ..untouched.clone()
            },
            InitialTab {
                beside: false,
                ..untouched.clone()
            },
            // Another address, even the blank page with a fragment.
            InitialTab {
                url: "about:blank#x".to_string(),
                ..untouched.clone()
            },
        ];
        for tab in &touched {
            assert!(!initial_tab_gives_way(Some(tab)), "{tab:?}");
        }
        assert!(!initial_tab_gives_way(None));
    }

    fn web(url: &str) -> Link {
        Link::Web(url.to_string())
    }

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
        assert_eq!(
            handed.links,
            [web("https://a.example/"), web("http://b.example/")]
        );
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
        assert_eq!(handed.links, [web("https://a.example/")]);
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
            decide(
                ProgramLinks::Refuse,
                &web("https://a.example/"),
                10,
                0,
                &mut rate,
                now
            ),
            Decision::Refuse(Refusal::Setting)
        );
        assert_eq!(
            decide(
                ProgramLinks::Ask,
                &web("https://a.example/"),
                2,
                0,
                &mut rate,
                now
            ),
            Decision::Ask
        );
        assert_eq!(
            decide(
                ProgramLinks::Open,
                &web("https://a.example/"),
                2,
                0,
                &mut rate,
                now
            ),
            Decision::Open
        );
        // Two counted (the refusal was not): the third is over the rate.
        assert_eq!(
            decide(
                ProgramLinks::Open,
                &web("https://a.example/"),
                2,
                0,
                &mut rate,
                now
            ),
            Decision::Refuse(Refusal::Rate)
        );
        assert_eq!(
            decide(
                ProgramLinks::Ask,
                &web("https://a.example/"),
                2,
                0,
                &mut rate,
                now
            ),
            Decision::Refuse(Refusal::Rate)
        );
    }

    #[test]
    fn questions_waiting_are_bounded() {
        let now = Instant::now();
        let mut rate = Rate::default();
        assert_eq!(
            decide(
                ProgramLinks::Ask,
                &web("https://a.example/"),
                60,
                MAX_WAITING - 1,
                &mut rate,
                now
            ),
            Decision::Ask
        );
        assert_eq!(
            decide(
                ProgramLinks::Ask,
                &web("https://a.example/"),
                60,
                MAX_WAITING,
                &mut rate,
                now
            ),
            Decision::Refuse(Refusal::Rate)
        );
        // Opening directly leaves nothing waiting.
        assert_eq!(
            decide(
                ProgramLinks::Open,
                &web("https://a.example/"),
                60,
                MAX_WAITING,
                &mut rate,
                now
            ),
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
            "5 links from other programs were refused: Settings, General, Tabs & memory is set to refuse links from other programs; more arrived than the limit of 10 a minute, or too many questions waited for an answer; only http and https addresses without a user name or password, and local HTML files, are opened."
        );
        refused.add(Refusal::File);
        assert!(refused.text(10).ends_with(
            "; a local file opens only if it is an .html or .htm file that exists outside the browser's profile."
        ));
    }

    #[test]
    fn local_pages_are_links_and_other_local_files_are_refused() {
        let file = |p: &str| Ok(Link::File(p.to_string()));
        assert_eq!(
            check_any("file:///home/u/page.html"),
            file("/home/u/page.html")
        );
        assert_eq!(
            check_any("FILE:///home/u/Page.HTM"),
            file("/home/u/Page.HTM")
        );
        assert_eq!(
            check_any("file://localhost/tmp/a.Html"),
            file("/tmp/a.Html")
        );
        assert_eq!(
            check_any("file:///home/u/my%20page%20%C3%BC.html"),
            file("/home/u/my page ü.html")
        );
        assert_eq!(
            check_any("https://example.org/"),
            Ok(web("https://example.org/"))
        );
        // Not a page: refused as a file, however the URL is spelled.
        for url in [
            "file:///etc/passwd",
            "file://localhost/etc/passwd",
            "file:///home/u/page.html.sh",
            "file:///home/u/page.xhtml",
            "file:///home/u/.html",
            "file:///home/u/",
            "file:///home/u/page.html/",
        ] {
            assert_eq!(check_any(url), Err(Refusal::File), "{url}");
        }
    }

    #[test]
    fn malformed_local_page_urls_are_refused() {
        for url in [
            "file:/home/u/page.html",
            "file:home/u/page.html",
            "file:",
            "file://",
            "file://example.org/home/u/page.html",
            "file://user@localhost/home/u/page.html",
            "file:///home/u/../../etc/x.html",
            "file:///home/u/%2E%2E/x.html",
            "file:///home/u/a%2Fb.html",
            "file:///home/u/a%00.html",
            "file:///home/u/a%0A.html",
            "file:///home/u/%FF.html",
            "file:///home/u/a.html?x=1",
            "file:///home/u/a.html#top",
            "file:///home/u/a b.html",
            "file:///home/u/a\tb.html",
            // A right-to-left override (U+202E) would show the name reversed on the card.
            "file:///home/u/evil%E2%80%AElmth.html",
            "file:///home/u/a%E2%81%A6b.html",
        ] {
            assert_eq!(check_any(url), Err(Refusal::Malformed), "{url:?}");
        }
        let long = format!("file:///{}.html", "a".repeat(MAX_URL_LEN));
        assert_eq!(check_any(&long), Err(Refusal::TooLong));
        // Only the scheme makes a file URL: anything else is a web address to check.
        assert_eq!(check_any("filesystem:file:///a.html"), Err(Refusal::Scheme));
        assert_eq!(check_any("ｆile:///home/u/page.html"), Err(Refusal::Scheme));
    }

    #[test]
    fn a_start_reads_local_pages_among_its_links() {
        let handed = read(
            &argv(&[
                "file:///home/u/a.html",
                "https://b.example/",
                "file:///etc/shadow",
            ]),
            &[],
        );
        assert_eq!(
            handed.links,
            [
                Link::File("/home/u/a.html".to_string()),
                web("https://b.example/")
            ]
        );
        assert_eq!(handed.refused, [Refusal::File]);
    }

    /// A file system for `judge_file`: `links` maps paths to what they resolve to,
    /// `files` lists the regular files; anything else does not exist.
    fn judged(path: &str, links: &[(&str, &str)], files: &[&str]) -> Result<String, Refusal> {
        let resolve = |p: &Path| -> std::io::Result<PathBuf> {
            let text = p.to_str().unwrap();
            match links.iter().find(|(from, _)| *from == text) {
                Some((_, to)) => Ok(PathBuf::from(to)),
                None if files.contains(&text) || text == "/home/u/.local/share/b" => {
                    Ok(p.to_path_buf())
                }
                None => Err(std::io::ErrorKind::NotFound.into()),
            }
        };
        let is_file = |p: &Path| files.contains(&p.to_str().unwrap());
        judge_file(path, Path::new("/home/u/.local/share/b"), resolve, is_file)
    }

    #[test]
    fn a_local_page_must_resolve_to_a_regular_page_outside_the_profile() {
        let page = "/home/u/page.html";
        assert_eq!(judged(page, &[], &[page]), Ok(page.to_string()));
        // What opens is where the links lead.
        assert_eq!(
            judged(
                "/tmp/link.html",
                &[("/tmp/link.html", "/home/u/real.htm")],
                &["/home/u/real.htm"]
            ),
            Ok("/home/u/real.htm".to_string())
        );
        for (path, links, files) in [
            // Missing.
            ("/home/u/gone.html", &[][..], &[][..]),
            // Not a regular file (a folder, a device, a pipe).
            (
                "/home/u/dir.html",
                &[("/home/u/dir.html", "/home/u/dir.html")][..],
                &[][..],
            ),
            // A page name that leads to something else.
            (
                "/tmp/x.html",
                &[("/tmp/x.html", "/home/u/.ssh/id_ed25519")][..],
                &["/home/u/.ssh/id_ed25519"][..],
            ),
            // Inside the profile, directly or through a link.
            (
                "/home/u/.local/share/b/Default/x.html",
                &[][..],
                &["/home/u/.local/share/b/Default/x.html"][..],
            ),
            (
                "/tmp/y.html",
                &[("/tmp/y.html", "/home/u/.local/share/b/cache/y.html")][..],
                &["/home/u/.local/share/b/cache/y.html"][..],
            ),
            // Hidden characters reached through a link.
            (
                "/tmp/z.html",
                &[("/tmp/z.html", "/tmp/a\u{202E}lmth.html")][..],
                &["/tmp/a\u{202E}lmth.html"][..],
            ),
        ] {
            let result = judged(path, links, files);
            assert!(
                matches!(result, Err(Refusal::File | Refusal::Malformed)),
                "{path}: {result:?}"
            );
        }
        // The profile's own name as a prefix of another folder is not inside it.
        let beside = "/home/u/.local/share/b2/page.html";
        assert_eq!(judged(beside, &[], &[beside]), Ok(beside.to_string()));
    }

    #[test]
    fn a_profile_that_cannot_be_resolved_refuses_every_file() {
        let page = "/home/u/page.html";
        let result = judge_file(
            page,
            Path::new("/gone/profile"),
            |p: &Path| {
                if p == Path::new(page) {
                    Ok(p.to_path_buf())
                } else {
                    Err(std::io::ErrorKind::NotFound.into())
                }
            },
            |_| true,
        );
        assert_eq!(result, Err(Refusal::File));
    }

    #[cfg(unix)]
    #[test]
    fn local_pages_are_judged_on_a_real_disk() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("relaunch-judge-{}", std::process::id()));
        let profile = root.join("profile");
        std::fs::create_dir_all(profile.join("Default")).unwrap();
        std::fs::create_dir_all(root.join("pages/folder.html")).unwrap();
        std::fs::write(root.join("pages/page.HTML"), "<p>").unwrap();
        std::fs::write(profile.join("Default/inside.html"), "<p>").unwrap();
        std::fs::write(root.join("pages/secret"), "key").unwrap();
        symlink(
            root.join("pages/page.HTML"),
            root.join("pages/to-page.html"),
        )
        .unwrap();
        symlink(
            profile.join("Default/inside.html"),
            root.join("pages/to-profile.html"),
        )
        .unwrap();
        symlink(root.join("pages/secret"), root.join("pages/to-secret.html")).unwrap();
        symlink(
            root.join("pages/missing.html"),
            root.join("pages/dangling.html"),
        )
        .unwrap();
        let judge = |name: &str| {
            let path = root.join(name);
            judge_file(
                path.to_str().unwrap(),
                &profile,
                |p: &Path| std::fs::canonicalize(p),
                |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file()),
            )
        };
        let real = std::fs::canonicalize(root.join("pages/page.HTML")).unwrap();
        let real = real.to_str().unwrap();
        let results = [
            judge("pages/page.HTML"),
            judge("pages/to-page.html"),
            judge("pages/to-profile.html"),
            judge("profile/Default/inside.html"),
            judge("pages/to-secret.html"),
            judge("pages/dangling.html"),
            judge("pages/folder.html"),
        ];
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(results[0].as_deref(), Ok(real));
        assert_eq!(results[1].as_deref(), Ok(real));
        for refused in &results[2..] {
            assert_eq!(refused, &Err(Refusal::File));
        }
    }

    #[test]
    fn a_local_page_is_always_asked_about_unless_links_are_refused() {
        let now = Instant::now();
        let page = Link::File("/home/u/page.html".to_string());
        let mut rate = Rate::default();
        assert_eq!(
            decide(ProgramLinks::Open, &page, 10, 0, &mut rate, now),
            Decision::Ask
        );
        assert_eq!(
            decide(ProgramLinks::Ask, &page, 10, 0, &mut rate, now),
            Decision::Ask
        );
        assert_eq!(
            decide(ProgramLinks::Refuse, &page, 10, 0, &mut rate, now),
            Decision::Refuse(Refusal::Setting)
        );
        // Asked, so the questions waiting bound it under "Open" too.
        assert_eq!(
            decide(ProgramLinks::Open, &page, 60, MAX_WAITING, &mut rate, now),
            Decision::Refuse(Refusal::Rate)
        );
        // And it counts in the rate.
        let mut rate = Rate::default();
        assert_eq!(
            decide(ProgramLinks::Open, &page, 1, 0, &mut rate, now),
            Decision::Ask
        );
        assert_eq!(
            decide(
                ProgramLinks::Open,
                &web("https://a.example/"),
                1,
                0,
                &mut rate,
                now
            ),
            Decision::Refuse(Refusal::Rate)
        );
    }

    fn switches(args: &[&str]) -> Vec<crate::security::guard::Switch> {
        crate::security::guard::parse_switches(args.iter().copied())
    }

    #[test]
    fn only_a_port_devtools_listens_on_counts_as_open() {
        for args in [
            &["--remote-debugging-port=0"][..],
            &["--remote-debugging-port=9222"][..],
            &["--remote-debugging-port=65534"][..],
            &["--remote-debugging-port=abc", "--remote-debugging-port=1"][..],
        ] {
            assert!(opens_devtools(&switches(args)), "{args:?}");
        }
        for args in [
            &[][..],
            &["--remote-debugging-port"][..],
            &["--remote-debugging-port="][..],
            &["--remote-debugging-port=65535"][..],
            &["--remote-debugging-port=99999"][..],
            &["--remote-debugging-port=123456"][..],
            &["--remote-debugging-port=-1"][..],
            &["--remote-debugging-port=+9222"][..],
            &["--remote-debugging-port= 9222"][..],
            &["--remote-debugging-port=0x10"][..],
            &["--remote-debugging-port=9222", "--remote-debugging-port=x"][..],
            &["--remote-debugging-pipe"][..],
            &["--remote-debugging-address=127.0.0.1"][..],
            &["--", "--remote-debugging-port=9222"][..],
        ] {
            assert!(!opens_devtools(&switches(args)), "{args:?}");
        }
    }

    #[test]
    fn a_first_start_with_devtools_opens_its_first_web_address_as_given() {
        let start = first_start(
            &argv(&[
                "--remote-debugging-port=0",
                "http://127.0.0.1:8080/one.html",
                "https://b.example/",
                "file:///home/u/a.html",
            ]),
            true,
        );
        assert_eq!(
            start.first_tab.as_deref(),
            Some("http://127.0.0.1:8080/one.html")
        );
        // The others follow the rules.
        assert_eq!(
            start.handed.links,
            [
                web("https://b.example/"),
                Link::File("/home/u/a.html".to_string())
            ]
        );
        assert!(start.handed.switches.is_empty());
    }

    #[test]
    fn a_first_start_without_devtools_asks_about_every_address() {
        let start = first_start(&argv(&["https://a.example/", "https://b.example/"]), false);
        assert_eq!(start.first_tab, None);
        assert_eq!(
            start.handed.links,
            [web("https://a.example/"), web("https://b.example/")]
        );
        let start = first_start(&argv(&["--x", "--", "https://a.example/"]), false);
        assert_eq!(start.first_tab, None);
        assert_eq!(start.handed.links, [web("https://a.example/")]);
    }

    #[test]
    fn the_exception_is_only_for_a_checked_web_address_first() {
        // A local page, a refused address or nothing first: no exception, every address
        // follows the rules.
        for (args, links, refused) in [
            (&["file:///home/u/a.html", "https://b.example/"][..], 2, 0),
            (&["javascript:alert(1)", "https://b.example/"][..], 1, 1),
            (&["https://user@a.example/", "https://b.example/"][..], 1, 1),
            (&["chrome://settings"][..], 0, 1),
            (&[][..], 0, 0),
        ] {
            let start = first_start(&argv(args), true);
            assert_eq!(start.first_tab, None, "{args:?}");
            assert_eq!(start.handed.links.len(), links, "{args:?}");
            assert_eq!(start.handed.refused.len(), refused, "{args:?}");
        }
        // Five more after the first tab's, then too many.
        let many: Vec<String> = (0..8).map(|i| format!("https://{i}.example/")).collect();
        let args: Vec<&str> = many.iter().map(String::as_str).collect();
        let start = first_start(&argv(&args), true);
        assert_eq!(start.first_tab.as_deref(), Some("https://0.example/"));
        assert_eq!(start.handed.links.len(), MAX_LINKS_PER_START);
        assert_eq!(start.handed.refused, [Refusal::TooMany, Refusal::TooMany]);
    }

    #[test]
    fn the_name_a_card_shows_for_a_local_page_is_its_file_name() {
        assert_eq!(file_name("/home/u/report 2026.html"), "report 2026.html");
        assert_eq!(file_name("/"), "/");
    }
}
