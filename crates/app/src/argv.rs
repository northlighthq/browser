//! The process's original argument vector, handed to CEF.
//!
//! Chromium names its processes by rewriting the memory that holds the original
//! `argv` and environment (`setproctitle`, `base/process/set_process_title.cc`), so a
//! renderer forked from the zygote shows up in `/proc/<pid>/cmdline` as
//! `--type=renderer ... --renderer-client-id=<n>`. The `cef` crate's `Args` hands CEF a
//! copy of the arguments, which leaves every zygote child with the zygote's command
//! line. The browser process reads the renderer's client id from that title to tell
//! which renderer hosts which tab.
//!
//! glibc passes `argc`, `argv` and `envp` to every `.init_array` function before
//! `main`, which is how the pointers are captured.

use cef::MainArgs;
use std::ffi::c_char;
use std::sync::atomic::{AtomicI32, AtomicPtr, Ordering};

static ARGC: AtomicI32 = AtomicI32::new(0);
static ARGV: AtomicPtr<*mut c_char> = AtomicPtr::new(std::ptr::null_mut());

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[used]
#[unsafe(link_section = ".init_array")]
static CAPTURE: extern "C" fn(i32, *mut *mut c_char, *mut *mut c_char) = capture;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
extern "C" fn capture(argc: i32, argv: *mut *mut c_char, _envp: *mut *mut c_char) {
    ARGC.store(argc, Ordering::Relaxed);
    ARGV.store(argv, Ordering::Relaxed);
}

/// The original `argc`/`argv` for CEF, or `None` where they could not be captured.
///
/// Chromium may overwrite the argument strings afterwards, so `std::env::args()` must
/// be read before CEF starts (`main` does so first).
pub fn original() -> Option<MainArgs> {
    let argv = ARGV.load(Ordering::Relaxed);
    let argc = ARGC.load(Ordering::Relaxed);
    (!argv.is_null() && argc > 0).then_some(MainArgs { argc, argv })
}
