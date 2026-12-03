//! What a patched libcef adds to the CEF API for a browser's web contents: discarding
//! its page in place, loading it again, and whether it sounds now.
//!
//! CEF 158 has no API to discard a page while keeping its history: closing the browser
//! loses the back/forward list, the scroll position and the contents of forms. Chromium
//! itself can (`content::WebContents::Discard`): the page's documents go, and with them
//! its renderer process once that hosts nothing else, while the navigation entries and
//! their page state stay in the browser process; the page reloads from them when shown.
//! CEF also reports audio streams only to a handler that captures them, which mutes the
//! page, so a tab that plays sound normally cannot be seen to stop; Chromium knows
//! (`content::WebContents::IsCurrentlyAudible`).
//!
//! A libcef built with the project's patch (`patches/cef/discard-in-place.patch`, ADR
//! 0037) exports these as `cef_browser_host_*` functions taking a browser identifier.
//! They are looked up at run time, so the browser runs on a stock libcef too: the
//! lookups then return `None`, discarding closes the tab's browser as before, a tab
//! that started an audio stream counts as sounding until it navigates, and the browser
//! says so once on standard error.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod exports {
    use std::ffi::{CStr, c_void};
    use std::sync::OnceLock;

    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
    }

    /// The signature of every export: a browser identifier in, a status out.
    pub type ById = unsafe extern "C" fn(i32) -> i32;

    pub struct Exports {
        pub discard: Option<ById>,
        pub load_if_discarded: Option<ById>,
        pub audible: Option<ById>,
    }

    fn find(name: &CStr) -> Option<ById> {
        // SAFETY: a null handle is RTLD_DEFAULT (libcef is loaded at start as a
        // dependency of the executable) and the name is NUL-terminated.
        let found = unsafe { dlsym(std::ptr::null_mut(), name.as_ptr()) };
        if found.is_null() {
            return None;
        }
        // SAFETY: the patch defines these symbols as `int name(int)` with C linkage, the
        // ABI of `ById`; a symbol of the same name and another type would have to come
        // from a library other than the project's libcef.
        Some(unsafe { std::mem::transmute::<*mut c_void, ById>(found) })
    }

    pub fn get() -> &'static Exports {
        static EXPORTS: OnceLock<Exports> = OnceLock::new();
        EXPORTS.get_or_init(|| {
            let exports = Exports {
                discard: find(c"cef_browser_host_discard_contents"),
                load_if_discarded: find(c"cef_browser_host_load_if_discarded"),
                audible: find(c"cef_browser_host_is_currently_audible"),
            };
            // The patch adds all three; a library with only some is not the project's.
            if exports.discard.is_none()
                || exports.load_if_discarded.is_none()
                || exports.audible.is_none()
            {
                eprintln!(
                    "warning: this libcef lacks the browser's patch: discarded tabs lose their history, scroll position and form contents, and a tab that played audio counts as sounding until it navigates"
                );
                return Exports {
                    discard: None,
                    load_if_discarded: None,
                    audible: None,
                };
            }
            exports
        })
    }
}

/// Discards the page of browser `browser_id` in place; see the module docs. Returns
/// `None` without the patched libcef, `Some(false)` when the browser is unknown, its page
/// already discarded, Chromium's `WebContentsDiscard` feature disabled or the call not
/// made on the UI thread.
pub fn discard_in_place(browser_id: i32) -> Option<bool> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let discard = exports::get().discard?;
        // SAFETY: the export takes any integer and checks it and the thread itself.
        Some(unsafe { discard(browser_id) } == 1)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = browser_id;
        None
    }
}

/// Whether discarding in place is available (the patched libcef is loaded).
pub fn can_discard_in_place() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        exports::get().discard.is_some()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// Loads the page of browser `browser_id` from its navigation entry if it was discarded
/// in place, also while the browser stays hidden. `None` without the patched libcef, for
/// an unknown browser or off the UI thread; `Some(false)` when the page needed no load.
pub fn load_if_discarded(browser_id: i32) -> Option<bool> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let load = exports::get().load_if_discarded?;
        // SAFETY: the export takes any integer and checks it and the thread itself.
        match unsafe { load(browser_id) } {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = browser_id;
        None
    }
}

/// Whether browser `browser_id` sounds now (Chromium keeps it audible for a moment after
/// the sound stops). `None` without the patched libcef, for an unknown browser or off
/// the UI thread.
pub fn is_audible(browser_id: i32) -> Option<bool> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let audible = exports::get().audible?;
        // SAFETY: the export takes any integer and checks it and the thread itself.
        match unsafe { audible(browser_id) } {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = browser_id;
        None
    }
}

/// Whether `is_audible` can answer (the patched libcef is loaded).
pub fn can_tell_audible() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        exports::get().audible.is_some()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}
