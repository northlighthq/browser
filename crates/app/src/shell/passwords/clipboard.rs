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
            Some("Password copied. It is cleared from the clipboard in 30 seconds.".into());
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
