//! Links to other programs (`mailto:`, `tel:`, `zoommtg:`): the navigation is cancelled
//! before it starts, so the page and what was typed into it stay, and the tab asks
//! whether to hand the address to the desktop's handler (`navigation::external`).
//!
//! A page can try such a link without a click: that is refused without asking, so a
//! page cannot pester the user into opening a program. Nothing is remembered: every
//! link asks again.

use super::*;
use crate::navigation::external;

/// Called for a navigation of tab `tab`'s frame to external address `url`, from a page
/// of `origin`, after the navigation was cancelled. With the user's click it asks;
/// without one, or for a scheme that is never opened, it says why nothing happens.
pub(super) fn external_link(tab: TabId, origin: String, url: &str, clicked: bool) {
    if !clicked {
        eprintln!(
            "warning: a page tried to open a link to another program without a click; refused"
        );
        return;
    }
    let (kind, message, reply) = match external::check(url) {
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

/// Hands the address to Explorer, which opens it with the program Windows has for its
/// scheme. Explorer's exit code says nothing about success, so only starting it is
/// checked.
#[cfg(windows)]
fn hand_over(url: &str) -> Result<(), String> {
    let scheme = external::external_scheme(url).unwrap_or_default();
    std::process::Command::new("explorer.exe")
        .arg(url)
        .status()
        .map(drop)
        .map_err(|e| format!("cannot open a {scheme}: link with explorer.exe: {e}"))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn hand_over(_url: &str) -> Result<(), String> {
    Err(format!(
        "opening links in other programs is not supported on {}",
        std::env::consts::OS
    ))
}
