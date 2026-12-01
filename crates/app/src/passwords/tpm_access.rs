//! Access to the TPM device for the TPM unlock method, and the guided fix when it is
//! missing: asking the system to add the user to group `tss`.
//!
//! The TPM helper (`sealer`) opens `/dev/tpmrm0`, which tpm2-tss's udev rules make
//! `root:tss 0660`. Before the TPM method runs, the browser checks whether it can open
//! the device and, when it cannot, why: the user is not in group `tss`, the user is in it
//! but this login session started before (a new login is needed), or something that
//! joining the group would not fix.
//!
//! Design constraints (security-sensitive: this module asks for administrator rights):
//! - The browser never reads the administrator's password. It hands the question to a
//!   program of the system that asks in its own window, in this order of preference
//!   ([`Way`]): pkexec with the desktop's polkit agent; KDE's `kdesu`; `sudo -A` with a
//!   graphical askpass helper; pkexec with an installed polkit agent the browser starts
//!   for this request only; and `sudo` in a terminal window. Each way runs only after
//!   the user's click, and a way is skipped only when it could not ask at all (never
//!   after the user dismissed a dialog or typed a wrong password).
//! - Every program is a fixed absolute path that must resolve, through every symlink and
//!   directory, to a file owned by root and writable by nobody else ([`trusted_program`]).
//!   No shell runs our arguments, no `PATH` lookup finds our programs, and the
//!   environment is empty for pkexec and a short checked list of session variables for
//!   the windows ([`session_env`]).
//! - The only variable argument is the user name of the process's real uid
//!   (`getpwuid_r`, never the environment), checked against a strict pattern and looked
//!   up again by name to the same uid ([`valid_name`]).
//! - The fix is offered only when the device belongs to group `tss` and that group may
//!   read and write it, so the browser never asks to join any other group.
//! - Success is never taken from a program's exit status alone: the browser reads the
//!   group file again afterwards.
//! - Group membership takes effect at the next login. Starting the helper under the new
//!   group without one (`sg tss -c`) was rejected: Arch's shadow package ships no `sg`,
//!   a `sg` found through `PATH` may be any program, and `sg -c` runs its command
//!   through `/bin/sh` (see `docs/adr/0016-tpm-access-through-polkit.md`).
//! - Decisions are pure functions of injected facts ([`assess`], [`outcome`],
//!   [`trusted_program`], [`terminal_wait`]); reading the system and running programs
//!   happen at the edges, on worker threads.

// Elsewhere the check reports nothing to fix and the grant refuses, so the decisions used
// only by the Linux probe are compiled (and tested) but unused there.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use serde::Serialize;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The kernel's TPM resource manager, which the TPM helper opens.
pub const DEVICE: &str = "/dev/tpmrm0";
/// The group tpm2-tss's udev rules give `DEVICE` to.
pub const GROUP: &str = "tss";
/// pkexec, by absolute path: never looked up through `PATH`.
const PKEXEC: &str = "/usr/bin/pkexec";
/// gpasswd from shadow-utils: `-a` adds one user to one group and changes nothing else
/// (unlike `usermod -G`, which replaces every supplementary group when `-a` is missing).
const GPASSWD: &str = "/usr/bin/gpasswd";
/// sudo, by absolute path.
const SUDO: &str = "/usr/bin/sudo";
/// sudo's own configuration, where an administrator may name an askpass helper
/// (`Path askpass`, sudo.conf(5)).
const SUDO_CONF: &str = "/etc/sudo.conf";
/// The text sudo shows when it asks (`-p`; sudo replaces `%p` with the user whose
/// password it wants). PAM may show its own prompt instead (sudo(8), `-p`).
const SUDO_PROMPT: &str =
    "The browser asks to add you to group tss to use the TPM. Password for %p: ";
/// kdesu reads which program asks (`su`, `sudo`, `doas`), that program's path and its
/// stub's path from `kdesurc` in `XDG_CONFIG_HOME`, which the user (and any program of
/// theirs) can write. kdesu gets root's configuration directory instead, so only the
/// administrator's `/etc/xdg/kdesurc` and the build's default count.
const KDESU_CONFIG_HOME: &str = "/etc/xdg";
/// The only `PATH` the started windows get. kdesu finds `sudo` or `su` through it, so a
/// program of the same name in the user's own directories is never used.
const SAFE_PATH: &str = "/usr/bin:/bin";
/// The longest user name shadow-utils creates on Linux.
const MAX_NAME_LEN: usize = 32;
/// How much of a command's error output is kept for the card.
const MAX_ERROR_LEN: usize = 200;
/// How many symlinks [`trusted_program`] follows, as Linux's `MAXSYMLINKS`.
const MAX_LINKS: usize = 40;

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

/// Installed graphical polkit agents the browser may start for one request when none
/// runs ([`Way::Agent`]), by the paths their distribution packages install (Arch,
/// Debian trixie or sid, and Fedora file lists).
const AGENT_PATHS: &[&str] = &[
    // KDE: Arch `polkit-kde-agent`.
    "/usr/lib/polkit-kde-authentication-agent-1",
    // KDE: Fedora `polkit-kde`.
    "/usr/libexec/kf6/polkit-kde-authentication-agent-1",
    // KDE: Debian `polkit-kde-agent-1`.
    "/usr/lib/x86_64-linux-gnu/libexec/polkit-kde-authentication-agent-1",
    "/usr/lib/aarch64-linux-gnu/libexec/polkit-kde-authentication-agent-1",
    // GNOME's stand-alone agent: Arch `polkit-gnome` (Debian and Fedora no longer ship it).
    "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
    // Hyprland: Arch `hyprpolkitagent`, Debian sid `hyprpolkitagent`.
    "/usr/lib/hyprpolkitagent/hyprpolkitagent",
    "/usr/libexec/hyprpolkitagent",
    // MATE: Arch `mate-polkit`; Debian and Fedora `mate-polkit`.
    "/usr/lib/mate-polkit/polkit-mate-authentication-agent-1",
    "/usr/libexec/polkit-mate-authentication-agent-1",
    // LXQt: Arch and Debian `lxqt-policykit`; Fedora `lxqt-policykit`.
    "/usr/bin/lxqt-policykit-agent",
    "/usr/libexec/lxqt-policykit-agent",
    // LXDE: Arch `lxsession`, Debian and Fedora `lxpolkit`.
    "/usr/bin/lxpolkit",
    // Xfce: Arch AUR `xfce-polkit`; Debian sid and Fedora `xfce-polkit`.
    "/usr/lib/xfce-polkit/xfce-polkit",
    "/usr/libexec/xfce-polkit",
];

/// KDE's `kdesu`, which asks for the password in its own window and gives it to `su` or
/// `sudo` ([`Way::Kdesu`]), by the paths KDE's packages install (it is not in `PATH`).
const KDESU_PATHS: &[&str] = &[
    // Arch `kde-cli-tools` (KDE Frameworks 6).
    "/usr/lib/kf6/kdesu",
    // Fedora `kdesu` (built from kde-cli-tools).
    "/usr/libexec/kf6/kdesu",
    // Debian `kde-cli-tools`.
    "/usr/lib/x86_64-linux-gnu/libexec/kf6/kdesu",
    "/usr/lib/aarch64-linux-gnu/libexec/kf6/kdesu",
    // The same layouts with KDE Frameworks 5, for older releases (not checked against
    // a current package).
    "/usr/lib/kf5/kdesu",
    "/usr/libexec/kf5/kdesu",
    "/usr/lib/x86_64-linux-gnu/libexec/kf5/kdesu",
    "/usr/lib/aarch64-linux-gnu/libexec/kf5/kdesu",
];

/// Graphical password helpers for `sudo -A` ([`Way::Askpass`]). The one sudo.conf names
/// comes first ([`askpass_in_sudo_conf`]); `SUDO_ASKPASS` from the browser's own
/// environment is never used (any program of the user may set it, and it overrides
/// sudo.conf, sudo(8)).
const ASKPASS_PATHS: &[&str] = &[
    // KDE: `ksshaskpass` on Arch, Debian and Fedora.
    "/usr/bin/ksshaskpass",
    // GNOME: Fedora `openssh-askpass`.
    "/usr/libexec/openssh/gnome-ssh-askpass",
    // GNOME: Debian `ssh-askpass-gnome`.
    "/usr/lib/openssh/gnome-ssh-askpass",
    // LXQt: Arch and Debian `lxqt-openssh-askpass`; Fedora `lxqt-openssh-askpass`.
    "/usr/bin/lxqt-openssh-askpass",
    "/usr/libexec/openssh/lxqt-openssh-askpass",
    // X11: Arch `x11-ssh-askpass`; Debian `ssh-askpass`.
    "/usr/lib/ssh/x11-ssh-askpass",
    "/usr/libexec/ssh-askpass/x11-ssh-askpass",
];

/// Terminals that can run `sudo` for the user to type the password into
/// ([`Way::Terminal`]), each with the arguments that make it run a program with its own
/// arguments, not through a shell. The command always has several arguments and starts
/// with an absolute path: xterm, konsole and kgx treat a lone argument as a shell line.
/// `$TERMINAL` is not honoured (see the ADR).
const TERMINALS: &[(&str, &[&str])] = &[
    // The XDG Default Terminal Execution proposal's launcher, which runs the user's
    // chosen terminal: `xdg-terminal-exec [--] command args`.
    ("/usr/bin/xdg-terminal-exec", &["--"]),
    // kitty and foot run the arguments after their options, `--` ending them (kitty's
    // parser, checked with `kitty +runpy`; foot through getopt).
    ("/usr/bin/kitty", &["--"]),
    // konsole: `-e` takes the rest of the line as the command.
    ("/usr/bin/konsole", &["-e"]),
    // GNOME Terminal and GNOME Console: the command follows `--`.
    ("/usr/bin/gnome-terminal", &["--"]),
    ("/usr/bin/kgx", &["--"]),
    ("/usr/bin/foot", &["--"]),
    // alacritty and xterm: `-e` is the last option and takes the rest.
    ("/usr/bin/alacritty", &["-e"]),
    ("/usr/bin/wezterm", &["start", "--"]),
    ("/usr/bin/xterm", &["-e"]),
];

/// Session variables the started windows need to reach the display, the session bus and
/// the user's language. Nothing else from the browser's environment is passed on, in
/// particular no `LD_*`, `SUDO_ASKPASS` or toolkit plugin paths.
const SESSION_VARS: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "HOME",
    "LANG",
    "LC_ALL",
    "LC_MESSAGES",
];
/// Of [`SESSION_VARS`], those that name a file or directory: only absolute paths pass.
const PATH_VARS: &[&str] = &["XAUTHORITY", "XDG_RUNTIME_DIR", "HOME"];

/// What the TPM method can expect from [`DEVICE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// The device opens, is missing, or fails for a reason the TPM method reports
    /// itself: nothing to fix here.
    Proceed,
    /// The user is not in group `tss`. `requests` are the ways the browser can ask the
    /// system, best first (empty when there is none, and `note` says why); `command` is
    /// what to run in a terminal.
    NotMember {
        requests: Vec<Request>,
        note: Option<String>,
        command: String,
    },
    /// The user is in group `tss`, but this login session started before: logging out
    /// and back in fixes it, asking again would not.
    Relogin,
    /// Access is denied for a reason joining group `tss` would not fix.
    Blocked(String),
}

/// How the browser asks the system for the administrator's password, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// pkexec, answered by the polkit agent that already runs.
    Polkit,
    /// KDE's `kdesu` window, which gives the password to `sudo` or `su`.
    Kdesu,
    /// `sudo -A` with a graphical askpass helper.
    Askpass,
    /// pkexec, answered by an installed polkit agent started for this request.
    Agent,
    /// `sudo` in a terminal window.
    Terminal,
}

impl std::fmt::Display for Way {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Way::Polkit => "polkit",
            Way::Kdesu => "kdesu",
            Way::Askpass => "sudo's password window",
            Way::Agent => "the polkit agent",
            Way::Terminal => "the terminal",
        })
    }
}

/// One way to ask, ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub way: Way,
    /// The program and its arguments (for [`Way::Agent`], the pkexec command).
    pub argv: Vec<String>,
    /// The program the user sees: kdesu, the askpass helper (passed to sudo as
    /// `SUDO_ASKPASS`), the agent to start, or the terminal. `None` for [`Way::Polkit`].
    pub helper: Option<String>,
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
    /// As stored, not yet checked ([`valid_name`] checks it).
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

/// A terminal found on the system: its path and the arguments before the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    pub program: String,
    pub prefix: &'static [&'static str],
}

/// Programs the grant needs, as found on the system. Paths have passed
/// [`trusted_program`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tools {
    /// pkexec is a trusted set-user-ID program.
    pub pkexec: bool,
    /// gpasswd is a trusted program.
    pub gpasswd: bool,
    /// sudo is a trusted set-user-ID program.
    pub sudo: bool,
    /// A graphical polkit agent seems to run ([`AGENTS`]).
    pub agent: bool,
    /// An installed agent the browser may start ([`AGENT_PATHS`]).
    pub agent_installed: Option<String>,
    pub kdesu: Option<String>,
    pub askpass: Option<String>,
    pub terminal: Option<Terminal>,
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
    if facts.user.as_ref().is_ok_and(|user| is_member(user, group)) {
        return Report::Relogin;
    }
    let name = facts.user.as_ref().ok().and_then(|u| valid_name(u).ok());
    let (requests, note) = match &facts.user {
        Err(e) => (Vec::new(), Some(e.clone())),
        Ok(user) => match valid_name(user) {
            Err(e) => (Vec::new(), Some(e)),
            Ok(name) => {
                let requests = requests(name, &facts.tools);
                let note = requests.is_empty().then(|| missing_tools(&facts.tools));
                (requests, note)
            }
        },
    };
    Report::NotMember {
        requests,
        note,
        command: manual_command(name),
    }
}

/// Whether the group file lists `user` in `group`, or it is the user's primary group.
pub fn is_member(user: &User, group: &GroupEntry) -> bool {
    user.gid == group.gid
        || std::str::from_utf8(&user.name).is_ok_and(|name| group.members.iter().any(|m| m == name))
}

/// The ways to ask for adding `name` (checked by [`valid_name`]) to group `tss` with
/// `tools`, best first.
pub fn requests(name: &str, tools: &Tools) -> Vec<Request> {
    let mut ways = Vec::new();
    if !tools.gpasswd {
        return ways;
    }
    if tools.pkexec && tools.agent {
        ways.push(Request {
            way: Way::Polkit,
            argv: pkexec_command(name),
            helper: None,
        });
    }
    if let Some(kdesu) = &tools.kdesu {
        ways.push(Request {
            way: Way::Kdesu,
            argv: kdesu_command(kdesu, name),
            helper: Some(kdesu.clone()),
        });
    }
    if tools.sudo
        && let Some(askpass) = &tools.askpass
    {
        ways.push(Request {
            way: Way::Askpass,
            argv: askpass_command(name),
            helper: Some(askpass.clone()),
        });
    }
    // Never a second agent: one that runs answers the polkit way.
    if tools.pkexec
        && !tools.agent
        && let Some(agent) = &tools.agent_installed
    {
        ways.push(Request {
            way: Way::Agent,
            argv: pkexec_command(name),
            helper: Some(agent.clone()),
        });
    }
    if tools.sudo
        && let Some(terminal) = &tools.terminal
    {
        ways.push(Request {
            way: Way::Terminal,
            argv: terminal_command(terminal, name),
            helper: Some(terminal.program.clone()),
        });
    }
    ways
}

/// The ways left after `way` ended with `outcome`: a way that could not ask at all is
/// dropped, so the next one is offered; after anything else (the user dismissed the
/// window, the password was wrong, it failed or was canceled) the same ways stay, and
/// the browser never moves on by itself.
pub fn remaining(requests: &[Request], way: Way, outcome: &Outcome) -> Vec<Request> {
    match outcome {
        Outcome::Unavailable(_) => without(requests, way),
        _ => requests.to_vec(),
    }
}

/// `requests` without `way`: the user chose to skip it.
pub fn without(requests: &[Request], way: Way) -> Vec<Request> {
    requests.iter().filter(|r| r.way != way).cloned().collect()
}

/// Why no way to ask is left, from what is missing.
fn missing_tools(tools: &Tools) -> String {
    if !tools.gpasswd {
        format!("{GPASSWD} is not installed")
    } else {
        "the system has no password dialog the browser can use (no running polkit agent, kdesu, sudo askpass helper or terminal)".into()
    }
}

/// `user`'s name if it is safe to pass as one argument to gpasswd: ASCII letters,
/// digits, `.`, `_` and `-`, starting with a letter or `_` (never `-`, which would read
/// as an option), at most [`MAX_NAME_LEN`] bytes, and not root. These characters are
/// also inert in the command line kdesu runs.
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

/// `pkexec --disable-internal-agent gpasswd -a <name> tss`. `--disable-internal-agent`
/// keeps pkexec from asking on the terminal the browser was started from.
fn pkexec_command(name: &str) -> Vec<String> {
    vec![
        PKEXEC.into(),
        "--disable-internal-agent".into(),
        GPASSWD.into(),
        "-a".into(),
        name.into(),
        GROUP.into(),
    ]
}

/// `kdesu -n --noignorebutton -c "gpasswd -a <name> tss"`: `-n` hides "keep password",
/// so kdesu's daemon never holds it; `--noignorebutton` removes the button that would
/// run the command without rights. kdesu's stub runs the command through `/bin/sh -c`;
/// `name` passed [`valid_name`], so the string holds no character a shell treats
/// specially.
fn kdesu_command(kdesu: &str, name: &str) -> Vec<String> {
    vec![
        kdesu.into(),
        "-n".into(),
        "--noignorebutton".into(),
        "-c".into(),
        format!("{GPASSWD} -a {name} {GROUP}"),
    ]
}

/// The sudo part of the askpass and terminal ways: `-k` with a command ignores and
/// never updates sudo's cached credentials, so no later sudo of this user runs without
/// a password because of this one (sudo(8)).
fn sudo_args(name: &str) -> Vec<String> {
    vec![
        "-k".into(),
        "-p".into(),
        SUDO_PROMPT.into(),
        "--".into(),
        GPASSWD.into(),
        "-a".into(),
        name.into(),
        GROUP.into(),
    ]
}

/// `sudo -A -k -p <prompt> -- gpasswd -a <name> tss`; the helper is passed as
/// `SUDO_ASKPASS`.
fn askpass_command(name: &str) -> Vec<String> {
    let mut argv = vec![SUDO.to_string(), "-A".into()];
    argv.extend(sudo_args(name));
    argv
}

/// `<terminal> <prefix> sudo -k -p <prompt> -- gpasswd -a <name> tss`.
fn terminal_command(terminal: &Terminal, name: &str) -> Vec<String> {
    let mut argv = vec![terminal.program.clone()];
    argv.extend(terminal.prefix.iter().map(|a| a.to_string()));
    argv.push(SUDO.into());
    argv.extend(sudo_args(name));
    argv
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

/// A file system entry as `lstat` sees it, without following symlinks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Dir {
        uid: u32,
        mode: u32,
    },
    File {
        uid: u32,
        mode: u32,
    },
    Link(PathBuf),
    /// A device, socket or pipe.
    Other,
}

/// Whether `path` names a program only root can have put there: it is absolute, and
/// every directory on the way to it, every symlink's directory and the file it finally
/// names are owned by root and writable by neither group nor others. The file must be
/// executable, and set-user-ID when `setuid`. `lstat` answers for one path (`None`:
/// missing).
///
/// Executing `path` afterwards reaches the same file: only root can change anything
/// along the way.
///
/// # Errors
/// Why the program is missing or not trusted.
pub fn trusted_program(
    path: &str,
    setuid: bool,
    lstat: &impl Fn(&Path) -> Option<Node>,
) -> Result<(), String> {
    let start = Path::new(path);
    if !start.is_absolute() {
        return Err(format!("{path} is not an absolute path"));
    }
    let trusted = |uid: u32, mode: u32| uid == 0 && mode & 0o022 == 0;
    let untrusted = |at: &Path| {
        format!(
            "{path} is not trusted: {} is not owned by root or is writable by others",
            at.display()
        )
    };
    match lstat(Path::new("/")) {
        Some(Node::Dir { uid, mode }) if trusted(uid, mode) => {}
        _ => return Err(untrusted(Path::new("/"))),
    }
    // Components still to walk, last first, so a symlink's target can be pushed on top.
    let mut todo: Vec<Part> = Vec::new();
    push_parts(&mut todo, start);
    let mut at = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = todo.pop() {
        match part {
            Part::Root => at = PathBuf::from("/"),
            Part::Parent => {
                at.pop();
            }
            Part::Name(name) => {
                let next = at.join(name);
                match lstat(&next) {
                    None => return Err(format!("{path} is not installed")),
                    Some(Node::Dir { uid, mode }) if trusted(uid, mode) => at = next,
                    Some(Node::Dir { .. }) => return Err(untrusted(&next)),
                    Some(Node::Link(target)) => {
                        links += 1;
                        if links > MAX_LINKS {
                            return Err(format!("{path} has too many symlinks"));
                        }
                        // `at`, the link's directory, was checked: only root made the link.
                        push_parts(&mut todo, &target);
                    }
                    Some(Node::File { uid, mode }) => {
                        if !todo.is_empty() {
                            return Err(format!("{path} is not installed"));
                        }
                        if !trusted(uid, mode) {
                            return Err(untrusted(&next));
                        }
                        if mode & 0o111 == 0 {
                            return Err(format!("{path} is not executable"));
                        }
                        if setuid && mode & 0o4000 == 0 {
                            return Err(format!("{path} is not set-user-ID"));
                        }
                        return Ok(());
                    }
                    Some(Node::Other) => return Err(format!("{path} is not a program")),
                }
            }
        }
    }
    Err(format!("{path} is not a program"))
}

/// A step of a path being resolved by [`trusted_program`].
enum Part {
    Root,
    Parent,
    Name(std::ffi::OsString),
}

/// Puts the components of `path` on `todo` so that the first is popped first.
fn push_parts(todo: &mut Vec<Part>, path: &Path) {
    let parts: Vec<Part> = path
        .components()
        .filter_map(|c| match c {
            Component::RootDir => Some(Part::Root),
            Component::ParentDir => Some(Part::Parent),
            Component::Normal(name) => Some(Part::Name(name.to_os_string())),
            Component::CurDir | Component::Prefix(_) => None,
        })
        .collect();
    todo.extend(parts.into_iter().rev());
}

/// The first of `paths` that is a trusted program ([`trusted_program`]).
pub fn first_trusted<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    lstat: &impl Fn(&Path) -> Option<Node>,
) -> Option<String> {
    paths
        .into_iter()
        .find(|p| trusted_program(p, false, lstat).is_ok())
        .map(String::from)
}

/// The askpass helper sudo.conf names (`Path askpass /absolute/path`); of several, the
/// last counts. Comments, relative paths and other lines are ignored. Either way the
/// helper must pass [`trusted_program`] before it is used.
pub fn askpass_in_sudo_conf(text: &str) -> Option<&str> {
    text.lines().rev().find_map(|line| {
        let line = line.split('#').next()?;
        let mut words = line.split_whitespace();
        match (words.next(), words.next(), words.next(), words.next()) {
            (Some("Path"), Some("askpass"), Some(path), None) if path.starts_with('/') => {
                Some(path)
            }
            _ => None,
        }
    })
}

/// The first trusted terminal of [`TERMINALS`].
pub fn pick_terminal(lstat: &impl Fn(&Path) -> Option<Node>) -> Option<Terminal> {
    TERMINALS
        .iter()
        .find(|(program, _)| trusted_program(program, false, lstat).is_ok())
        .map(|(program, prefix)| Terminal {
            program: (*program).into(),
            prefix,
        })
}

/// The environment of a started window: [`SESSION_VARS`] as `lookup` finds them, without
/// empty values, control characters or relative paths, and `PATH` set to
/// [`SAFE_PATH`].
pub fn session_env(lookup: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = SESSION_VARS
        .iter()
        .filter_map(|name| {
            let value = lookup(name)?;
            let ok = !value.is_empty()
                && !value.chars().any(char::is_control)
                && (!PATH_VARS.contains(name) || value.starts_with('/'));
            ok.then(|| ((*name).to_string(), value))
        })
        .collect();
    env.push(("PATH".into(), SAFE_PATH.into()));
    env
}

/// How a grant ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Granted,
    /// The user closed the authentication dialog.
    Dismissed,
    /// This way could not ask at all (no agent answered, a program would not start):
    /// the next way may be offered. The text is safe to show.
    Unavailable(String),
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
            Outcome::Unavailable(why) => write!(f, "could not ask: {why}"),
            Outcome::NotAuthorized => f.write_str("polkit did not authorize it"),
            Outcome::Canceled => f.write_str("canceled"),
            Outcome::Failed(why) => f.write_str(why),
        }
    }
}

/// Reads pkexec's exit `code` (`None`: killed by a signal) and error output. pkexec
/// exits with 126 when the dialog was dismissed and 127 when authorization failed or
/// no agent answered; otherwise the code is gpasswd's. The message is pkexec's own,
/// untranslated because pkexec runs with an empty environment.
pub fn outcome(code: Option<i32>, stderr: &[u8]) -> Outcome {
    let text = String::from_utf8_lossy(stderr);
    match code {
        Some(0) => Outcome::Granted,
        Some(126) => Outcome::Dismissed,
        Some(127) if text.contains("No authentication agent found") => {
            Outcome::Unavailable("no polkit authentication agent answered".into())
        }
        Some(127) => Outcome::NotAuthorized,
        Some(code) => Outcome::Failed(match first_line(&text) {
            Some(line) => format!("the command failed ({code}): {line}"),
            None => format!("the command failed ({code})"),
        }),
        None => Outcome::Failed("the command was stopped by a signal".into()),
    }
}

/// How kdesu or `sudo -A` ended, judged by the group file (`member`), never by the exit
/// status alone: kdesu's and sudo's statuses do not tell a dismissed window from a
/// failure, and their messages are translated.
pub fn ended(program: &str, code: Option<i32>, stderr: &[u8], member: bool) -> Outcome {
    if member {
        return Outcome::Granted;
    }
    let status = match code {
        Some(code) => format!("exit status {code}"),
        None => "stopped by a signal".into(),
    };
    let detail = first_line(&String::from_utf8_lossy(stderr))
        .map(|line| format!(": {line}"))
        .unwrap_or_default();
    Outcome::Failed(format!(
        "{program} ended ({status}{detail}) and you are not in group {GROUP}"
    ))
}

/// How long the browser waits for the user to finish in a terminal window.
pub const TERMINAL_LIMIT: Duration = Duration::from_secs(10 * 60);
/// A terminal that exits sooner than this with status 0 only handed the window to a
/// running instance (`gnome-terminal`, `kitty --single-instance`, Konsole's single
/// process); one that ran longer was the window itself, closed by the user.
pub const TERMINAL_HANDOFF: Duration = Duration::from_secs(5);

/// While a terminal way runs: whether it ended. `exit` is the terminal process's
/// status once it exited (`Some(None)`: killed by a signal), `ran` how long it ran
/// before, `member` whether the group file lists the user now, `waited` the time since
/// the terminal started. `None`: keep waiting. The terminal's status never counts as
/// success; only the group file does.
pub fn terminal_wait(
    exit: Option<Option<i32>>,
    ran: Duration,
    member: bool,
    waited: Duration,
) -> Option<Outcome> {
    if member {
        return Some(Outcome::Granted);
    }
    match exit {
        Some(Some(0)) if ran < TERMINAL_HANDOFF => {}
        Some(Some(0)) => {
            return Some(Outcome::Failed(format!(
                "the terminal closed and you are not in group {GROUP}"
            )));
        }
        Some(Some(code)) => {
            return Some(Outcome::Failed(format!(
                "the terminal ended with exit status {code} and you are not in group {GROUP}"
            )));
        }
        Some(None) => {
            return Some(Outcome::Failed(format!(
                "the terminal was stopped by a signal and you are not in group {GROUP}"
            )));
        }
        None => {}
    }
    (waited >= TERMINAL_LIMIT).then(|| {
        Outcome::Failed(format!(
            "you are still not in group {GROUP} after {} minutes",
            TERMINAL_LIMIT.as_secs() / 60
        ))
    })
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

/// Runs `request` (from [`check`]) and waits until it ends or `cancel` is set. Blocks
/// until the user answers; run it on a worker thread.
pub fn grant(request: &Request, cancel: &AtomicBool) -> Outcome {
    if SIMULATE.load(Ordering::SeqCst) {
        // A fake executor: nothing runs. The line lets the tests see the command.
        eprintln!(
            "warning: TPM access (simulated): would run {}",
            request.argv.join(" ")
        );
        SIMULATED_GRANT.store(true, Ordering::SeqCst);
        return Outcome::Granted;
    }
    #[cfg(target_os = "linux")]
    {
        linux::run(request, cancel)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (request, cancel);
        Outcome::Failed(format!(
            "asking for access to the TPM is not supported on {}",
            std::env::consts::OS
        ))
    }
}

/// The facts of a user outside group `tss` (inside it after a simulated grant) on a
/// system where pkexec, an agent, sudo and a terminal are present. The user is the real
/// one, so the command shows the real name.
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
            sudo: true,
            agent: true,
            terminal: Some(Terminal {
                program: "/usr/bin/xterm".into(),
                prefix: &["-e"],
            }),
            ..Tools::default()
        },
    }
}

#[cfg(target_os = "linux")]
mod linux {
    //! Reading the system and running the programs that ask.

    use super::*;
    use std::ffi::{CStr, CString};
    use std::io::Read;
    use std::os::raw::{c_char, c_int};
    use std::os::unix::fs::MetadataExt;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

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

    /// `path` as `lstat` sees it; `None` when it does not exist or cannot be read.
    fn node(path: &Path) -> Option<Node> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        let kind = meta.file_type();
        Some(if kind.is_symlink() {
            Node::Link(std::fs::read_link(path).ok()?)
        } else if kind.is_dir() {
            Node::Dir {
                uid: meta.uid(),
                mode: meta.mode(),
            }
        } else if kind.is_file() {
            Node::File {
                uid: meta.uid(),
                mode: meta.mode(),
            }
        } else {
            Node::Other
        })
    }

    /// The askpass helper sudo.conf names, when sudo.conf is root's.
    fn configured_askpass() -> Option<String> {
        let owned = std::fs::symlink_metadata(SUDO_CONF)
            .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0);
        if !owned {
            return None;
        }
        let text = std::fs::read_to_string(SUDO_CONF).ok()?;
        askpass_in_sudo_conf(&text).map(String::from)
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

    fn group() -> Option<GroupEntry> {
        std::fs::read_to_string("/etc/group")
            .ok()
            .and_then(|text| find_group(&text, GROUP))
    }

    /// Whether the group file lists the user in group `tss` now.
    pub(super) fn listed() -> bool {
        match (user(), group()) {
            (Ok(user), Some(group)) => is_member(&user, &group),
            _ => false,
        }
    }

    pub(super) fn facts() -> Facts {
        let device = device();
        if !matches!(device, Device::Denied { .. }) {
            return Facts {
                device,
                user: Err(String::new()),
                group: None,
                session_groups: Vec::new(),
                tools: Tools::default(),
            };
        }
        // SAFETY: getuid cannot fail and touches no memory.
        let uid = unsafe { getuid() };
        let programs = programs(uid);
        let askpass = configured_askpass();
        let askpass_paths = askpass
            .iter()
            .map(String::as_str)
            .chain(ASKPASS_PATHS.iter().copied());
        Facts {
            device,
            user: user(),
            group: group(),
            session_groups: session_groups(),
            tools: Tools {
                pkexec: trusted_program(PKEXEC, true, &node).is_ok(),
                gpasswd: trusted_program(GPASSWD, false, &node).is_ok(),
                sudo: trusted_program(SUDO, true, &node).is_ok(),
                agent: agent_among(programs.iter().map(Vec::as_slice)),
                agent_installed: first_trusted(AGENT_PATHS.iter().copied(), &node),
                kdesu: first_trusted(KDESU_PATHS.iter().copied(), &node),
                askpass: first_trusted(askpass_paths, &node),
                terminal: pick_terminal(&node),
            },
        }
    }

    /// How often a running request checks whether it ended or was canceled.
    const POLL: Duration = Duration::from_millis(100);
    /// How often a terminal way reads the group file.
    const TERMINAL_POLL: Duration = Duration::from_secs(1);
    /// How long a started agent may take to register with polkit.
    const AGENT_DEADLINE: Duration = Duration::from_secs(10);
    /// How much error output is read.
    const MAX_STDERR: u64 = 16 * 1024;

    /// Starts `argv` with `env` (nothing else), standard input and output closed and
    /// error output captured when `capture`.
    fn start(argv: &[String], env: &[(String, String)], capture: bool) -> Result<Child, Outcome> {
        let Some((program, args)) = argv.split_first() else {
            return Err(Outcome::Failed("no command to run".into()));
        };
        Command::new(program)
            .args(args)
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k, v)))
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(if capture {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .spawn()
            .map_err(|e| Outcome::Unavailable(format!("cannot start {program}: {e}")))
    }

    /// Stops a child the browser started (its real uid is ours) and reaps it.
    fn stop(child: &mut Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Runs `argv` with `env` until it ends or `cancel` is set: its exit code and error
    /// output.
    fn wait_for(
        argv: &[String],
        env: &[(String, String)],
        cancel: &AtomicBool,
    ) -> Result<(Option<i32>, Vec<u8>), Outcome> {
        let mut child = start(argv, env, true)?;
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
                    // Allowed while pkexec or sudo waits for the password: its real uid
                    // is ours.
                    stop(&mut child);
                    break Err(Outcome::Canceled);
                }
                Ok(None) => std::thread::sleep(POLL),
                Err(e) => {
                    stop(&mut child);
                    break Err(Outcome::Failed(format!("cannot wait for {}: {e}", argv[0])));
                }
            }
        };
        let stderr = reader.and_then(|r| r.join().ok()).unwrap_or_default();
        status.map(|status| (status.code(), stderr))
    }

    fn session() -> Vec<(String, String)> {
        session_env(|name| std::env::var(name).ok())
    }

    pub(super) fn run(request: &Request, cancel: &AtomicBool) -> Outcome {
        match request.way {
            Way::Polkit => match wait_for(&request.argv, &[], cancel) {
                Ok((code, stderr)) => outcome(code, &stderr),
                Err(outcome) => outcome,
            },
            Way::Kdesu => {
                let program = request.helper.as_deref().unwrap_or("kdesu");
                let mut env = session();
                env.push(("XDG_CONFIG_HOME".into(), KDESU_CONFIG_HOME.into()));
                match wait_for(&request.argv, &env, cancel) {
                    Ok((code, stderr)) => ended(program, code, &stderr, listed()),
                    Err(outcome) => outcome,
                }
            }
            Way::Askpass => {
                let Some(helper) = &request.helper else {
                    return Outcome::Failed("no askpass helper".into());
                };
                let mut env = session();
                env.push(("SUDO_ASKPASS".into(), helper.clone()));
                match wait_for(&request.argv, &env, cancel) {
                    Ok((code, stderr)) => ended("sudo", code, &stderr, listed()),
                    Err(outcome) => outcome,
                }
            }
            Way::Agent => with_agent(request, cancel),
            Way::Terminal => in_terminal(request, cancel),
        }
    }

    /// The agent way: pkexec first (an agent the browser did not see may answer); only
    /// when polkit says no agent answered, the installed agent starts, and pkexec is
    /// asked again until the agent has registered (the first ask that reaches it is the
    /// request itself, so nothing extra is shown). The agent is stopped afterwards.
    fn with_agent(request: &Request, cancel: &AtomicBool) -> Outcome {
        let ask = || match wait_for(&request.argv, &[], cancel) {
            Ok((code, stderr)) => outcome(code, &stderr),
            Err(outcome) => outcome,
        };
        let first = ask();
        if !matches!(first, Outcome::Unavailable(_)) {
            return first;
        }
        let Some(agent) = &request.helper else {
            return first;
        };
        let mut child = match start(std::slice::from_ref(agent), &session(), false) {
            Ok(child) => child,
            Err(outcome) => return outcome,
        };
        let started = Instant::now();
        let mut pause = Duration::from_millis(200);
        let result = loop {
            if cancel.load(Ordering::SeqCst) {
                break Outcome::Canceled;
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(1));
            if let Ok(Some(status)) = child.try_wait() {
                break Outcome::Unavailable(format!(
                    "{agent} exited ({status}) before it could ask"
                ));
            }
            match ask() {
                Outcome::Unavailable(_) if started.elapsed() < AGENT_DEADLINE => continue,
                Outcome::Unavailable(_) => {
                    break Outcome::Unavailable(format!(
                        "{agent} did not register with polkit within {} seconds",
                        AGENT_DEADLINE.as_secs()
                    ));
                }
                other => break other,
            }
        };
        stop(&mut child);
        result
    }

    /// The terminal way: the terminal runs sudo, and the browser reads the group file
    /// until it lists the user, the terminal closes, or the user gives up.
    fn in_terminal(request: &Request, cancel: &AtomicBool) -> Outcome {
        let mut child = match start(&request.argv, &session(), false) {
            Ok(child) => child,
            Err(outcome) => return outcome,
        };
        let started = Instant::now();
        let mut exit: Option<(Option<i32>, Duration)> = None;
        loop {
            if cancel.load(Ordering::SeqCst) {
                if exit.is_none() {
                    stop(&mut child);
                }
                return Outcome::Canceled;
            }
            if exit.is_none()
                && let Ok(Some(status)) = child.try_wait()
            {
                exit = Some((status.code(), started.elapsed()));
            }
            let (status, ran) = match exit {
                Some((code, ran)) => (Some(code), ran),
                None => (None, started.elapsed()),
            };
            if let Some(outcome) = terminal_wait(status, ran, listed(), started.elapsed()) {
                if exit.is_none() {
                    stop(&mut child);
                }
                return outcome;
            }
            std::thread::sleep(TERMINAL_POLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const TSS: u32 = 974;

    fn user(name: &str) -> User {
        User {
            uid: 1000,
            name: name.as_bytes().to_vec(),
            gid: 1000,
        }
    }

    /// Everything installed, a polkit agent running.
    fn tools() -> Tools {
        Tools {
            pkexec: true,
            gpasswd: true,
            sudo: true,
            agent: true,
            agent_installed: Some("/usr/lib/polkit-kde-authentication-agent-1".into()),
            kdesu: Some("/usr/lib/kf6/kdesu".into()),
            askpass: Some("/usr/bin/ksshaskpass".into()),
            terminal: Some(Terminal {
                program: "/usr/bin/konsole".into(),
                prefix: &["-e"],
            }),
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

    /// The pkexec command for `user`, or why its name is not passed.
    fn grant_command(user: &User) -> Result<Vec<String>, String> {
        Ok(pkexec_command(valid_name(user)?))
    }

    fn ways(tools: &Tools) -> Vec<Way> {
        requests("alice", tools).iter().map(|r| r.way).collect()
    }

    /// A file system for [`trusted_program`]: root-owned `0755` directories `/`, `/usr`,
    /// `/usr/bin`, `/usr/lib`, `/home` and a user's `/home/alice`, plus `entries`.
    fn fs(entries: &[(&str, Node)]) -> impl Fn(&Path) -> Option<Node> + use<> {
        let mut map: HashMap<PathBuf, Node> = [
            (
                "/",
                Node::Dir {
                    uid: 0,
                    mode: 0o40755,
                },
            ),
            (
                "/usr",
                Node::Dir {
                    uid: 0,
                    mode: 0o40755,
                },
            ),
            (
                "/usr/bin",
                Node::Dir {
                    uid: 0,
                    mode: 0o40755,
                },
            ),
            (
                "/usr/lib",
                Node::Dir {
                    uid: 0,
                    mode: 0o40755,
                },
            ),
            ("/bin", Node::Link("usr/bin".into())),
            (
                "/home",
                Node::Dir {
                    uid: 0,
                    mode: 0o40755,
                },
            ),
            (
                "/home/alice",
                Node::Dir {
                    uid: 1000,
                    mode: 0o40700,
                },
            ),
            (
                "/tmp",
                Node::Dir {
                    uid: 0,
                    mode: 0o41777,
                },
            ),
        ]
        .into_iter()
        .map(|(p, n)| (PathBuf::from(p), n))
        .collect();
        for (p, n) in entries {
            map.insert(PathBuf::from(p), n.clone());
        }
        move |p: &Path| map.get(p).cloned()
    }

    fn file(uid: u32, mode: u32) -> Node {
        Node::File { uid, mode }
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
    fn every_way_passes_the_name_as_one_argument_of_a_fixed_command() {
        let all = requests(
            "alice",
            &Tools {
                agent: false,
                ..tools()
            },
        );
        let by_way = |way| all.iter().find(|r| r.way == way).unwrap().clone();
        assert_eq!(
            by_way(Way::Kdesu).argv,
            [
                "/usr/lib/kf6/kdesu",
                "-n",
                "--noignorebutton",
                "-c",
                "/usr/bin/gpasswd -a alice tss"
            ]
        );
        let sudo_tail = [
            "/usr/bin/sudo",
            "-k",
            "-p",
            SUDO_PROMPT,
            "--",
            "/usr/bin/gpasswd",
            "-a",
            "alice",
            "tss",
        ];
        let askpass = by_way(Way::Askpass);
        assert_eq!(askpass.argv[..2], ["/usr/bin/sudo", "-A"]);
        assert_eq!(askpass.argv[2..], sudo_tail[1..]);
        assert_eq!(askpass.helper.as_deref(), Some("/usr/bin/ksshaskpass"));
        let terminal = by_way(Way::Terminal);
        assert_eq!(terminal.argv[..2], ["/usr/bin/konsole", "-e"]);
        assert_eq!(terminal.argv[2..], sudo_tail);
        let agent = by_way(Way::Agent);
        assert_eq!(agent.argv, grant_command(&user("alice")).unwrap());
        assert_eq!(
            agent.helper.as_deref(),
            Some("/usr/lib/polkit-kde-authentication-agent-1")
        );
        // sudo's prompt expands only `%p`; any other `%` would be read as an escape.
        assert_eq!(SUDO_PROMPT.matches('%').count(), 1);
        assert!(SUDO_PROMPT.contains("%p"));
    }

    #[test]
    fn only_a_way_that_could_not_ask_is_dropped_and_the_next_one_comes_first() {
        let all = requests(
            "alice",
            &Tools {
                agent: false,
                ..tools()
            },
        );
        let first = |left: &[Request]| left.first().map(|r| r.way);
        let gone = remaining(&all, Way::Kdesu, &Outcome::Unavailable("no display".into()));
        assert_eq!(gone.len(), all.len() - 1);
        assert_eq!(first(&gone), Some(Way::Askpass));
        assert!(gone.iter().all(|r| r.way != Way::Kdesu));
        for outcome in [
            Outcome::Granted,
            Outcome::Dismissed,
            Outcome::NotAuthorized,
            Outcome::Canceled,
            Outcome::Failed("kdesu ended (exit status 1)".into()),
        ] {
            assert_eq!(remaining(&all, Way::Kdesu, &outcome), all, "{outcome:?}");
        }
        // The user may skip a way; the others keep their order.
        let skipped = without(&all, Way::Kdesu);
        let order: Vec<Way> = skipped.iter().map(|r| r.way).collect();
        assert_eq!(order, [Way::Askpass, Way::Agent, Way::Terminal]);
        assert_eq!(without(&skipped, Way::Polkit), skipped);
    }

    #[test]
    fn hostile_user_names_get_no_command_of_any_way() {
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
            "alice&&id",
            "alice|id",
            "alice'",
            "alice\"",
            "al*ce",
            "álice",
            "アリス",
            "1alice",
            ".alice",
            "..",
            long.as_str(),
        ] {
            assert!(grant_command(&user(name)).is_err(), "{name:?}");
            let report = assess(&Facts {
                user: Ok(user(name)),
                ..facts()
            });
            match report {
                Report::NotMember {
                    requests, command, ..
                } => {
                    assert!(requests.is_empty(), "{name:?}");
                    assert_eq!(command, "sudo gpasswd -a \"$(id -un)\" tss");
                }
                other => panic!("{name:?}: {other:?}"),
            }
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
    fn a_user_outside_the_group_is_offered_the_ways_best_first() {
        let Report::NotMember {
            requests,
            note,
            command,
        } = assess(&facts())
        else {
            panic!()
        };
        // An agent runs: polkit first, and no second agent is ever started.
        let found: Vec<Way> = requests.iter().map(|r| r.way).collect();
        assert_eq!(
            found,
            [Way::Polkit, Way::Kdesu, Way::Askpass, Way::Terminal]
        );
        assert_eq!(requests[0].argv, grant_command(&user("alice")).unwrap());
        assert_eq!(note, None);
        assert_eq!(command, "sudo gpasswd -a alice tss");
        assert_eq!(
            ways(&Tools {
                agent: false,
                ..tools()
            }),
            [Way::Kdesu, Way::Askpass, Way::Agent, Way::Terminal]
        );
    }

    #[test]
    fn each_way_needs_exactly_its_programs() {
        let none = Tools {
            gpasswd: true,
            ..Tools::default()
        };
        assert_eq!(ways(&none), []);
        // gpasswd is what every way runs.
        assert_eq!(
            ways(&Tools {
                gpasswd: false,
                ..tools()
            }),
            []
        );
        assert_eq!(
            ways(&Tools {
                pkexec: true,
                agent: true,
                ..none.clone()
            }),
            [Way::Polkit]
        );
        assert_eq!(
            ways(&Tools {
                pkexec: false,
                ..tools()
            }),
            [Way::Kdesu, Way::Askpass, Way::Terminal]
        );
        assert_eq!(
            ways(&Tools {
                kdesu: Some("/usr/lib/kf6/kdesu".into()),
                ..none.clone()
            }),
            [Way::Kdesu]
        );
        // The askpass and terminal ways need sudo.
        assert_eq!(
            ways(&Tools {
                sudo: false,
                agent: false,
                ..tools()
            }),
            [Way::Kdesu, Way::Agent]
        );
        assert_eq!(
            ways(&Tools {
                pkexec: true,
                agent_installed: Some("/usr/bin/lxpolkit".into()),
                ..none.clone()
            }),
            [Way::Agent]
        );
    }

    #[test]
    fn without_any_way_only_the_command_is_shown_and_the_card_says_why() {
        let report = assess(&Facts {
            tools: Tools {
                gpasswd: true,
                ..Tools::default()
            },
            ..facts()
        });
        let Report::NotMember {
            requests,
            note,
            command,
        } = report
        else {
            panic!()
        };
        assert!(requests.is_empty());
        assert!(note.unwrap().contains("no password dialog"));
        assert_eq!(command, "sudo gpasswd -a alice tss");
        let Report::NotMember { note, .. } = assess(&Facts {
            tools: Tools::default(),
            ..facts()
        }) else {
            panic!()
        };
        assert!(note.unwrap().contains("/usr/bin/gpasswd"));
    }

    #[test]
    fn a_name_unsafe_to_pass_gets_the_shell_command_and_no_way() {
        let report = assess(&Facts {
            user: Ok(user("-o")),
            ..facts()
        });
        assert_eq!(
            report,
            Report::NotMember {
                requests: Vec::new(),
                note: Some(valid_name(&user("-o")).unwrap_err()),
                command: "sudo gpasswd -a \"$(id -un)\" tss".into(),
            }
        );
        let unknown = assess(&Facts {
            user: Err("user 1000 is not in the user database".into()),
            ..facts()
        });
        assert!(
            matches!(unknown, Report::NotMember { requests, note: Some(_), .. } if requests.is_empty())
        );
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
    fn every_listed_agent_path_runs_an_agent_the_hint_recognises() {
        // Otherwise the browser could start an agent while one it does not see runs.
        for path in AGENT_PATHS {
            assert!(agent_among([path.as_bytes()]), "{path}");
        }
    }

    #[test]
    fn every_listed_program_path_is_absolute_and_normal() {
        let terminals = TERMINALS.iter().map(|(p, _)| *p);
        for path in AGENT_PATHS
            .iter()
            .chain(KDESU_PATHS)
            .chain(ASKPASS_PATHS)
            .copied()
            .chain(terminals)
            .chain([PKEXEC, GPASSWD, SUDO])
        {
            assert!(path.starts_with('/'), "{path}");
            assert!(!path.contains("/./") && !path.contains("/../"), "{path}");
        }
    }

    #[test]
    fn a_root_owned_program_in_root_owned_directories_is_trusted() {
        let lstat = fs(&[("/usr/bin/kitty", file(0, 0o100755))]);
        assert_eq!(trusted_program("/usr/bin/kitty", false, &lstat), Ok(()));
        // Reached through the `/bin` symlink, as on merged-/usr systems.
        assert_eq!(trusted_program("/bin/kitty", false, &lstat), Ok(()));
        assert!(
            trusted_program("/usr/bin/kitty", true, &lstat)
                .unwrap_err()
                .contains("set-user-ID")
        );
        let setuid = fs(&[("/usr/bin/sudo", file(0, 0o104755))]);
        assert_eq!(trusted_program("/usr/bin/sudo", true, &setuid), Ok(()));
    }

    #[test]
    fn programs_others_can_change_are_not_trusted() {
        for (name, node) in [
            ("owned by a user", file(1000, 0o100755)),
            ("group-writable", file(0, 0o100775)),
            ("world-writable", file(0, 0o100757)),
            ("not executable", file(0, 0o100644)),
            ("a device", Node::Other),
            (
                "a directory",
                Node::Dir {
                    uid: 0,
                    mode: 0o40755,
                },
            ),
        ] {
            let lstat = fs(&[("/usr/bin/agent", node)]);
            assert!(
                trusted_program("/usr/bin/agent", false, &lstat).is_err(),
                "{name}"
            );
        }
        // A writable directory on the way lets anyone replace the file.
        for dir in [
            Node::Dir {
                uid: 1000,
                mode: 0o40755,
            },
            Node::Dir {
                uid: 0,
                mode: 0o40775,
            },
            Node::Dir {
                uid: 0,
                mode: 0o41777,
            },
        ] {
            let lstat = fs(&[
                ("/usr/lib/agent", dir.clone()),
                ("/usr/lib/agent/agent", file(0, 0o100755)),
            ]);
            assert!(
                trusted_program("/usr/lib/agent/agent", false, &lstat).is_err(),
                "{dir:?}"
            );
        }
        let root = |node: Node| {
            let rest = fs(&[("/usr/bin/agent", file(0, 0o100755))]);
            move |p: &Path| {
                if p == Path::new("/") {
                    Some(node.clone())
                } else {
                    rest(p)
                }
            }
        };
        assert!(
            trusted_program(
                "/usr/bin/agent",
                false,
                &root(Node::Dir {
                    uid: 0,
                    mode: 0o40777
                })
            )
            .is_err()
        );
        assert!(
            trusted_program("/usr/bin/missing", false, &fs(&[]))
                .unwrap_err()
                .contains("not installed")
        );
        assert!(trusted_program("usr/bin/kitty", false, &fs(&[])).is_err());
        assert!(trusted_program("", false, &fs(&[])).is_err());
    }

    #[test]
    fn symlinks_are_trusted_only_when_the_whole_way_to_the_file_is() {
        // Root's link to root's file, relative and absolute.
        let good = fs(&[
            ("/usr/bin/sh", Node::Link("bash".into())),
            ("/usr/bin/bash", file(0, 0o100755)),
            ("/usr/bin/agent", Node::Link("/usr/lib/real/agent".into())),
            (
                "/usr/lib/real",
                Node::Dir {
                    uid: 0,
                    mode: 0o40755,
                },
            ),
            ("/usr/lib/real/agent", file(0, 0o100755)),
            ("/usr/bin/up", Node::Link("../lib/real/./agent".into())),
        ]);
        for path in ["/usr/bin/sh", "/bin/sh", "/usr/bin/agent", "/usr/bin/up"] {
            assert_eq!(trusted_program(path, false, &good), Ok(()), "{path}");
        }
        // Root's link into a user's directory, a link in a world-writable directory, a
        // link to a user's file, a dangling link, and loops.
        let bad = fs(&[
            ("/usr/bin/agent", Node::Link("/home/alice/agent".into())),
            ("/home/alice/agent", file(1000, 0o100755)),
            ("/tmp/agent", Node::Link("/usr/bin/real".into())),
            ("/usr/bin/real", file(0, 0o100755)),
            ("/usr/bin/owned", Node::Link("users".into())),
            ("/usr/bin/users", file(1000, 0o100755)),
            ("/usr/bin/dangling", Node::Link("nowhere".into())),
            ("/usr/bin/loop", Node::Link("loop".into())),
            ("/usr/bin/ping", Node::Link("pong".into())),
            ("/usr/bin/pong", Node::Link("ping".into())),
            ("/usr/bin/through", Node::Link("real/agent".into())),
        ]);
        for path in [
            "/usr/bin/agent",
            "/tmp/agent",
            "/usr/bin/owned",
            "/usr/bin/dangling",
            "/usr/bin/loop",
            "/usr/bin/ping",
            "/usr/bin/through",
            "/home/alice/agent",
        ] {
            assert!(trusted_program(path, false, &bad).is_err(), "{path}");
        }
        assert!(
            trusted_program("/usr/bin/loop", false, &bad)
                .unwrap_err()
                .contains("symlinks")
        );
    }

    #[test]
    fn the_first_trusted_candidate_is_used() {
        let lstat = fs(&[
            ("/usr/bin/first", file(1000, 0o100755)),
            ("/usr/bin/second", file(0, 0o100755)),
            ("/usr/bin/third", file(0, 0o100755)),
        ]);
        assert_eq!(
            first_trusted(
                [
                    "/usr/bin/none",
                    "/usr/bin/first",
                    "/usr/bin/second",
                    "/usr/bin/third"
                ],
                &lstat
            ),
            Some("/usr/bin/second".into())
        );
        assert_eq!(first_trusted(["/usr/bin/first"], &lstat), None);
    }

    #[test]
    fn the_terminal_is_the_first_trusted_one_of_the_list() {
        assert_eq!(pick_terminal(&fs(&[])), None);
        let lstat = fs(&[
            ("/usr/bin/kitty", file(1000, 0o100755)),
            ("/usr/bin/konsole", file(0, 0o100755)),
            ("/usr/bin/xterm", file(0, 0o100755)),
        ]);
        assert_eq!(
            pick_terminal(&lstat),
            Some(Terminal {
                program: "/usr/bin/konsole".into(),
                prefix: &["-e"],
            })
        );
        let launcher = fs(&[
            ("/usr/bin/xdg-terminal-exec", file(0, 0o100755)),
            ("/usr/bin/kitty", file(0, 0o100755)),
        ]);
        assert_eq!(
            pick_terminal(&launcher).unwrap().program,
            "/usr/bin/xdg-terminal-exec"
        );
    }

    #[test]
    fn sudo_conf_askpass_is_read_strictly_and_the_last_wins() {
        let text = "# Path askpass /usr/bin/commented\n\
                    Path askpass relative/helper\n\
                    Path askpass /usr/bin/first\n\
                    Path noexec /usr/lib/sudo/sudo_noexec.so\n\
                    Path askpass /usr/bin/a /usr/bin/b\n\
                    \tPath   askpass   /usr/lib/ssh/x11-ssh-askpass  # chosen\n\
                    path askpass /usr/bin/lowercase\n";
        assert_eq!(
            askpass_in_sudo_conf(text),
            Some("/usr/lib/ssh/x11-ssh-askpass")
        );
        assert_eq!(askpass_in_sudo_conf(""), None);
        assert_eq!(askpass_in_sudo_conf("Path askpass\n"), None);
    }

    #[test]
    fn started_windows_get_only_checked_session_variables_and_a_fixed_path() {
        let browser: HashMap<&str, &str> = [
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("DISPLAY", ":0"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("HOME", "relative/home"),
            ("XAUTHORITY", ""),
            ("LANG", "en_US.UTF-8\nLD_PRELOAD=/x.so"),
            ("PATH", "/home/alice/.local/bin:/usr/bin"),
            ("LD_PRELOAD", "/home/alice/evil.so"),
            ("SUDO_ASKPASS", "/home/alice/fake-askpass"),
            ("QT_PLUGIN_PATH", "/home/alice/plugins"),
            ("GTK_MODULES", "evil"),
        ]
        .into_iter()
        .collect();
        let env = session_env(|name| browser.get(name).map(|v| v.to_string()));
        let mut names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["DISPLAY", "PATH", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR"]
        );
        assert!(env.contains(&("PATH".into(), "/usr/bin:/bin".into())));
        // Every listed variable passes when its value is sound.
        let all = session_env(|_| Some("/sound".into()));
        assert_eq!(all.len(), SESSION_VARS.len() + 1);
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
        assert!(matches!(
            outcome(
                Some(127),
                b"Error executing command as another user: No authentication agent found.\n"
            ),
            Outcome::Unavailable(_)
        ));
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
    fn kdesu_and_sudo_succeed_only_when_the_group_file_says_so() {
        assert_eq!(ended("kdesu", Some(1), b"", true), Outcome::Granted);
        assert_eq!(
            ended("sudo", Some(0), b"", false),
            Outcome::Failed("sudo ended (exit status 0) and you are not in group tss".into())
        );
        assert_eq!(
            ended("sudo", Some(1), b"sudo: no password was provided\n", false),
            Outcome::Failed(
                "sudo ended (exit status 1: sudo: no password was provided) and you are not in group tss"
                    .into()
            )
        );
        assert!(matches!(
            ended("kdesu", None, b"", false),
            Outcome::Failed(_)
        ));
    }

    #[test]
    fn a_terminal_way_ends_on_membership_not_on_the_terminal_status() {
        let s = Duration::from_secs;
        // Listed: granted, whatever the terminal did.
        for exit in [None, Some(Some(0)), Some(Some(1)), Some(None)] {
            assert_eq!(
                terminal_wait(exit, s(1), true, s(2)),
                Some(Outcome::Granted)
            );
        }
        // Still open, or a launcher that handed the window over: keep waiting.
        assert_eq!(terminal_wait(None, s(30), false, s(30)), None);
        assert_eq!(terminal_wait(Some(Some(0)), s(1), false, s(30)), None);
        // The window itself closed, or the terminal failed: not granted.
        assert!(matches!(
            terminal_wait(Some(Some(0)), s(20), false, s(21)),
            Some(Outcome::Failed(_))
        ));
        assert!(matches!(
            terminal_wait(Some(Some(2)), s(1), false, s(1)),
            Some(Outcome::Failed(_))
        ));
        assert!(matches!(
            terminal_wait(Some(None), s(1), false, s(1)),
            Some(Outcome::Failed(_))
        ));
        // Nobody finished in time.
        assert!(matches!(
            terminal_wait(None, TERMINAL_LIMIT, false, TERMINAL_LIMIT),
            Some(Outcome::Failed(_))
        ));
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
