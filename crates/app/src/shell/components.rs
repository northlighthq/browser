//! Settings, Privacy, "Chromium components": what this start applied of the user's
//! component choices (`security::components`), what the Widevine check decided
//! (`security::widevine`), and the restart that applies a change.
//!
//! Chromium reads the choices only at start, from switches, so the page compares the
//! choices with the ones this start was given to say what waits for a restart. With the
//! patched libcef the CDM check runs inside libcef; its verdict is read once on a
//! worker thread after start (the export may read the CDM from disk), and a refused CDM
//! is said in the window. On a stock libcef the browser's own check ran before CEF
//! started and its finding arrives with `Launch`.

use super::*;
use crate::security::components::Components;
use crate::security::widevine::Verdict;

/// What the start applied, on the UI thread.
#[derive(Default)]
pub(super) struct ComponentsState {
    /// The libcef has the optional components patch (`contents::chooses_components`).
    patched: bool,
    /// The choices this start's switches carried.
    started_with: Components,
    /// Why the choices could not be applied (a stock libcef).
    refused: Option<&'static str>,
    /// What the patched libcef's CDM check decided; `None` until it is read, and on a
    /// stock libcef.
    widevine: Option<Verdict>,
    /// The switches to start the browser again with (`restart_args`).
    restart_args: Vec<String>,
}

/// What the start found and chose, from the preflight (`Launch::components`).
#[derive(Debug, Clone, Default)]
pub struct ComponentsLaunch {
    pub patched: bool,
    pub started_with: Components,
    pub refused: Option<&'static str>,
    /// The stock-libcef tripwire's notice for the window (`widevine::check_profile`).
    pub notice: Option<String>,
    /// This start's switches without the addresses it opened (`restart_args`).
    pub restart_args: Vec<String>,
}

/// The state Settings shows.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiComponents {
    /// The choices can be applied (the patched libcef).
    patched: bool,
    /// Why they cannot, when not.
    refused: Option<&'static str>,
    /// The choices this start applied: a choice that differs waits for a restart.
    started_with: Components,
    /// What this start did with Widevine: `off`, `loaded`, `missing` (none installed
    /// yet), `refused`, or `unknown` (not read yet, or a stock libcef).
    widevine: &'static str,
    /// Why the CDM was refused, when it was.
    widevine_reason: Option<&'static str>,
}

impl ComponentsState {
    pub(super) fn ui(&self) -> UiComponents {
        let (widevine, widevine_reason) = match self.widevine {
            None => ("unknown", None),
            Some(Verdict::Off) => ("off", None),
            Some(Verdict::Loaded) => ("loaded", None),
            Some(Verdict::Missing) => ("missing", None),
            Some(v) => ("refused", Some(v.reason())),
        };
        UiComponents {
            patched: self.patched,
            refused: self.refused,
            started_with: self.started_with,
            widevine,
            widevine_reason,
        }
    }
}

/// The arguments to start the browser again with: this start's switches up to a `--`
/// separator, without the addresses it opened (which would open again) and without
/// the program's name.
pub fn restart_args(raw_args: &[String]) -> Vec<String> {
    raw_args
        .iter()
        .skip(1)
        .take_while(|a| a.as_str() != "--")
        .filter(|a| a.starts_with("--"))
        .cloned()
        .collect()
}

/// Takes what the preflight found; shows the tripwire's notice and, on the patched
/// libcef, reads the CDM check's verdict on a worker thread.
pub(super) fn start(launch: ComponentsLaunch) {
    let ComponentsLaunch {
        patched,
        started_with,
        refused,
        notice,
        restart_args,
    } = launch;
    with_shell(|s| {
        s.components = ComponentsState {
            patched,
            started_with,
            refused,
            widevine: None,
            restart_args,
        }
    });
    if let Some(notice) = notice {
        protection_notice(&notice);
    }
    if !patched {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("widevine-verdict".into())
        .spawn(|| {
            let verdict = contents::widevine_verdict();
            let mut task = VerdictTask::new(Arc::new(Mutex::new(verdict)));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot hand the Widevine check's verdict to the UI thread");
            }
        });
    if let Err(e) = spawned {
        eprintln!("error: cannot start the thread that reads the Widevine check's verdict: {e}");
    }
}

wrap_task! {
    struct VerdictTask {
        verdict: Arc<Mutex<Option<Verdict>>>,
    }

    impl Task {
        fn execute(&self) {
            let verdict = self.verdict.lock().ok().and_then(|v| *v);
            let Some(verdict) = verdict else {
                eprintln!("warning: this libcef's Widevine check gave a verdict the browser does not know");
                return;
            };
            with_shell(|s| s.components.widevine = Some(verdict));
            if verdict.refused() {
                let text = format!(
                    "The Widevine module in this profile was not loaded because {}. Protected video will not play; something other than the browser may have changed the profile",
                    verdict.reason()
                );
                eprintln!("warning: {text}");
                protection_notice(&format!("{text}."));
            }
            push_state();
        }
    }
}

/// The program that starts this browser again: the AppImage file when the executable
/// runs from an AppImage (whose mount at `APPDIR` goes away when this process exits),
/// otherwise the executable itself.
fn restart_program(
    exe: std::path::PathBuf,
    appimage: Option<&std::ffi::OsStr>,
    appdir: Option<&std::ffi::OsStr>,
) -> std::path::PathBuf {
    match (
        crate::updates::install_kind(&exe, appimage, appdir),
        appimage,
    ) {
        (crate::updates::InstallKind::AppImage, Some(image)) => image.into(),
        _ => exe,
    }
}

/// Quits and starts the browser again with this start's switches (Settings, Privacy).
pub(super) fn restart(w: WindowId) -> Result<(), String> {
    let args = with_shell(|s| s.components.restart_args.clone());
    let exe =
        std::env::current_exe().map_err(|e| format!("cannot find the browser's program: {e}"))?;
    let program = restart_program(
        exe,
        std::env::var_os("APPIMAGE").as_deref(),
        std::env::var_os("APPDIR").as_deref(),
    );
    installation::start_after_exit(&program, &args)?;
    quit(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_restart_keeps_the_switches_and_drops_the_addresses() {
        let raw = args(&[
            "/opt/browser/browser",
            "--user-data-dir=/tmp/p",
            "https://example.org/?q=1",
            "--ozone-platform=x11",
            "about:blank",
        ]);
        assert_eq!(
            restart_args(&raw),
            args(&["--user-data-dir=/tmp/p", "--ozone-platform=x11"])
        );
    }

    #[test]
    fn a_restart_keeps_nothing_after_a_separator() {
        let raw = args(&["browser", "--a", "--", "--looks-like-a-switch", "x"]);
        assert_eq!(restart_args(&raw), args(&["--a"]));
        assert!(restart_args(&args(&["browser"])).is_empty());
        assert!(restart_args(&[]).is_empty());
    }

    #[test]
    fn a_restart_from_an_appimage_starts_the_appimage_file() {
        use std::ffi::OsStr;
        use std::path::PathBuf;
        let exe = PathBuf::from("/tmp/.mount_nyzuriAb12/usr/lib/nyzuri/browser");
        let image = OsStr::new("/home/u/Applications/Nyzuri.AppImage");
        let dir = OsStr::new("/tmp/.mount_nyzuriAb12");
        assert_eq!(
            restart_program(exe.clone(), Some(image), Some(dir)),
            PathBuf::from("/home/u/Applications/Nyzuri.AppImage")
        );
        // Not inside APPDIR, or no AppImage: the executable itself.
        let system = PathBuf::from("/opt/nyzuri-browser/browser");
        assert_eq!(
            restart_program(system.clone(), Some(image), Some(dir)),
            system
        );
        assert_eq!(restart_program(exe.clone(), None, Some(dir)), exe);
        assert_eq!(restart_program(exe.clone(), Some(image), None), exe);
    }

    #[test]
    fn every_refused_verdict_has_a_reason_and_shows_as_refused() {
        for code in 0..8 {
            let Some(v) = Verdict::from_code(code) else {
                continue;
            };
            let state = ComponentsState {
                widevine: Some(v),
                ..Default::default()
            };
            let ui = state.ui();
            assert_eq!(ui.widevine == "refused", v.refused(), "{v:?}");
            assert_eq!(ui.widevine_reason.is_some(), v.refused(), "{v:?}");
        }
        assert_eq!(ComponentsState::default().ui().widevine, "unknown");
    }
}
