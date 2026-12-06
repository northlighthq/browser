//! Browser entry point on Linux. The same executable runs the browser process and all
//! CEF subprocesses (renderer, GPU, utility); `--type=` tells them apart.
//!
//! What stays here, and not in the library, only works from the executable: the capture
//! of the original `argv` and the link order of libcef.

#[cfg(not(windows))]
mod argv;

use std::process::ExitCode;

// libcef replaces close() and finds libc's version with dlsym(RTLD_NEXT, "close"),
// which only works when libcef precedes libc in the executable's library order. Any
// dependency on the `libc` crate puts `-lc` early on the link line; naming libcef in
// the top-level crate puts `-lcef` first. Without this the browser aborts at startup
// with "close symbol missing".
#[cfg(target_os = "linux")]
#[link(name = "cef")]
unsafe extern "C" {}

#[cfg(not(windows))]
fn main() -> ExitCode {
    // Before anything allocates much, in every process type (see `heap`).
    app::configure_heap();
    let raw_args: Vec<String> = std::env::args().collect();
    // The file chooser's helper, which the browser starts with exactly this command
    // line: never CEF, nor any of the browser's startup.
    #[cfg(target_os = "linux")]
    if app::is_portal_helper(&raw_args) {
        return ExitCode::from(app::run_portal_helper());
    }
    // CEF gets the original argument memory so that Chromium can set process titles
    // (see `argv`).
    ExitCode::from(app::run(raw_args, argv::original(), std::ptr::null_mut()))
}

/// On Windows Chromium's sandbox is set up by CEF's bootstrap executable, which loads
/// the browser as a DLL; started directly, the browser would run unsandboxed.
#[cfg(windows)]
fn main() -> ExitCode {
    eprintln!(
        "error: on Windows the browser starts through CEF's bootstrap executable, \
         which loads browser.dll with Chromium's sandbox; this executable is not it"
    );
    ExitCode::FAILURE
}
