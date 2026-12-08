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
//!
//! Another patch (`patches/cef/blocked-popups.patch`, ADR 0040) exports
//! `cef_set_blocked_popup_reporter`: Chrome's pop-up blocker refuses a window a page
//! opens without a click before CEF asks the browser, and Alloy style has none of
//! Chrome's UI for it, so only the patch lets the browser say that one was blocked.
//! The patch's first version exported `cef_set_blocked_popup_callback` and called the
//! browser's function through a control-flow-integrity check (CFI) that official
//! builds trap on, so the first page that opened a pop-up without a click ended the
//! browser. The browser never looks that export up: on such a libcef pop-ups stay
//! blocked without a notice.
//!
//! A third patch (`patches/cef/keyboard-lock.patch`, ADR 0052) makes libcef refuse
//! every keyboard lock (`navigator.keyboard.lock()`), which a stock libcef grants
//! without asking; it exports `cef_keyboard_lock_refused` only so that the browser can
//! tell which libcef it runs on.
//!
//! A fourth patch (`patches/cef/webauthn-dialog.patch` with
//! `patches/chromium/webauthn-dialog-factory.patch`, ADR 0073) exports
//! `cef_set_webauthn_dialog_reporter` and `cef_webauthn_dialog_act`: with them the
//! browser draws WebAuthn requests itself instead of Chrome's dialog, which shows in
//! Chrome's style even in Alloy-style views.
//!
//! A fifth patch (`patches/cef/optional-components.patch` with
//! `patches/chromium/component-allowlist.patch`, ADR 0078) registers only the
//! components the browser lists in `--allowed-components` and loads a Widevine CDM
//! only with `--allow-widevine-cdm` and only once its Google signatures hold
//! (`security::widevine`). It exports `cef_component_allowlist_supported`, a marker,
//! and `cef_widevine_cdm_verdict`, what the CDM check decided in the browser process.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod exports {
    use std::ffi::{CStr, c_void};
    use std::sync::OnceLock;

    /// glibc's `Dl_info`, filled by `dladdr`.
    #[repr(C)]
    struct DlInfo {
        dli_fname: *const std::ffi::c_char,
        dli_fbase: *mut c_void,
        dli_sname: *const std::ffi::c_char,
        dli_saddr: *mut c_void,
    }

    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
        fn dladdr(address: *const c_void, info: *mut DlInfo) -> i32;
    }

    /// The base address of the loaded object that holds `address`, if any.
    fn object_of(address: *const c_void) -> Option<usize> {
        let mut info = DlInfo {
            dli_fname: std::ptr::null(),
            dli_fbase: std::ptr::null_mut(),
            dli_sname: std::ptr::null(),
            dli_saddr: std::ptr::null_mut(),
        };
        // SAFETY: `dladdr` only reads the address (any value is allowed) and writes the
        // four fields of `info`, which has glibc's `Dl_info` layout.
        let found = unsafe { dladdr(address, &mut info) };
        (found != 0 && !info.dli_fbase.is_null()).then_some(info.dli_fbase as usize)
    }

    /// The signature of every export: a browser identifier in, a status out.
    pub type ById = unsafe extern "C" fn(i32) -> i32;

    pub struct Exports {
        pub discard: Option<ById>,
        pub load_if_discarded: Option<ById>,
        pub audible: Option<ById>,
    }

    /// The function the patched libcef tells about a blocked pop-up: the opener's
    /// browser identifier, the target URL (valid during the call only), the
    /// `WindowOpenDisposition`, and the width and height asked for (0 when not given).
    pub type BlockedPopup = extern "C" fn(i32, *const std::ffi::c_char, i32, i32, i32);

    /// `cef_set_blocked_popup_reporter`.
    pub type SetBlockedPopup = unsafe extern "C" fn(Option<BlockedPopup>);

    /// The export `name` of the libcef the browser runs on. `dlsym` with
    /// `RTLD_DEFAULT` finds a name in any loaded object, a preloaded library or another
    /// dependency included, so the symbol counts only if it lies in the same object as
    /// `cef_initialize`, which the executable links; one found elsewhere is treated as
    /// missing.
    fn symbol(name: &CStr) -> Option<*mut c_void> {
        // SAFETY: a null handle is RTLD_DEFAULT (libcef is loaded at start as a
        // dependency of the executable) and the name is NUL-terminated.
        let found = unsafe { dlsym(std::ptr::null_mut(), name.as_ptr()) };
        if found.is_null() {
            return None;
        }
        let libcef = object_of(cef::sys::cef_initialize as *const c_void)?;
        (object_of(found) == Some(libcef)).then_some(found)
    }

    /// Whether the libcef has the keyboard lock patch: its marker export is there.
    pub fn refuses_keyboard_lock() -> bool {
        symbol(c"cef_keyboard_lock_refused").is_some()
    }

    /// Whether the libcef has the optional components patch: its marker export is
    /// there.
    pub fn chooses_components() -> bool {
        symbol(c"cef_component_allowlist_supported").is_some()
    }

    /// `cef_widevine_cdm_verdict`: what the patched libcef's CDM check decided in this
    /// process (`security::widevine::Verdict::code`).
    pub fn widevine_verdict() -> Option<i32> {
        let found = symbol(c"cef_widevine_cdm_verdict")?;
        // SAFETY: the patch defines the symbol as `int cef_widevine_cdm_verdict(void)`
        // with C linkage.
        let verdict = unsafe { std::mem::transmute::<*mut c_void, extern "C" fn() -> i32>(found) };
        Some(verdict())
    }

    /// `cef_set_blocked_popup_reporter`, when the libcef has the pop-up patch in the
    /// version that calls the browser outside the CFI check (module docs).
    pub fn set_blocked_popup() -> Option<SetBlockedPopup> {
        let found = symbol(c"cef_set_blocked_popup_reporter")?;
        // SAFETY: the patch defines the symbol as `void name(BlockedPopupCallback)` with
        // C linkage, where the callback is `void (*)(int, const char*, int, int, int)`:
        // the ABI of `SetBlockedPopup` (a nullable function pointer is `Option<fn>`).
        Some(unsafe { std::mem::transmute::<*mut c_void, SetBlockedPopup>(found) })
    }

    /// The function the patched libcef tells about a WebAuthn request's step: browser
    /// identifier, request identifier, step generation, and the step as JSON (valid
    /// during the call only) or null when the request needs no interface any more.
    pub type WebAuthnReport = extern "C" fn(i32, i32, i32, *const std::ffi::c_char);

    /// `cef_set_webauthn_dialog_reporter`.
    pub type SetWebAuthnReport = unsafe extern "C" fn(Option<WebAuthnReport>);

    /// `cef_webauthn_dialog_act`: request, generation, action, index, PIN and its
    /// confirmation (NUL-terminated UTF-8 or null); 1 when carried out.
    pub type WebAuthnAct = unsafe extern "C" fn(
        i32,
        i32,
        i32,
        i32,
        *const std::ffi::c_char,
        *const std::ffi::c_char,
    ) -> i32;

    /// Both WebAuthn exports, or neither: the patch adds them together.
    pub fn webauthn() -> Option<(SetWebAuthnReport, WebAuthnAct)> {
        let set = symbol(c"cef_set_webauthn_dialog_reporter")?;
        let act = symbol(c"cef_webauthn_dialog_act")?;
        // SAFETY: the patch defines `void cef_set_webauthn_dialog_reporter(Reporter)`,
        // where the reporter is `void (*)(int, int, int, const char*)`, and `int
        // cef_webauthn_dialog_act(int, int, int, int, const char*, const char*)`, with C
        // linkage: the ABIs of `SetWebAuthnReport` (a nullable function pointer is
        // `Option<fn>`) and `WebAuthnAct`.
        Some(unsafe {
            (
                std::mem::transmute::<*mut c_void, SetWebAuthnReport>(set),
                std::mem::transmute::<*mut c_void, WebAuthnAct>(act),
            )
        })
    }

    fn find(name: &CStr) -> Option<ById> {
        let found = symbol(name)?;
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

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn an_export_counts_only_from_the_libcef_the_executable_links() {
            // A name another loaded object exports does not count, though `dlsym` finds
            // it...
            // SAFETY: as in `symbol`.
            let anywhere = unsafe { dlsym(std::ptr::null_mut(), c"getpid".as_ptr()) };
            assert!(!anywhere.is_null());
            assert!(symbol(c"getpid").is_none());
            // ...while libcef's own functions do.
            assert!(symbol(c"cef_initialize").is_some());
            assert!(symbol(c"cef_shutdown").is_some());
        }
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

/// A pop-up Chrome's blocker refused because the page had no user gesture, as the
/// patched libcef reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedPopup {
    /// The opener's browser.
    pub browser_id: i32,
    /// Where the pop-up was to go (Chromium already turned `javascript:` and other
    /// addresses the page may not open into `about:blank`).
    pub url: String,
    /// How it was to open: a `WindowOpenDisposition` value.
    pub disposition: i32,
    /// The size the page asked for; 0 where it gave none.
    pub width: i32,
    pub height: i32,
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
static BLOCKED_POPUP_REPORT: std::sync::OnceLock<fn(BlockedPopup)> = std::sync::OnceLock::new();

#[cfg(all(target_os = "linux", target_env = "gnu"))]
extern "C" fn blocked_popup(
    browser_id: i32,
    url: *const std::ffi::c_char,
    disposition: i32,
    width: i32,
    height: i32,
) {
    let Some(report) = BLOCKED_POPUP_REPORT.get() else {
        return;
    };
    let url = if url.is_null() {
        String::new()
    } else {
        // SAFETY: the patch passes a NUL-terminated string that lives for the call
        // (`GURL::spec().c_str()`); it is copied here before the call returns.
        unsafe { std::ffi::CStr::from_ptr(url) }
            .to_string_lossy()
            .into_owned()
    };
    report(BlockedPopup {
        browser_id,
        url,
        disposition,
        width: width.max(0),
        height: height.max(0),
    });
}

/// Has the patched libcef tell `report` about every pop-up Chrome's blocker refuses,
/// on the UI thread while Chromium decides about the window (so `report` must not call
/// back into CEF; it posts a task). Returns `false` without the pop-up patch, or when a
/// report function was set before.
pub fn report_blocked_popups(report: fn(BlockedPopup)) -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let Some(set) = exports::set_blocked_popup() else {
            return false;
        };
        if BLOCKED_POPUP_REPORT.set(report).is_err() {
            return false;
        }
        // SAFETY: `blocked_popup` has the C signature the patch calls, never unwinds
        // (it only copies and calls `report`), and lives as long as the process.
        unsafe { set(Some(blocked_popup)) };
        true
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = report;
        false
    }
}

/// Whether blocked pop-ups are reported: the libcef has the pop-up patch and
/// [`report_blocked_popups`] handed it the report.
pub fn reports_blocked_popups() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        BLOCKED_POPUP_REPORT.get().is_some()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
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

/// Whether this libcef refuses every keyboard lock a page asks for (the keyboard lock
/// patch is loaded). Without it a page that was fullscreen and locked the keyboard
/// receives the browser's shortcuts until it unlocks or is left.
pub fn refuses_keyboard_lock() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        exports::refuses_keyboard_lock()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// Whether this libcef can limit Chromium's component updater to chosen components
/// and checks the Widevine CDM's signatures (the optional components patch is loaded).
/// Without it the browser keeps the updater off whenever a component is chosen
/// (`security::components::plan`).
pub fn chooses_components() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        exports::chooses_components()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// What the patched libcef's Widevine check decided at start, or `None` without the
/// patch or for a code the browser does not know (a newer patch).
pub fn widevine_verdict() -> Option<crate::security::widevine::Verdict> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        exports::widevine_verdict().and_then(crate::security::widevine::Verdict::from_code)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

/// A step of a WebAuthn request as the patched libcef reports it (ADR 0073).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAuthnReport {
    /// The browser whose page made the request.
    pub browser_id: i32,
    pub request: i32,
    /// Changes with every step; an action names the one it answers.
    pub generation: i32,
    /// The step as JSON (`security::webauthn::parse_step`), or `None` once the request
    /// needs no interface any more.
    pub state: Option<String>,
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
static WEBAUTHN: std::sync::OnceLock<(fn(WebAuthnReport), exports::WebAuthnAct)> =
    std::sync::OnceLock::new();

#[cfg(all(target_os = "linux", target_env = "gnu"))]
extern "C" fn webauthn_report(
    browser_id: i32,
    request: i32,
    generation: i32,
    state: *const std::ffi::c_char,
) {
    let Some((report, _)) = WEBAUTHN.get() else {
        return;
    };
    let state = (!state.is_null()).then(|| {
        // SAFETY: the patch passes a NUL-terminated string that lives for the call (the
        // JSON it just wrote); it is copied here before the call returns.
        unsafe { std::ffi::CStr::from_ptr(state) }
            .to_string_lossy()
            .into_owned()
    });
    report(WebAuthnReport {
        browser_id,
        request,
        generation,
        state,
    });
}

/// Has the patched libcef hand every WebAuthn request of the browser's pages to
/// `report` instead of showing Chrome's dialog. `report` runs on the UI thread inside
/// Chromium's request code, so it must not call back into CEF (it posts a task).
/// Returns `false` without the WebAuthn patch, or when a report function was set before.
pub fn report_webauthn(report: fn(WebAuthnReport)) -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let Some((set, act)) = exports::webauthn() else {
            return false;
        };
        if WEBAUTHN.set((report, act)).is_err() {
            return false;
        }
        // SAFETY: `webauthn_report` has the C signature the patch calls, never unwinds
        // (it only copies and calls `report`), and lives as long as the process; the
        // call is made on the UI thread, as the export requires.
        unsafe { set(Some(webauthn_report)) };
        true
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = report;
        false
    }
}

/// Whether WebAuthn requests are drawn by the browser ([`report_webauthn`] succeeded).
pub fn reports_webauthn() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        WEBAUTHN.get().is_some()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// Answers step `generation` of WebAuthn request `request` with `action` and `index`
/// (`security::webauthn::Action::code`), and for a PIN its text and confirmation.
/// Returns whether libcef carried it out (it refuses a stale step or an action that
/// does not fit). Call on the UI thread, never from inside a report.
pub fn webauthn_act(
    request: i32,
    generation: i32,
    (action, index): (i32, i32),
    pin: Option<&std::ffi::CStr>,
    confirmation: Option<&std::ffi::CStr>,
) -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let Some((_, act)) = WEBAUTHN.get() else {
            return false;
        };
        let ptr = |s: Option<&std::ffi::CStr>| s.map_or(std::ptr::null(), |s| s.as_ptr());
        // SAFETY: the export checks every integer itself and only reads the strings,
        // which are NUL-terminated and outlive the call (or null).
        unsafe {
            act(
                request,
                generation,
                action,
                index,
                ptr(pin),
                ptr(confirmation),
            ) == 1
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = (request, generation, action, index, pin, confirmation);
        false
    }
}
