//! Links to other programs (`mailto:`, `tel:`, `zoommtg:`): the navigation is cancelled
//! before it starts, so the page and what was typed into it stay, and the tab asks
//! whether to hand the address to the desktop's handler (`navigation::external`).
//!
//! A page can try such a link without a click: that is refused without asking, so a
//! page cannot pester the user into opening a program. Nothing is remembered: every
//! link asks again.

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
        Ok(origin) => (origin, external::check(url)),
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
/// from a thread of its own: the opener is a program to start and wait for. Failures
/// are printed.
pub(super) fn open_external(url: String) {
    let started = std::thread::Builder::new()
        .name("open-external".into())
        .spawn(move || {
            if let Err(e) = hand_over(&url) {
                eprintln!("error: {e}");
            }
        });
    if let Err(e) = started {
        eprintln!("error: cannot open the link in another program: cannot start a thread: {e}");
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
        let scheme = external::external_scheme(url).unwrap_or_default();
        Err(format!(
            "cannot open a {scheme}: link: ShellExecuteW failed with code {result}"
        ))
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn hand_over(_url: &str) -> Result<(), String> {
    Err(format!(
        "opening links in other programs is not supported on {}",
        std::env::consts::OS
    ))
}
