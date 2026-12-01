//! Access to the TPM device for the TPM unlock method, and the guided fix when it is
//! missing: asking the system, through polkit, to add the user to group `tss`.
//!
//! The TPM helper (`sealer`) opens `/dev/tpmrm0`, which tpm2-tss's udev rules make
//! `root:tss 0660`. Before the TPM method runs, the browser checks whether it can open
//! the device and, when it cannot, why: the user is not in group `tss`, the user is in it
//! but this login session started before (a new login is needed), or something that
//! joining the group would not fix.
//!
//! Design constraints (security-sensitive: this module asks for administrator rights):
//! - The browser never asks for the administrator's password. `pkexec` hands the
//!   question to the desktop's polkit authentication agent, which shows its own dialog;
//!   `--disable-internal-agent` stops pkexec from asking on the terminal the browser
//!   was started from. Without pkexec or a running agent, the card shows the command to
//!   run in a terminal instead.
//! - The privileged command is fixed: absolute paths, no shell, no `PATH` lookup, an
//!   empty environment, and one variable argument, the user name of the process's real
//!   uid (`getpwuid_r`, never the environment), checked against a strict pattern and
//!   looked up again by name to the same uid ([`grant_command`]).
//! - The fix is offered only when the device belongs to group `tss` and that group may
//!   read and write it, so the browser never asks to join any other group.
//! - Group membership takes effect at the next login. Starting the helper under the new
//!   group without one (`sg tss -c`) was rejected: Arch's shadow package ships no `sg`,
//!   a `sg` found through `PATH` may be any program, and `sg -c` runs its command
//!   through `/bin/sh` (see `docs/adr/0016-tpm-access-through-polkit.md`).
//! - Decisions are pure functions of injected facts ([`assess`], [`outcome`]); reading
//!   the system and running pkexec happen at the edges, on worker threads.

// Elsewhere the check reports nothing to fix and the grant refuses, so the decisions used
// only by the Linux probe are compiled (and tested) but unused there.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering};

/// The kernel's TPM resource manager, which the TPM helper opens.
pub const DEVICE: &str = "/dev/tpmrm0";
/// The group tpm2-tss's udev rules give `DEVICE` to.
pub const GROUP: &str = "tss";
/// pkexec, by absolute path: never looked up through `PATH`.
const PKEXEC: &str = "/usr/bin/pkexec";
/// gpasswd from shadow-utils: `-a` adds one user to one group and changes nothing else
/// (unlike `usermod -G`, which replaces every supplementary group when `-a` is missing).
const GPASSWD: &str = "/usr/bin/gpasswd";
/// The longest user name shadow-utils creates on Linux.
const MAX_NAME_LEN: usize = 32;
/// How much of the command's error output is kept for the card.
const MAX_ERROR_LEN: usize = 200;

/// polkit authentication agents that show a graphical dialog, by executable name. A
/// running agent is a hint, not a promise (polkit offers no way to ask whether one is
/// registered for this session); pkexec's own "no agent" answer is authoritative
/// ([`outcome`]). `pkttyagent` is not listed: it asks on a terminal nobody may be
/// looking at.
const AGENTS: &[&str] = &[
    // Hyprland.
    "hyprpolkitagent",
    // KDE Plasma.
    "polkit-kde-authentication-agent-1",
    // GNOME's stand-alone agent, used by many window managers.
    "polkit-gnome-authentication-agent-1",
    // GNOME Shell and Cinnamon include their own agent.
    "gnome-shell",
    "cinnamon",
    // MATE, LXQt, LXDE and Xfce.
    "polkit-mate-authentication-agent-1",
    "lxqt-policykit-agent",
    "lxpolkit",
    "xfce-polkit",
    // A GTK agent for wlroots compositors and COSMIC.
    "soteria",
];

/// What the TPM method can expect from [`DEVICE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// The device opens, is missing, or fails for a reason the TPM method reports
    /// itself: nothing to fix here.
    Proceed,
    /// The user is not in group `tss`. `grant` is the privileged command to run, or why
    /// the browser cannot ask the system; `command` is what to run in a terminal.
    NotMember {
        grant: Result<Vec<String>, String>,
        command: String,
    },
    /// The user is in group `tss`, but this login session started before: logging out
    /// and back in fixes it, asking again would not.
    Relogin,
    /// Access is denied for a reason joining group `tss` would not fix.
    Blocked(String),
}

/// How opening [`DEVICE`] read-write went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    Opens,
    Missing,
    /// Permission denied: the device's group and mode bits.
    Denied {
        gid: u32,
        mode: u32,
    },
    /// Any other failure; the TPM method reports it.
    Failed,
}

/// The user the browser runs as, from the user database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub uid: u32,
    /// As stored, not yet checked ([`grant_command`] checks it).
    pub name: Vec<u8>,
    /// The primary group.
    pub gid: u32,
}

/// A line of the group file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupEntry {
    pub gid: u32,
    pub members: Vec<String>,
}

/// Programs the grant needs, as found on the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tools {
    /// pkexec is a set-user-ID program owned by root.
    pub pkexec: bool,
    /// gpasswd is a regular file owned by root.
    pub gpasswd: bool,
    /// A graphical polkit agent seems to run ([`AGENTS`]).
    pub agent: bool,
}

/// What the browser knows about the device, the user and this session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub device: Device,
    /// The user, or why it could not be read.
    pub user: Result<User, String>,
    /// Group `tss` in the group file, if it is there.
    pub group: Option<GroupEntry>,
    /// The groups of this process: `getgroups()` and the effective group.
    pub session_groups: Vec<u32>,
    pub tools: Tools,
}

/// Decides what the card shows from `facts`.
pub fn assess(facts: &Facts) -> Report {
    let (gid, mode) = match facts.device {
        Device::Opens | Device::Missing | Device::Failed => return Report::Proceed,
        Device::Denied { gid, mode } => (gid, mode),
    };
    let Some(group) = &facts.group else {
        return Report::Blocked(format!(
            "{DEVICE} is not readable by this user, and the system has no group {GROUP} that would give access"
        ));
    };
    if gid != group.gid {
        return Report::Blocked(format!(
            "{DEVICE} belongs to group {gid}, not to group {GROUP}; joining {GROUP} would not help"
        ));
    }
    if mode & 0o060 != 0o060 {
        return Report::Blocked(format!(
            "members of group {GROUP} may not read and write {DEVICE} (its mode is {:o})",
            mode & 0o7777
        ));
    }
    if facts.session_groups.contains(&group.gid) {
        return Report::Blocked(format!(
            "this session is in group {GROUP} but still cannot open {DEVICE}; an access list or a security module denies it"
        ));
    }
    let member = facts.user.as_ref().is_ok_and(|user| {
        user.gid == group.gid
            || std::str::from_utf8(&user.name)
                .is_ok_and(|name| group.members.iter().any(|m| m == name))
    });
    if member {
        return Report::Relogin;
    }
    let name = facts.user.as_ref().ok().and_then(|u| valid_name(u).ok());
    let grant = match &facts.user {
        Err(e) => Err(e.clone()),
        Ok(user) => grant_command(user).and_then(|argv| {
            if !facts.tools.pkexec {
                Err(format!("{PKEXEC} is not installed"))
            } else if !facts.tools.gpasswd {
                Err(format!("{GPASSWD} is not installed"))
            } else if !facts.tools.agent {
                Err("no polkit authentication agent is running to ask for an administrator's password".into())
            } else {
                Ok(argv)
            }
        }),
    };
    Report::NotMember {
        grant,
        command: manual_command(name),
    }
}

/// `user`'s name if it is safe to pass as one argument to gpasswd: ASCII letters,
/// digits, `.`, `_` and `-`, starting with a letter or `_` (never `-`, which would read
/// as an option), at most [`MAX_NAME_LEN`] bytes, and not root.
pub fn valid_name(user: &User) -> Result<&str, String> {
    if user.uid == 0 {
        return Err("the browser runs as root, which needs no group to open the TPM".into());
    }
    let name = &user.name;
    let first_ok = name
        .first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_');
    let rest_ok = name
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
    if !first_ok || !rest_ok || name.len() > MAX_NAME_LEN || name.as_slice() == b"root" {
        return Err(
            "the user name has characters the browser does not pass to an administrator command"
                .into(),
        );
    }
    // Checked above: ASCII only.
    std::str::from_utf8(name).map_err(|_| "the user name is not text".to_string())
}

/// The privileged command that adds `user` to group `tss`, as an argument vector (no
/// shell).
///
/// # Errors
/// The user name is not safe to pass ([`valid_name`]).
pub fn grant_command(user: &User) -> Result<Vec<String>, String> {
    let name = valid_name(user)?;
    Ok(vec![
        PKEXEC.into(),
        "--disable-internal-agent".into(),
        GPASSWD.into(),
        "-a".into(),
        name.into(),
        GROUP.into(),
    ])
}

/// The command to run in a terminal: with the user's name when it is safe to show,
/// otherwise with the shell asking for it.
pub fn manual_command(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("sudo gpasswd -a {name} {GROUP}"),
        None => format!("sudo gpasswd -a \"$(id -un)\" {GROUP}"),
    }
}

/// Group `name` in group-file text (`name:password:gid:member,member`). The first
/// entry wins, as the C library's file lookup does; malformed lines and NIS markers
/// (`+`, `-`) are skipped.
pub fn find_group(text: &str, name: &str) -> Option<GroupEntry> {
    text.lines().find_map(|line| {
        let mut fields = line.split(':');
        let (group, _, gid, members) = (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        );
        if fields.next().is_some() || group != name {
            return None;
        }
        let gid = gid.parse().ok()?;
        let members = members
            .split(',')
            .filter(|m| !m.is_empty())
            .map(String::from)
            .collect();
        Some(GroupEntry { gid, members })
    })
}

/// Whether one of `programs` (the first argument of each process of the user, as in
/// `/proc/<pid>/cmdline`) is a graphical polkit agent.
pub fn agent_among<'a>(programs: impl IntoIterator<Item = &'a [u8]>) -> bool {
    programs.into_iter().any(|argv0| {
        let name = argv0.rsplit(|c| *c == b'/').next().unwrap_or(argv0);
        AGENTS.iter().any(|agent| agent.as_bytes() == name)
    })
}

/// How a grant ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Granted,
    /// The user closed the authentication dialog.
    Dismissed,
    /// No agent answered pkexec.
    NoAgent,
    /// polkit refused (a wrong password, or the user may not administer the system).
    NotAuthorized,
    /// The browser canceled it.
    Canceled,
    /// It failed; the text is safe to show.
    Failed(String),
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Outcome::Granted => write!(f, "added to group {GROUP}"),
            Outcome::Dismissed => f.write_str("the authentication dialog was dismissed"),
            Outcome::NoAgent => f.write_str("no polkit authentication agent answered"),
            Outcome::NotAuthorized => f.write_str("polkit did not authorize it"),
            Outcome::Canceled => f.write_str("canceled"),
            Outcome::Failed(why) => f.write_str(why),
        }
    }
}

/// Reads pkexec's exit `code` (`None`: killed by a signal) and error output. pkexec
/// exits with 126 when the dialog was dismissed and 127 when authorization failed or
/// no agent answered; otherwise the code is gpasswd's.
pub fn outcome(code: Option<i32>, stderr: &[u8]) -> Outcome {
    let text = String::from_utf8_lossy(stderr);
    match code {
        Some(0) => Outcome::Granted,
        Some(126) => Outcome::Dismissed,
        Some(127) if text.contains("No authentication agent found") => Outcome::NoAgent,
        Some(127) => Outcome::NotAuthorized,
        Some(code) => Outcome::Failed(match first_line(&text) {
            Some(line) => format!("the command failed ({code}): {line}"),
            None => format!("the command failed ({code})"),
        }),
        None => Outcome::Failed("the command was stopped by a signal".into()),
    }
}

/// The first non-empty line of `text`, without control characters, at most
/// [`MAX_ERROR_LEN`] characters.
fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut clean: String = line.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() > MAX_ERROR_LEN {
        clean = clean.chars().take(MAX_ERROR_LEN).collect::<String>() + "…";
    }
    Some(clean)
}

/// Set once at startup by `--simulate-missing-tpm-access` (throwaway profiles only, see
/// `guard`): the check reports a missing membership and the grant runs nothing.
static SIMULATE: AtomicBool = AtomicBool::new(false);
/// A simulated grant ran: the simulated user is now in the group file, not the session.
static SIMULATED_GRANT: AtomicBool = AtomicBool::new(false);

/// Makes [`check`] and [`grant`] simulate a user outside group `tss`, for tests.
pub fn simulate() {
    SIMULATE.store(true, Ordering::SeqCst);
}

/// Checks the device, the user and the session. Blocks on the file system; run it on a
/// worker thread.
pub fn check() -> Report {
    if SIMULATE.load(Ordering::SeqCst) {
        return assess(&simulated_facts());
    }
    #[cfg(target_os = "linux")]
    {
        assess(&linux::facts())
    }
    #[cfg(not(target_os = "linux"))]
    Report::Proceed
}

/// Runs the privileged command `argv` (from [`check`]) and waits until it ends or
/// `cancel` is set. Blocks until the user answers the dialog; run it on a worker thread.
pub fn grant(argv: &[String], cancel: &AtomicBool) -> Outcome {
    if SIMULATE.load(Ordering::SeqCst) {
        // A fake executor: nothing runs. The line lets the tests see the command.
        eprintln!(
            "warning: TPM access (simulated): would run {}",
            argv.join(" ")
        );
        SIMULATED_GRANT.store(true, Ordering::SeqCst);
        return Outcome::Granted;
    }
    #[cfg(target_os = "linux")]
    {
        linux::run(argv, cancel)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (argv, cancel);
        Outcome::Failed(format!(
            "asking for access to the TPM is not supported on {}",
            std::env::consts::OS
        ))
    }
}

/// The facts of a user outside group `tss` (inside it after a simulated grant) on a
/// system where pkexec and an agent are present. The user is the real one, so the
/// command shows the real name.
fn simulated_facts() -> Facts {
    const TSS: u32 = 4_000_000;
    #[cfg(target_os = "linux")]
    let user = linux::user();
    #[cfg(not(target_os = "linux"))]
    let user: Result<User, String> = Err("no user database on this platform".to_string());
    let name = user
        .as_ref()
        .ok()
        .and_then(|u| String::from_utf8(u.name.clone()).ok());
    let members = match (SIMULATED_GRANT.load(Ordering::SeqCst), name) {
        (true, Some(name)) => vec![name],
        _ => Vec::new(),
    };
    Facts {
        device: Device::Denied {
            gid: TSS,
            mode: 0o20660,
        },
        user,
        group: Some(GroupEntry { gid: TSS, members }),
        session_groups: Vec::new(),
        tools: Tools {
            pkexec: true,
            gpasswd: true,
            agent: true,
        },
    }
}

#[cfg(target_os = "linux")]
mod linux {
    //! Reading the system and running pkexec.

    use super::*;
    use std::ffi::{CStr, CString};
    use std::io::Read;
    use std::os::raw::{c_char, c_int};
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    /// glibc's and musl's `struct passwd` on Linux.
    #[repr(C)]
    struct Passwd {
        pw_name: *mut c_char,
        pw_passwd: *mut c_char,
        pw_uid: u32,
        pw_gid: u32,
        pw_gecos: *mut c_char,
        pw_dir: *mut c_char,
        pw_shell: *mut c_char,
    }

    unsafe extern "C" {
        fn getuid() -> u32;
        fn getegid() -> u32;
        fn getgroups(size: c_int, list: *mut u32) -> c_int;
        fn getpwuid_r(
            uid: u32,
            pwd: *mut Passwd,
            buf: *mut c_char,
            buflen: usize,
            result: *mut *mut Passwd,
        ) -> c_int;
        fn getpwnam_r(
            name: *const c_char,
            pwd: *mut Passwd,
            buf: *mut c_char,
            buflen: usize,
            result: *mut *mut Passwd,
        ) -> c_int;
    }

    /// Room for one user database entry; NSS modules answer ERANGE when it is too small.
    const PASSWD_BUF: usize = 16 * 1024;

    /// The entry `lookup` fills in, copied out of the C buffers.
    fn passwd_entry(
        lookup: impl FnOnce(*mut Passwd, *mut c_char, usize, *mut *mut Passwd) -> c_int,
    ) -> Result<Option<User>, String> {
        let mut buf = vec![0 as c_char; PASSWD_BUF];
        // SAFETY: an all-zero `Passwd` is valid (null pointers and zero ids); it is only
        // read after the lookup filled it.
        let mut pwd: Passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut Passwd = std::ptr::null_mut();
        let rc = lookup(&mut pwd, buf.as_mut_ptr(), buf.len(), &mut result);
        if rc != 0 {
            return Err(format!(
                "cannot read the user database: {}",
                std::io::Error::from_raw_os_error(rc)
            ));
        }
        if result.is_null() || pwd.pw_name.is_null() {
            return Ok(None);
        }
        // SAFETY: on success `pw_name` points to a NUL-terminated string inside `buf`,
        // which is still alive.
        let name = unsafe { CStr::from_ptr(pwd.pw_name) }.to_bytes().to_vec();
        Ok(Some(User {
            uid: pwd.pw_uid,
            name,
            gid: pwd.pw_gid,
        }))
    }

    /// The user of the process's real uid, confirmed by looking its name up again.
    pub(super) fn user() -> Result<User, String> {
        // SAFETY: getuid cannot fail and touches no memory.
        let uid = unsafe { getuid() };
        // SAFETY: the pointers are to live locals and a buffer of the given length, as
        // getpwuid_r(3) requires.
        let user = passwd_entry(|pwd, buf, len, result| unsafe {
            getpwuid_r(uid, pwd, buf, len, result)
        })?
        .ok_or_else(|| format!("user {uid} is not in the user database"))?;
        let name = CString::new(user.name.clone())
            .map_err(|_| "the user name contains a NUL byte".to_string())?;
        // SAFETY: as above, with `name` a NUL-terminated string alive for the call.
        let again = passwd_entry(|pwd, buf, len, result| unsafe {
            getpwnam_r(name.as_ptr(), pwd, buf, len, result)
        })?;
        match again {
            Some(again) if again.uid == uid => Ok(user),
            _ => Err(format!(
                "the user name of user {uid} does not lead back to it in the user database"
            )),
        }
    }

    /// The process's supplementary groups and its effective group.
    fn session_groups() -> Vec<u32> {
        // SAFETY: a size of 0 asks only for the count and writes nothing.
        let count = unsafe { getgroups(0, std::ptr::null_mut()) };
        let mut groups = vec![0u32; usize::try_from(count).unwrap_or(0)];
        // SAFETY: `groups` holds `count` entries, the size passed.
        let filled = unsafe { getgroups(count, groups.as_mut_ptr()) };
        groups.truncate(usize::try_from(filled).unwrap_or(0));
        // SAFETY: getegid cannot fail and touches no memory.
        groups.push(unsafe { getegid() });
        groups
    }

    fn device() -> Device {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(DEVICE)
        {
            Ok(_) => Device::Opens,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Device::Missing,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                match std::fs::metadata(DEVICE) {
                    Ok(meta) => Device::Denied {
                        gid: meta.gid(),
                        mode: meta.mode(),
                    },
                    Err(_) => Device::Failed,
                }
            }
            Err(_) => Device::Failed,
        }
    }

    fn owned_by_root(path: &str, setuid: bool) -> bool {
        std::fs::metadata(path).is_ok_and(|meta| {
            meta.is_file() && meta.uid() == 0 && (!setuid || meta.mode() & 0o4000 != 0)
        })
    }

    /// The first arguments of this user's processes.
    fn programs(uid: u32) -> Vec<Vec<u8>> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter(|e| {
                e.file_name()
                    .as_encoded_bytes()
                    .iter()
                    .all(u8::is_ascii_digit)
            })
            .filter(|e| e.metadata().is_ok_and(|m| m.uid() == uid))
            .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
            .filter_map(|cmdline| cmdline.split(|c| *c == 0).next().map(<[u8]>::to_vec))
            .collect()
    }

    pub(super) fn facts() -> Facts {
        let device = device();
        if !matches!(device, Device::Denied { .. }) {
            return Facts {
                device,
                user: Err(String::new()),
                group: None,
                session_groups: Vec::new(),
                tools: Tools {
                    pkexec: false,
                    gpasswd: false,
                    agent: false,
                },
            };
        }
        let group = std::fs::read_to_string("/etc/group")
            .ok()
            .and_then(|text| find_group(&text, GROUP));
        // SAFETY: getuid cannot fail and touches no memory.
        let uid = unsafe { getuid() };
        let programs = programs(uid);
        Facts {
            device,
            user: user(),
            group,
            session_groups: session_groups(),
            tools: Tools {
                pkexec: owned_by_root(PKEXEC, true),
                gpasswd: owned_by_root(GPASSWD, false),
                agent: agent_among(programs.iter().map(Vec::as_slice)),
            },
        }
    }

    /// How often a running grant checks whether it ended or was canceled.
    const POLL: Duration = Duration::from_millis(100);
    /// How much error output is read.
    const MAX_STDERR: u64 = 16 * 1024;

    pub(super) fn run(argv: &[String], cancel: &AtomicBool) -> Outcome {
        let Some((program, args)) = argv.split_first() else {
            return Outcome::Failed("no command to run".into());
        };
        let mut child = match Command::new(program)
            .args(args)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => return Outcome::Failed(format!("cannot start {program}: {e}")),
        };
        let reader = child.stderr.take().map(|stderr| {
            std::thread::spawn(move || {
                let mut text = Vec::new();
                let _ = stderr.take(MAX_STDERR).read_to_end(&mut text);
                text
            })
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if cancel.load(Ordering::SeqCst) => {
                    // Allowed while pkexec waits for the agent: its real uid is ours.
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(Outcome::Canceled);
                }
                Ok(None) => std::thread::sleep(POLL),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(Outcome::Failed(format!("cannot wait for {program}: {e}")));
                }
            }
        };
        let stderr = reader.and_then(|r| r.join().ok()).unwrap_or_default();
        match status {
            Ok(status) => outcome(status.code(), &stderr),
            Err(outcome) => outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TSS: u32 = 974;

    fn user(name: &str) -> User {
        User {
            uid: 1000,
            name: name.as_bytes().to_vec(),
            gid: 1000,
        }
    }

    fn tools() -> Tools {
        Tools {
            pkexec: true,
            gpasswd: true,
            agent: true,
        }
    }

    /// Arch's device (`root:tss 0660`), a user outside the group.
    fn facts() -> Facts {
        Facts {
            device: Device::Denied {
                gid: TSS,
                mode: 0o20660,
            },
            user: Ok(user("alice")),
            group: Some(GroupEntry {
                gid: TSS,
                members: vec!["bob".into()],
            }),
            session_groups: vec![1000, 998],
            tools: tools(),
        }
    }

    #[test]
    fn the_grant_command_is_fixed_but_for_the_user_name() {
        assert_eq!(
            grant_command(&user("alice")).unwrap(),
            [
                "/usr/bin/pkexec",
                "--disable-internal-agent",
                "/usr/bin/gpasswd",
                "-a",
                "alice",
                "tss"
            ]
        );
        assert_eq!(
            grant_command(&user("Build_bot.2-x")).unwrap()[4],
            "Build_bot.2-x"
        );
    }

    #[test]
    fn hostile_user_names_get_no_grant_command() {
        let long = "a".repeat(MAX_NAME_LEN + 1);
        for name in [
            "",
            "root",
            "-a",
            "--help",
            "-",
            "alice bob",
            " alice",
            "alice\n",
            "alice\nroot",
            "alice\0",
            "al:ice",
            "al,ice",
            "al/ice",
            "al$ice",
            "$(id)",
            "`id`",
            "alice;id",
            "álice",
            "アリス",
            "1alice",
            ".alice",
            "..",
            long.as_str(),
        ] {
            assert!(grant_command(&user(name)).is_err(), "{name:?}");
        }
        assert!(grant_command(&user(&"a".repeat(MAX_NAME_LEN))).is_ok());
        let invalid_utf8 = User {
            uid: 1000,
            name: vec![b'a', 0xff],
            gid: 1000,
        };
        assert!(grant_command(&invalid_utf8).is_err());
    }

    #[test]
    fn root_never_gets_a_grant_command_whatever_its_name() {
        let root = User {
            uid: 0,
            name: b"admin".to_vec(),
            gid: 0,
        };
        assert!(grant_command(&root).is_err());
    }

    #[test]
    fn a_user_outside_the_group_is_offered_the_grant() {
        assert_eq!(
            assess(&facts()),
            Report::NotMember {
                grant: Ok(grant_command(&user("alice")).unwrap()),
                command: "sudo gpasswd -a alice tss".into(),
            }
        );
    }

    #[test]
    fn without_pkexec_gpasswd_or_an_agent_only_the_command_is_shown() {
        for tools in [
            Tools {
                pkexec: false,
                ..tools()
            },
            Tools {
                gpasswd: false,
                ..tools()
            },
            Tools {
                agent: false,
                ..tools()
            },
        ] {
            let report = assess(&Facts { tools, ..facts() });
            match report {
                Report::NotMember { grant, command } => {
                    assert!(grant.is_err(), "{tools:?}");
                    assert_eq!(command, "sudo gpasswd -a alice tss");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_name_unsafe_to_pass_gets_the_shell_command_and_no_grant() {
        let report = assess(&Facts {
            user: Ok(user("-o")),
            ..facts()
        });
        assert_eq!(
            report,
            Report::NotMember {
                grant: Err(valid_name(&user("-o")).unwrap_err()),
                command: "sudo gpasswd -a \"$(id -un)\" tss".into(),
            }
        );
        let unknown = assess(&Facts {
            user: Err("user 1000 is not in the user database".into()),
            ..facts()
        });
        assert!(matches!(unknown, Report::NotMember { grant: Err(_), .. }));
    }

    #[test]
    fn a_member_whose_session_lacks_the_group_must_log_in_again() {
        let mut listed = facts();
        listed.group.as_mut().unwrap().members.push("alice".into());
        assert_eq!(assess(&listed), Report::Relogin);
        // The group file lists members by name; a primary group counts too.
        let primary = Facts {
            user: Ok(User {
                gid: TSS,
                ..user("alice")
            }),
            ..facts()
        };
        assert_eq!(assess(&primary), Report::Relogin);
        // A member named like a prefix of the user is someone else.
        let mut prefix = facts();
        prefix.group.as_mut().unwrap().members = vec!["alic".into(), "alice2".into()];
        assert!(matches!(assess(&prefix), Report::NotMember { .. }));
    }

    #[test]
    fn a_session_in_the_group_that_is_still_denied_is_never_offered_the_grant() {
        let mut inside = facts();
        inside.session_groups.push(TSS);
        assert!(matches!(assess(&inside), Report::Blocked(_)));
    }

    #[test]
    fn only_a_device_of_group_tss_with_group_read_write_is_fixed_by_joining() {
        for device in [
            Device::Denied {
                gid: 0,
                mode: 0o20660,
            },
            Device::Denied {
                gid: TSS,
                mode: 0o20600,
            },
            Device::Denied {
                gid: TSS,
                mode: 0o20640,
            },
        ] {
            assert!(
                matches!(
                    assess(&Facts {
                        device: device.clone(),
                        ..facts()
                    }),
                    Report::Blocked(_)
                ),
                "{device:?}"
            );
        }
        let no_group = Facts {
            group: None,
            ..facts()
        };
        assert!(matches!(assess(&no_group), Report::Blocked(_)));
    }

    #[test]
    fn a_device_that_opens_is_missing_or_fails_otherwise_needs_no_card() {
        for device in [Device::Opens, Device::Missing, Device::Failed] {
            assert_eq!(assess(&Facts { device, ..facts() }), Report::Proceed);
        }
    }

    #[test]
    fn group_lines_are_read_strictly_and_the_first_wins() {
        let text = "root:x:0:\n\
                    +tss::::\n\
                    tss:x:974\n\
                    tss:x:notanumber:alice\n\
                    tss:x:974:bob,,carol:extra\n\
                    tssx:x:975:alice\n\
                    tss:x:974:bob,carol\n\
                    tss:x:976:alice\n";
        assert_eq!(
            find_group(text, "tss"),
            Some(GroupEntry {
                gid: 974,
                members: vec!["bob".into(), "carol".into()],
            })
        );
        assert_eq!(find_group("", "tss"), None);
        assert_eq!(
            find_group("tss:x:974:", "tss"),
            Some(GroupEntry {
                gid: 974,
                members: Vec::new()
            })
        );
    }

    #[test]
    fn only_graphical_agents_count() {
        let found = |programs: &[&str]| agent_among(programs.iter().map(|p| p.as_bytes()));
        for agent in AGENTS {
            assert!(
                found(&["/usr/bin/bash", &format!("/usr/lib/{agent}")]),
                "{agent}"
            );
            assert!(found(&[agent]), "{agent}");
        }
        assert!(!found(&["/usr/bin/pkttyagent", "polkitd", "/usr/bin/bash"]));
        assert!(!found(&[
            "/usr/lib/hyprpolkitagent-wrapper",
            "xhyprpolkitagent"
        ]));
        assert!(!found(&[]));
    }

    #[test]
    fn pkexec_exit_codes_and_messages_are_told_apart() {
        assert_eq!(outcome(Some(0), b""), Outcome::Granted);
        assert_eq!(
            outcome(
                Some(126),
                b"Error executing command as another user: Request dismissed\n"
            ),
            Outcome::Dismissed
        );
        assert_eq!(
            outcome(
                Some(127),
                b"Error executing command as another user: No authentication agent found.\n"
            ),
            Outcome::NoAgent
        );
        assert_eq!(
            outcome(
                Some(127),
                b"Error executing command as another user: Not authorized\n"
            ),
            Outcome::NotAuthorized
        );
        assert_eq!(
            outcome(Some(3), b"\n  gpasswd: user 'alice' does not exist\n"),
            Outcome::Failed("the command failed (3): gpasswd: user 'alice' does not exist".into())
        );
        assert_eq!(
            outcome(Some(1), b""),
            Outcome::Failed("the command failed (1)".into())
        );
        assert!(matches!(outcome(None, b""), Outcome::Failed(_)));
    }

    #[test]
    fn error_output_is_cut_and_stripped_of_control_characters() {
        let noisy = format!("\x1b[31mbad\x07 thing\r{}\nsecond line", "x".repeat(400));
        let Outcome::Failed(text) = outcome(Some(2), noisy.as_bytes()) else {
            panic!()
        };
        assert!(!text.chars().any(char::is_control), "{text:?}");
        assert!(!text.contains("second line"));
        assert!(text.ends_with('…'));
        assert!(text.chars().count() <= "the command failed (2): ".len() + MAX_ERROR_LEN + 1);
    }
}
