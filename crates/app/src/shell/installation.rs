//! The window's side of AppImage installs (`updates::install`, ADR 0058): the card
//! offering to install a copy started from an AppImage, the installation's update mode
//! and updates in Settings, and the sheet asking for a restart once a newer version was
//! installed under the running one.
//!
//! Every change runs the root-owned updater through `pkexec` on a worker thread, which
//! blocks until the user answered the password dialog; the result comes back to the UI
//! thread as a task. The installation's files are read on worker threads too.

use super::*;
use crate::ui::commands::{InstallAction, UpdateMode};
use crate::updates::InstallKind;
use crate::updates::install::{self as inst, Installed, Layout, Verb};
use std::path::PathBuf;

/// How often the browser looks whether its executable was moved or replaced (a newer
/// version installed under it).
const MOVED_CHECK: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// How the window learns about the installation, from the start (`lib.rs`).
#[derive(Debug, Clone, Default)]
pub struct InstallLaunch {
    /// The AppImage file and its mount, when started from one (`None` for
    /// `--test-appimage`, which has neither, and for every other kind).
    pub appimage: Option<(PathBuf, PathBuf)>,
    /// Started from an AppImage (or `--test-appimage`).
    pub from_appimage: bool,
    /// Offer to install this copy (`updates::install::offers_install`).
    pub offer: bool,
    /// Where the installation's files are (`--test-installation` names another root).
    pub layout: Option<Layout>,
    /// Where this process's executable was at the start.
    pub start_exe: Option<PathBuf>,
}

/// The install card's step.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Offered,
    Installing,
    Installed,
    Failed(String),
}

#[derive(Default)]
pub(super) struct Installation {
    launch: InstallLaunch,
    profile: PathBuf,
    kind: Option<InstallKind>,
    offer: Option<Step>,
    /// The updater's installation this copy runs from, or why it cannot be read.
    installed: Option<Result<Installed, String>>,
    /// The project's repository is configured (package manager installs).
    repository: bool,
    /// What runs now (`"Updating"`, …) and how the last action ended.
    busy: Option<&'static str>,
    result: Option<Result<String, String>>,
    /// The executable was moved or replaced: a newer version waits for a restart.
    restart: bool,
    /// The user put the restart off: its notice stays hidden until the next start.
    restart_later: bool,
}

/// The install card.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiInstallOffer {
    /// `offered`, `installing`, `installed` or `failed`.
    step: &'static str,
    error: Option<String>,
    /// The product's name, as the card names it.
    name: &'static str,
}

/// The installation as Settings shows it, beside the update check.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiInstallation {
    /// Installed by the updater from the AppImage: the mode can be changed and updates
    /// installed from here.
    managed: bool,
    mode: Option<UpdateMode>,
    /// The installed version and the updater's last check (seconds since the epoch).
    installed_version: Option<String>,
    #[cfg_attr(test, ts(type = "number | null"))]
    checked: Option<i64>,
    /// Why the updater's last check or install failed, or why its files cannot be read.
    error: Option<String>,
    /// The newest release the updater's last accepted manifest lists.
    newest: Option<String>,
    /// A newer release is known than the one installed.
    update_available: bool,
    /// What happens to updates of a package manager's installation.
    package_manager: Option<&'static str>,
    /// Started from an AppImage that can install itself (Settings offers it again).
    can_install: bool,
    /// What runs now, and how the last action ended.
    busy: Option<&'static str>,
    result: Option<String>,
    failed: bool,
}

/// The sheet asking for a restart.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRestart {
    /// The version now installed, when the updater's state names it.
    version: Option<String>,
}

impl Installation {
    /// How this copy was installed, as detected at start; `None` before [`start`].
    pub(super) fn kind(&self) -> Option<InstallKind> {
        self.kind
    }

    pub(super) fn offer_ui(&self) -> Option<UiInstallOffer> {
        let step = self.offer.as_ref()?;
        let (step, error) = match step {
            Step::Offered => ("offered", None),
            Step::Installing => ("installing", None),
            Step::Installed => ("installed", None),
            Step::Failed(e) => ("failed", Some(e.clone())),
        };
        Some(UiInstallOffer {
            step,
            error,
            name: inst::DISPLAY_NAME,
        })
    }

    fn managed(&self) -> Option<&Installed> {
        self.installed.as_ref().and_then(|i| i.as_ref().ok())
    }

    pub(super) fn ui(&self) -> UiInstallation {
        let managed = self.managed();
        let newer = |m: &Installed| {
            let (Some(newest), Ok(installed)) = (
                m.state
                    .newest
                    .as_deref()
                    .and_then(|v| package::version::Version::parse(v).ok()),
                package::version::Version::parse(&m.state.version),
            ) else {
                return false;
            };
            newest > installed
        };
        UiInstallation {
            managed: managed.is_some(),
            mode: managed.map(|m| UpdateMode::of(m.mode)),
            installed_version: managed.map(|m| m.state.version.clone()),
            checked: managed.and_then(|m| m.state.checked),
            error: match &self.installed {
                Some(Err(e)) => Some(e.clone()),
                Some(Ok(m)) => m.state.error.clone(),
                None => None,
            },
            newest: managed.and_then(|m| m.state.newest.clone()),
            update_available: managed.is_some_and(newer),
            package_manager: (self.kind == Some(InstallKind::System) && self.installed.is_none())
                .then(|| inst::package_manager_updates(self.repository)),
            can_install: self.launch.from_appimage
                && self.offer.is_none()
                && !self.installed_elsewhere(),
            busy: self.busy,
            result: self.result.as_ref().map(|r| match r {
                Ok(m) | Err(m) => m.clone(),
            }),
            failed: matches!(self.result, Some(Err(_))),
        }
    }

    /// Whether the updater's installation exists while this copy runs from an AppImage.
    fn installed_elsewhere(&self) -> bool {
        self.launch.from_appimage && self.installed.is_some()
    }

    pub(super) fn restart_ui(&self) -> Option<UiRestart> {
        (self.restart && !self.restart_later).then(|| UiRestart {
            version: self.managed().map(|m| m.state.version.clone()),
        })
    }

    /// What an update notice says to do in this installation, when that differs from
    /// what the install kind says.
    pub(super) fn how_to_update(&self) -> Option<&'static str> {
        Some(match self.managed()?.mode {
            package::installation::Mode::Silent => {
                "It is installed automatically within a day; the browser asks for a restart then."
            }
            package::installation::Mode::Ask | package::installation::Mode::Notify => {
                "Install it with Update now here or in Settings, Privacy, \"Connections the browser makes\"; the administrator's password is asked for."
            }
        })
    }
}

/// UI thread, at start: keeps what the start found and reads the installation on a
/// worker thread.
pub(super) fn start(profile: PathBuf, kind: InstallKind, launch: InstallLaunch) {
    let offer = launch.offer;
    with_shell(|s| {
        let i = &mut s.installation;
        i.profile = profile;
        i.kind = Some(kind);
        i.offer = offer.then_some(Step::Offered);
        i.launch = launch;
    });
    refresh();
    watch_executable();
}

/// Reads the installation's files again (worker thread), then pushes the state.
fn refresh() {
    let (layout, kind) =
        with_shell(|s| (s.installation.launch.layout.clone(), s.installation.kind));
    let Some(layout) = layout else {
        return;
    };
    // Only a copy that runs from the installation, or from an AppImage (to know whether
    // one exists), reads it.
    let relevant = matches!(
        kind,
        Some(InstallKind::System) | Some(InstallKind::AppImage)
    );
    if !relevant {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("installation".into())
        .spawn(move || {
            let installed = inst::read_installation(&layout).transpose();
            let repository = inst::repository_files().iter().any(|p| p.exists());
            to_ui(Box::new(move || {
                with_shell(|s| {
                    let i = &mut s.installation;
                    if let Some(Err(e)) = &installed {
                        eprintln!("warning: {e}");
                    }
                    i.installed = installed;
                    i.repository = repository;
                    // An AppImage started where the updater's installation exists does
                    // not offer to install again.
                    if i.installed.is_some()
                        && i.offer == Some(Step::Offered)
                        && i.launch.from_appimage
                    {
                        i.offer = None;
                    }
                });
                push_state();
            }));
        });
    if let Err(e) = spawned {
        eprintln!("error: cannot read the installation's state: {e}");
    }
}

/// Looks every few minutes whether this process's executable was moved or replaced
/// (a worker thread that only reads `/proc/self/exe`), and asks for a restart once.
fn watch_executable() {
    let (start, relevant) = with_shell(|s| {
        (
            s.installation.launch.start_exe.clone(),
            s.installation.kind == Some(InstallKind::System),
        )
    });
    let (Some(start), true) = (start, relevant) else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("exe-watch".into())
        .spawn(move || {
            loop {
                std::thread::sleep(MOVED_CHECK);
                let now = std::fs::read_link("/proc/self/exe").ok();
                if inst::moved(&start, now.as_deref()) {
                    to_ui(Box::new(|| {
                        with_shell(|s| s.installation.restart = true);
                        refresh();
                    }));
                    return;
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("warning: cannot watch for a newer installed version: {e}");
    }
}

/// Runs `job` on a worker thread while `busy` is shown, then shows its result.
fn run_job(
    busy: &'static str,
    job: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Result<(), String> {
    let already = with_shell(|s| {
        let i = &mut s.installation;
        if i.busy.is_some() {
            return true;
        }
        i.busy = Some(busy);
        i.result = None;
        false
    });
    if already {
        return Err("the installation is busy with another step".to_string());
    }
    push_state();
    std::thread::Builder::new()
        .name("installation".into())
        .spawn(move || {
            let result = job();
            to_ui(Box::new(move || {
                with_shell(|s| {
                    // Settings show the result; a failure is also a message of its own,
                    // since "Update now" can be clicked in the update notice.
                    if let Err(e) = &result {
                        eprintln!("warning: {e}");
                        s.notices.push(Level::Error, Topic::Installation, e.clone());
                    }
                    s.installation.busy = None;
                    s.installation.result = Some(result);
                });
                refresh();
                push_state();
            }));
        })
        .map(|_| ())
        .map_err(|e| {
            with_shell(|s| s.installation.busy = None);
            format!("cannot start the installer: {e}")
        })
}

/// Settings and the sheets: what the user asked of the installation.
pub(super) fn run(w: WindowId, action: InstallAction) -> Result<(), String> {
    match action {
        InstallAction::Install { mode } => install(mode),
        InstallAction::RunPortable { remember } => run_portable(remember),
        InstallAction::OpenInstalled => open_installed(w),
        InstallAction::SetMode { mode } => {
            let layout = managed_layout()?;
            run_job("Changing the update mode", move || {
                inst::run_verb(&layout, Verb::SetMode(mode.mode()))
            })
        }
        InstallAction::UpdateNow => {
            let layout = managed_layout()?;
            run_job("Updating", move || inst::run_verb(&layout, Verb::Update))
        }
        InstallAction::Uninstall => {
            let layout = managed_layout()?;
            run_job("Uninstalling", move || {
                inst::run_verb(&layout, Verb::Uninstall)
            })
        }
        InstallAction::Restart => restart(w),
        InstallAction::RestartLater => {
            with_shell(|s| s.installation.restart_later = true);
            push_state();
            Ok(())
        }
        InstallAction::CheckNow => update_check::check_now(),
        InstallAction::Dismiss => {
            with_shell(|s| s.installation.result = None);
            push_state();
            Ok(())
        }
    }
}

/// The layout of the updater's installation this copy can change.
fn managed_layout() -> Result<Layout, String> {
    with_shell(|s| {
        let i = &s.installation;
        match (&i.launch.layout, i.managed()) {
            (Some(layout), Some(_)) => Ok(layout.clone()),
            _ => Err("this copy was not installed from the AppImage; its updates are not the browser's to install".to_string()),
        }
    })
}

/// Installs the running AppImage (the install card, or Settings).
fn install(mode: UpdateMode) -> Result<(), String> {
    let appimage = with_shell(|s| {
        let i = &mut s.installation;
        if !i.launch.from_appimage || i.installed.is_some() {
            return Err(
                "only a copy started from an AppImage that is not installed yet can install itself"
                    .to_string(),
            );
        }
        if i.offer == Some(Step::Installing) {
            return Err("the installation is already running".to_string());
        }
        i.offer = Some(Step::Installing);
        Ok(i.launch.appimage.clone())
    })?;
    push_state();
    let spawned = std::thread::Builder::new()
        .name("installation".into())
        .spawn(move || {
            let result = match appimage {
                Some((file, dir)) => inst::install_appimage(&file, &dir, mode.mode()),
                None => {
                    Err("this test run (--test-appimage) has no AppImage to install".to_string())
                }
            };
            to_ui(Box::new(move || {
                with_shell(|s| {
                    s.installation.offer = Some(match result {
                        Ok(message) => {
                            eprintln!("warning: {message}");
                            Step::Installed
                        }
                        Err(e) => {
                            eprintln!("warning: installing failed: {e}");
                            Step::Failed(e)
                        }
                    });
                });
                refresh();
                push_state();
            }));
        });
    if let Err(e) = spawned {
        with_shell(|s| s.installation.offer = Some(Step::Failed(e.to_string())));
        push_state();
        return Err(format!("cannot start the installer: {e}"));
    }
    Ok(())
}

/// Closes the install card; with `remember`, the profile keeps the choice.
fn run_portable(remember: bool) -> Result<(), String> {
    let profile = with_shell(|s| {
        s.installation.offer = None;
        s.installation.profile.clone()
    });
    push_state();
    if remember {
        std::thread::Builder::new()
            .name("installation".into())
            .spawn(move || {
                let path = profile.join(inst::PORTABLE_MARKER);
                if let Err(e) = std::fs::write(
                    &path,
                    b"The user chose to run this copy without installing it.\n",
                ) {
                    let text = format!(
                        "cannot write {}: {e}; the install card shows again at the next start",
                        path.display()
                    );
                    eprintln!("warning: {text}");
                    to_ui(Box::new(move || {
                        with_shell(|s| s.notices.push(Level::Error, Topic::Installation, text));
                        push_state();
                    }));
                }
            })
            .map_err(|e| format!("cannot keep the choice: {e}"))?;
    }
    Ok(())
}

/// Starts `program` once this process has exited (so that it finds the profile free),
/// detached: `/bin/sh` waits for this process's id, both passed as arguments, never
/// written into the script.
pub(super) fn start_after_exit(program: &std::path::Path, args: &[String]) -> Result<(), String> {
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"pid=$1; shift; while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done; exec "$0" "$@""#)
        .arg(program)
        .arg(std::process::id().to_string())
        .args(args)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot start {}: {e}", program.display()))
}

/// Starts the installed copy and quits this one.
fn open_installed(w: WindowId) -> Result<(), String> {
    let installed = with_shell(|s| s.installation.offer == Some(Step::Installed));
    if !installed {
        return Err("nothing was installed in this run".to_string());
    }
    start_after_exit(&Layout::system().browser(), &[])?;
    quit(w)
}

/// Quits and starts the installed copy again (a newer version was installed).
fn restart(w: WindowId) -> Result<(), String> {
    let (restart, layout) =
        with_shell(|s| (s.installation.restart, s.installation.launch.layout.clone()));
    if !restart {
        return Err("no newer version waits for a restart".to_string());
    }
    let layout = layout.unwrap_or_else(Layout::system);
    if layout.test {
        return Err(
            "this is a test installation (--test-installation): nothing is started".to_string(),
        );
    }
    start_after_exit(&layout.browser(), &[])?;
    quit(w)
}

type Job = Box<dyn FnOnce() + Send>;

wrap_task! {
    struct OnUi {
        job: Arc<Mutex<Option<Job>>>,
    }

    impl Task {
        fn execute(&self) {
            let job = self.job.lock().ok().and_then(|mut j| j.take());
            if let Some(job) = job {
                job();
            }
        }
    }
}

fn to_ui(job: Job) {
    let mut task = OnUi::new(Arc::new(Mutex::new(Some(job))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot hand the installation's result to the UI thread");
    }
}
