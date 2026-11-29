//! Browser entry point. The same executable runs the browser process and all
//! CEF subprocesses (renderer, GPU, utility); `--type=` tells them apart.

mod app;
mod argv;
mod commands;
mod corners;
mod downloads;
mod error_page;
mod governor;
mod guard;
mod heap;
mod history;
mod icon;
mod memstat;
mod omnibox;
mod profile;
mod prompts;
mod scope;
mod settings;
mod shell;
mod shield;
mod tabs;
mod tuning;
mod zoom;

use cef::{args::Args, *};
use std::process::ExitCode;

// libcef replaces close() and finds libc's version with dlsym(RTLD_NEXT, "close"),
// which only works when libcef precedes libc in the executable's library order. Any
// dependency on the `libc` crate puts `-lc` early on the link line; naming libcef in
// the top-level crate puts `-lcef` first. Without this the browser aborts at startup
// with "close symbol missing".
#[cfg(target_os = "linux")]
#[link(name = "cef")]
unsafe extern "C" {}

const DEFAULT_START_URL: &str = "about:blank";

/// Where `cargo test` writes the UI page's TypeScript types, relative to `bindings/` in
/// this crate.
#[cfg(test)]
const UI_BINDINGS: &str = "../ui/src/bindings/";

fn main() -> ExitCode {
    // Before anything allocates much, in every process type (see `heap`).
    heap::configure();
    let raw_args: Vec<String> = std::env::args().collect();
    let switches = guard::parse_switches(raw_args.iter().skip(1));
    let is_browser_process = !guard::is_subprocess(&switches);

    // Resolve the profile and run startup checks before CEF touches anything.
    let paths = if is_browser_process {
        match browser_process_preflight(&switches) {
            Ok(paths) => Some(paths),
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    // CEF gets the original argument memory so that Chromium can set process titles
    // (see `argv`); `args` stays alive as the fallback's storage.
    let args = Args::new();
    let main_args = argv::original().unwrap_or_else(|| {
        if is_browser_process {
            eprintln!("warning: the original arguments are unavailable; renderers cannot be matched to tabs");
        }
        args.as_main_args().clone()
    });
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let policy = match memory_policy(&switches) {
        Ok(policy) => policy,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    // Subprocesses never use the data directory; they get an empty path.
    let data_dir = paths.as_ref().map(|p| p.root.clone()).unwrap_or_default();
    // Read before CEF starts, so no CEF thread waits on the disk.
    let settings = match paths
        .as_ref()
        .map(|p| settings::load(&settings::path(&p.root)))
    {
        Some(Err(e)) => {
            eprintln!("warning: {e}; using the default interface settings");
            settings::Settings::default()
        }
        Some(Ok(s)) => s,
        None => settings::Settings::default(),
    };
    let mut app = app::BrowserApp::new(start_url(&raw_args), policy, data_dir, settings);

    // Subprocesses run to completion here; the browser process gets -1.
    let code = execute_process(Some(&main_args), Some(&mut app), std::ptr::null_mut());
    if code >= 0 {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    let Some(paths) = paths else {
        eprintln!("error: CEF treated a subprocess as the browser process");
        return ExitCode::FAILURE;
    };

    // Before CEF starts its zygotes, so that every browser process stays in a cgroup
    // tree the browser owns (see `scope`).
    #[cfg(target_os = "linux")]
    if let Err(e) = scope::enter() {
        eprintln!(
            "warning: {e}; memory compression only reaches cgroups that hold nothing but browser processes"
        );
    }

    let settings = Settings {
        // The sandbox must stay on: never weaken Chromium's protections.
        no_sandbox: 0,
        remote_debugging_port: 0,
        root_cache_path: CefString::from(paths.root.to_string_lossy().as_ref()),
        cache_path: CefString::from(paths.cache.to_string_lossy().as_ref()),
        ..Default::default()
    };

    if initialize(
        Some(&main_args),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    ) != 1
    {
        eprintln!("error: CEF failed to initialize (see the CEF log for details)");
        return ExitCode::FAILURE;
    }
    run_message_loop();
    shutdown();
    ExitCode::SUCCESS
}

/// Profile resolution and startup checks for the browser process.
fn browser_process_preflight(switches: &[guard::Switch]) -> Result<profile::ProfilePaths, String> {
    let env = |k: &str| std::env::var(k).ok();
    let real = profile::resolve(env).map_err(|e| format!("error: {e}"))?;
    guard::check_switches(switches, &real.root).map_err(|e| format!("error: {e}"))?;

    // CEF takes its profile location from Settings, not from --user-data-dir, so a
    // throwaway directory must be applied explicitly; otherwise switches allowed for
    // the throwaway profile would run against the real one.
    let paths = match guard::user_data_dir(switches) {
        Some(dir) => {
            // CEF requires absolute cache paths.
            let dir = std::path::absolute(&dir)
                .map_err(|e| format!("error: invalid --user-data-dir {}: {e}", dir.display()))?;
            profile::ProfilePaths {
                cache: dir.join("profile"),
                root: dir,
            }
        }
        None => real,
    };

    let injected = guard::injection_env_vars(env);
    if !injected.is_empty() {
        // No secrets store exists yet, so this is a loud warning rather than a reduced mode.
        eprintln!(
            "warning: {} is set; another program may be injecting code into the browser",
            injected.join(", ")
        );
    }
    std::fs::create_dir_all(&paths.cache).map_err(|e| {
        format!(
            "error: cannot create profile directory {}: {e}",
            paths.cache.display()
        )
    })?;
    Ok(paths)
}

/// Tab governor policy, with the memory budget from `--memory-budget-mb=<MiB>`.
fn memory_policy(switches: &[guard::Switch]) -> Result<governor::Policy, String> {
    let mut policy = governor::Policy::default();
    if let Some(switch) = switches.iter().rev().find(|s| s.name == "memory-budget-mb") {
        let value = switch.value.as_deref().unwrap_or("");
        let mib: u64 = value.parse().ok().filter(|&m| m >= 128).ok_or_else(|| {
            format!("invalid --memory-budget-mb={value:?}: expected a number of MiB >= 128")
        })?;
        policy.budget_bytes = mib * 1024 * 1024;
    }
    Ok(policy)
}

/// First positional argument (a URL from a launcher or `xdg-open`), else the default.
fn start_url(raw_args: &[String]) -> String {
    raw_args
        .iter()
        .skip(1)
        .take_while(|a| a.as_str() != "--")
        .find(|a| !a.starts_with('-'))
        .or_else(|| raw_args.iter().skip_while(|a| a.as_str() != "--").nth(1))
        .cloned()
        .unwrap_or_else(|| DEFAULT_START_URL.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn start_url_takes_first_positional() {
        assert_eq!(
            start_url(&args(&["browser", "--x", "https://a.b", "https://c.d"])),
            "https://a.b"
        );
    }

    #[test]
    fn start_url_after_double_dash() {
        assert_eq!(
            start_url(&args(&["browser", "--", "-weird-but-a-url"])),
            "-weird-but-a-url"
        );
    }

    #[test]
    fn memory_budget_switch() {
        let p = memory_policy(&guard::parse_switches(["--memory-budget-mb=512"])).unwrap();
        assert_eq!(p.budget_bytes, 512 * 1024 * 1024);
        let p = memory_policy(&guard::parse_switches(["--x"])).unwrap();
        assert_eq!(p, governor::Policy::default());
        assert!(memory_policy(&guard::parse_switches(["--memory-budget-mb=abc"])).is_err());
        assert!(memory_policy(&guard::parse_switches(["--memory-budget-mb=64"])).is_err());
        assert!(memory_policy(&guard::parse_switches(["--memory-budget-mb"])).is_err());
    }

    #[test]
    fn start_url_defaults() {
        assert_eq!(start_url(&args(&["browser", "--x=1"])), DEFAULT_START_URL);
    }
}
