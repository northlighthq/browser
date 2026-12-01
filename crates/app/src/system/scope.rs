//! Runs the browser in a systemd scope of its own, with one cgroup per renderer.
//!
//! cgroup v2 charges memory to the cgroup a process was in when it allocated the
//! memory, and moving a process later leaves its memory behind. `memory.reclaim` can
//! therefore only target one tab's memory if that tab's renderer has lived in a cgroup
//! of its own from nearly the start. Three facts shape this module:
//!
//! - Chromium moves its browser process, and only that process, into
//!   `app-<app id>-<pid>.scope` on its first XDG portal request
//!   (`components/dbus/xdg/systemd.cc`). The zygotes, and every renderer they fork,
//!   stay in the cgroup the browser was launched in, which can be shared with other
//!   programs (a terminal's shell); memory is never reclaimed from a shared cgroup.
//! - Creating that same unit first, as a delegated scope, makes Chromium's request fail
//!   with `UnitExists` (Chromium logs this as an error) and keeps every browser process
//!   in a cgroup tree the browser owns. The XDG portal still sees the app id it expects.
//! - Renderers are forked by the zygote. Moved into their own cgroup a few milliseconds
//!   after the fork, they leave only their first few megabytes behind.
//!
//! Layout: `<scope>/browser` holds the browser process and everything it starts
//! (zygotes, GPU and utility processes); `<scope>/renderers/<pid>` holds one renderer.
//! The scope is created with `busctl` (part of systemd) before CEF starts any process.
//! The placement thread moves new renderers out of `browser` when CEF announces a
//! renderer launch, and in a slow sweep for any it missed.
//!
//! Renderers are matched to tabs through the renderer client id in their process title
//! (`--renderer-client-id=<n>`, set by Chromium, see `argv`), which also prefixes every
//! frame identifier. The title lives in renderer-writable memory, but it is read once,
//! right after the fork and before the renderer loads any page, and a wrong match only
//! makes the browser compress the wrong renderer's memory.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
#[cfg(target_os = "linux")]
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::Instant;

#[cfg(target_os = "linux")]
use crate::memory::memstat::parse_cgroup_path;

/// Chromium's application id for unbranded builds (`version_info::nix::GetAppName`).
const APP_ID: &str = "org.chromium.Chromium";
/// How often the placement thread looks for renderers it missed and removes the
/// cgroups of renderers that exited.
const SWEEP_INTERVAL: Duration = Duration::from_secs(2);
/// After a renderer launch is announced, how often and for how long the placement
/// thread looks for the new process.
const LAUNCH_POLL: Duration = Duration::from_millis(5);
const LAUNCH_WINDOW: Duration = Duration::from_secs(3);

/// The browser's scope and its renderer cgroups.
pub struct Scope {
    root: PathBuf,
    pid: u32,
    /// Placed renderers: pid → renderer client id (`None` if the title had none).
    renderers: Mutex<HashMap<u32, Option<u32>>>,
    /// Set once the browser process was found outside the scope (see `still_inside`).
    left: AtomicBool,
}

static SCOPE: OnceLock<Scope> = OnceLock::new();
static LAUNCHES: OnceLock<Sender<()>> = OnceLock::new();
/// Whether a renderer title without client id was reported (once is enough).
static TITLE_WARNED: AtomicBool = AtomicBool::new(false);

/// The scope the browser runs in, once `enter` succeeded and until the browser process
/// was found outside it (see `Scope::still_inside`).
pub fn current() -> Option<&'static Scope> {
    SCOPE
        .get()
        .filter(|scope| !scope.left.load(Ordering::Relaxed))
}

/// Name of the scope unit Chromium would create for process `pid`, so that creating it
/// first makes Chromium's own attempt fail. Mirrors `version_info::nix::GetAppName`,
/// which appends a channel suffix taken from `CHROME_VERSION_EXTRA`.
pub fn unit_name(pid: u32, version_extra: Option<&str>) -> String {
    let suffix = match version_extra {
        Some("beta") => ".beta",
        Some("unstable") => ".unstable",
        Some("canary") => ".canary",
        _ => "",
    };
    format!("app-{APP_ID}{suffix}-{pid}.scope")
}

/// Process type and renderer client id from a NUL-separated `/proc/<pid>/cmdline`.
fn process_title(cmdline: &str) -> (Option<&str>, Option<u32>) {
    let mut kind = None;
    let mut client_id = None;
    // Chromium writes the title as one space-separated string; older titles and
    // unmodified command lines are NUL-separated.
    for arg in cmdline.split(['\0', ' ']) {
        if let Some(value) = arg.strip_prefix("--type=") {
            kind = Some(value);
        } else if let Some(value) = arg.strip_prefix("--renderer-client-id=") {
            client_id = value.parse().ok();
        }
    }
    (kind, client_id)
}

/// Tells the placement thread that CEF is about to launch a renderer.
pub fn renderer_launching() {
    if let Some(launches) = LAUNCHES.get()
        && launches.send(()).is_err()
    {
        eprintln!("error: the renderer placement thread has stopped");
    }
}

impl Scope {
    /// Root of the scope's cgroup tree.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The cgroup holding the browser process and every non-renderer process.
    fn browser_cgroup(&self) -> PathBuf {
        self.root.join("browser")
    }

    fn renderer_cgroup(&self, pid: u32) -> PathBuf {
        self.root.join("renderers").join(pid.to_string())
    }

    /// Whether any placed renderer's client id is known, that is whether renderers can
    /// be matched to tabs.
    pub fn knows_client_ids(&self) -> bool {
        let renderers = self.renderers.lock().unwrap_or_else(|e| e.into_inner());
        renderers.values().any(Option::is_some)
    }

    /// Whether the browser process is still inside the scope. Another program can move
    /// the browser's processes into a cgroup of its own (a process manager that groups
    /// processes by executable name does, through systemd); the scope then no longer
    /// holds them, and systemd removes it once it is empty. The first time the browser
    /// is found outside, the scope is given up for good: `current` returns `None`, so
    /// renderers are no longer placed and memory is measured over the browser's process
    /// tree, and a warning says so. Reads `/proc`: never call it on a CEF thread.
    #[cfg(target_os = "linux")]
    pub fn still_inside(&self) -> bool {
        if self.left.load(Ordering::Relaxed) {
            return false;
        }
        let cgroup = std::fs::read_to_string(format!("/proc/{}/cgroup", self.pid));
        if cgroup.as_deref().is_ok_and(|c| inside(c, &self.root)) {
            return true;
        }
        if !self.left.swap(true, Ordering::Relaxed) {
            let now = match &cgroup {
                Ok(c) => parse_cgroup_path(c).unwrap_or_else(|| "an unknown cgroup".to_string()),
                Err(e) => format!(
                    "an unknown cgroup (cannot read /proc/{}/cgroup: {e})",
                    self.pid
                ),
            };
            eprintln!(
                "warning: the browser process left {} for {now}; renderers are no longer placed in their own cgroups and memory is measured over the browser's process tree",
                self.root.display()
            );
        }
        false
    }

    /// Cgroups of the placed renderers whose client id is in `client_ids`.
    pub fn renderer_cgroups(&self, client_ids: &HashSet<u32>) -> Vec<PathBuf> {
        let renderers = self.renderers.lock().unwrap_or_else(|e| e.into_inner());
        renderers
            .iter()
            .filter(|(_, id)| id.is_some_and(|id| client_ids.contains(&id)))
            .map(|(&pid, _)| self.renderer_cgroup(pid))
            .collect()
    }
}

/// Creates the browser's delegated scope, moves this process into `<scope>/browser`
/// and enables the memory controller below it. Must run in the browser process before
/// CEF starts any child process; on failure the browser keeps running where it is.
#[cfg(target_os = "linux")]
pub fn enter() -> Result<(), String> {
    let pid = std::process::id();
    let name = unit_name(pid, std::env::var("CHROME_VERSION_EXTRA").ok().as_deref());
    let pid_arg = pid.to_string();
    let output = std::process::Command::new("busctl")
        .args([
            "--user",
            "call",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "StartTransientUnit",
            "ssa(sv)a(sa(sv))",
            &name,
            "fail",
            "3",
            "PIDs",
            "au",
            "1",
            &pid_arg,
            "Delegate",
            "b",
            "true",
            "CollectMode",
            "s",
            "inactive-or-failed",
            "0",
        ])
        .stdout(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run busctl to create a systemd scope: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot create the systemd scope {name}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    // systemd moves the process when the start job runs, shortly after the call.
    let deadline = Instant::now() + Duration::from_secs(2);
    let path = loop {
        let cgroup = std::fs::read_to_string("/proc/self/cgroup")
            .map_err(|e| format!("cannot read /proc/self/cgroup: {e}"))?;
        if let Some(path) = parse_cgroup_path(&cgroup).filter(|p| p.ends_with(&format!("/{name}")))
        {
            break path;
        }
        if Instant::now() > deadline {
            return Err(format!("systemd did not move the browser into {name}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let root = cgroup_dir(&path);
    let controllers = read(&root.join("cgroup.controllers"))?;
    if !controllers.split_whitespace().any(|c| c == "memory") {
        return Err(format!(
            "the memory controller is not delegated to {}",
            root.display()
        ));
    }
    // cgroup v2 allows processes only in leaves once controllers are enabled below.
    make_dir(&root.join("browser"))?;
    write(&root.join("browser/cgroup.procs"), &pid_arg)?;
    write(&root.join("cgroup.subtree_control"), "+memory")?;
    make_dir(&root.join("renderers"))?;
    write(&root.join("renderers/cgroup.subtree_control"), "+memory")?;
    SCOPE
        .set(Scope {
            root,
            pid,
            renderers: Mutex::new(HashMap::new()),
            left: AtomicBool::new(false),
        })
        .map_err(|_| "the browser scope was entered twice".to_string())
}

/// Starts the thread that moves new renderers into their own cgroups.
#[cfg(target_os = "linux")]
pub fn spawn_placement(scope: &'static Scope) -> Result<(), String> {
    let (sender, launches) = mpsc::channel();
    LAUNCHES
        .set(sender)
        .map_err(|_| "the renderer placement thread was started twice".to_string())?;
    std::thread::Builder::new()
        .name("cgroups".to_string())
        .spawn(move || place_renderers(scope, &launches))
        .map(|_| ())
        .map_err(|e| format!("cannot start the renderer placement thread: {e}"))
}

#[cfg(target_os = "linux")]
fn place_renderers(scope: &Scope, launches: &Receiver<()>) {
    let mut others = HashSet::new();
    loop {
        match launches.recv_timeout(SWEEP_INTERVAL) {
            // Moved out by another program: the scope's cgroups may be gone already.
            Ok(()) | Err(RecvTimeoutError::Timeout) if !scope.still_inside() => {
                // Keep receiving so that launch announcements do not fail.
                for () in launches {}
                return;
            }
            Ok(()) => {
                // Poll until as many renderers were placed as launches were announced.
                let (mut announced, mut placed) = (1, 0);
                let deadline = Instant::now() + LAUNCH_WINDOW;
                while placed < announced && Instant::now() < deadline {
                    announced += launches.try_iter().count();
                    placed += sweep(scope, &mut others);
                    std::thread::sleep(LAUNCH_POLL);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                sweep(scope, &mut others);
                remove_exited(scope);
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Moves every renderer found in the browser cgroup into a cgroup of its own; returns
/// how many were moved. `others` remembers processes that are not renderers.
#[cfg(target_os = "linux")]
fn sweep(scope: &Scope, others: &mut HashSet<u32>) -> usize {
    let procs = match read(&scope.browser_cgroup().join("cgroup.procs")) {
        Ok(procs) => procs,
        Err(e) => {
            eprintln!("warning: {e}");
            return 0;
        }
    };
    let pids: HashSet<u32> = procs.lines().filter_map(|l| l.parse().ok()).collect();
    others.retain(|pid| pids.contains(pid));
    let mut placed = 0;
    for pid in pids {
        if others.contains(&pid) {
            continue;
        }
        // The process can exit at any time; skip it then.
        let Ok(cmdline) = std::fs::read_to_string(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        match process_title(&cmdline) {
            (Some("renderer"), client_id) => match place(scope, pid) {
                Ok(()) => {
                    // Chromium can only write the title into the original argument and
                    // environment memory; a small environment cuts it short.
                    if client_id.is_none() && !TITLE_WARNED.swap(true, Ordering::Relaxed) {
                        eprintln!(
                            "warning: renderer {pid} has no client id in its process title; its tabs cannot be compressed separately"
                        );
                    }
                    let mut renderers = scope.renderers.lock().unwrap_or_else(|e| e.into_inner());
                    renderers.insert(pid, client_id);
                    placed += 1;
                }
                Err(e) => {
                    eprintln!("warning: {e}");
                    others.insert(pid);
                }
            },
            // A process just forked by the zygote keeps the zygote's title until it
            // sets its own; look again next time.
            (Some("zygote"), _) => {}
            _ => {
                others.insert(pid);
            }
        }
    }
    placed
}

#[cfg(target_os = "linux")]
fn place(scope: &Scope, pid: u32) -> Result<(), String> {
    let dir = scope.renderer_cgroup(pid);
    if let Err(e) = std::fs::create_dir(&dir)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(format!("cannot create {}: {e}", dir.display()));
    }
    write(&dir.join("cgroup.procs"), &pid.to_string())
}

/// Removes the cgroups of renderers that exited.
#[cfg(target_os = "linux")]
fn remove_exited(scope: &Scope) {
    let mut renderers = scope.renderers.lock().unwrap_or_else(|e| e.into_inner());
    renderers.retain(|&pid, _| {
        let dir = scope.renderer_cgroup(pid);
        match std::fs::read_to_string(dir.join("cgroup.procs")) {
            Ok(procs) if procs.trim().is_empty() => {
                if let Err(e) = std::fs::remove_dir(&dir) {
                    eprintln!("warning: cannot remove {}: {e}", dir.display());
                }
                false
            }
            Ok(_) => true,
            Err(e) => {
                eprintln!("warning: cannot read {}: {e}", dir.display());
                false
            }
        }
    });
}

/// Whether a process with this `/proc/<pid>/cgroup` content is in the cgroup tree
/// below `root` (whole path components: a sibling whose name starts like `root` is
/// outside).
#[cfg(target_os = "linux")]
fn inside(cgroup: &str, root: &Path) -> bool {
    parse_cgroup_path(cgroup).is_some_and(|p| cgroup_dir(&p).starts_with(root))
}

/// The cgroupfs directory of a cgroup v2 path.
pub fn cgroup_dir(path: &str) -> PathBuf {
    PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/'))
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn write(path: &Path, value: &str) -> Result<(), String> {
    std::fs::write(path, value)
        .map_err(|e| format!("cannot write {value:?} to {}: {e}", path.display()))
}

fn make_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir(path).map_err(|e| format!("cannot create {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_name_matches_chromium_for_each_channel() {
        assert_eq!(unit_name(42, None), "app-org.chromium.Chromium-42.scope");
        assert_eq!(
            unit_name(42, Some("stable")),
            "app-org.chromium.Chromium-42.scope"
        );
        assert_eq!(
            unit_name(42, Some("extended")),
            "app-org.chromium.Chromium-42.scope"
        );
        assert_eq!(
            unit_name(7, Some("beta")),
            "app-org.chromium.Chromium.beta-7.scope"
        );
        assert_eq!(
            unit_name(7, Some("unstable")),
            "app-org.chromium.Chromium.unstable-7.scope"
        );
        assert_eq!(
            unit_name(7, Some("canary")),
            "app-org.chromium.Chromium.canary-7.scope"
        );
        // Chromium compares exactly: other values, including other casing, add nothing.
        assert_eq!(
            unit_name(7, Some("Beta")),
            "app-org.chromium.Chromium-7.scope"
        );
        assert_eq!(unit_name(7, Some("")), "app-org.chromium.Chromium-7.scope");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_is_inside_only_below_the_scope_root() {
        let root = Path::new(
            "/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.chromium.Chromium-42.scope",
        );
        let scope = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.chromium.Chromium-42.scope";
        assert!(inside(&format!("{scope}/browser\n"), root));
        assert!(inside(&format!("{scope}/renderers/77\n"), root));
        assert!(inside(&format!("{scope}\n"), root));
        // Moved by a process manager that groups processes by executable name.
        assert!(!inside(
            "0::/user.slice/user-1000.slice/procmgr-browser.scope\n",
            root
        ));
        // A sibling whose name starts with the scope's name.
        assert!(!inside(&format!("{scope}0/browser\n"), root));
        assert!(!inside(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice\n",
            root
        ));
        // cgroup v1 lines only, or nothing readable.
        assert!(!inside("1:name=systemd:/x\n", root));
        assert!(!inside("", root));
    }

    #[test]
    fn reads_type_and_client_id_from_process_titles() {
        let title = "/opt/b/browser --type=renderer --crashpad-handler-pid=0 --renderer-client-id=12 --launch-time-ticks=1";
        assert_eq!(process_title(title), (Some("renderer"), Some(12)));
        let nul = "/opt/b/browser\0--type=zygote\0--no-zygote-sandbox\0";
        assert_eq!(process_title(nul), (Some("zygote"), None));
        assert_eq!(
            process_title("/opt/b/browser\0https://a.test\0"),
            (None, None)
        );
        assert_eq!(
            process_title("b --type=renderer --renderer-client-id=x1"),
            (Some("renderer"), None)
        );
    }
}
