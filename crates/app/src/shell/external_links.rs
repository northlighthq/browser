//! Links to other programs (`mailto:`, `tel:`, `zoommtg:`): the navigation is cancelled
//! before it starts, so the page and what was typed into it stay, and the tab asks
//! whether to hand the address to the desktop's handler (`navigation::external`).
//!
//! A page can try such a link without a click: that is refused without asking, so a
//! page cannot pester the user into opening a program. No answer is remembered: every
//! link asks again. Which schemes are asked about and which are refused is a setting
//! (Settings › Advanced › Links to other programs, also shown on Settings › Chromium;
//! ADR 0080), kept as the user's changes to the defaults.

use super::*;
use crate::navigation::external;

/// Called for a navigation of tab `tab`'s frame to external address `url`, after the
/// navigation was cancelled. `asker` is who asks (`external::asking_origin`: the
/// navigating frame's origin, or why that frame is not asked about) and `page` the
/// tab's page address, which names a refusal of a frame. With the user's click it
/// asks; without one, for a frame that is not asked about, or for a scheme that is
/// never opened, it says why nothing happens.
pub(super) fn external_link(
    tab: TabId,
    asker: Result<String, external::Refusal>,
    page: &str,
    url: &str,
    clicked: bool,
) {
    if !clicked {
        eprintln!(
            "warning: a page tried to open a link to another program without a click; refused"
        );
        return;
    }
    let (origin, checked) = match asker {
        Ok(origin) => (
            origin,
            external::check(url, &with_shell(|s| s.external_schemes.clone())),
        ),
        Err(refusal) => (external::shown_origin(page), Err(refusal)),
    };
    let (kind, message, reply) = match checked {
        Ok(()) => (
            PromptKind::External,
            format!(
                "wants to open {} in another program.",
                external::describe(url)
            ),
            PromptReply::External(url.to_string()),
        ),
        Err(refusal) => (
            PromptKind::ExternalRefused,
            format!("{refusal}."),
            PromptReply::ExternalRefused,
        ),
    };
    // A page that clicks the same link again replaces the question instead of queuing more.
    drop_prompts(|p| {
        p.tab == tab && matches!(p.kind, PromptKind::External | PromptKind::ExternalRefused)
    });
    queue_prompt(tab, kind, origin, message, String::new(), reply);
}

/// Hands `url`, which the user agreed to open, to the desktop's handler for its scheme,
/// from a thread of its own: the opener is a program to start and wait for. Checked
/// again first, in case the setting changed while the question waited. Failures are
/// printed and shown in the window.
pub(super) fn open_external(url: String) {
    if let Err(refusal) = external::check(&url, &with_shell(|s| s.external_schemes.clone())) {
        link_not_opened(format!("{refusal}."));
        return;
    }
    let started = std::thread::Builder::new()
        .name("open-external".into())
        .spawn(move || {
            if let Err(e) = hand_over(&url) {
                eprintln!("error: {e}");
                let mut task = LinkNotOpenedTask::new(format!("Cannot open the link: {e}."));
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot post a failed link to the UI thread");
                }
            }
        });
    if let Err(e) = started {
        eprintln!("error: cannot open the link in another program: cannot start a thread: {e}");
    }
}

/// Says in the window that a link was not opened, and why (`text`). Runs on the UI
/// thread.
pub(super) fn link_not_opened(text: String) {
    with_shell(|s| s.notices.push(Level::Error, Topic::Links, text));
    push_state();
}

wrap_task! {
    struct LinkNotOpenedTask {
        text: String,
    }

    impl Task {
        fn execute(&self) {
            link_not_opened(self.text.clone());
        }
    }
}

/// Sets the policy for links to `scheme` (`None`: back to the default). Only a policy
/// that differs from the default is kept (`external::set`).
pub(super) fn set_external_scheme(
    scheme: &str,
    policy: Option<external::SchemePolicy>,
) -> Result<(), String> {
    with_shell(|s| external::set(&mut s.external_schemes, scheme, policy))?;
    push_state();
    save_settings();
    Ok(())
}

/// Settings › Advanced › Links to other programs (and its section on Settings ›
/// Chromium), as the UI shows it: sent only while the settings are open.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiExternalSchemes {
    /// The schemes refused by default, with the reason.
    refused_by_default: &'static [external::RefusedScheme],
    /// The user's changes to the defaults.
    overrides: external::Overrides,
}

pub(super) fn ui_external_schemes(s: &Shell) -> UiExternalSchemes {
    UiExternalSchemes {
        refused_by_default: external::REFUSED,
        overrides: s.external_schemes.clone(),
    }
}

/// Runs `xdg-open` with the address and waits for it to exit. `navigation::external`
/// checked it: an external scheme, no spaces or control characters, so it is one
/// argument that cannot be read as an option.
#[cfg(target_os = "linux")]
fn hand_over(url: &str) -> Result<(), String> {
    let scheme = external::external_scheme(url).unwrap_or_default();
    std::process::Command::new("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("cannot open a {scheme}: link with xdg-open: {e}"))
        .and_then(|status| match status.success() {
            true => Ok(()),
            false => Err(format!(
                "cannot open a {scheme}: link: xdg-open {status} (is a program set for {scheme}: links?)"
            )),
        })
}

/// Hands the address to the program Windows has for its scheme (`ShellExecuteW` with
/// "open"). Explorer is not used: given an address it does not understand as a path, it
/// opens the Documents folder instead. With no program for the scheme, Windows offers
/// to find one itself.
#[cfg(windows)]
fn hand_over(url: &str) -> Result<(), String> {
    use std::ffi::c_void;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    /// `SW_SHOWNORMAL`.
    const SHOW_NORMAL: i32 = 1;
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let scheme = external::external_scheme(url).unwrap_or_default();
    if !url_protocol(&scheme)? {
        return Err(format!(
            "no program is set for {scheme}: links (HKEY_CLASSES_ROOT\\{scheme} has no \"URL Protocol\" value)"
        ));
    }
    let operation = wide("open");
    let file = wide(url);
    // SAFETY: both strings are NUL-terminated UTF-16 buffers that outlive the call; the
    // window, parameters and directory may be null, as ShellExecuteW documents.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SHOW_NORMAL,
        )
    };
    // Values above 32 mean success; lower ones are error codes.
    if result > 32 {
        Ok(())
    } else {
        Err(format!(
            "cannot open a {scheme}: link: ShellExecuteW failed with code {result}"
        ))
    }
}

/// Whether `HKEY_CLASSES_ROOT\<scheme>` is a URL scheme's key: Windows treats a key as
/// an Internet scheme only if it holds a `URL Protocol` value, while `ShellExecuteW`
/// opens any key, file types (`exefile`) included. Chromium checks the same before it
/// names a program for a scheme (`IsValidCustomScheme`,
/// `chrome/browser/shell_integration_win.cc`). Fails when the registry cannot be read
/// for another reason.
#[cfg(windows)]
fn url_protocol(scheme: &str) -> Result<bool, String> {
    use std::ffi::c_void;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            key: isize,
            sub_key: *const u16,
            options: u32,
            desired: u32,
            result: *mut isize,
        ) -> u32;
        fn RegQueryValueExW(
            key: isize,
            value_name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut c_void,
            data_len: *mut u32,
        ) -> u32;
        fn RegCloseKey(key: isize) -> u32;
    }
    /// `HKEY_CLASSES_ROOT`, a predefined key (`(HKEY)0x80000000`).
    const CLASSES_ROOT: isize = 0x8000_0000_u32 as i32 as isize;
    /// `KEY_QUERY_VALUE`.
    const QUERY_VALUE: u32 = 0x0001;
    const SUCCESS: u32 = 0;
    /// `ERROR_FILE_NOT_FOUND`: no such key or value.
    const NOT_FOUND: u32 = 2;
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let name = wide(scheme);
    let mut key: isize = 0;
    // SAFETY: `name` is a NUL-terminated UTF-16 buffer that outlives the call, and `key`
    // is a valid place for the opened key's handle.
    let opened = unsafe { RegOpenKeyExW(CLASSES_ROOT, name.as_ptr(), 0, QUERY_VALUE, &mut key) };
    match opened {
        SUCCESS => {}
        NOT_FOUND => return Ok(false),
        code => {
            return Err(format!(
                "cannot read HKEY_CLASSES_ROOT\\{scheme}: error {code}"
            ));
        }
    }
    let value = wide("URL Protocol");
    // SAFETY: `key` was opened above and is closed below; `value` is NUL-terminated and
    // outlives the call; the type, data and length may be null when only the value's
    // existence is asked, as RegQueryValueExW documents.
    let queried = unsafe {
        RegQueryValueExW(
            key,
            value.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    // SAFETY: `key` is the handle opened above, closed once.
    unsafe { RegCloseKey(key) };
    match queried {
        SUCCESS => Ok(true),
        NOT_FOUND => Ok(false),
        code => Err(format!(
            "cannot read HKEY_CLASSES_ROOT\\{scheme}\\URL Protocol: error {code}"
        )),
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn hand_over(_url: &str) -> Result<(), String> {
    Err(format!(
        "opening links in other programs is not supported on {}",
        std::env::consts::OS
    ))
}
