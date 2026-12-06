//! "From <storage>…" in the upload menu (ADR 0057, ADR 0061): the user's own files on
//! the sync connection's storage, browsed in the menu and handed to the page like a
//! file fetched from a link.
//!
//! The item is offered only while sync is set up and its keyring unlocked
//! (`syncing::remote_storage`), and opening the menu asks the storage nothing: the
//! first request is the listing the user asks for by choosing the item. The listing and
//! the file are read on a `remote-files` thread of their own (`syncing::remote`, which
//! gets the connection from the vault's thread each time), so a sync round in progress
//! never holds the menu up. The UI page names rows, never paths: the browser keeps the
//! folder shown and its rows, so neither the page nor a fault in the UI can name a file
//! the menu did not list. A file goes into a directory of its own like a link's
//! (`next_slot`: under the profile, or for a private tab in memory under
//! `$XDG_RUNTIME_DIR`), private to the user, and is removed when the tab's browser
//! closes. Nothing is written to the storage, and no remote name or path is logged.

use super::*;
use crate::navigation::uploads;
use crate::syncing::{remote, storage::Entry};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Fewest milliseconds between two progress updates of a file being fetched.
const PROGRESS_EVERY_MS: u128 = 100;

/// The user's files on remote storage as one upload menu browses them.
pub(super) struct RemoteBrowse {
    /// The folder shown, as names below the connection's root.
    path: Vec<String>,
    /// Its rows; `None` while it is listed.
    rows: Option<Vec<Entry>>,
    /// Entries left out past `uploads::MAX_REMOTE_ROWS`.
    more: usize,
    error: Option<String>,
    /// The request the menu waits for; answers to older ones are dropped.
    request: u32,
    fetching: Option<RemoteFetch>,
}

/// A file being copied for the page.
struct RemoteFetch {
    request: u32,
    name: String,
    received: u64,
    total: Option<u64>,
    /// Set to stop the copy; the `remote-files` thread then removes what it wrote.
    cancel: Arc<AtomicBool>,
}

impl RemoteBrowse {
    /// Stops a file being fetched, if any.
    pub(super) fn stop(&mut self) {
        if let Some(fetching) = self.fetching.take() {
            fetching.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// The remote storage the upload menu offers.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRemoteStorage<'a> {
    /// The folder's own name, or the server's host.
    pub(super) name: &'a str,
    /// A server rather than a folder on this computer.
    pub(super) web: bool,
}

/// The browser of remote files as the UI page draws it in the upload menu.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRemoteBrowse<'a> {
    /// The folder shown, as names below the storage's root (empty: the root).
    path: Vec<&'a str>,
    /// Its rows, folders first; `null` while it is listed.
    rows: Option<Vec<UiRemoteRow<'a>>>,
    /// Entries left out past the most the menu lists.
    more: u32,
    error: Option<&'a str>,
    fetching: Option<UiRemoteFetch<'a>>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRemoteRow<'a> {
    name: &'a str,
    directory: bool,
    #[cfg_attr(test, ts(type = "number | null"))]
    size: Option<u64>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRemoteFetch<'a> {
    name: &'a str,
    #[cfg_attr(test, ts(type = "number"))]
    received: u64,
    #[cfg_attr(test, ts(type = "number | null"))]
    total: Option<u64>,
}

/// What the UI page draws of `browse`.
pub(super) fn ui_remote_browse(browse: &RemoteBrowse) -> UiRemoteBrowse<'_> {
    UiRemoteBrowse {
        path: browse.path.iter().map(String::as_str).collect(),
        rows: browse.rows.as_ref().map(|rows| {
            rows.iter()
                .map(|e| UiRemoteRow {
                    name: &e.name,
                    directory: e.directory,
                    size: e.size,
                })
                .collect()
        }),
        more: u32::try_from(browse.more).unwrap_or(u32::MAX),
        error: browse.error.as_deref(),
        fetching: browse.fetching.as_ref().map(|f| UiRemoteFetch {
            name: &f.name,
            received: f.received,
            total: f.total,
        }),
    }
}

/// "From <storage>…": the menu shows the storage's root.
pub(super) fn open_remote(w: WindowId, token: u32) -> Result<(), String> {
    let offered = with_shell(|s| {
        let menu = menu_mut(s, w, token)?;
        menu.remote.as_ref()?;
        if menu.browse.is_none() {
            menu.browse = Some(RemoteBrowse {
                path: Vec::new(),
                rows: None,
                more: 0,
                error: None,
                request: 0,
                fetching: None,
            });
        }
        Some(())
    });
    offered.ok_or("the upload menu offers no remote storage")?;
    list(w, token);
    Ok(())
}

/// Back from the remote files to the menu's items.
pub(super) fn close_remote(w: WindowId, token: u32) {
    let browse = with_shell(|s| menu_mut(s, w, token).and_then(|m| m.browse.take()));
    if let Some(mut browse) = browse {
        browse.stop();
    }
    send_upload_menu(w, token);
}

/// Shows the folder `depth` names below the root of the one shown (a step back up).
pub(super) fn remote_up(w: WindowId, token: u32, depth: u32) -> Result<(), String> {
    with_shell(|s| {
        let browse = menu_mut(s, w, token)?.browse.as_mut()?;
        let depth = usize::try_from(depth).ok()?;
        (depth <= browse.path.len()).then(|| {
            browse.stop();
            browse.path.truncate(depth);
        })
    })
    .ok_or("that folder is not above the one shown")?;
    list(w, token);
    Ok(())
}

/// Row `row` of the folder shown: a folder opens, a file is fetched for the page.
/// `armed`: the menu has been on screen long enough for a choice to count.
pub(super) fn remote_row(w: WindowId, token: u32, row: u32, armed: bool) -> Result<(), String> {
    let found = with_shell(|s| {
        let menu = menu(s, w, token)?;
        let browse = menu.browse.as_ref()?;
        let entry = browse
            .rows
            .as_ref()?
            .get(usize::try_from(row).ok()?)?
            .clone();
        Some((entry, menu.accept.clone(), menu.session))
    });
    let (entry, accept, session) = found.ok_or("that row is not in the upload menu")?;
    if entry.directory {
        with_shell(|s| {
            if let Some(browse) = menu_mut(s, w, token).and_then(|m| m.browse.as_mut()) {
                browse.stop();
                browse.path.push(entry.name.clone());
            }
        });
        list(w, token);
        return Ok(());
    }
    // A file reaches the page only after the menu was on screen for a moment.
    if !armed {
        return Err("the upload menu was used too soon after it appeared".to_string());
    }
    let name = match uploads::remote_choice(&entry, &accept) {
        Ok(name) => name,
        Err(problem) => {
            refuse(w, token, problem.to_string());
            return Ok(());
        }
    };
    let dir = match next_slot(session) {
        Ok(dir) => dir,
        Err(e) => {
            refuse(w, token, uploads::LinkProblem::Failed(e).to_string());
            return Ok(());
        }
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let started = with_shell(|s| {
        let allow = s.sync.allow_http_loopback;
        let browse = menu_mut(s, w, token)?.browse.as_mut()?;
        browse.stop();
        browse.request = browse.request.wrapping_add(1);
        browse.error = None;
        browse.fetching = Some(RemoteFetch {
            request: browse.request,
            name: entry.name.clone(),
            received: 0,
            total: entry.size,
            cancel: cancel.clone(),
        });
        let mut path = browse.path.clone();
        path.push(entry.name.clone());
        Some((browse.request, path.join("/"), allow))
    });
    let Some((request, path, allow)) = started else {
        return Ok(());
    };
    send_upload_menu(w, token);
    let queued = queue(RemoteJob::Fetch {
        window: w,
        token,
        request,
        path,
        dir,
        name,
        cancel,
        allow,
    });
    if let Err(e) = queued {
        fetched(w, token, request, Err(e));
    }
    Ok(())
}

/// Stops the file being fetched; the folder stays.
pub(super) fn stop_remote(w: WindowId, token: u32) {
    with_shell(|s| {
        if let Some(browse) = menu_mut(s, w, token).and_then(|m| m.browse.as_mut()) {
            browse.stop();
        }
    });
    send_upload_menu(w, token);
}

/// Shows why a file was not handed over.
fn refuse(w: WindowId, token: u32, why: String) {
    with_shell(|s| {
        if let Some(browse) = menu_mut(s, w, token).and_then(|m| m.browse.as_mut()) {
            browse.error = Some(why);
        }
    });
    send_upload_menu(w, token);
}

/// Lists the folder the menu shows.
fn list(w: WindowId, token: u32) {
    let asked = with_shell(|s| {
        let allow = s.sync.allow_http_loopback;
        let browse = menu_mut(s, w, token)?.browse.as_mut()?;
        browse.request = browse.request.wrapping_add(1);
        browse.rows = None;
        browse.more = 0;
        browse.error = None;
        Some((browse.request, browse.path.join("/"), allow))
    });
    let Some((request, path, allow)) = asked else {
        return;
    };
    send_upload_menu(w, token);
    let queued = queue(RemoteJob::List {
        window: w,
        token,
        request,
        path,
        allow,
    });
    if let Err(e) = queued {
        listed(w, token, request, Err(e));
    }
}

/// The listing of request `request` arrived.
fn listed(w: WindowId, token: u32, request: u32, result: Result<Vec<Entry>, String>) {
    let current = with_shell(|s| {
        let menu = menu_mut(s, w, token)?;
        let accept = menu.accept.clone();
        let browse = menu.browse.as_mut().filter(|b| b.request == request)?;
        match result {
            Ok(entries) => {
                let (rows, more) = uploads::remote_rows(entries, &accept);
                browse.rows = Some(rows);
                browse.more = more;
            }
            Err(e) => {
                browse.rows = Some(Vec::new());
                browse.error = Some(passwords::capitalized(&e));
            }
        }
        Some(())
    });
    if current.is_some() {
        send_upload_menu(w, token);
    }
}

/// `received` bytes of fetch `request` arrived.
fn progressed(w: WindowId, token: u32, request: u32, received: u64) {
    let current = with_shell(|s| {
        let browse = menu_mut(s, w, token)?.browse.as_mut()?;
        let fetching = browse.fetching.as_mut().filter(|f| f.request == request)?;
        fetching.received = received;
        Some(())
    });
    if current.is_some() {
        send_upload_menu(w, token);
    }
}

/// Fetch `request` ended: its file and directory, or why it failed.
fn fetched(w: WindowId, token: u32, request: u32, result: Result<(PathBuf, PathBuf), String>) {
    let current = with_shell(|s| {
        let browse = menu_mut(s, w, token)?.browse.as_mut()?;
        browse
            .fetching
            .as_ref()
            .is_some_and(|f| f.request == request)
            .then(|| browse.fetching = None)
    })
    .is_some();
    match (current, result) {
        (true, Ok((path, dir))) => hand_over(w, token, path, Some(dir)),
        (false, Ok((_, dir))) => remove_dir(dir),
        (true, Err(e)) => {
            // Neither the file's name nor its path: they are the user's.
            eprintln!("warning: a file from remote storage was not handed to a page");
            refuse(w, token, uploads::LinkProblem::Failed(e).to_string());
        }
        (false, Err(_)) => {}
    }
}

/// Work of the `remote-files` thread.
enum RemoteJob {
    List {
        window: WindowId,
        token: u32,
        request: u32,
        path: String,
        allow: bool,
    },
    /// Copies the file at `path` into `dir`/`name`.
    Fetch {
        window: WindowId,
        token: u32,
        request: u32,
        path: String,
        dir: PathBuf,
        name: String,
        cancel: Arc<AtomicBool>,
        allow: bool,
    },
}

/// The `remote-files` thread's queue, started by the first job.
static JOBS: Mutex<Option<std::sync::mpsc::Sender<RemoteJob>>> = Mutex::new(None);

fn queue(job: RemoteJob) -> Result<(), String> {
    let mut jobs = JOBS
        .lock()
        .map_err(|_| "the remote files thread's lock is poisoned".to_string())?;
    if jobs.is_none() {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("remote-files".into())
            .spawn(move || {
                for job in receiver {
                    run(job);
                }
            })
            .map_err(|e| format!("cannot start the remote files thread: {e}"))?;
        *jobs = Some(sender);
    }
    jobs.as_ref()
        .and_then(|j| j.send(job).ok())
        .ok_or_else(|| "the remote files thread has stopped".to_string())
}

fn run(job: RemoteJob) {
    match job {
        RemoteJob::List {
            window,
            token,
            request,
            path,
            allow,
        } => {
            let result = remote::list(&passwords::submit_sync, allow, &path);
            let mut task =
                RemoteListedTask::new(window, token, request, Arc::new(Mutex::new(Some(result))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a remote folder to the upload menu");
            }
        }
        RemoteJob::Fetch {
            window,
            token,
            request,
            path,
            dir,
            name,
            cancel,
            allow,
        } => {
            let file = dir.join(&name);
            let report = |received: u64| {
                let mut task = RemoteProgressTask::new(window, token, request, received);
                post_task(ThreadId::UI, Some(&mut task));
            };
            let result = write_fetched(&path, &file, &dir, &cancel, allow, &report)
                .map(|()| (file, dir.clone()));
            if result.is_err() {
                remove_dir_now(&dir);
            }
            let mut task =
                RemoteFetchedTask::new(window, token, request, Arc::new(Mutex::new(Some(result))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a remote file to the upload menu");
            }
        }
    }
}

/// Copies the remote file at `path` into the new private file `file` in `dir`.
fn write_fetched(
    path: &str,
    file: &std::path::Path,
    dir: &std::path::Path,
    cancel: &AtomicBool,
    allow: bool,
    report: &dyn Fn(u64),
) -> Result<(), String> {
    create_private_dir(dir)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let opened = options
        .open(file)
        .map_err(|e| format!("cannot create the file: {e}"))?;
    let mut out = Counting {
        file: opened,
        cancel,
        received: 0,
        last: Instant::now(),
        report,
    };
    remote::fetch(
        &passwords::submit_sync,
        allow,
        path,
        uploads::MAX_LINK_BYTES,
        &mut out,
    )?;
    out.file
        .sync_all()
        .map_err(|e| format!("cannot write the file: {e}"))
}

/// The file being written, counting what arrived and refusing more once stopped.
struct Counting<'a> {
    file: std::fs::File,
    cancel: &'a AtomicBool,
    received: u64,
    last: Instant,
    report: &'a dyn Fn(u64),
}

impl std::io::Write for Counting<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("stopped"));
        }
        let n = self.file.write(bytes)?;
        self.received += n as u64;
        if self.last.elapsed().as_millis() >= PROGRESS_EVERY_MS {
            self.last = Instant::now();
            (self.report)(self.received);
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Removes `dir` on the calling thread; a missing directory is fine.
fn remove_dir_now(dir: &std::path::Path) {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("warning: cannot remove a file fetched for a page: {e}"),
    }
}

/// A result a worker thread hands to a CEF task, taken out once on the UI thread (task
/// fields must be `Clone`).
type Handed<T> = Arc<Mutex<Option<Result<T, String>>>>;

wrap_task! {
    struct RemoteListedTask {
        window: WindowId,
        token: u32,
        request: u32,
        result: Handed<Vec<Entry>>,
    }

    impl Task {
        fn execute(&self) {
            let result = self.result.lock().ok().and_then(|mut r| r.take());
            if let Some(result) = result {
                listed(self.window, self.token, self.request, result);
            }
        }
    }
}

wrap_task! {
    struct RemoteProgressTask {
        window: WindowId,
        token: u32,
        request: u32,
        received: u64,
    }

    impl Task {
        fn execute(&self) {
            progressed(self.window, self.token, self.request, self.received);
        }
    }
}

wrap_task! {
    struct RemoteFetchedTask {
        window: WindowId,
        token: u32,
        request: u32,
        result: Handed<(PathBuf, PathBuf)>,
    }

    impl Task {
        fn execute(&self) {
            let result = self.result.lock().ok().and_then(|mut r| r.take());
            if let Some(result) = result {
                fetched(self.window, self.token, self.request, result);
            }
        }
    }
}
