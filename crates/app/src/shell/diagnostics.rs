//! Settings, Advanced, Diagnostics: gathers the facts of the diagnostics report
//! (`crate::diagnostics`, which decides what goes in) and hands its text to the UI page
//! that asked, which shows it before anything is copied.
//!
//! What the browser knows in memory is read on the UI thread. The system's files
//! (`/proc`, `/sys`, `os-release`) and loading libfido2 are left to a thread of its own,
//! since neither the UI thread nor the IO thread may wait on the disk.

use super::*;
use crate::diagnostics::{self as report, Build, Facts, Patches, Plugins, Run};

/// The report, for the page's preview. Sent in a message of its own, never in
/// `UiState`, which is pushed on every change.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiDiagnostics<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"diagnostics\""))]
    kind: &'static str,
    report: &'a str,
}

/// Gathers the report for window `w`, with the plugins' ids when `plugin_ids`.
pub(super) fn collect(w: WindowId, plugin_ids: bool) -> Result<(), String> {
    let (install, last_run, safe_mode) = with_shell(|s| {
        (
            s.installation.kind(),
            s.session_restore.last_run(),
            s.safe_mode,
        )
    });
    let build = Build {
        version: crate::updates::VERSION.to_string(),
        channel: crate::updates::CHANNEL_NAME.to_string(),
        commit: option_env!("BROWSER_COMMIT").map(str::to_string),
        cef: std::ffi::CStr::from_bytes_until_nul(cef::sys::CEF_VERSION).map_or_else(
            |_| "unknown".to_string(),
            |v| v.to_string_lossy().into_owned(),
        ),
        patches: Patches {
            discard_in_place: contents::can_discard_in_place(),
            blocked_popups: contents::reports_blocked_popups(),
            keyboard_lock_refused: contents::refuses_keyboard_lock(),
            webauthn_card: contents::reports_webauthn(),
        },
        install,
    };
    let run = Run {
        safe_mode,
        crash_loop: last_run.crash_loop,
        unclean_exit: last_run.unclean,
    };
    let plugins = plugins(plugin_ids);
    std::thread::Builder::new()
        .name("diagnostics".into())
        .spawn(move || {
            let facts = Facts {
                build,
                run,
                system: system(),
                plugins,
            };
            let text = report::report(&facts);
            let mut task = DiagnosticsTask::new(w, Arc::new(Mutex::new(Some(text))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot hand the diagnostics report to the UI thread");
            }
        })
        .map(|_| ())
        .map_err(|e| format!("cannot start the diagnostics thread: {e}"))
}

wrap_task! {
    struct DiagnosticsTask {
        window: WindowId,
        // Taken when the task runs.
        report: Arc<Mutex<Option<String>>>,
    }

    impl Task {
        fn execute(&self) {
            let report = self.report.lock().ok().and_then(|mut r| r.take());
            if let Some(report) = report {
                send_to_ui(
                    self.window,
                    &UiDiagnostics {
                        kind: "diagnostics",
                        report: &report,
                    },
                );
            }
        }
    }
}

/// The plugins with logic and the installed ones, as Settings lists them.
fn plugins(with_ids: bool) -> Plugins {
    let (list, _) = plugin_ui::plugins_for_ui();
    let installed = list.iter().filter(|p| p.installed).count();
    Plugins {
        installed,
        unpacked: list.len() - installed,
        failed: list.iter().filter(|p| p.state == "failed").count(),
        ids: with_ids.then(|| {
            list.iter()
                .map(|p| {
                    let id = report::clean(&p.id).unwrap_or_else(|| "(no id)".to_string());
                    (id, p.installed, p.state.to_string())
                })
                .collect()
        }),
    }
}

/// What the browser's features need of the system, read from its files and the
/// environment. Reads files: never call it on the UI or IO thread.
#[cfg(target_os = "linux")]
fn system() -> Result<report::System, String> {
    use crate::updates::install::{namespace_sandbox, read_sysctl};
    use std::path::Path;
    let read = |path: &str| std::fs::read_to_string(path).ok();
    let is_set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let text = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|value| report::clean(&value))
    };
    let exists = |path: &str| Path::new(path).try_exists().ok();
    let scope = match scope::current() {
        Some(scope) if scope.still_inside() => report::Scope::Own,
        Some(_) => report::Scope::Left,
        None => report::Scope::None,
    };
    Ok(report::System {
        kernel: read("/proc/sys/kernel/osrelease").and_then(|t| report::clean(&t)),
        distribution: read("/etc/os-release")
            .or_else(|| read("/usr/lib/os-release"))
            .and_then(|t| report::distribution(&t)),
        display: report::Display {
            session_type: text("XDG_SESSION_TYPE"),
            wayland: is_set("WAYLAND_DISPLAY"),
            x11: is_set("DISPLAY"),
            desktop: text("XDG_CURRENT_DESKTOP"),
            compositor: report::compositor(is_set),
        },
        gpus: gpus(),
        cgroup_v2: exists("/sys/fs/cgroup/cgroup.controllers"),
        scope,
        swap: read("/proc/swaps").map(|t| report::swaps(&t)),
        zswap: read("/sys/module/zswap/parameters/enabled").map(|t| t.trim() == "Y"),
        sandbox: report::Sandbox {
            setuid_helper: setuid_helper(),
            // The kernel's settings only: the probe that tries in a forked child is
            // for the start, before CEF's threads exist.
            user_namespaces: namespace_sandbox(read_sysctl, || true).map_err(|why| why.reason()),
        },
        tpm: exists("/dev/tpmrm0") == Some(true),
        fido2: fido2_loads(),
    })
}

#[cfg(not(target_os = "linux"))]
fn system() -> Result<report::System, String> {
    Err(format!("not collected on {}", std::env::consts::OS))
}

/// The vendors of the GPUs the kernel's DRM drivers know, sorted, without repeats.
#[cfg(target_os = "linux")]
fn gpus() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut vendors: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| {
            // `card0`, not its connectors (`card0-HDMI-A-1`).
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_prefix("card"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .filter_map(|e| std::fs::read_to_string(e.path().join("device/vendor")).ok())
        .filter_map(|text| report::gpu_vendor(&text))
        .collect();
    vendors.sort();
    vendors.dedup();
    vendors
}

/// Whether a root-owned, set-user-ID `chrome-sandbox` is beside the executable, as an
/// installation puts it (a build directory's copy belongs to the user).
#[cfg(target_os = "linux")]
fn setuid_helper() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("chrome-sandbox")))
        .and_then(|helper| std::fs::metadata(helper).ok())
        .is_some_and(|m| m.uid() == 0 && m.mode() & 0o4000 != 0)
}

/// Whether libfido2 loads, as the security key method loads it (`vault`'s
/// `libfido2.so.1`, through the same library search).
#[cfg(target_os = "linux")]
fn fido2_loads() -> bool {
    // SAFETY: the name is NUL-terminated; a handle that is not null is closed once and
    // nothing of the library is used. dlopen counts references, so a copy the vault
    // loaded stays loaded.
    unsafe {
        let handle = libc::dlopen(
            c"libfido2.so.1".as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_LOCAL,
        );
        if handle.is_null() {
            return false;
        }
        libc::dlclose(handle);
        true
    }
}
