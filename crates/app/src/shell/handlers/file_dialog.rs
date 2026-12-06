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
//! Pop-up windows and the UI page use this handler too: the portal draws the chooser,
//! so no prompt of the browser's is needed. The UI page's choosers are the browser's
//! own (`BrowserHost::run_file_dialog` in the settings), which CEF hands to the page's
//! client like a page's request; without this handler they were cancelled at once.
//!
//! A tab's request to open files goes to the upload menu first when the user chose it
//! (`settings::FileChooser`, `upload_menu`); its "From your computer" comes back here
//! through [`ask_system_chooser`].

use super::*;

/// The missing portal was reported on stderr: once per run, though every chooser
/// tries again and shows the notice.
#[cfg(target_os = "linux")]
static UNAVAILABLE_REPORTED: AtomicBool = AtomicBool::new(false);

/// The notice shown when no portal file chooser can be reached.
#[cfg(target_os = "linux")]
const NO_PORTAL_NOTICE: &str = "Choosing files needs xdg-desktop-portal with a file chooser \
     backend (such as xdg-desktop-portal-gtk or -kde), and none is running. \
     Nothing was chosen.";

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

/// Starts the portal request for chooser `id`, asked by the page of `browser`, on a
/// thread of its own, which posts the outcome to the UI thread. The request is placed
/// above the window that shows the page.
#[cfg(target_os = "linux")]
fn ask_portal(id: u32, browser: &Browser, mut request: portal::Request) -> Result<(), String> {
    request.parent_window = parent_window_of(browser);
    // Announced before the thread starts, so that a withdrawal is never missed.
    portal::expect(id);
    with_shell(|s| s.portal_choosers.insert(id, browser.identifier()));
    std::thread::Builder::new()
        .name("file-chooser".into())
        .spawn(move || {
            // Withdrawn: the page is gone or left the document that asked, and its
            // callback was cancelled.
            let Some(outcome) = portal::choose(id, &request) else {
                return;
            };
            let mut task = FileChosenTask::new(id, outcome);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the file chooser's answer to the UI thread");
            }
        })
        .map(drop)
        .map_err(|e| {
            with_shell(|s| s.portal_choosers.remove(&id));
            portal::withdraw(id);
            format!("cannot start the file chooser's thread: {e}")
        })
}

/// The portal's name for the window that shows `browser` (a tab, a pop-up or the UI
/// page), from the platform Chromium draws through (`portal::parent_window`).
#[cfg(target_os = "linux")]
fn parent_window_of(browser: &Browser) -> String {
    let tab = tab_of(browser);
    let window = with_shell(|s| {
        tab.and_then(|t| s.window_of_tab(t))
            .or_else(|| s.window_of_ui(browser))
            .and_then(|w| s.win(w).window.clone())
    })
    .or_else(|| popup_window_of(browser));
    let platform = command_line_get_global().map(|line| {
        CefString::from(&line.switch_value(Some(&CefString::from("ozone-platform")))).to_string()
    });
    portal::parent_window(platform.as_deref(), window.map_or(0, |w| w.window_handle()))
}

/// Withdraws the file choosers the page of `browser` asked the portal for: its browser
/// closed, or it left the document that asked. Their callbacks are cancelled and their
/// helpers ended, which closes the choosers on the desktop.
#[cfg(target_os = "linux")]
pub(in crate::shell) fn withdraw_file_choosers(browser: i32) {
    let withdrawn = with_shell(|s| {
        let ids: Vec<u32> = s
            .portal_choosers
            .iter()
            .filter(|(_, b)| **b == browser)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .map(|id| {
                s.portal_choosers.remove(&id);
                (id, s.file_dialogs.remove(&id))
            })
            .collect::<Vec<_>>()
    });
    for (id, callback) in withdrawn {
        portal::withdraw(id);
        if let Some(callback) = callback {
            callback.cancel();
        }
    }
}

/// A page's request to open files, kept while the upload menu offers other ways to
/// answer it: what the system's chooser needs if the user picks it.
pub(in crate::shell) struct Chooser {
    pub(in crate::shell) multiple: bool,
    pub(in crate::shell) title: String,
    pub(in crate::shell) default_path: String,
    /// CEF's lists: accepted MIME types and extensions, each MIME type's extensions,
    /// and their descriptions.
    pub(in crate::shell) accept: Vec<String>,
    pub(in crate::shell) extensions: Vec<String>,
    pub(in crate::shell) descriptions: Vec<String>,
}

/// Opens the system's file chooser for chooser `id` (its callback in the shell state),
/// asked by the page of `browser`, as `on_file_dialog` does without the menu.
#[cfg(target_os = "linux")]
pub(in crate::shell) fn ask_system_chooser(
    id: u32,
    browser: &Browser,
    chooser: &Chooser,
) -> Result<(), String> {
    let request = portal::Request {
        kind: if chooser.multiple {
            portal::Kind::OpenMultiple
        } else {
            portal::Kind::Open
        },
        title: chooser.title.clone(),
        filters: portal::filters(&chooser.accept, &chooser.extensions, &chooser.descriptions),
        default_path: chooser.default_path.clone(),
        parent_window: String::new(),
    };
    ask_portal(id, browser, request)
}

/// Without the portal there is no chooser to open; the upload menu is only offered
/// where `on_file_dialog` handles choosers (Linux).
#[cfg(not(target_os = "linux"))]
pub(in crate::shell) fn ask_system_chooser(
    _id: u32,
    _browser: &Browser,
    _chooser: &Chooser,
) -> Result<(), String> {
    Err(format!(
        "the system's file chooser is not supported from the upload menu on {}",
        std::env::consts::OS
    ))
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
            let callback = with_shell(|s| {
                s.portal_choosers.remove(&self.id);
                s.file_dialogs.remove(&self.id)
            });
            let Some(callback) = callback else {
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
                        s.notices.push(Level::Error, Topic::Files, format!("The file chooser failed: {why}. Nothing was chosen."));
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
            browser: Option<&mut Browser>,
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
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            let default_path = default_file_path.map(|p| p.to_string()).unwrap_or_default();
            let accept = lent_strings(accept_filters);
            let extensions = lent_strings(accept_extensions);
            let descriptions = lent_strings(accept_descriptions);
            // Opening files from a tab: the upload menu, if the user chose it and the tab
            // can show it. Saving and choosing a folder always ask the system.
            if matches!(kind, portal::Kind::Open | portal::Kind::OpenMultiple)
                && let Some(browser) = browser.as_deref()
            {
                let chooser = Chooser {
                    multiple: kind == portal::Kind::OpenMultiple,
                    title: title.clone(),
                    default_path: default_path.clone(),
                    accept: accept.clone(),
                    extensions: extensions.clone(),
                    descriptions: descriptions.clone(),
                };
                if offer_upload_menu(browser, chooser, callback) {
                    return 1;
                }
            }
            let Some(browser) = browser else {
                eprintln!("error: file chooser cancelled: CEF named no page that asked");
                callback.cancel();
                return 1;
            };
            let request = portal::Request {
                kind,
                title,
                filters: portal::filters(&accept, &extensions, &descriptions),
                default_path,
                parent_window: String::new(),
            };
            let id = with_shell(|s| {
                s.last_file_dialog = s.last_file_dialog.wrapping_add(1).max(1);
                s.file_dialogs.insert(s.last_file_dialog, callback.clone());
                s.last_file_dialog
            });
            if let Err(e) = ask_portal(id, browser, request) {
                with_shell(|s| s.file_dialogs.remove(&id));
                eprintln!("error: file chooser cancelled: {e}");
                callback.cancel();
            }
            1
        }
    }
}
