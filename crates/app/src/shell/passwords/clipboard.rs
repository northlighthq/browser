//! Copying a saved password or a new recovery code: put on the clipboard by the UI page
//! as a user gesture, and cleared again after a while unless something else was copied
//! since.

use super::*;
use crate::security::clickfix::removal::Check;

/// How long a copied password stays on the clipboard, if nothing else was copied since.
const CLIPBOARD_MS: i64 = 30_000;

/// The last saved password copied (only which copy it was, never the text).
pub(super) struct Clip {
    token: u32,
}

pub(super) fn copy_password(w: WindowId, password: Secret) {
    let token = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    });
    with_shell(|s| {
        s.passwords.clipboard = Some(Clip { token });
        s.passwords.message =
            Some("Password copied. It is cleared from the clipboard in 30 seconds; a clipboard manager may keep its own copy.".into());
    });
    // After the card that asked for it has closed and the UI page has the focus again:
    // Chromium copies only from a focused document.
    schedule(CopyTask::new(w, password.0), COPY_DELAY_MS);
    push_state();
    schedule(ClipboardTask::new(w, token), CLIPBOARD_MS + COPY_DELAY_MS);
}

/// Copies the recovery code a vault card or Settings › Backups shows, from its Copy
/// button; it leaves the clipboard like a copied password. The card keeps the keyboard
/// focus: the UI page copies without it (the TPM command's copy does the same).
pub(in crate::shell) fn copy_recovery_code(w: WindowId, code: &str) {
    let token = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    });
    with_shell(|s| s.passwords.clipboard = Some(Clip { token }));
    copy_secret(w, code);
    schedule(ClipboardTask::new(w, token), CLIPBOARD_MS);
}

/// Asks window `w`'s UI page to empty the clipboard if it holds what `check` names (a
/// command a page copied, see `warnings` and `clickfix::removal`): the page reads the
/// clipboard and compares it there, so the user's own text never leaves it. The texts
/// cross in the evaluated expression, like a copied password. Whether the page emptied
/// the clipboard is not reported back, so a copied password's clearing stays scheduled
/// (it empties the clipboard only if nothing the browser copied replaced it since).
pub(in crate::shell) fn remove_page_text(w: WindowId, check: &Check) {
    let Some(ui) = with_shell(|s| s.win(w).ui_browser.clone()) else {
        return eprintln!(
            "error: the UI page is not there to remove a command a page copied from the clipboard"
        );
    };
    let written = match check {
        Check::Whatever => serde_json::Value::Null,
        Check::Holding(texts) => texts
            .iter()
            .map(|e| serde_json::json!({ "text": e.text, "cut": e.cut }))
            .collect(),
    };
    if let Err(e) = evaluate_as_gesture(&ui, &format!("clearClipboardIf({written})")) {
        eprintln!("warning: cannot remove a command a page copied from the clipboard: {e}");
    }
}

/// Puts `text` on the clipboard from the UI page, as a user gesture: Chromium lets a
/// page write the clipboard only during one, and the click that asked for the copy was
/// on the surface, a document of its own. The text crosses in the evaluated expression,
/// in this process's DevTools channel to the UI page, which nothing logs. Returns false
/// when the UI page could not be asked (said on stderr).
///
/// A page cannot mark what it copies as private, and Chromium offers clipboard managers
/// on Linux nothing that says so (its X11 and Wayland clipboards ignore the privacy
/// marks its own password manager sets), so a clipboard manager there may keep a copy;
/// the UI says so when it copies.
#[cfg(not(windows))]
fn copy_secret(w: WindowId, text: &str) -> bool {
    let Some(ui) = with_shell(|s| s.win(w).ui_browser.clone()) else {
        eprintln!("error: the UI page is not there to copy a password");
        return false;
    };
    let expression = Zeroizing::new(format!(
        "copySecret({})",
        serde_json::Value::String(text.to_string())
    ));
    if let Err(e) = evaluate_as_gesture(&ui, &expression) {
        eprintln!("warning: cannot copy the password: {e}");
        return false;
    }
    true
}

/// Puts `text` on the clipboard from the browser process with the Win32 clipboard,
/// marked as private with the formats Windows documents for it ([`PRIVATE_FORMATS`]),
/// so that clipboard history (Win+V), the cloud clipboard and the clipboard monitors
/// that honour them keep no copy. An empty `text` empties the clipboard. The page
/// could not set these formats: Chromium writes them only for its own password
/// manager. Returns false when the clipboard could not be written (said on stderr).
#[cfg(windows)]
fn copy_secret(w: WindowId, text: &str) -> bool {
    let Some(window) = with_shell(|s| s.win(w).window.clone()) else {
        eprintln!("error: the window is not there to copy a password");
        return false;
    };
    match win32::write_private(window.window_handle().0.cast(), text) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("warning: cannot copy the password: {e}");
            false
        }
    }
}

/// The registered clipboard formats that keep a copied secret out of clipboard history,
/// the cloud clipboard and clipboard monitors, with the 32-bit value each holds
/// (Microsoft's "Cloud Clipboard and Clipboard History Formats"): data in
/// `ExcludeClipboardContentFromMonitorProcessing` excludes the whole content, whatever
/// it holds; `CanIncludeInClipboardHistory` and `CanUploadToCloudClipboard` exclude it
/// when 0, for monitors that read only those.
#[cfg(any(windows, test))]
const PRIVATE_FORMATS: [(&str, u32); 3] = [
    ("ExcludeClipboardContentFromMonitorProcessing", 0),
    ("CanIncludeInClipboardHistory", 0),
    ("CanUploadToCloudClipboard", 0),
];

/// `text` as `CF_UNICODETEXT` holds it: UTF-16 ending in one NUL. Zeroed when dropped.
#[cfg(any(windows, test))]
fn unicode_text(text: &str) -> Zeroizing<Vec<u16>> {
    Zeroizing::new(text.encode_utf16().chain(Some(0)).collect())
}

#[cfg(windows)]
mod win32 {
    use super::{PRIVATE_FORMATS, unicode_text};
    use std::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, memory: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(memory: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(memory: *mut c_void) -> i32;
        fn GlobalFree(memory: *mut c_void) -> *mut c_void;
    }
    /// `GMEM_MOVEABLE`: the clipboard needs movable global memory.
    const MOVEABLE: u32 = 0x0002;
    /// `CF_UNICODETEXT`.
    const UNICODE_TEXT: u32 = 13;

    /// Empties the clipboard and, unless `text` is empty, puts `text` on it with the
    /// [`PRIVATE_FORMATS`], owned by window `owner` (with no owner window,
    /// `SetClipboardData` fails after `EmptyClipboard`).
    pub(super) fn write_private(owner: *mut c_void, text: &str) -> Result<(), String> {
        // SAFETY: `owner` is the browser window's handle, valid while the window is
        // open, which it is on the UI thread that runs this.
        if unsafe { OpenClipboard(owner) } == 0 {
            return Err(format!(
                "the clipboard is in use by another program ({})",
                std::io::Error::last_os_error()
            ));
        }
        let written = fill(text);
        // SAFETY: the clipboard was opened above by this thread.
        unsafe { CloseClipboard() };
        written
    }

    /// Fills the open clipboard.
    fn fill(text: &str) -> Result<(), String> {
        // SAFETY: called with the clipboard open by this thread.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(format!(
                "cannot empty the clipboard ({})",
                std::io::Error::last_os_error()
            ));
        }
        if text.is_empty() {
            return Ok(());
        }
        // The marks first: a monitor that reads the clipboard as soon as text appears
        // finds them already there.
        for (name, value) in PRIVATE_FORMATS {
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
            let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
            if format == 0 {
                return Err(format!(
                    "cannot register the clipboard format {name} ({})",
                    std::io::Error::last_os_error()
                ));
            }
            set(format, &value.to_ne_bytes())?;
        }
        let units = unicode_text(text);
        // SAFETY: a `u16` slice is readable as bytes of twice its length.
        let bytes =
            unsafe { std::slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * 2) };
        set(UNICODE_TEXT, bytes)
    }

    /// Puts `bytes` on the open clipboard as `format`, in global memory the clipboard
    /// takes over.
    fn set(format: u32, bytes: &[u8]) -> Result<(), String> {
        let error = |what: &str| format!("cannot {what} ({})", std::io::Error::last_os_error());
        // SAFETY: allocating has no precondition; the result is checked.
        let memory = unsafe { GlobalAlloc(MOVEABLE, bytes.len()) };
        if memory.is_null() {
            return Err(error("allocate clipboard memory"));
        }
        // SAFETY: `memory` is a live movable allocation of `bytes.len()` bytes; the
        // pointer GlobalLock returns is valid until GlobalUnlock.
        unsafe {
            let target = GlobalLock(memory);
            if target.is_null() {
                GlobalFree(memory);
                return Err(error("lock clipboard memory"));
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
            GlobalUnlock(memory);
        }
        // SAFETY: the clipboard is open by this thread and `memory` is movable global
        // memory; on success the system owns it, on failure it is still ours.
        if unsafe { SetClipboardData(format, memory) }.is_null() {
            let e = error("put data on the clipboard");
            // SAFETY: the clipboard did not take `memory`. A copy of a secret in it is
            // overwritten before it is freed.
            unsafe {
                let target = GlobalLock(memory);
                if !target.is_null() {
                    std::ptr::write_bytes(target.cast::<u8>(), 0, bytes.len());
                    GlobalUnlock(memory);
                }
                GlobalFree(memory);
            }
            return Err(e);
        }
        Ok(())
    }
}

/// How long after the confirming card closes the password is copied, in ms.
const COPY_DELAY_MS: i64 = 300;

wrap_task! {
    struct CopyTask {
        window: WindowId,
        text: Zeroizing<String>,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            // The window that asked closed meanwhile: the password goes with this task
            // (zeroed) instead of to another window.
            if !with_shell(|s| s.windows.contains_key(&w)) {
                with_shell(|s| {
                    s.passwords.message =
                        Some("The password was not copied: its window closed.".into());
                });
                push_state();
                return;
            }
            // The settings asked for it: the UI page takes the focus back from the card.
            focus_opener(w, Opener::Ui);
            copy_secret(w, &self.text);
        }
    }
}

wrap_task! {
    struct ClipboardTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            // Cleared only if no later copy of a saved password replaced it. Whatever
            // the user copied since in another program is cleared too: the browser
            // cannot read the clipboard without the user's input to compare.
            let last = with_shell(|s| {
                s.passwords
                    .clipboard
                    .as_ref()
                    .is_some_and(|c| c.token == self.token)
            });
            if !last {
                return;
            }
            // The window that copied may have closed since: another one clears it.
            let Some(w) = with_shell(|s| clearing_window(s, self.window)) else {
                return eprintln!(
                    "error: a copied password could not be cleared from the clipboard: no window is open"
                );
            };
            with_shell(|s| s.passwords.clipboard = None);
            if copy_secret(w, "") {
                with_shell(|s| s.passwords.message = None);
            } else {
                let text = "The copied password could not be cleared from the clipboard; copy something else to replace it.";
                with_shell(|s| {
                    s.passwords.message = Some(text.into());
                    s.notices.push(Level::Security, Topic::Passwords, text);
                });
            }
            push_state();
        }
    }
}

/// The window whose UI page clears what window `copied_in` copied: that window while it
/// is open, else the one the user last activated; `None` when no window is open.
fn clearing_window(s: &Shell, copied_in: WindowId) -> Option<WindowId> {
    if s.windows.contains_key(&copied_in) {
        Some(copied_in)
    } else {
        s.focused_window()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_written_as_nul_terminated_utf16() {
        assert_eq!(
            *unicode_text("pa\u{e9}"),
            [u16::from(b'p'), u16::from(b'a'), 0xe9, 0]
        );
        assert_eq!(*unicode_text("\u{1F512}"), [0xD83D, 0xDD12, 0]);
        assert_eq!(*unicode_text(""), [0]);
    }

    #[test]
    fn a_copied_secret_is_marked_for_history_cloud_and_monitors() {
        // The names Windows registers, as Microsoft documents them, each with 0.
        let names: Vec<&str> = PRIVATE_FORMATS.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "ExcludeClipboardContentFromMonitorProcessing",
                "CanIncludeInClipboardHistory",
                "CanUploadToCloudClipboard",
            ]
        );
        assert!(PRIVATE_FORMATS.iter().all(|&(_, value)| value == 0));
    }

    #[test]
    fn a_window_that_closed_leaves_the_clearing_to_another() {
        let mut s = Shell::default();
        let first = s.add_window_state(WindowState::default());
        let second = s.add_window_state(WindowState::default());
        assert_eq!(clearing_window(&s, first), Some(first));
        assert_eq!(clearing_window(&s, second), Some(second));
        s.windows.remove(&second);
        // The copy came from the window that closed; the one left clears it.
        assert_eq!(clearing_window(&s, second), Some(first));
        s.windows.remove(&first);
        assert_eq!(clearing_window(&s, second), None);
    }
}
