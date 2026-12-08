//! Importing and exporting bookmark files (ADR 0069). The file is chosen with the UI
//! page's file chooser, read or written on a thread of its own so that the UI thread
//! never waits on the disk, and what was read is placed in a new folder on the UI
//! thread. An imported file is hostile input: `navigation::bookmarks::netscape` reads
//! it with limits, and nothing in it is ever shown as a page.

use super::*;
use crate::navigation::bookmarks::netscape;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// A new bookmark folder id that `folders` does not hold yet; fails without the
/// system's randomness.
pub(super) fn new_folder_id(folders: &[bookmarks::Folder]) -> Result<String, String> {
    loop {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(|e| format!("no randomness for a folder id: {e}"))?;
        let id = bookmarks::folder_id(bytes);
        if !folders.iter().any(|f| f.id == id) {
            return Ok(id);
        }
    }
}

fn ui_host(w: WindowId) -> Result<BrowserHost, String> {
    with_shell(|s| s.win(w).ui_browser.clone())
        .and_then(|b| b.host())
        .ok_or_else(|| "the browser's interface has no host to show a file chooser".to_string())
}

/// Asks for a bookmark file and imports it into a new folder named `folder`.
pub(super) fn choose_import(w: WindowId, folder: String) -> Result<(), String> {
    let host = ui_host(w)?;
    let mut filters = CefStringList::new();
    filters.append(".html");
    filters.append(".htm");
    let mut callback = ImportChosen::new(folder);
    host.run_file_dialog(
        FileDialogMode::OPEN,
        Some(&CefString::from("Import bookmarks")),
        None,
        Some(&mut filters),
        Some(&mut callback),
    );
    Ok(())
}

/// Asks where to write the bookmarks as a bookmark file.
pub(super) fn choose_export(w: WindowId) -> Result<(), String> {
    let host = ui_host(w)?;
    // An empty list, never none: libcef reads the list without checking for null.
    let mut filters = CefStringList::new();
    filters.append(".html");
    let mut callback = ExportChosen::new();
    host.run_file_dialog(
        FileDialogMode::SAVE,
        Some(&CefString::from("Export bookmarks")),
        Some(&CefString::from("bookmarks.html")),
        Some(&mut filters),
        Some(&mut callback),
    );
    Ok(())
}

/// The first path a file chooser returned; none when it was cancelled.
fn picked(file_paths: Option<&mut CefStringList>) -> Option<PathBuf> {
    file_paths.and_then(|list| {
        let raw: *mut cef::sys::_cef_string_list_t = list.into();
        CefStringList::from(raw)
            .into_iter()
            .next()
            .map(PathBuf::from)
    })
}

wrap_run_file_dialog_callback! {
    struct ImportChosen {
        folder: String,
    }

    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            if let Some(path) = picked(file_paths) {
                off_thread(Job::Import(path, self.folder.clone()));
            }
        }
    }
}

wrap_run_file_dialog_callback! {
    struct ExportChosen {}

    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            if let Some(path) = picked(file_paths) {
                let text = with_shell(|s| netscape::write(&s.bookmarks, &s.bookmark_folders));
                off_thread(Job::Export(path, text));
            }
        }
    }
}

enum Job {
    Import(PathBuf, String),
    Export(PathBuf, String),
}

enum Outcome {
    Imported(String, Result<netscape::Read, String>),
    Exported(Result<usize, String>),
}

fn off_thread(job: Job) {
    let started = std::thread::Builder::new()
        .name("bookmark-file".into())
        .spawn(move || {
            let outcome = match job {
                Job::Import(path, folder) => Outcome::Imported(folder, read_file(&path)),
                Job::Export(path, text) => Outcome::Exported(
                    std::fs::write(&path, &text)
                        .map(|()| text.len())
                        .map_err(|e| format!("cannot write {}: {e}", path.display())),
                ),
            };
            let mut task = BookmarkFileTask::new(Arc::new(Mutex::new(Some(outcome))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot hand a bookmark file's result to the UI thread");
            }
        });
    if let Err(e) = started {
        tell(
            Level::Error,
            format!("Cannot read or write the bookmark file: no thread for it ({e})."),
        );
    }
}

/// Reads at most one byte more than a bookmark file may hold, so a larger one is
/// refused without being read whole.
fn read_file(path: &Path) -> Result<netscape::Read, String> {
    let file =
        std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(netscape::MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() > netscape::MAX_FILE_BYTES {
        return Err(netscape::ReadError::TooLarge(bytes.len()).to_string());
    }
    netscape::read(&String::from_utf8_lossy(&bytes)).map_err(|e| e.to_string())
}

wrap_task! {
    struct BookmarkFileTask {
        // Taken when the task runs.
        outcome: Arc<Mutex<Option<Outcome>>>,
    }

    impl Task {
        fn execute(&self) {
            let outcome = self.outcome.lock().ok().and_then(|mut o| o.take());
            if let Some(outcome) = outcome {
                arrived(outcome);
            }
        }
    }
}

fn tell(level: Level, text: String) {
    with_shell(|s| s.notices.push(level, Topic::Bookmarks, text));
    push_state();
}

fn arrived(outcome: Outcome) {
    match outcome {
        Outcome::Exported(Ok(_)) => tell(Level::Info, "Bookmarks exported.".to_string()),
        Outcome::Exported(Err(e)) => tell(Level::Error, format!("Bookmarks not exported: {e}.")),
        Outcome::Imported(_, Err(e)) => tell(Level::Error, format!("Bookmarks not imported: {e}.")),
        Outcome::Imported(folder, Ok(read)) => match place(&read, &folder) {
            Ok(text) => {
                save_settings();
                tell(Level::Info, text);
            }
            Err(e) => tell(Level::Error, format!("Bookmarks not imported: {e}.")),
        },
    }
}

/// Places what was read in a new folder and says what happened.
fn place(read: &netscape::Read, folder: &str) -> Result<String, String> {
    with_shell(|s| {
        // Every id the folders could need, drawn first: `place` holds the lists.
        let mut ids: Vec<String> = Vec::with_capacity(read.folders.len() + 1);
        while ids.len() <= read.folders.len() {
            let id = new_folder_id(&s.bookmark_folders)?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let mut ids = ids.into_iter();
        let placed = netscape::place(
            read,
            &mut s.bookmarks,
            &mut s.bookmark_folders,
            folder,
            syncing::now_ms(),
            // Holds one id per folder read plus the new folder, all `place` asks for.
            || ids.next().unwrap_or_default(),
        )?;
        let mut text = format!(
            "Imported {} into \"{}\".",
            crate::ui::summary::count(placed.added, "bookmark", "bookmarks"),
            bookmarks::clean_name(folder).unwrap_or_default()
        );
        let left = crate::ui::summary::left_out(&[
            (placed.present, "already bookmarked"),
            (placed.full, "past the limits"),
            (read.refused, "not web addresses"),
            (read.skipped, "past the file limits"),
        ]);
        if let Some(left) = left {
            text.push(' ');
            text.push_str(&left);
        }
        Ok(text)
    })
}
