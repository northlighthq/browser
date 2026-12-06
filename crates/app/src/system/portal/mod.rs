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
//! The browser process does not talk to the portal itself: it is non-dumpable, and
//! xdg-desktop-portal refuses a caller whose `/proc/<pid>/root` it cannot open (ADR
//! 0064). Each request is carried out by a helper process of its own, the browser's
//! executable started again with [`HELPER_SWITCH`] (`helper`), which gets the request on
//! stdin and says what the portal answered on stdout (`wire`). What it says is checked
//! here as strictly as the portal's answer was before: a program of the user could
//! attach to the dumpable helper and make it say anything.
//!
//! A request blocks until the user answers, which can take minutes: [`choose`] runs on
//! a worker thread, never on a CEF thread. Without a session bus or a portal with a
//! file chooser the request fails as [`Outcome::Unavailable`]; there is no fallback
//! dialog.
//!
//! Nothing is remembered between requests: no last folder, so private tabs and
//! protected containers leave no trace here.

pub mod helper;
mod wire;

use std::ffi::OsString;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use wire::Said;

/// The switch that starts the executable as the helper; only a command line of exactly
/// the executable and this switch does (see [`is_helper`]).
pub const HELPER_SWITCH: &str = "--portal-file-chooser";

/// The helper's environment: the session bus's address and the runtime directory zbus
/// finds the bus in without one; and the library path, which the browser was started
/// with and `guard` checked, because a development build finds `libcef.so` only through
/// it (packaged builds carry `RUNPATH $ORIGIN`). Nothing else of the browser's
/// environment reaches the helper.
const HELPER_ENV: &[&str] = &[
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "LD_LIBRARY_PATH",
];

/// Longest wait for the helper to say that the portal took the request: its own two
/// calls to the portal ([`helper::CALL_TIMEOUT`] each) and its start and connection.
/// The user's answer that follows has no limit.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(2 * helper::CALL_TIMEOUT.as_secs() + 15);

/// Longest text of the helper's that reaches a notice.
const MAX_REASON: usize = 300;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<Pattern>,
}

/// How a filter matches a file: by a shell-style glob of its name, or by its MIME type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// The window the chooser belongs to, as the portal names it ([`parent_window`]);
    /// empty when the browser cannot name it.
    pub parent_window: String,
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

/// Longest X11 window id: 32 bits in the X protocol; 64 bits for `cef_window_handle_t`.
const MAX_XID_DIGITS: usize = 16;

/// The portal's name for the window a chooser belongs to (its `parent_window`
/// argument), so that the desktop places the chooser above that window and keeps the
/// two together: `x11:<window id in hex>` when Chromium draws through X11 (`platform`:
/// the `--ozone-platform` Chromium settled on, which it writes into its command line
/// when it chose one itself) and the window has a handle; empty otherwise, which the
/// portal accepts as "no parent". On Wayland the portal wants a handle exported
/// through `xdg-foreign`, which CEF does not offer, and the handle CEF gives there is a
/// number of Chromium's own, not a window any other program knows.
pub fn parent_window(platform: Option<&str>, handle: u64) -> String {
    match platform {
        Some("x11") if handle != 0 => format!("x11:{handle:x}"),
        _ => String::new(),
    }
}

/// Whether `text` is a parent window [`parent_window`] can give: empty, or `x11:` and a
/// window id in lower-case hex without leading zeros.
pub(crate) fn is_parent_window(text: &str) -> bool {
    text.is_empty()
        || text.strip_prefix("x11:").is_some_and(|id| {
            (1..=MAX_XID_DIGITS).contains(&id.len())
                && !id.starts_with('0')
                && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Whether the command line `args` (the executable first) starts the helper: exactly
/// the executable and [`HELPER_SWITCH`]. CEF's subprocesses always carry `--type=`, and
/// a browser started with the switch among other arguments stays the browser.
pub fn is_helper(args: &[String]) -> bool {
    matches!(args, [_, switch] if switch == HELPER_SWITCH)
}

/// Where each request the browser expects an answer for stands: waiting for its helper
/// to start, its helper running (with a process descriptor `F`, signalled without the
/// risk of a reused pid), or withdrawn before its helper was known. Kept apart from the
/// processes so that the order of starts and withdrawals, which arrive from different
/// threads, is tested without them.
#[derive(Debug)]
struct Requests<F> {
    stages: Vec<(u32, Stage<F>)>,
    /// Set by [`withdraw_all`]: no helper starts any more.
    closed: bool,
}

#[derive(Debug)]
enum Stage<F> {
    Waiting,
    Running(F),
    Withdrawn,
}

impl<F> Requests<F> {
    const fn new() -> Self {
        Self {
            stages: Vec::new(),
            closed: false,
        }
    }

    fn at(&self, id: u32) -> Option<usize> {
        self.stages.iter().position(|(i, _)| *i == id)
    }

    /// Request `id` is about to be asked; withdrawn at once after shutdown began.
    fn expect(&mut self, id: u32) {
        let stage = if self.closed {
            Stage::Withdrawn
        } else {
            Stage::Waiting
        };
        match self.at(id) {
            Some(at) => self.stages[at].1 = stage,
            None => self.stages.push((id, stage)),
        }
    }

    /// Whether request `id` may start its helper: it is expected and not withdrawn.
    fn may_start(&self, id: u32) -> bool {
        !self.closed
            && self
                .at(id)
                .is_some_and(|at| matches!(self.stages[at].1, Stage::Waiting))
    }

    /// Records the helper of request `id`. `Err` gives the descriptor back when the
    /// request was withdrawn meanwhile: the caller ends that helper.
    fn started(&mut self, id: u32, helper: F) -> Result<(), F> {
        match self.at(id) {
            Some(at) if !self.closed && matches!(self.stages[at].1, Stage::Waiting) => {
                self.stages[at].1 = Stage::Running(helper);
                Ok(())
            }
            _ => Err(helper),
        }
    }

    /// The helper of request `id`, while it runs.
    fn helper(&self, id: u32) -> Option<&F> {
        match &self.stages[self.at(id)?].1 {
            Stage::Running(helper) => Some(helper),
            Stage::Waiting | Stage::Withdrawn => None,
        }
    }

    /// Withdraws request `id`: gives its helper to end if it runs, keeps one that has
    /// not started from starting, and does nothing for a request it does not know (one
    /// already answered).
    fn withdraw(&mut self, id: u32) -> Option<F> {
        let at = self.at(id)?;
        match std::mem::replace(&mut self.stages[at].1, Stage::Withdrawn) {
            Stage::Running(helper) => Some(helper),
            Stage::Waiting | Stage::Withdrawn => None,
        }
    }

    /// Withdraws every request and any that is expected later; gives the helpers to end.
    fn withdraw_all(&mut self) -> Vec<F> {
        self.closed = true;
        let mut running = Vec::new();
        for (_, stage) in &mut self.stages {
            if let Stage::Running(helper) = std::mem::replace(stage, Stage::Withdrawn) {
                running.push(helper);
            }
        }
        running
    }

    /// Request `id` ended; forgets it and says whether it had been withdrawn.
    fn finish(&mut self, id: u32) -> bool {
        match self.at(id) {
            Some(at) => matches!(self.stages.swap_remove(at).1, Stage::Withdrawn),
            None => true,
        }
    }
}

/// The requests of this browser and their helpers.
static REQUESTS: Mutex<Requests<OwnedFd>> = Mutex::new(Requests::new());

fn requests() -> std::sync::MutexGuard<'static, Requests<OwnedFd>> {
    // The list stays consistent whatever panicked while holding it: each change is one
    // assignment, push or removal.
    REQUESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Announces request `id` before [`choose`] is called for it on another thread, so that
/// a [`withdraw`] arriving before its helper starts is not missed.
pub fn expect(id: u32) {
    requests().expect(id);
}

/// Asks the portal's file chooser through a helper process and waits for the user's
/// answer to request `id` (announced with [`expect`]). Blocks for as long as the
/// chooser is open: run it on a worker thread. `None` when the browser withdrew the
/// request ([`withdraw`], [`withdraw_all`]): nothing waits for an answer any more.
pub fn choose(id: u32, request: &Request) -> Option<Outcome> {
    let (folder, name) = start_location(request.kind, &request.default_path, Path::is_dir);
    let ask = wire::Ask {
        version: wire::VERSION,
        kind: request.kind,
        title: request.title.clone(),
        filters: request.filters.clone(),
        // Made from CEF's text, so the conversion is exact.
        current_folder: folder.map(|f| f.to_string_lossy().into_owned()),
        current_name: name,
        parent_window: request.parent_window.clone(),
    };
    let mut payload = Vec::new();
    if let Err(e) = wire::write_frame(&mut payload, &ask) {
        return (!requests().finish(id)).then_some(Outcome::Failed(e));
    }
    // The running build, even after an update replaced the file: both sides speak the
    // same `wire`.
    let command = helper_command(
        Path::new("/proc/self/exe"),
        &[HELPER_SWITCH],
        |name| std::env::var_os(name),
        BUS.get().map(String::as_str),
    );
    run_helper(command, id, request.kind, &payload, ACCEPT_TIMEOUT)
}

/// Withdraws request `id`: its page closed or left the document that asked. Its helper
/// is ended, which closes its chooser on the desktop (the portal closes the dialog of
/// a caller that left the bus); one that has not started never starts. [`choose`]
/// then gives `None`.
pub fn withdraw(id: u32) {
    let helper = requests().withdraw(id);
    if let Some(pidfd) = helper {
        kill(&pidfd);
    }
}

/// Ends every helper still waiting for the user, which closes their choosers: the
/// browser is shutting down and their pages are gone. A request that starts later is
/// withdrawn at once.
pub fn withdraw_all() {
    let running = requests().withdraw_all();
    for pidfd in running {
        kill(&pidfd);
    }
}

/// The helper's command: `program` with `args`, stdin and stdout piped, stderr the
/// browser's, and of the environment only [`HELPER_ENV`] as `lookup` gives it, the bus
/// address replaced by `bus` (`--portal-bus`) when given. Every other descriptor is
/// closed when the program starts: not all of Chromium's are close-on-exec, and the
/// dumpable helper's descriptors are open to other programs of the user through
/// `/proc/<pid>/fd`.
fn helper_command(
    program: &Path,
    args: &[&str],
    lookup: impl Fn(&str) -> Option<OsString>,
    bus: Option<&str>,
) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    for name in HELPER_ENV {
        if let Some(value) = lookup(name) {
            command.env(name, value);
        }
    }
    if let Some(bus) = bus {
        command.env("DBUS_SESSION_BUS_ADDRESS", bus);
    }
    // SAFETY: `close_inherited` runs in the forked child before exec and only makes
    // system calls that are async-signal-safe (close_range, getrlimit, fcntl); it
    // allocates nothing and takes no lock.
    unsafe {
        command.pre_exec(close_inherited);
    }
    command
}

/// Marks every descriptor above the standard streams close-on-exec, in the forked child
/// (see [`helper_command`]). Kernels before 5.11 lack `CLOSE_RANGE_CLOEXEC`; there each
/// descriptor below the open-file limit is marked on its own.
fn close_inherited() -> std::io::Result<()> {
    // SAFETY: close_range only changes the flags of this process's descriptors.
    let marked = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3u32,
            u32::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    };
    if marked == 0 {
        return Ok(());
    }
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes the limit into the struct it is given.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let end = libc::c_int::try_from(limit.rlim_cur).unwrap_or(libc::c_int::MAX);
    for fd in 3..end {
        // SAFETY: F_SETFD on a descriptor number; one that is not open fails with
        // EBADF and changes nothing.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok(())
}

/// A descriptor of `child`'s process, taken before anything reaps it, so the pid
/// cannot name another process yet.
fn pidfd_of(child: &Child) -> std::io::Result<OwnedFd> {
    let pid = libc::pid_t::try_from(child.id()).map_err(std::io::Error::other)?;
    // SAFETY: pidfd_open takes a pid and flags and returns a new descriptor or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    let fd = std::os::fd::RawFd::try_from(fd).map_err(std::io::Error::other)?;
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the kernel returned a new descriptor, close-on-exec, that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Sends SIGKILL to the process `pidfd` names. One that already ended is left alone.
fn kill(pidfd: &OwnedFd) {
    // SAFETY: pidfd_send_signal with a descriptor this process owns, no signal
    // information and no flags.
    let sent = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            pidfd.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    };
    let error = std::io::Error::last_os_error();
    if sent != 0 && error.raw_os_error() != Some(libc::ESRCH) {
        eprintln!("warning: cannot end the file chooser's helper: {error}");
    }
}

/// Kills the helper of request `id`, if it was not withdrawn already.
fn kill_helper(id: u32) {
    if let Some(pidfd) = requests().helper(id) {
        kill(pidfd);
    }
}

/// Starts `command` as the helper of request `id` (announced with [`expect`]), of
/// `kind`, sends it `payload` and waits for its answer: that the portal took the
/// request within `accept_timeout`, then the user's answer without a limit. `None` when
/// the request was withdrawn.
fn run_helper(
    mut command: Command,
    id: u32,
    kind: Kind,
    payload: &[u8],
    accept_timeout: Duration,
) -> Option<Outcome> {
    if !requests().may_start(id) {
        requests().finish(id);
        return None;
    }
    let ended = |outcome: Outcome| (!requests().finish(id)).then_some(outcome);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return ended(Outcome::Failed(format!(
                "cannot start the file chooser's helper: {e}"
            )));
        }
    };
    let pidfd = match pidfd_of(&child) {
        Ok(pidfd) => pidfd,
        Err(e) => {
            // Not reaped yet, so the pid is still the helper's.
            let _ = child.kill();
            let _ = child.wait();
            return ended(Outcome::Failed(format!(
                "cannot watch the file chooser's helper: {e}"
            )));
        }
    };
    // Withdrawn between the check above and now: the helper is ended at once.
    let refused = requests().started(id, pidfd);
    if let Err(pidfd) = refused {
        kill(&pidfd);
        let _ = child.wait();
        requests().finish(id);
        return None;
    }
    let outcome = converse(&mut child, id, kind, payload, accept_timeout);
    ended(outcome)
}

/// What a message of the helper means for a request of `kind`; `accepted`: the helper
/// already said that the portal took the request.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// The portal took the request; the answer follows.
    Accepted,
    /// The helper's last word: what to tell the page.
    Answered(Outcome),
    /// The helper broke the protocol; says how. It is killed.
    Broken(String),
}

fn step(kind: Kind, accepted: bool, frame: &[u8]) -> Step {
    match (accepted, wire::decode::<Said>(frame)) {
        (_, Err(e)) => Step::Broken(format!("the file chooser's helper: {e}")),
        (false, Ok(Said::Accepted)) => Step::Accepted,
        (true, Ok(Said::Answer { response, uris })) => {
            Step::Answered(outcome_of(kind, response, uris))
        }
        (false, Ok(Said::Unavailable(why))) => Step::Answered(Outcome::Unavailable(shown(&why))),
        (_, Ok(Said::Failed(why))) => Step::Answered(Outcome::Failed(shown(&why))),
        (true, Ok(Said::Accepted | Said::Unavailable(_))) | (false, Ok(Said::Answer { .. })) => {
            Step::Broken("the file chooser's helper answered out of order".to_string())
        }
    }
}

/// The helper's text as a notice may show it: without control characters or
/// bidirectional overrides, and at most [`MAX_REASON`] characters long.
fn shown(text: &str) -> String {
    let mut kept = text.chars().filter(|&c| {
        !(c.is_control()
            || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
    });
    let mut out: String = kept.by_ref().take(MAX_REASON).collect();
    if kept.next().is_some() {
        out.push('…');
    }
    out
}

/// Sends the request to the helper and reads what it says (see [`run_helper`]). The
/// helper keeps its stdin open until it is reaped: it ends itself when stdin closes.
fn converse(
    child: &mut Child,
    id: u32,
    kind: Kind,
    payload: &[u8],
    accept_timeout: Duration,
) -> Outcome {
    let failed = |child: &mut Child, why: String| {
        kill_helper(id);
        let _ = child.wait();
        Outcome::Failed(why)
    };
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return failed(child, "no pipes to the file chooser's helper".to_string());
    };
    if let Err(e) = stdin.write_all(payload).and_then(|()| stdin.flush()) {
        return failed(
            child,
            format!("cannot send the request to the file chooser's helper: {e}"),
        );
    }
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::Builder::new()
        .name("file-chooser-read".into())
        .spawn(move || {
            loop {
                let frame = wire::read_frame(&mut stdout);
                let last = !matches!(frame, Ok(Some(_)));
                if tx.send(frame).is_err() || last {
                    break;
                }
            }
        });
    if let Err(e) = reader {
        return failed(
            child,
            format!("cannot read from the file chooser's helper: {e}"),
        );
    }
    let mut accepted = false;
    let answer = loop {
        let next = if accepted {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(accept_timeout)
        };
        let why = match next {
            Ok(Ok(Some(frame))) => match step(kind, accepted, &frame) {
                Step::Accepted => {
                    accepted = true;
                    continue;
                }
                Step::Answered(outcome) => break outcome,
                Step::Broken(why) => why,
            },
            Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                "the file chooser's helper ended without an answer".to_string()
            }
            Ok(Err(e)) => format!("the file chooser's helper: {e}"),
            Err(RecvTimeoutError::Timeout) => format!(
                "the portal did not take the request within {} s",
                accept_timeout.as_secs_f32()
            ),
        };
        return failed(child, why);
    };
    // The answer is the helper's last message; it exits right after it.
    if !matches!(rx.recv(), Ok(Ok(None)) | Err(_)) {
        return failed(
            child,
            "the file chooser's helper said more than one answer".to_string(),
        );
    }
    let status = child.wait();
    drop(stdin);
    match status {
        Ok(status) if status.success() => answer,
        Ok(status) => Outcome::Failed(format!("the file chooser's helper failed ({status})")),
        Err(e) => Outcome::Failed(format!("cannot wait for the file chooser's helper: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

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
    fn only_the_executable_and_the_switch_start_the_helper() {
        assert!(is_helper(&strings(&[
            "/opt/browser/browser",
            HELPER_SWITCH
        ])));
        for hostile in [
            &["/opt/browser/browser"][..],
            &[HELPER_SWITCH],
            &["browser", HELPER_SWITCH, "--type=renderer"],
            &["browser", "--type=renderer", HELPER_SWITCH],
            &["browser", HELPER_SWITCH, HELPER_SWITCH],
            &["browser", "--portal-file-chooser=1"],
            &["browser", "--PORTAL-FILE-CHOOSER"],
            &["browser", "-portal-file-chooser"],
            &["browser", "--", HELPER_SWITCH],
            &["browser", " --portal-file-chooser"],
            &[],
        ] {
            assert!(!is_helper(&strings(hostile)), "{hostile:?}");
        }
    }

    fn frame(said: &Said) -> Vec<u8> {
        let mut out = Vec::new();
        wire::write_frame(&mut out, said).unwrap();
        out[4..].to_vec()
    }

    fn answer(uris: &[&str]) -> Said {
        Said::Answer {
            response: 0,
            uris: strings(uris),
        }
    }

    #[test]
    fn the_helper_must_say_accepted_before_its_answer() {
        assert_eq!(
            step(Kind::Open, false, &frame(&Said::Accepted)),
            Step::Accepted
        );
        assert_eq!(
            step(Kind::Open, true, &frame(&answer(&["file:///tmp/a"]))),
            Step::Answered(Outcome::Chosen(strings(&["/tmp/a"])))
        );
        for (accepted, said) in [
            (false, answer(&["file:///tmp/a"])),
            (true, Said::Accepted),
            (true, Said::Unavailable("no portal".to_string())),
        ] {
            assert!(
                matches!(step(Kind::Open, accepted, &frame(&said)), Step::Broken(_)),
                "{accepted} {said:?}"
            );
        }
        assert!(matches!(
            step(Kind::Open, false, b"{\"chosen\":[\"/etc/passwd\"]}"),
            Step::Broken(_)
        ));
    }

    #[test]
    fn the_helpers_answer_is_checked_as_the_portals_was() {
        for (kind, uris) in [
            (Kind::Open, &["file:///home/u/../../etc/shadow"][..]),
            (Kind::Open, &["file:///tmp/a", "file:///tmp/b"]),
            (Kind::Save, &["https://example.org/a"]),
            (Kind::Folder, &["file:///tmp/a%2Fb"]),
        ] {
            assert!(
                matches!(
                    step(kind, true, &frame(&answer(uris))),
                    Step::Answered(Outcome::Failed(_))
                ),
                "{uris:?}"
            );
        }
    }

    #[test]
    fn failures_the_helper_reports_keep_their_kind() {
        assert_eq!(
            step(
                Kind::Open,
                false,
                &frame(&Said::Unavailable("no session bus".to_string()))
            ),
            Step::Answered(Outcome::Unavailable("no session bus".to_string()))
        );
        for accepted in [false, true] {
            assert_eq!(
                step(
                    Kind::Open,
                    accepted,
                    &frame(&Said::Failed("refused".to_string()))
                ),
                Step::Answered(Outcome::Failed("refused".to_string()))
            );
        }
    }

    #[test]
    fn the_helpers_text_loses_control_characters_and_overrides_and_is_cut() {
        assert_eq!(
            shown("a\nb\u{1b}[31mc\u{202E}d\u{2066}e\u{200F}"),
            "ab[31mcde"
        );
        let long = shown(&"é".repeat(MAX_REASON + 1));
        assert_eq!(long.chars().count(), MAX_REASON + 1);
        assert!(long.ends_with('…'));
        assert_eq!(shown(&"x".repeat(MAX_REASON)), "x".repeat(MAX_REASON));
    }

    #[test]
    fn a_request_withdrawn_before_its_helper_starts_never_starts() {
        let mut requests = Requests::<&str>::new();
        requests.expect(1);
        assert_eq!(requests.withdraw(1), None);
        assert!(!requests.may_start(1));
        // Withdrawn between the check and the start: the helper is given back to end.
        assert_eq!(requests.started(1, "helper"), Err("helper"));
        assert!(requests.finish(1));
        assert!(requests.stages.is_empty());
    }

    #[test]
    fn withdrawing_one_request_ends_only_its_helper() {
        let mut requests = Requests::new();
        requests.expect(1);
        requests.expect(2);
        assert!(requests.may_start(1) && requests.may_start(2));
        assert_eq!(requests.started(1, "one"), Ok(()));
        assert_eq!(requests.started(2, "two"), Ok(()));
        assert_eq!(requests.withdraw(1), Some("one"));
        // Withdrawn twice: nothing more to end.
        assert_eq!(requests.withdraw(1), None);
        assert_eq!(requests.helper(1), None);
        assert_eq!(requests.helper(2), Some(&"two"));
        assert!(requests.finish(1));
        assert!(!requests.finish(2));
        assert!(requests.stages.is_empty());
    }

    #[test]
    fn withdrawing_an_answered_or_unknown_request_changes_nothing() {
        let mut requests = Requests::new();
        requests.expect(1);
        assert_eq!(requests.started(1, "one"), Ok(()));
        assert!(!requests.finish(1));
        assert_eq!(requests.withdraw(1), None);
        assert_eq!(requests.withdraw(7), None);
        assert!(requests.stages.is_empty());
        // A request never announced may not start.
        assert!(!requests.may_start(7));
        assert_eq!(requests.started(7, "seven"), Err("seven"));
    }

    #[test]
    fn after_shutdown_no_request_starts() {
        let mut requests = Requests::new();
        requests.expect(1);
        requests.expect(2);
        assert_eq!(requests.started(1, "one"), Ok(()));
        assert_eq!(requests.withdraw_all(), vec!["one"]);
        assert!(!requests.may_start(2));
        assert!(requests.finish(1));
        assert!(requests.finish(2));
        requests.expect(3);
        assert!(!requests.may_start(3));
        assert_eq!(requests.started(3, "three"), Err("three"));
    }

    #[test]
    fn the_parent_window_is_named_only_on_x11() {
        assert_eq!(parent_window(Some("x11"), 0x2a0_003c), "x11:2a0003c");
        assert_eq!(parent_window(Some("x11"), u64::MAX), "x11:ffffffffffffffff");
        // No window yet, Wayland (whose handle is Chromium's own number), headless, or
        // a platform Chromium did not name.
        assert_eq!(parent_window(Some("x11"), 0), "");
        assert_eq!(parent_window(Some("wayland"), 1), "");
        assert_eq!(parent_window(Some("headless"), 1), "");
        assert_eq!(parent_window(Some("X11"), 1), "");
        assert_eq!(parent_window(None, 0x200_002), "");
        for handle in [1, 0x200_002, u64::from(u32::MAX), u64::MAX] {
            assert!(
                is_parent_window(&parent_window(Some("x11"), handle)),
                "{handle}"
            );
        }
    }

    #[test]
    fn only_parent_windows_the_browser_names_are_accepted() {
        assert!(is_parent_window(""));
        assert!(is_parent_window("x11:1"));
        for hostile in [
            "x11:",
            "x11:0",
            "x11:02a",
            "x11:2A0003C",
            "x11:0x2a",
            "x11:-1",
            "x11: 2a",
            "x11:2a\n",
            "x11:12345678901234567",
            "X11:2a",
            "wayland:abc",
            "wayland:",
            "2a0003c",
        ] {
            assert!(!is_parent_window(hostile), "{hostile:?}");
        }
    }

    /// A shell script standing in for the helper: reads the start of the request, writes
    /// `said` as frames and exits with `status`.
    fn fake_helper(said: &[Said], status: u8) -> Command {
        let mut frames = Vec::new();
        for s in said {
            wire::write_frame(&mut frames, s).unwrap();
        }
        let octal: String = frames.iter().map(|b| format!("\\{b:03o}")).collect();
        let script = format!("/usr/bin/head -c 4 >/dev/null; printf '{octal}'; exit {status}");
        helper_command(Path::new("/bin/sh"), &["-c", &script], |_| None, None)
    }

    fn request_payload() -> Vec<u8> {
        let ask = wire::Ask {
            version: wire::VERSION,
            kind: Kind::Open,
            title: String::new(),
            filters: Vec::new(),
            current_folder: None,
            current_name: None,
            parent_window: String::new(),
        };
        let mut payload = Vec::new();
        wire::write_frame(&mut payload, &ask).unwrap();
        payload
    }

    /// A request id no other test uses, announced: tests run in parallel and share the
    /// browser's list of requests.
    fn new_request() -> u32 {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1_000_000);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        expect(id);
        id
    }

    fn ask_fake(said: &[Said], status: u8) -> Option<Outcome> {
        run_helper(
            fake_helper(said, status),
            new_request(),
            Kind::Open,
            &request_payload(),
            Duration::from_secs(20),
        )
    }

    #[test]
    fn a_helper_that_accepts_and_answers_gives_the_checked_paths() {
        assert_eq!(
            ask_fake(&[Said::Accepted, answer(&["file:///tmp/a%20b"])], 0),
            Some(Outcome::Chosen(strings(&["/tmp/a b"])))
        );
        assert_eq!(
            ask_fake(&[Said::Unavailable("no bus".to_string())], 0),
            Some(Outcome::Unavailable("no bus".to_string()))
        );
    }

    #[test]
    fn a_helper_that_breaks_off_misbehaves_or_fails_fails_the_request() {
        let chosen = answer(&["file:///tmp/a"]);
        for (said, status) in [
            (vec![], 0),
            (vec![Said::Accepted], 0),
            (vec![Said::Accepted, chosen.clone()], 1),
            (vec![Said::Accepted, chosen.clone(), chosen.clone()], 0),
            (vec![chosen.clone()], 0),
        ] {
            let outcome = ask_fake(&said, status);
            assert!(
                matches!(outcome, Some(Outcome::Failed(_))),
                "{said:?} {status}: {outcome:?}"
            );
        }
        let missing = run_helper(
            helper_command(Path::new("/nonexistent/helper"), &[], |_| None, None),
            new_request(),
            Kind::Open,
            &request_payload(),
            Duration::from_secs(20),
        );
        assert!(
            matches!(&missing, Some(Outcome::Failed(why)) if why.contains("cannot start")),
            "{missing:?}"
        );
    }

    #[test]
    fn a_helper_that_never_says_the_portal_took_the_request_is_killed() {
        let started = std::time::Instant::now();
        let outcome = run_helper(
            helper_command(
                Path::new("/bin/sh"),
                &[
                    "-c",
                    "/usr/bin/head -c 4 >/dev/null; exec /usr/bin/sleep 60",
                ],
                |_| None,
                None,
            ),
            new_request(),
            Kind::Open,
            &request_payload(),
            Duration::from_millis(300),
        );
        assert!(
            matches!(&outcome, Some(Outcome::Failed(why)) if why.contains("did not take")),
            "{outcome:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// Run as a child by the test below: non-dumpable as the browser is, and holding a
    /// descriptor that is not close-on-exec, it starts programs as the helper is
    /// started, withdraws a request, reports each on stdout and waits to be killed.
    #[test]
    fn child_that_starts_helpers() {
        let Ok(marker) = std::env::var("PORTAL_TEST_CHILD") else {
            return;
        };
        crate::security::guard::deny_ptrace().unwrap();
        let leaked = std::fs::File::open(&marker).unwrap();
        // SAFETY: clears the close-on-exec flag of a descriptor this test owns.
        let cleared = unsafe { libc::fcntl(leaked.as_raw_fd(), libc::F_SETFD, 0) };
        assert_eq!(cleared, 0);
        let lookup = |name: &str| -> Option<OsString> {
            match name {
                "DBUS_SESSION_BUS_ADDRESS" => Some("unix:path=/run/user/1/bus".into()),
                "XDG_RUNTIME_DIR" => Some("/run/user/1".into()),
                "LD_LIBRARY_PATH" => Some("/nonexistent/lib".into()),
                _ => None,
            }
        };
        let run = |program: &str, args: &[&str]| {
            let out = helper_command(Path::new(program), args, lookup, Some("unix:path=/tmp/b"))
                .stdin(Stdio::null())
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).replace('\n', "|")
        };
        println!("fds {}", run("/usr/bin/ls", &["-l", "/proc/self/fd"]));
        println!("env {}", run("/usr/bin/env", &[]));
        let waiting = helper_command(Path::new("/usr/bin/cat"), &[], lookup, None)
            .spawn()
            .unwrap();
        println!("helper {}", waiting.id());
        let started = std::time::Instant::now();
        let sleeper = || helper_command(Path::new("/usr/bin/sleep"), &["60"], |_| None, None);
        let run = |id: u32| {
            std::thread::spawn(move || {
                run_helper(sleeper(), id, Kind::Open, b"", Duration::from_secs(120))
            })
        };
        let wait_running = |id: u32| {
            while requests().helper(id).is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // One request withdrawn on its own: the other one goes on.
        let (one, other) = (new_request(), new_request());
        let (first, second) = (run(one), run(other));
        wait_running(one);
        wait_running(other);
        withdraw(one);
        let alone = first.join().unwrap();
        println!(
            "alone {alone:?} {} {}",
            started.elapsed() < Duration::from_secs(30),
            requests().helper(other).is_some()
        );
        withdraw_all();
        let withdrawn = second.join().unwrap();
        println!(
            "withdrawn {withdrawn:?} {}",
            started.elapsed() < Duration::from_secs(30)
        );
        let later = run_helper(
            sleeper(),
            new_request(),
            Kind::Open,
            b"",
            Duration::from_secs(1),
        );
        println!("later {later:?}");
        println!("ready");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(30));
        drop((leaked, waiting));
    }

    #[test]
    fn helpers_of_a_non_dumpable_browser_are_open_to_the_portal_and_inherit_only_what_they_need() {
        use std::io::{BufRead, BufReader};
        let marker = std::env::temp_dir().join(format!("portal-leak-check-{}", std::process::id()));
        std::fs::write(&marker, b"").unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "system::portal::tests::child_that_starts_helpers",
                "--nocapture",
            ])
            .env("PORTAL_TEST_CHILD", &marker)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut report: HashMap<String, String> = HashMap::new();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !report.contains_key("ready") {
            line.clear();
            assert!(
                out.read_line(&mut line).unwrap() > 0,
                "the child exited early: {report:?}"
            );
            let (key, value) = line
                .trim_end()
                .split_once(' ')
                .unwrap_or((line.trim_end(), ""));
            report.insert(key.to_string(), value.to_string());
        }
        let helper = report["helper"].clone();
        // What the real portal opens to identify the caller.
        let helper_root = std::fs::File::open(format!("/proc/{helper}/root"));
        let browser_root = std::fs::File::open(format!("/proc/{}/root", child.id()));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&marker);

        assert!(helper_root.is_ok(), "{helper_root:?}");
        assert_eq!(
            browser_root.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        let fds = &report["fds"];
        for standard in ["0 -> ", "1 -> ", "2 -> "] {
            assert!(fds.contains(standard), "{fds}");
        }
        let name = marker.file_name().unwrap().to_string_lossy().into_owned();
        assert!(!fds.contains(&name), "the helper inherited {name}: {fds}");
        let mut env: Vec<&str> = report["env"].split('|').filter(|l| !l.is_empty()).collect();
        env.sort();
        assert_eq!(
            env,
            [
                "DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/b",
                "LD_LIBRARY_PATH=/nonexistent/lib",
                "XDG_RUNTIME_DIR=/run/user/1",
            ]
        );
        assert_eq!(report["alone"], "None true true");
        assert_eq!(report["withdrawn"], "None true");
        assert_eq!(report["later"], "None");
    }
}
