//! The browser's side of AppImage installs (`docs/adr/0058-appimage-installer-and-updater.md`):
//! whether a copy started from an AppImage can run sandboxed without root, which
//! profile it uses, offering to install it, and the root-owned installation's mode and
//! state as Settings shows them.
//!
//! Everything that changes the system is done by the root-owned updater
//! (`crates/updater`), started through `pkexec`, which asks for the administrator's
//! password every time. The browser only chooses a verb and an update mode, fixed
//! words, and for the first install hands over the AppImage's bytes on standard input;
//! the updater verifies them against the signed release manifest the AppImage carries
//! before it parses any of them. For that first install there is no updater on the
//! system yet: the browser runs a copy of the AppImage's own updater, which is only as
//! trustworthy as the download (the project publishes its signatures and fingerprints).
//! Every later step runs `/opt/<name>/updater`, root's.
//!
//! The installation's files are root-owned and readable by everyone; reading them
//! decides only what the window shows, so a missing or damaged file is reported, never
//! replaced by a default.

use package::installation::{self, Mode, State};
use std::path::{Path, PathBuf};

/// The product's name: `/opt/<NAME>`, `/etc/<NAME>`, `/var/lib/<NAME>`.
pub const NAME: &str = crate::system::profile::APP_DIR_NAME;

/// The name people see (`packaging/name.env`'s `DISPLAY_NAME`, which `stage.sh` checks
/// against this).
pub const DISPLAY_NAME: &str = "Nyzuri Browser";

/// The reverse-DNS application ID (`packaging/name.env`'s `APP_ID`, which `stage.sh`
/// checks against this): the Wayland app id and X11 window class, which match the
/// desktop file's name.
pub const APP_ID: &str = "com.uqlock.Nyzuri";

/// Where `pkexec` is looked for (fixed paths: the caller's `PATH` is not used).
const PKEXEC: [&str; 2] = ["/usr/bin/pkexec", "/bin/pkexec"];

/// The marker the browser leaves in a portable copy's profile when the user chose to
/// run it without installing, so the offer is not shown again.
pub const PORTABLE_MARKER: &str = "run-without-installing";

/// Where an installation's files are: `/` for the real system, a directory of the
/// test's for `--test-installation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: PathBuf,
    /// Set for `--test-installation`: nothing is ever run against it.
    pub test: bool,
}

impl Layout {
    /// The real system.
    pub fn system() -> Layout {
        Layout {
            root: PathBuf::from("/"),
            test: false,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// The installed tree.
    pub fn opt(&self) -> PathBuf {
        self.path(&format!("opt/{NAME}"))
    }

    /// The root-owned updater, by the fixed path its polkit policy names.
    pub fn updater(&self) -> PathBuf {
        self.opt().join("updater")
    }

    /// The installed browser.
    pub fn browser(&self) -> PathBuf {
        self.opt().join(NAME)
    }

    pub fn config(&self) -> PathBuf {
        self.path(&format!("etc/{NAME}/update.conf"))
    }

    pub fn state(&self) -> PathBuf {
        self.path(&format!("var/lib/{NAME}/state.json"))
    }
}

/// An installation made by the updater: the update mode the user chose and what the
/// updater last did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub mode: Mode,
    pub state: State,
}

/// Reads at most [`installation::MAX_FILE`] bytes of `path`; `Ok(None)` when it does not
/// exist.
fn read_small(path: &Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let mut bytes = Vec::new();
    file.take(installation::MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() > installation::MAX_FILE {
        return Err(format!(
            "{} is larger than {} bytes",
            path.display(),
            installation::MAX_FILE
        ));
    }
    Ok(Some(bytes))
}

/// The updater's installation in `layout`: `Ok(None)` when there is none (no state
/// file: nothing installed, or a package manager's installation).
pub fn read_installation(layout: &Layout) -> Result<Option<Installed>, String> {
    let Some(state) = read_small(&layout.state())? else {
        return Ok(None);
    };
    let state = installation::parse_state(&state)?;
    let config = read_small(&layout.config())?
        .ok_or_else(|| format!("{} is missing", layout.config().display()))?;
    let text = String::from_utf8(config)
        .map_err(|_| format!("{} is not UTF-8", layout.config().display()))?;
    let mode = installation::parse_config(&text)?;
    Ok(Some(Installed { mode, state }))
}

/// Why a copy run from a user-owned file gets no sandbox: Chromium's namespace sandbox
/// needs unprivileged user namespaces, and its setuid helper must belong to root, which
/// only an installation can give it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSandbox {
    /// AppArmor restricts unprivileged user namespaces to programs a profile allows
    /// (Ubuntu since 23.10, by default since 24.04).
    AppArmor,
    /// The kernel's `unprivileged_userns_clone` switch is off (older Debian kernels).
    UsernsCloneOff,
    /// `user.max_user_namespaces` is 0.
    NoUserNamespaces,
    /// A child could not create a user namespace and, inside it, a network namespace
    /// (a seccomp filter, a container, another security module).
    ProbeFailed,
    /// Simulated by `--simulate-no-userns`.
    Simulated,
}

impl NoSandbox {
    /// Why, in a sentence for the user.
    pub fn reason(self) -> &'static str {
        match self {
            NoSandbox::AppArmor => {
                "this system's AppArmor settings allow the sandbox only to installed programs"
            }
            NoSandbox::UsernsCloneOff | NoSandbox::NoUserNamespaces => {
                "this system's kernel does not let programs create the user namespaces the sandbox needs"
            }
            NoSandbox::ProbeFailed => {
                "this system does not let programs create the namespaces the sandbox needs"
            }
            NoSandbox::Simulated => "the sandbox is unavailable (simulated for a test)",
        }
    }
}

/// Whether Chromium's namespace sandbox can start for a program run by the user, from
/// the kernel's settings (`read` gives the trimmed contents of a `/proc/sys` file) and,
/// when they allow it, a `probe` that tries in a child. The settings are checked first
/// because they are authoritative: with AppArmor's restriction, creating a user
/// namespace succeeds but the namespace gets no capabilities.
pub fn namespace_sandbox(
    read: impl Fn(&str) -> Option<String>,
    probe: impl FnOnce() -> bool,
) -> Result<(), NoSandbox> {
    if read("kernel/apparmor_restrict_unprivileged_userns").as_deref() == Some("1") {
        return Err(NoSandbox::AppArmor);
    }
    if read("kernel/unprivileged_userns_clone").as_deref() == Some("0") {
        return Err(NoSandbox::UsernsCloneOff);
    }
    if read("user/max_user_namespaces").as_deref() == Some("0") {
        return Err(NoSandbox::NoUserNamespaces);
    }
    if probe() {
        Ok(())
    } else {
        Err(NoSandbox::ProbeFailed)
    }
}

/// `/proc/sys/<name>`, trimmed; `None` when it cannot be read (the setting does not
/// exist on this kernel).
#[cfg(target_os = "linux")]
pub fn read_sysctl(name: &str) -> Option<String> {
    std::fs::read_to_string(Path::new("/proc/sys").join(name))
        .ok()
        .map(|s| s.trim().to_string())
}

/// Tries what Chromium's namespace sandbox does first, in a forked child: create a user
/// namespace, then a network namespace inside it (which needs the capabilities the new
/// user namespace should give). Called in the browser process before CEF starts.
#[cfg(target_os = "linux")]
pub fn probe_user_namespaces() -> bool {
    // SAFETY: the child calls only async-signal-safe functions (unshare, _exit) and
    // touches no memory of the parent's; the parent waits for it.
    unsafe {
        match libc::fork() {
            0 => {
                if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                    libc::_exit(1);
                }
                if libc::unshare(libc::CLONE_NEWNET) != 0 {
                    libc::_exit(2);
                }
                libc::_exit(0);
            }
            -1 => false,
            pid => {
                let mut status = 0;
                loop {
                    let r = libc::waitpid(pid, &mut status, 0);
                    if r == pid {
                        break libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
                    }
                    if r == -1
                        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                    {
                        break false;
                    }
                }
            }
        }
    }
}

/// What a copy started from an AppImage does when it cannot run sandboxed, before CEF
/// starts (CEF cannot show anything then).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsandboxed {
    /// The updater's installation exists: start it instead.
    RunInstalled,
    /// Install this AppImage (the administrator's password is asked), then start it.
    Install,
    /// `--portable` was asked for: say why it cannot run, and stop.
    Refuse(String),
}

/// [`Unsandboxed`] for a copy whose sandbox is unavailable for `why`.
pub fn unsandboxed(why: NoSandbox, portable: bool, installed: bool) -> Unsandboxed {
    if portable {
        Unsandboxed::Refuse(format!(
            "this copy cannot run without installing: {}, and the browser never runs without \
             its sandbox. Start it without --portable to install it.",
            why.reason()
        ))
    } else if installed {
        Unsandboxed::RunInstalled
    } else {
        Unsandboxed::Install
    }
}

/// Whether a copy started from an AppImage offers to install itself: not when asked
/// to run portable (`--portable`, or the user's choice kept in the profile), and not
/// when the updater's installation exists already (newer releases reach it through
/// the updater).
pub fn offers_install(portable: bool, chose_portable: bool, installed: bool) -> bool {
    !portable && !chose_portable && !installed
}

/// The profile of a copy started from an AppImage: beside the installed copy's, never
/// the same, so that a replaced portable file cannot open the installed copy's vault
/// (ADR 0056). `real` is the installed copy's profile.
pub fn portable_profile(
    real: &crate::system::profile::ProfilePaths,
) -> crate::system::profile::ProfilePaths {
    let root = real.root.with_file_name(format!("{NAME}-portable"));
    crate::system::profile::ProfilePaths {
        cache: root.join("profile"),
        root,
    }
}

/// Whether the executable this process runs was moved or replaced since it started:
/// `start` is where it was then, `now` what `/proc/self/exe` names now. The updater
/// moves the installed tree aside when it installs a release (a running copy keeps
/// working from there), and a package manager replaces the file; either way the new
/// version is used at the next start.
pub fn moved(start: &Path, now: Option<&Path>) -> bool {
    now.is_some_and(|now| now != start)
}

/// What Settings says about updates of a copy installed by a package manager:
/// whether the project's repository was added decides who installs releases.
pub fn package_manager_updates(repository: bool) -> &'static str {
    if repository {
        "Installed by your package manager from the project's repository: your system's \
         updater installs new releases (automatically if your system is set up for it, \
         for example with unattended-upgrades or dnf-automatic). The browser only tells \
         you when one exists."
    } else {
        "Installed by your package manager from a downloaded package: the browser tells \
         you when a new release exists, and you install its package the same way."
    }
}

/// The repository files ADR 0056 names, which say the user added the project's
/// repository (APT's deb822 source, DNF's repository file).
pub fn repository_files() -> [PathBuf; 2] {
    [
        PathBuf::from(format!("/etc/apt/sources.list.d/{NAME}.sources")),
        PathBuf::from(format!("/etc/yum.repos.d/{NAME}.repo")),
    ]
}

/// What the user can ask of the updater's installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    SetMode(Mode),
    Update,
    Uninstall,
}

/// The updater's arguments for `verb`: fixed words only.
pub fn verb_args(verb: Verb) -> Vec<&'static str> {
    match verb {
        Verb::SetMode(mode) => vec!["set-mode", mode.name()],
        Verb::Update => vec!["update"],
        Verb::Uninstall => vec!["uninstall"],
    }
}

/// What `pkexec` running the updater ended in: the updater's last line of output, or
/// why it failed. `pkexec` exits with 126 when the user dismissed the dialog and 127
/// when authorization failed.
pub fn pkexec_outcome(code: Option<i32>, stdout: &str, stderr: &str) -> Result<String, String> {
    let last = |text: &str| {
        text.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(|l| l.trim().trim_start_matches("error: ").to_string())
    };
    match code {
        Some(0) => Ok(last(stdout).unwrap_or_else(|| "done".to_string())),
        Some(126) => Err("the administrator's password was not given; nothing changed".to_string()),
        Some(127) => Err("not authorized; nothing changed".to_string()),
        Some(code) => {
            Err(last(stderr).unwrap_or_else(|| format!("the updater failed with status {code}")))
        }
        None => Err("the updater was stopped by a signal".to_string()),
    }
}

/// Runs `program args` as root through `pkexec`, with an empty environment, standard
/// input from `stdin` (or nothing); the updater's result ([`pkexec_outcome`]). Blocks
/// until the user answered and the updater finished: call it on a worker thread.
pub fn run_as_root(
    program: &Path,
    args: &[&str],
    stdin: Option<std::fs::File>,
) -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err(unsupported());
    }
    let pkexec = PKEXEC.iter().find(|p| Path::new(p).is_file()).ok_or(
        "pkexec is not installed (polkit's pkexec runs the installer as the administrator)",
    )?;
    let stdin = match stdin {
        Some(file) => std::process::Stdio::from(file),
        None => std::process::Stdio::null(),
    };
    let output = std::process::Command::new(pkexec)
        .arg(program)
        .args(args)
        .env_clear()
        .stdin(stdin)
        .output()
        .map_err(|e| format!("cannot run {pkexec}: {e}"))?;
    pkexec_outcome(
        output.status.code(),
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
    )
}

/// Runs `verb` on the installation in `layout` through `pkexec` and the root-owned
/// updater at its fixed path. Refused for a test installation.
pub fn run_verb(layout: &Layout, verb: Verb) -> Result<String, String> {
    if layout.test {
        return Err(
            "this is a test installation (--test-installation): nothing is run".to_string(),
        );
    }
    run_as_root(&layout.updater(), &verb_args(verb), None)
}

/// Installs the AppImage at `appimage`, mounted at `appdir`, with update `mode`: copies
/// the updater it carries into a new private directory (root cannot read the
/// AppImage's mount, which belongs to the user) and runs that copy through `pkexec`
/// with the AppImage's bytes on standard input. The copy is removed afterwards.
pub fn install_appimage(appimage: &Path, appdir: &Path, mode: Mode) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    return install_appimage_linux(appimage, appdir, mode);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (appimage, appdir, mode);
        Err(unsupported())
    }
}

/// The error of every installation step where AppImages do not exist.
fn unsupported() -> String {
    format!(
        "installing from an AppImage is not supported on {}",
        std::env::consts::OS
    )
}

#[cfg(target_os = "linux")]
fn install_appimage_linux(appimage: &Path, appdir: &Path, mode: Mode) -> Result<String, String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let file = std::fs::File::open(appimage)
        .map_err(|e| format!("cannot open the AppImage {}: {e}", appimage.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot read the AppImage {}: {e}", appimage.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", appimage.display()));
    }
    let mut seed = [0u8; 8];
    getrandom::fill(&mut seed)
        .map_err(|e| format!("no randomness for a private directory: {e}"))?;
    let dir =
        std::env::temp_dir().join(format!("{NAME}-install-{:016x}", u64::from_le_bytes(seed)));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let result = (|| {
        let source = appdir.join(format!("opt/{NAME}/updater"));
        let copy = dir.join("updater");
        let mut from = std::fs::File::open(&source).map_err(|e| {
            format!(
                "cannot open the AppImage's installer {}: {e}",
                source.display()
            )
        })?;
        let mut to = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&copy)
            .map_err(|e| format!("cannot create {}: {e}", copy.display()))?;
        std::io::copy(&mut from, &mut to)
            .map_err(|e| format!("cannot copy the AppImage's installer: {e}"))?;
        drop(to);
        run_as_root(&copy, &["install", mode.name()], Some(file))
    })();
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        eprintln!("warning: cannot remove {}: {e}", dir.display());
    }
    result
}

#[cfg(test)]
mod tests;
