//! Downloads: saved to the download folder without asking, listed for the UI, and the
//! folder shown in the file manager. Downloaded files are never opened or run.
//!
//! The UI thread never touches the disk: the downloads thread finds the default folder,
//! creates it and chooses each file's name, and posts the answer back. CEF lets a
//! download wait for its name: `on_before_download` keeps the callback and the answer
//! continues it; a callback dropped without an answer cancels the download.

use super::*;

/// A download as shown in the UI.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(in crate::shell) struct DownloadEntry {
    pub(in crate::shell) id: u32,
    /// File name on disk (not the full path).
    pub(in crate::shell) name: String,
    #[cfg_attr(test, ts(type = "number"))]
    received: i64,
    /// Negative when the server sent no size.
    #[cfg_attr(test, ts(type = "number"))]
    total: i64,
    pub(in crate::shell) state: DownloadState,
    /// A running download the user paused.
    pub(in crate::shell) paused: bool,
    /// A running download that stopped on its own (the connection or the disk failed);
    /// it can be resumed like a paused one.
    pub(in crate::shell) interrupted: bool,
    /// Why the file looks like a program in disguise (see `disguise`); the file is
    /// saved all the same and never opened.
    pub(in crate::shell) warning: Option<String>,
    /// Kept while the download runs: how it is canceled, paused and resumed.
    #[serde(skip)]
    pub(in crate::shell) control: Option<DownloadItemCallback>,
    /// Where the file is on disk, as CEF reports it.
    #[serde(skip)]
    pub(in crate::shell) path: std::path::PathBuf,
    /// Where the page it came from lives for plugins (`plugins::scope`), decided when
    /// it was first seen; `None` for a page the browser could not place, which keeps
    /// it from every plugin (fail closed). Plugins never learn of a file from a private
    /// tab or a protected container (`Reach::sees_files_of`).
    #[serde(skip)]
    pub(in crate::shell) scope: Option<Scope>,
    /// The origin of the address it came from, the most plugins learn of it; `None`
    /// for a file the browser saved itself and for an address that is not `http(s)`.
    #[serde(skip)]
    pub(in crate::shell) origin: Option<String>,
    /// The session of the tab it came from, decided when it was first seen; `None` for
    /// a file the browser saved itself or a tab it did not know. The upload menu offers
    /// a download only to tabs of the same session (`uploads::recent_downloads`).
    #[serde(skip)]
    pub(in crate::shell) session: Option<Session>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(in crate::shell) enum DownloadState {
    Running,
    Done,
    Canceled,
}

/// Longest origin a plugin is told of a download; a longer one (no real host name is
/// that long) is left out, so that `MAX_LISTED_DOWNLOADS` entries fit one message.
const MAX_LISTED_ORIGIN: usize = 300;

/// The downloads a plugin of reach `reach` may know of (`downloads_list`), oldest
/// first: the newest `MAX_LISTED_DOWNLOADS`, without those from private tabs, protected
/// containers or unplaced pages, with the file name and the origin only.
pub(in crate::shell) fn plugin_downloads(
    downloads: &[DownloadEntry],
    reach: &Reach,
) -> Vec<ipc::request::DownloadInfo> {
    use ipc::request::{DownloadInfo, DownloadStatus};
    let visible: Vec<&DownloadEntry> = downloads
        .iter()
        .filter(|d| d.scope.is_some_and(|scope| reach.sees_files_of(scope)))
        .collect();
    let skip = visible
        .len()
        .saturating_sub(ipc::limits::MAX_LISTED_DOWNLOADS);
    visible
        .into_iter()
        .skip(skip)
        .map(|d| DownloadInfo {
            download: d.id,
            name: Text::truncated(&d.name),
            state: match d.state {
                DownloadState::Done => DownloadStatus::Completed,
                DownloadState::Canceled => DownloadStatus::Canceled,
                DownloadState::Running if d.paused => DownloadStatus::Paused,
                DownloadState::Running if d.interrupted => DownloadStatus::Interrupted,
                DownloadState::Running => DownloadStatus::Running,
            },
            received: d.received,
            total: d.total,
            origin: d
                .origin
                .as_deref()
                .filter(|o| o.len() <= MAX_LISTED_ORIGIN)
                .and_then(|o| Text::new(o).ok()),
        })
        .collect()
}

/// The finished downloads the UI page may be given for dragging (see `download_drag`),
/// oldest first: ids and paths of those it does not hold yet (`held`), at most `limit`.
/// Running and canceled downloads have no file to give.
pub(in crate::shell) fn lendable_downloads(
    downloads: &[DownloadEntry],
    held: &[u32],
    limit: usize,
) -> Vec<(u32, std::path::PathBuf)> {
    downloads
        .iter()
        .filter(|d| d.state == DownloadState::Done && !held.contains(&d.id))
        .map(|d| (d.id, d.path.clone()))
        .take(limit)
        .collect()
}

/// Shows `dir` in the file manager, from a thread of its own: creating the folder and
/// starting the file manager touch the disk, and the thread waits for the opener to exit
/// so it leaves no zombie process. Failures are printed.
pub(in crate::shell) fn show_directory(dir: std::path::PathBuf) -> Result<(), String> {
    std::thread::Builder::new()
        .name("show-downloads".into())
        .spawn(move || {
            if let Err(e) = open_directory(&dir) {
                eprintln!("error: {e}");
            }
        })
        .map(drop)
        .map_err(|e| format!("cannot show downloads: cannot start a thread: {e}"))
}

/// Opens `dir` in the desktop's file manager and waits for `xdg-open` to exit. Only
/// directories the browser owns are passed here, never a downloaded file, so nothing
/// downloaded is ever executed.
#[cfg(target_os = "linux")]
fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::process::Command::new("xdg-open")
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("cannot open {} with xdg-open: {e}", dir.display()))
        .and_then(|status| match status.success() {
            true => Ok(()),
            false => Err(format!("cannot open {}: xdg-open {status}", dir.display())),
        })
}

/// Opens `dir` in Explorer. Only directories the browser owns are passed here, never a
/// downloaded file, so nothing downloaded is ever executed.
#[cfg(windows)]
fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // Explorer's exit code says nothing about success, so only starting it is checked.
    std::process::Command::new("explorer.exe")
        .arg(dir)
        .status()
        .map(drop)
        .map_err(|e| format!("cannot open {} with explorer.exe: {e}", dir.display()))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn open_directory(_dir: &std::path::Path) -> Result<(), String> {
    Err(format!(
        "showing downloads is not supported on {}",
        std::env::consts::OS
    ))
}

/// The XDG download directory, reading the xdg-user-dirs configuration if present.
/// Reads a file: only for the downloads thread.
#[cfg(not(windows))]
fn download_directory() -> Result<std::path::PathBuf, String> {
    let env = |k: &str| std::env::var(k).ok();
    let config_home = env("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let user_dirs =
        config_home.and_then(|c| std::fs::read_to_string(c.join("user-dirs.dirs")).ok());
    downloads::directory(env, user_dirs.as_deref()).ok_or_else(|| "HOME is not set".to_string())
}

/// The user's Downloads folder.
#[cfg(windows)]
fn download_directory() -> Result<std::path::PathBuf, String> {
    downloads::windows_downloads_folder()
}

/// Work for the downloads thread.
enum FileJob {
    /// Find the default download folder; [`DefaultDirTask`] gets the answer.
    DefaultDir,
    /// Choose the file download `id` is saved to, named after `name` (already
    /// sanitized), in `dir` or else in the default folder; [`NamedTask`] gets the answer.
    Name {
        id: u32,
        dir: Option<std::path::PathBuf>,
        name: String,
    },
    /// Delete the file of finished download `id` at `path`.
    Delete { id: u32, path: std::path::PathBuf },
    /// Write the exported theme `text` to `dir` as `file`, or a free name like it;
    /// [`ExportedTask`] gets the path or the error.
    ExportTheme {
        dir: std::path::PathBuf,
        file: String,
        text: String,
    },
    /// Copy print job `id`'s PDF at `source` to `dir`, or else the default folder, as
    /// `name` or a free name like it; [`PrintSavedTask`] gets the path or the error.
    SavePrint {
        id: u32,
        dir: Option<std::path::PathBuf>,
        name: String,
        source: std::path::PathBuf,
    },
    /// Write saved page `id`'s snapshot `text` to `dir`, or else the default folder, as
    /// `name` or a free name like it; [`PageSavedTask`] gets the path or the error.
    SavePage {
        id: u32,
        dir: Option<std::path::PathBuf>,
        name: String,
        text: String,
    },
    /// Check that `dir` can be the download folder of `container` (`None`: the
    /// browser's), with `profile` the profile's root; [`FolderCheckedTask`] gets the
    /// answer.
    CheckFolder {
        container: Option<ContainerId>,
        dir: std::path::PathBuf,
        profile: std::path::PathBuf,
    },
}

/// The downloads thread's queue, started by the first job.
static FILE_JOBS: Mutex<Option<std::sync::mpsc::Sender<FileJob>>> = Mutex::new(None);

/// Queues `job` for the downloads thread, starting it if needed.
fn queue_file_job(job: FileJob) -> Result<(), String> {
    let mut jobs = FILE_JOBS
        .lock()
        .map_err(|_| "the downloads thread's lock is poisoned".to_string())?;
    if jobs.is_none() {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("downloads".into())
            .spawn(move || {
                for job in receiver {
                    run_file_job(job);
                }
            })
            .map_err(|e| format!("cannot start the downloads thread: {e}"))?;
        *jobs = Some(sender);
    }
    jobs.as_ref()
        .and_then(|j| j.send(job).ok())
        .ok_or_else(|| "the downloads thread has stopped".to_string())
}

/// Runs on the downloads thread and posts the answer to the UI thread.
fn run_file_job(job: FileJob) {
    let posted = match job {
        FileJob::DefaultDir => {
            let mut task = DefaultDirTask::new(download_directory());
            post_task(ThreadId::UI, Some(&mut task))
        }
        FileJob::Name { id, dir, name } => {
            let path = dir.map_or_else(download_directory, Ok).and_then(|dir| {
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                Ok(downloads::unique_path(&dir, &name, std::path::Path::exists))
            });
            let mut task = NamedTask::new(id, path);
            post_task(ThreadId::UI, Some(&mut task))
        }
        FileJob::Delete { id, path } => {
            if let Err(e) = std::fs::remove_file(&path) {
                eprintln!("error: cannot delete download {id}: {e}");
            }
            return;
        }
        FileJob::ExportTheme { dir, file, text } => {
            let mut task = ExportedTask::new(write_new_file(&dir, &file, &text));
            post_task(ThreadId::UI, Some(&mut task))
        }
        FileJob::SavePrint {
            id,
            dir,
            name,
            source,
        } => {
            let saved = dir
                .map_or_else(download_directory, Ok)
                .and_then(|dir| copy_to_new_file(&source, &dir, &name));
            let mut task = PrintSavedTask::new(id, saved);
            post_task(ThreadId::UI, Some(&mut task))
        }
        FileJob::SavePage {
            id,
            dir,
            name,
            text,
        } => {
            let saved = dir
                .map_or_else(download_directory, Ok)
                .and_then(|dir| write_new_file(&dir, &name, &text))
                .map(|path| (path, text.len() as u64));
            let mut task = PageSavedTask::new(id, saved);
            post_task(ThreadId::UI, Some(&mut task))
        }
        FileJob::CheckFolder {
            container,
            dir,
            profile,
        } => {
            let checked = check_folder(&dir, &profile);
            let mut task = FolderCheckedTask::new(container, dir, checked);
            post_task(ThreadId::UI, Some(&mut task))
        }
    };
    if posted != 1 {
        eprintln!("error: cannot post the downloads thread's answer to the UI thread");
    }
}

/// Writes `text` to a file in `dir` named `name`, or `name (1)` and so on when that
/// exists; never replaces a file, even one created meanwhile. Returns the path written.
fn write_new_file(
    dir: &std::path::Path,
    name: &str,
    text: &str,
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = downloads::unique_path(dir, name, std::path::Path::exists);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// Whether `dir` can hold downloads, judged where it really is: links resolved in the
/// part that exists, the result checked again with `downloads::folder_problem` (a link
/// into the profile or a system folder is refused), the existing part a folder the
/// browser may write to (to create the rest in, or to save in). Touches the disk: only
/// for the downloads thread.
pub(in crate::shell) fn check_folder(
    dir: &std::path::Path,
    profile: &std::path::Path,
) -> Result<(), String> {
    if let Some(problem) = downloads::folder_problem(dir, profile) {
        return Err(problem);
    }
    let profile = std::fs::canonicalize(profile)
        .map_err(|e| format!("cannot find the browser's profile: {e}"))?;
    // The deepest part that exists; the rest is created by the first download.
    let mut existing = dir;
    let mut missing = Vec::new();
    let found = loop {
        match std::fs::metadata(existing) {
            Ok(meta) => break meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing.extend(existing.file_name());
                existing = existing
                    .parent()
                    .ok_or_else(|| format!("nothing of {} exists", dir.display()))?;
            }
            Err(e) => return Err(format!("cannot read {}: {e}", existing.display())),
        }
    };
    if !found.is_dir() {
        return Err(format!("{} is not a folder", existing.display()));
    }
    let mut real = std::fs::canonicalize(existing)
        .map_err(|e| format!("cannot resolve {}: {e}", existing.display()))?;
    real.extend(missing.iter().rev());
    if let Some(problem) = downloads::folder_problem(&real, &profile) {
        return Err(format!("it leads to {}: {problem}", real.display()));
    }
    writable(existing)
}

/// Whether the browser may create files in the existing folder `dir`.
#[cfg(unix)]
fn writable(dir: &std::path::Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| format!("{} holds a NUL byte", dir.display()))?;
    // SAFETY: `path` is a NUL-terminated string that lives across the call; `access`
    // only reads it.
    let allowed = unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } == 0;
    if allowed {
        Ok(())
    } else {
        Err(format!(
            "the browser cannot write to {}: {}",
            dir.display(),
            std::io::Error::last_os_error()
        ))
    }
}

/// Whether the browser may create files in the existing folder `dir`: the folder is
/// not read-only. Windows' access rules are not consulted.
#[cfg(not(unix))]
fn writable(dir: &std::path::Path) -> Result<(), String> {
    let meta = std::fs::metadata(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    if meta.permissions().readonly() {
        Err(format!("{} is read-only", dir.display()))
    } else {
        Ok(())
    }
}

/// Checks folder `dir` on the downloads thread before it becomes the download folder
/// of `container` (`None`: the browser's); `folder_checked` gets the outcome.
pub(in crate::shell) fn check_download_folder(
    container: Option<ContainerId>,
    dir: std::path::PathBuf,
) -> Result<(), String> {
    let profile = with_shell(|s| s.data_dir.clone());
    queue_file_job(FileJob::CheckFolder {
        container,
        dir,
        profile,
    })
}

/// Copies the file at `source` to a file in `dir` named `name`, or `name (1)` and so on
/// when that exists; never replaces a file, even one created meanwhile. Returns the path
/// written and its size.
fn copy_to_new_file(
    source: &std::path::Path,
    dir: &std::path::Path,
    name: &str,
) -> Result<(std::path::PathBuf, u64), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let mut from = std::fs::File::open(source)
        .map_err(|e| format!("cannot read the printed PDF {}: {e}", source.display()))?;
    let path = downloads::unique_path(dir, name, std::path::Path::exists);
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    let size = std::io::copy(&mut from, &mut to)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok((path, size))
}

/// The folder a download from a page of `session` goes to: its container's own folder,
/// else the browser's (`session::Containers::download_folder`); the browser's for a
/// page the browser cannot place. `None` while the browser's folder is still unknown.
pub(in crate::shell) fn download_folder(
    s: &Shell,
    session: Option<Session>,
) -> Option<std::path::PathBuf> {
    match session {
        Some(session) => s
            .containers
            .download_folder(session, s.download_dir.as_deref()),
        None => s.download_dir.clone(),
    }
}

/// The download id of the next print job or page the browser saves itself, at or above
/// `downloads::FIRST_SAVED_ID`, far from downloads' ids, so that all share the
/// downloads list.
fn next_saved_id(s: &mut Shell) -> u32 {
    s.next_print = s.next_print.wrapping_add(1) % downloads::FIRST_SAVED_ID;
    downloads::FIRST_SAVED_ID + s.next_print
}

/// Saves the snapshot `text` of a page as `name` in `dir`, the download folder of its
/// tab when the save began (`download_folder`; `None`: the default folder), where it
/// shows as a finished download; the file is written on the downloads thread. `scope`
/// is where its tab lives for plugins (`None`: no plugin learns of it). A failure is
/// said in a notice.
pub(in crate::shell) fn save_page_file(
    name: String,
    text: String,
    scope: Option<Scope>,
    dir: Option<std::path::PathBuf>,
) {
    let id = with_shell(|s| {
        let id = next_saved_id(s);
        if let Some(scope) = scope {
            s.save_scopes.insert(id, scope);
        }
        id
    });
    if let Err(e) = queue_file_job(FileJob::SavePage {
        id,
        dir,
        name,
        text,
    }) {
        page_not_saved(&e);
    }
}

/// Says that a page was not saved, and why.
pub(in crate::shell) fn page_not_saved(why: &str) {
    eprintln!("error: cannot save the page: {why}");
    with_shell(|s| {
        s.notices.push(
            Level::Error,
            Topic::Downloads,
            format!("The page was not saved: {why}."),
        )
    });
    push_state();
}

/// Lists a file the browser saved itself (`id`, at `path`, `size` bytes) as a finished
/// download, and reports it as one.
fn list_saved_file(id: u32, path: &std::path::Path, size: u64) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let size = i64::try_from(size).unwrap_or(i64::MAX);
    let scope = with_shell(|s| s.save_scopes.remove(&id));
    let entry = DownloadEntry {
        id,
        name: name.clone(),
        received: size,
        total: size,
        state: DownloadState::Done,
        paused: false,
        interrupted: false,
        warning: None,
        control: None,
        path: path.to_path_buf(),
        scope,
        origin: None,
        session: None,
    };
    with_shell(|s| s.downloads.push(entry));
    // Its events reach only the plugins that may know of its tab's files.
    event_bus::note_download(id, scope);
    push_state();
    emit(EventKind::DownloadStarted, || Event::DownloadStarted {
        download: id,
        name: Text::truncated(&name),
    });
    emit(EventKind::DownloadCompleted, || Event::DownloadCompleted {
        download: id,
    });
}

/// Saves a print job, rendered by CEF into the PDF at `source`, as `name` in the
/// download folder of the tab it printed (`tab`, see `download_folder`), where it shows
/// as a finished download. The copy runs on the downloads thread; `callback` runs once
/// it is done, which lets CEF delete `source`. Plugins learn of it as of the tab's
/// downloads (nothing of a page that is no tab). A failure is said in a notice.
pub(in crate::shell) fn save_print_job(
    name: String,
    source: std::path::PathBuf,
    callback: PrintJobCallback,
    tab: Option<TabId>,
) {
    let (id, dir) = with_shell(|s| {
        let id = next_saved_id(s);
        s.print_jobs.insert(id, callback.clone());
        let session = tab.and_then(|tab| s.entries.get(&tab)).map(|e| e.session);
        if let Some(session) = session {
            s.save_scopes.insert(id, s.containers.plugin_scope(session));
        }
        (id, download_folder(s, session))
    });
    if let Err(e) = queue_file_job(FileJob::SavePrint {
        id,
        dir,
        name,
        source,
    }) {
        with_shell(|s| s.print_jobs.remove(&id));
        print_not_saved(&e);
        callback.cont();
    }
}

/// Says that a print job was not saved, and why.
fn print_not_saved(why: &str) {
    eprintln!("error: cannot save the page as a PDF: {why}");
    with_shell(|s| {
        s.notices.push(
            Level::Error,
            Topic::Downloads,
            format!("Cannot save the page as a PDF: {why}."),
        )
    });
    push_state();
}

/// Writes an exported theme to `dir` on the downloads thread: the UI thread does no
/// file I/O. The settings show the outcome.
pub(in crate::shell) fn export_theme_file(
    dir: std::path::PathBuf,
    file: String,
    text: String,
) -> Result<(), String> {
    queue_file_job(FileJob::ExportTheme { dir, file, text })
        .map_err(|e| format!("cannot export the theme: {e}"))
}

/// Deletes the file of finished download `id` at `path` on the downloads thread: the
/// UI thread does no file I/O.
pub(in crate::shell) fn delete_download_file(id: u32, path: std::path::PathBuf) {
    if let Err(e) = queue_file_job(FileJob::Delete { id, path }) {
        eprintln!("error: cannot delete download {id}: {e}");
    }
}

/// Finds the default download folder on the downloads thread; until it answers,
/// downloads still find it themselves.
pub(in crate::shell) fn find_default_download_dir() {
    if let Err(e) = queue_file_job(FileJob::DefaultDir) {
        eprintln!("warning: {e}; the download folder is unknown");
    }
}

wrap_task! {
    struct DefaultDirTask {
        dir: Result<std::path::PathBuf, String>,
    }

    impl Task {
        fn execute(&self) {
            let dir = match &self.dir {
                Ok(dir) => Some(dir.clone()),
                Err(e) => {
                    eprintln!("warning: no download directory ({e}); downloads are disabled");
                    None
                }
            };
            // A folder chosen in the settings meanwhile wins.
            with_shell(|s| {
                if s.custom_download_dir.is_none() {
                    s.download_dir = dir;
                }
            });
            push_state();
        }
    }
}

wrap_task! {
    struct ExportedTask {
        path: Result<std::path::PathBuf, String>,
    }

    impl Task {
        fn execute(&self) {
            let outcome = match &self.path {
                Ok(path) => Ok(path.display().to_string()),
                Err(e) => {
                    eprintln!("error: cannot export the theme: {e}");
                    Err(format!("cannot export the theme: {e}"))
                }
            };
            with_shell(|s| s.theme_exported = Some(outcome));
            push_state();
        }
    }
}

wrap_task! {
    struct FolderCheckedTask {
        container: Option<ContainerId>,
        dir: std::path::PathBuf,
        checked: Result<(), String>,
    }

    impl Task {
        fn execute(&self) {
            folder_checked(self.container, self.dir.clone(), self.checked.clone());
        }
    }
}

wrap_task! {
    struct PageSavedTask {
        id: u32,
        saved: Result<(std::path::PathBuf, u64), String>,
    }

    impl Task {
        fn execute(&self) {
            match &self.saved {
                Ok((path, size)) => list_saved_file(self.id, path, *size),
                Err(e) => page_not_saved(e),
            }
        }
    }
}

wrap_task! {
    struct PrintSavedTask {
        id: u32,
        saved: Result<(std::path::PathBuf, u64), String>,
    }

    impl Task {
        fn execute(&self) {
            let callback = with_shell(|s| s.print_jobs.remove(&self.id));
            match &self.saved {
                Ok((path, size)) => list_saved_file(self.id, path, *size),
                Err(e) => print_not_saved(e),
            }
            // CEF deletes its file once the job is done.
            match callback {
                Some(callback) => callback.cont(),
                None => eprintln!("error: print job {} has no callback to finish", self.id),
            }
        }
    }
}

wrap_task! {
    struct NamedTask {
        id: u32,
        path: Result<std::path::PathBuf, String>,
    }

    impl Task {
        fn execute(&self) {
            let Some(callback) = with_shell(|s| s.naming.remove(&self.id)) else {
                return eprintln!("error: download {} has no file to continue", self.id);
            };
            match &self.path {
                Ok(path) => callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0),
                // Dropping the callback without continuing cancels the download.
                Err(e) => eprintln!("error: download cancelled: {e}"),
            }
        }
    }
}

/// Why a download about to be saved as `name` (already sanitized) from `url`, started
/// by `browser`'s page, looks like a program in disguise (see `disguise`); `None` when
/// it does not, or when the user turned the check off. The site is the page's, where
/// the user clicked, or else the download's own.
fn disguised_download(browser: Option<&Browser>, url: &str, name: &str) -> Option<String> {
    use crate::security::{disguise, sites};
    let page = browser.and_then(tab_of);
    with_shell(|s| {
        if !s.scam.disguised_downloads {
            return None;
        }
        let site = page
            .and_then(|tab| s.entries.get(&tab))
            .and_then(|e| sites::site_of(&e.url))
            .or_else(|| sites::site_of(url));
        let known = site.as_deref().is_some_and(|site| {
            let saved = passwords::saved_origins(s);
            disguise::known_site(
                site,
                saved.iter().map(String::as_str),
                s.bookmarks.iter().map(|b| b.url.as_str()),
                s.history.iter().map(|v| v.url.as_str()),
            )
        });
        let risk = disguise::judge(name, disguise::Platform::current(), known)?;
        Some(disguise::warning_text(
            name,
            site.as_deref().unwrap_or("an unknown site"),
            risk,
        ))
    })
}

wrap_download_handler! {
    pub(in crate::shell) struct SaveDownloadHandler {
        // The session of the client's pages: a tab's, or a pop-up window's opener tab's.
        // CEF moves a download whose page closed only to a browser of the same request
        // context, and each session has its own, so it is the download's session too.
        session: Session,
    }

    impl DownloadHandler {
        // The cef crate's default answer cancels every download.
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _request_method: Option<&CefString>) -> i32 {
            1
        }

        // The file is chosen on the downloads thread; the download waits for it.
        fn on_before_download(
            &self,
            browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            let (Some(callback), Some(item)) = (callback, download_item) else {
                eprintln!("error: download cancelled: CEF gave no download to continue");
                return 0;
            };
            let session = self.session;
            let id = with_shell(|s| s.download_ids.id(session, item.id()));
            let name = downloads::sanitize(&suggested_name.map(|n| n.to_string()).unwrap_or_default());
            let download_url = CefString::from(&item.url()).to_string();
            let warning = disguised_download(browser.as_deref(), &download_url, &name);
            // The warning is shown in the sidebar, which a page's fullscreen hides.
            if warning.is_some()
                && let Some(w) = browser.as_deref().and_then(browser_window)
            {
                leave_fullscreen(w);
            }
            let dir = with_shell(|s| {
                s.naming.insert(id, callback.clone());
                if let Some(warning) = warning {
                    s.download_warnings.insert(id, warning);
                }
                download_folder(s, Some(session))
            });
            if let Err(e) = queue_file_job(FileJob::Name { id, dir, name }) {
                // Dropping the callback without continuing cancels the download.
                with_shell(|s| {
                    s.naming.remove(&id);
                    s.download_warnings.remove(&id);
                });
                eprintln!("error: download cancelled: {e}");
            }
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return };
            let path = CefString::from(&item.full_path()).to_string();
            // The path is empty until the destination is chosen in `on_before_download`.
            if path.is_empty() {
                return;
            }
            let full = std::path::PathBuf::from(&path);
            let name = full
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(path);
            let state = if item.is_complete() == 1 {
                DownloadState::Done
            } else if item.is_canceled() == 1 {
                DownloadState::Canceled
            } else {
                DownloadState::Running
            };
            let session = self.session;
            let mut entry = DownloadEntry {
                id: with_shell(|s| s.download_ids.id(session, item.id())),
                name,
                received: item.received_bytes(),
                total: item.total_bytes(),
                state,
                paused: state == DownloadState::Running && item.is_paused() == 1,
                interrupted: state == DownloadState::Running && item.is_interrupted() == 1,
                warning: None,
                control: (state == DownloadState::Running).then(|| callback.cloned()).flatten(),
                path: full,
                scope: None,
                origin: ipc::events::origin_of(&CefString::from(&item.url()).to_string())
                    .filter(|o| o.starts_with("https://") || o.starts_with("http://")),
                session: None,
            };
            let (id, received, total) = (entry.id, entry.received, entry.total);
            let started = entry.name.clone();
            let previous = with_shell(|s| match s.downloads.iter_mut().find(|d| d.id == entry.id) {
                Some(existing) => {
                    entry.warning = existing.warning.take();
                    entry.scope = existing.scope;
                    entry.session = existing.session;
                    Some(std::mem::replace(existing, entry).state)
                }
                None => {
                    entry.warning = s.download_warnings.remove(&entry.id);
                    entry.scope = Some(s.containers.plugin_scope(session));
                    entry.session = Some(session);
                    // Its events reach only the plugins that may know of its tab's files.
                    event_bus::note_download(entry.id, entry.scope);
                    s.downloads.push(entry);
                    None
                }
            });
            push_state();
            if previous.is_none() {
                emit(EventKind::DownloadStarted, || Event::DownloadStarted { download: id, name: Text::truncated(&started) });
            }
            match (previous, state) {
                (Some(DownloadState::Running) | None, DownloadState::Done) => {
                    emit(EventKind::DownloadCompleted, || Event::DownloadCompleted { download: id });
                }
                (Some(DownloadState::Running) | None, DownloadState::Canceled) => {
                    emit(EventKind::DownloadCanceled, || Event::DownloadCanceled { download: id });
                }
                (_, DownloadState::Running) => {
                    emit(EventKind::DownloadProgressed, || Event::DownloadProgressed { download: id, received, total });
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::request::DownloadStatus;

    /// A download from a private tab when `hidden`, from an ordinary one otherwise.
    fn entry(id: u32, state: DownloadState, hidden: bool) -> DownloadEntry {
        DownloadEntry {
            id,
            name: format!("file-{id}.zip"),
            received: 10,
            total: 20,
            state,
            paused: false,
            interrupted: false,
            warning: None,
            control: None,
            path: std::path::PathBuf::from(format!("/home/someone/Downloads/file-{id}.zip")),
            scope: Some(if hidden { Scope::Private } else { Scope::Open }),
            origin: Some("https://files.example.org".to_string()),
            session: Some(Session::Default),
        }
    }

    #[test]
    fn only_finished_downloads_not_yet_held_are_lent_up_to_the_limit() {
        let downloads = [
            entry(1, DownloadState::Done, false),
            entry(2, DownloadState::Running, false),
            entry(3, DownloadState::Canceled, false),
            entry(4, DownloadState::Done, true),
            entry(5, DownloadState::Done, false),
            entry(6, DownloadState::Done, false),
        ];
        let ids = |lent: Vec<(u32, std::path::PathBuf)>| {
            lent.into_iter().map(|(id, _)| id).collect::<Vec<_>>()
        };
        assert_eq!(ids(lendable_downloads(&downloads, &[], 10)), [1, 4, 5, 6]);
        assert_eq!(ids(lendable_downloads(&downloads, &[1, 5], 10)), [4, 6]);
        assert_eq!(ids(lendable_downloads(&downloads, &[], 2)), [1, 4]);
        let lent = lendable_downloads(&downloads, &[1, 4, 6], 10);
        assert_eq!(
            lent,
            [(
                5,
                std::path::PathBuf::from("/home/someone/Downloads/file-5.zip")
            )]
        );
    }

    #[test]
    fn plugins_get_names_states_and_origins_never_paths_or_private_downloads() {
        let mut paused = entry(3, DownloadState::Running, false);
        paused.paused = true;
        let mut interrupted = entry(4, DownloadState::Running, false);
        interrupted.interrupted = true;
        let mut long = entry(6, DownloadState::Done, false);
        long.origin = Some(format!("https://{}.example.org", "a".repeat(400)));
        let downloads = [
            entry(1, DownloadState::Done, false),
            entry(2, DownloadState::Running, true),
            paused,
            interrupted,
            entry(5, DownloadState::Canceled, false),
            long,
        ];
        let listed = plugin_downloads(&downloads, &Reach::default());
        let summary: Vec<(u32, DownloadStatus, Option<&str>)> = listed
            .iter()
            .map(|d| (d.download, d.state, d.origin.as_ref().map(|o| o.as_str())))
            .collect();
        let origin = Some("https://files.example.org");
        assert_eq!(
            summary,
            [
                (1, DownloadStatus::Completed, origin),
                (3, DownloadStatus::Paused, origin),
                (4, DownloadStatus::Interrupted, origin),
                (5, DownloadStatus::Canceled, origin),
                (6, DownloadStatus::Completed, None),
            ]
        );
        let wire = serde_json::to_string(&listed).unwrap();
        assert!(!wire.contains("/home/"), "{wire}");
        assert!(listed.iter().all(|d| d.name.as_str().starts_with("file-")));
    }

    #[test]
    fn a_full_list_of_the_longest_names_and_origins_fits_one_message() {
        // Control characters are the longest a name can get in JSON (`\u0001`).
        let longest: Vec<DownloadEntry> = (0..ipc::limits::MAX_LISTED_DOWNLOADS as u32)
            .map(|id| {
                let mut d = entry(id, DownloadState::Running, false);
                d.name = "\u{1}".repeat(ipc::limits::MAX_FILE_NAME + 10);
                d.origin = Some(format!("https://{}", "a".repeat(MAX_LISTED_ORIGIN - 8)));
                d.received = (1 << 53) - 1;
                d.total = (1 << 53) - 1;
                d
            })
            .collect();
        let listed = plugin_downloads(&longest, &Reach::default());
        assert!(listed.iter().all(|d| d.origin.is_some()));
        let answer = ipc::request::Response::Downloads {
            downloads: ipc::text::List::new(listed).unwrap(),
        };
        let bytes = serde_json::to_vec(&answer).unwrap().len();
        // The reply's envelope (instance, call, result tag) takes well under 1 KiB.
        assert!(
            bytes + 1024 <= ipc::limits::MAX_MESSAGE_BYTES as usize,
            "{bytes} bytes"
        );
    }

    #[test]
    fn protected_containers_private_tabs_and_unplaced_pages_downloads_are_never_listed() {
        let mut protected = entry(2, DownloadState::Done, false);
        protected.scope = Some(Scope::Protected(5));
        let mut unplaced = entry(4, DownloadState::Done, false);
        unplaced.scope = None;
        let downloads = [
            entry(1, DownloadState::Done, false),
            protected,
            entry(3, DownloadState::Done, true),
            unplaced,
        ];
        // Whatever the plugin holds, `tabs.private` included, and with another
        // protected container allowed.
        for private in [false, true] {
            let containers = [6].into();
            let listed = plugin_downloads(
                &downloads,
                &Reach {
                    private,
                    containers,
                },
            );
            let ids: Vec<u32> = listed.iter().map(|d| d.download).collect();
            assert_eq!(ids, [1], "tabs.private: {private}");
        }
    }

    #[test]
    fn an_allowed_protected_containers_downloads_are_listed_and_private_ones_still_not() {
        let mut protected = entry(2, DownloadState::Done, false);
        protected.scope = Some(Scope::Protected(5));
        let downloads = [
            entry(1, DownloadState::Done, false),
            protected,
            entry(3, DownloadState::Done, true),
        ];
        let reach = Reach {
            private: true,
            containers: [5].into(),
        };
        let ids: Vec<u32> = plugin_downloads(&downloads, &reach)
            .iter()
            .map(|d| d.download)
            .collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn only_the_newest_downloads_are_listed() {
        let many: Vec<DownloadEntry> = (0..ipc::limits::MAX_LISTED_DOWNLOADS as u32 + 5)
            .map(|id| entry(id, DownloadState::Done, false))
            .collect();
        let listed = plugin_downloads(&many, &Reach::default());
        assert_eq!(listed.len(), ipc::limits::MAX_LISTED_DOWNLOADS);
        assert_eq!(listed[0].download, 5);
        assert_eq!(
            listed.last().map(|d| d.download),
            Some(ipc::limits::MAX_LISTED_DOWNLOADS as u32 + 4)
        );
    }
}
