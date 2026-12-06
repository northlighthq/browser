//! File choosers (`<input type=file>`, `showOpenFilePicker()`, `showSaveFilePicker()`,
//! `showDirectoryPicker()`): asked through the XDG desktop portal on Linux
//! (`system::portal`, ADR 0041), because CEF's Alloy style has no file dialog there.
//!
//! The portal request blocks until the user answers, so it runs on a thread of its own
//! per chooser (a second tab's chooser never waits behind the first); the answer comes
//! back as a UI-thread task. CEF's callback stays in the shell state meanwhile, as a
//! download's does while its file is named. Without a portal the chooser is cancelled
//! and the UI says what is missing.
//!
//! Pop-up windows use this handler too: the portal draws the chooser, so no prompt of
//! the browser's is needed.

use super::*;

/// The missing portal was reported on stderr: once per run, though every chooser
/// tries again and shows the notice.
#[cfg(target_os = "linux")]
static UNAVAILABLE_REPORTED: AtomicBool = AtomicBool::new(false);

/// The notice shown when no portal file chooser can be reached.
#[cfg(target_os = "linux")]
const NO_PORTAL_NOTICE: &str = "Choosing files needs xdg-desktop-portal with a file chooser \
     backend (such as xdg-desktop-portal-gtk or -kde), and none is running. \
     The page got no file.";

/// The strings of a list CEF lends to a handler. A list built from the raw pointer
/// borrows CEF's list and does not free it.
#[cfg(target_os = "linux")]
fn lent_strings(list: Option<&mut CefStringList>) -> Vec<String> {
    list.map(|list| {
        let raw: *mut cef::sys::_cef_string_list_t = list.into();
        CefStringList::from(raw).into_iter().collect()
    })
    .unwrap_or_default()
}

/// Starts the portal request for chooser `id` on a thread of its own, which posts the
/// outcome to the UI thread.
#[cfg(target_os = "linux")]
fn ask_portal(id: u32, request: portal::Request) -> Result<(), String> {
    std::thread::Builder::new()
        .name("file-chooser".into())
        .spawn(move || {
            let mut task = FileChosenTask::new(id, portal::choose(&request));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the file chooser's answer to the UI thread");
            }
        })
        .map(drop)
        .map_err(|e| format!("cannot start the file chooser's thread: {e}"))
}

#[cfg(target_os = "linux")]
wrap_task! {
    struct FileChosenTask {
        id: u32,
        outcome: portal::Outcome,
    }

    impl Task {
        fn execute(&self) {
            // Taken out before it is answered: CEF may call back into the shell.
            let Some(callback) = with_shell(|s| s.file_dialogs.remove(&self.id)) else {
                return eprintln!("error: file chooser {} has no page to answer", self.id);
            };
            match &self.outcome {
                portal::Outcome::Chosen(paths) => {
                    let mut list = CefStringList::new();
                    for path in paths {
                        list.append(path);
                    }
                    callback.cont(Some(&mut list));
                }
                portal::Outcome::Cancelled => callback.cancel(),
                portal::Outcome::Unavailable(why) => {
                    if !UNAVAILABLE_REPORTED.swap(true, Ordering::SeqCst) {
                        eprintln!(
                            "warning: file selection needs xdg-desktop-portal with a file chooser \
                             backend ({why}); file choosers are cancelled"
                        );
                    }
                    with_shell(|s| s.notices.push(Level::Error, Topic::Files, NO_PORTAL_NOTICE.to_string()));
                    push_state();
                    callback.cancel();
                }
                portal::Outcome::Failed(why) => {
                    eprintln!("error: file chooser cancelled: {why}");
                    with_shell(|s| {
                        s.notices.push(Level::Error, Topic::Files, format!("The file chooser failed: {why}. The page got no file."));
                    });
                    push_state();
                    callback.cancel();
                }
            }
        }
    }
}

wrap_dialog_handler! {
    pub(in crate::shell) struct PortalDialogHandler;

    impl DialogHandler {
        // Once the chooser is taken (1), CEF waits for the callback; 0 would make CEF
        // ask again and then cancel, as it does without a handler.
        #[cfg(target_os = "linux")]
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            mode: FileDialogMode,
            title: Option<&CefString>,
            default_file_path: Option<&CefString>,
            accept_filters: Option<&mut CefStringList>,
            accept_extensions: Option<&mut CefStringList>,
            accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> i32 {
            let Some(callback) = callback else {
                eprintln!("error: file chooser cancelled: CEF gave no callback to answer");
                return 0;
            };
            let kind = if mode == FileDialogMode::OPEN {
                portal::Kind::Open
            } else if mode == FileDialogMode::OPEN_MULTIPLE {
                portal::Kind::OpenMultiple
            } else if mode == FileDialogMode::OPEN_FOLDER {
                portal::Kind::Folder
            } else if mode == FileDialogMode::SAVE {
                portal::Kind::Save
            } else {
                eprintln!("error: file chooser cancelled: unknown dialog mode");
                callback.cancel();
                return 1;
            };
            let request = portal::Request {
                kind,
                title: title.map(|t| t.to_string()).unwrap_or_default(),
                filters: portal::filters(
                    &lent_strings(accept_filters),
                    &lent_strings(accept_extensions),
                    &lent_strings(accept_descriptions),
                ),
                default_path: default_file_path.map(|p| p.to_string()).unwrap_or_default(),
            };
            let id = with_shell(|s| {
                s.last_file_dialog = s.last_file_dialog.wrapping_add(1).max(1);
                s.file_dialogs.insert(s.last_file_dialog, callback.clone());
                s.last_file_dialog
            });
            if let Err(e) = ask_portal(id, request) {
                with_shell(|s| s.file_dialogs.remove(&id));
                eprintln!("error: file chooser cancelled: {e}");
                callback.cancel();
            }
            1
        }
    }
}
