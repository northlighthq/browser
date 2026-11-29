//! Windows entry point of the browser.
//!
//! Chromium's sandbox on Windows is set up by CEF's prebuilt `bootstrap.exe`, installed
//! as `browser.exe`, before any of the browser's code runs; it then loads `browser.dll`
//! (this crate) and calls [`RunWinMain`]. Everything else is the `app` library, which
//! the Linux executable runs too (see `docs/adr/0004-windows-build-through-cef-bootstrap.md`).
#![cfg(windows)]

use std::ffi::{CStr, c_char, c_int, c_void};

/// The start of `cef_version_info_t` (`include/cef_version_info.h`) up to the sandbox
/// compatibility hash. The bootstrap's structure is longer; later fields are not read.
#[repr(C)]
struct VersionInfoPrefix {
    size: usize,
    versions: [c_int; 8],
    sandbox_compat_hash: [c_char; 17],
}

/// `cef_api_hash` entry for `CEF_SANDBOX_COMPAT_HASH` (see `cef_api_hash` in
/// `include/cef_api_hash.h`).
const SANDBOX_COMPAT_HASH_ENTRY: c_int = 3;

/// Called once by CEF's bootstrap executable, with the arguments declared in
/// `include/cef_sandbox_win.h`. Returns the process exit status.
///
/// # Safety
///
/// `instance` is the module handle of the process, `sandbox_info` the sandbox
/// information created by the bootstrap and `version_info` null or a valid
/// `cef_version_info_t` whose `size` covers the fields it holds.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn RunWinMain(
    instance: *mut c_void,
    _command_line: *const u16,
    _show: c_int,
    sandbox_info: *mut c_void,
    version_info: *const c_void,
) -> c_int {
    // SAFETY: forwarded under the caller's guarantee.
    let bootstrap = unsafe { bootstrap_sandbox_hash(version_info) };
    // SAFETY: the library returns a NUL-terminated string it owns for the process
    // lifetime, or null.
    let library = unsafe {
        let hash = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, SANDBOX_COMPAT_HASH_ENTRY);
        (!hash.is_null()).then(|| CStr::from_ptr(hash).to_string_lossy().into_owned())
    };
    // A bootstrap built for another libcef may not set up a sandbox that this one
    // can use; refuse instead of running with a sandbox that may not hold.
    if bootstrap.is_none() || bootstrap != library {
        eprintln!(
            "error: the sandbox of browser.exe ({}) does not match libcef.dll ({}); \
             reinstall the browser",
            bootstrap.as_deref().unwrap_or("unknown"),
            library.as_deref().unwrap_or("unknown")
        );
        return c_int::from(app::FAILURE);
    }

    let raw_args = match command_line() {
        Ok(args) => args,
        Err(e) => {
            eprintln!("error: {e}");
            return c_int::from(app::FAILURE);
        }
    };
    let main_args = cef::MainArgs {
        instance: cef::sys::HINSTANCE(instance.cast()),
    };
    c_int::from(app::run(raw_args, Some(main_args), sandbox_info.cast()))
}

/// The sandbox compatibility hash the bootstrap was built with, if it passed one.
///
/// # Safety
///
/// Same contract as `version_info` in [`RunWinMain`].
unsafe fn bootstrap_sandbox_hash(version_info: *const c_void) -> Option<String> {
    let info = version_info.cast::<VersionInfoPrefix>();
    if info.is_null() {
        return None;
    }
    // SAFETY: `size` is the first field of every version of the structure.
    let size = unsafe { (*info).size };
    if size < std::mem::size_of::<VersionInfoPrefix>() {
        return None;
    }
    // SAFETY: `size` says the structure holds the whole prefix.
    let hash = unsafe { &(*info).sandbox_compat_hash };
    let bytes: Vec<u8> = hash
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8(bytes).ok().filter(|h| !h.is_empty())
}

/// The command line split the way Chromium splits it (`CommandLineToArgvW` over
/// `GetCommandLineW()`), so that the startup checks see the switches Chromium will.
fn command_line() -> Result<Vec<String>, String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCommandLineW() -> *const u16;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn CommandLineToArgvW(command_line: *const u16, count: *mut c_int) -> *mut *mut u16;
    }

    let mut count: c_int = 0;
    // SAFETY: GetCommandLineW returns the process's command line, valid for the process
    // lifetime; `count` is a valid out pointer.
    let argv = unsafe { CommandLineToArgvW(GetCommandLineW(), &mut count) };
    if argv.is_null() {
        return Err(format!(
            "cannot read the command line: {}",
            std::io::Error::last_os_error()
        ));
    }
    let count = usize::try_from(count).unwrap_or(0);
    // An argument that is not valid UTF-16 is refused rather than converted lossily,
    // so the startup checks never see a different switch or path than Chromium.
    let args = (0..count)
        .map(|i| {
            // SAFETY: CommandLineToArgvW returns `count` NUL-terminated UTF-16 strings.
            let wide = unsafe {
                let arg = *argv.add(i);
                let len = (0..).take_while(|&j| *arg.add(j) != 0).count();
                std::slice::from_raw_parts(arg, len)
            };
            String::from_utf16(wide)
                .map_err(|_| format!("command-line argument {i} is not valid UTF-16"))
        })
        .collect();
    // SAFETY: the array was allocated by CommandLineToArgvW, which documents LocalFree.
    unsafe { LocalFree(argv.cast()) };
    args
}
