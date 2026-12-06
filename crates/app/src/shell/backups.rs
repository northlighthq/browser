//! Settings, Backups (`docs/adr/0049-profile-backups.md`): the local snapshots, what
//! the check at start found, exporting the profile's state to an encrypted file and
//! importing one at the next start.
//!
//! Everything slow runs on the `backups` thread: reading the profile, Argon2id, writing
//! the file. An opened backup stays on that thread until it is staged or dropped; the
//! UI thread only ever holds its summary. While a backup reads the profile, the
//! threads that write keyrings, sealed files and plugins' files are held
//! (`keys::Job::Hold`), so the copy is never taken in the middle of their writes.

use super::*;
use crate::backup::format::Archive;
use crate::backup::{self, snapshots, transfer};
use crate::ui::commands::BackupAction;
use std::sync::mpsc;
use vault::{OsRandom, Zeroizing};

/// Longest a backup waits for the writing threads to finish what they are doing.
const HOLD_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
/// Longest the browser waits at exit for a backup being written.
const FINISH_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// What Settings, Backups shows, on the UI thread.
#[derive(Default)]
pub(super) struct Backups {
    /// Snapshot times, newest first.
    snapshots: Vec<u64>,
    /// What the check at start found and the import it applied.
    at_start: Vec<String>,
    busy: Option<BackupBusy>,
    /// Where the last export was written, and the files it left out.
    exported: Option<String>,
    left_out: Vec<String>,
    /// The recovery code of the last export, until the user dismisses it.
    code: Option<Zeroizing<String>>,
    /// The backup file chosen for import.
    chosen: Option<std::path::PathBuf>,
    /// What the chosen file holds, once opened.
    checked: Option<transfer::BackupSummary>,
    /// An import waits for the next start.
    staged: bool,
    error: Option<String>,
}

/// What the `backups` thread is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum BackupBusy {
    Export,
    Check,
    Stage,
}

/// Settings, Backups as the UI page shows it: sent only while the settings are open.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiBackups<'a> {
    /// Snapshot times, newest first, `2026-12-04 10:00 UTC`.
    snapshots: Vec<String>,
    at_start: &'a [String],
    busy: Option<BackupBusy>,
    exported: Option<&'a str>,
    left_out: &'a [String],
    /// The chosen file's name.
    chosen: Option<String>,
    checked: Option<&'a transfer::BackupSummary>,
    staged: bool,
    error: Option<&'a str>,
    min_passphrase: u32,
}

/// The recovery code of the last export, or `None` to take it off the page. Sent in a
/// message of its own, like a vault card's code, never in `UiState`, which is pushed on
/// every change and kept by the page as a whole.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiBackupCode<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"backup_code\""))]
    kind: &'static str,
    code: Option<&'a str>,
}

/// Sends the UI page the recovery code the backups hold now, or that there is none.
fn show_code(w: WindowId) {
    let code = with_shell(|s| s.backups.code.clone());
    send_to_ui(
        w,
        &UiBackupCode {
            kind: "backup_code",
            code: code.as_ref().map(|c| c.as_str()),
        },
    );
}

pub(super) fn ui_backups(s: &Shell) -> UiBackups<'_> {
    let b = &s.backups;
    UiBackups {
        snapshots: b
            .snapshots
            .iter()
            .map(|t| certificate::format_utc(*t as i64).unwrap_or_else(|| t.to_string()))
            .collect(),
        at_start: &b.at_start,
        busy: b.busy,
        exported: b.exported.as_deref(),
        left_out: &b.left_out,
        chosen: b.chosen.as_ref().map(|p| {
            p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        }),
        checked: b.checked.as_ref(),
        staged: b.staged,
        error: b.error.as_deref(),
        min_passphrase: transfer::MIN_PASSPHRASE_CHARS as u32,
    }
}

/// Work for the `backups` thread.
enum Job {
    /// Takes a snapshot if something changed, and lists them.
    Snapshot,
    Export {
        dir: std::path::PathBuf,
        protection: transfer::Protection,
    },
    /// Opens the backup at `path` with `secret` and keeps it for [`Job::Stage`].
    Check {
        path: std::path::PathBuf,
        secret: Zeroizing<String>,
    },
    /// Stages the backup opened last.
    Stage,
    /// Drops the backup opened last and the staged import.
    Cancel,
    Flush {
        done: mpsc::Sender<()>,
    },
}

/// An export's file, the files it left out and its recovery code.
type Exported = (String, Vec<String>, Option<Zeroizing<String>>);

/// What a job found, for the UI thread.
enum Outcome {
    Snapshots { times: Vec<u64>, staged: bool },
    Exported(Result<Exported, String>),
    Checked(Result<transfer::BackupSummary, String>),
    Staged(Result<(), String>),
    Canceled(Result<(), String>),
}

static JOBS: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);

/// Starts the `backups` thread for the profile at `root`, with what the check at start
/// found, and takes the snapshot of this start.
pub(super) fn start(root: std::path::PathBuf, at_start: Vec<String>) {
    if !at_start.is_empty() {
        let first = capitalized(&at_start[0]);
        let more = match at_start.len() {
            1 => String::new(),
            n => format!(
                " Settings, Import & backups, Snapshots lists {} more.",
                n - 1
            ),
        };
        with_shell(|s| {
            s.notices
                .push(Level::Error, Topic::Backups, format!("{first}.{more}"))
        });
    }
    with_shell(|s| s.backups.at_start = at_start);
    let (sender, receiver) = mpsc::channel::<Job>();
    let started = std::thread::Builder::new()
        .name("backups".into())
        .spawn(move || work(&root, receiver));
    match started {
        Ok(_) => {
            if let Ok(mut jobs) = JOBS.lock() {
                *jobs = Some(sender);
            }
            submit(Job::Snapshot);
        }
        Err(e) => eprintln!("error: cannot start the backups thread: {e}; no snapshot is taken"),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().chain(chars).collect::<String>()
    })
}

fn submit(job: Job) -> bool {
    let sent = JOBS
        .lock()
        .ok()
        .and_then(|jobs| jobs.as_ref().map(|j| j.send(job).is_ok()))
        .unwrap_or(false);
    if !sent {
        eprintln!("error: the backups thread is not running");
    }
    sent
}

/// Waits until the `backups` thread finished what it was given, at most a little
/// while: at exit, so a backup file or snapshot is not cut short.
pub fn finish_backups() {
    let (done, finished) = mpsc::channel();
    let sent = JOBS
        .lock()
        .ok()
        .and_then(|jobs| jobs.as_ref().map(|j| j.send(Job::Flush { done }).is_ok()))
        .unwrap_or(false);
    if sent && finished.recv_timeout(FINISH_WAIT).is_err() {
        eprintln!(
            "warning: the backups thread did not finish within {} s; a backup being written may be incomplete",
            FINISH_WAIT.as_secs()
        );
    }
}

/// The `backups` thread: runs jobs in order and posts what they found.
fn work(root: &std::path::Path, jobs: mpsc::Receiver<Job>) {
    // The backup opened last; it never leaves this thread except into the stage.
    let mut opened: Option<Archive> = None;
    for job in jobs {
        let outcome = match job {
            Job::Snapshot => {
                if let Err(e) = snapshots::take(root, backup::now()) {
                    eprintln!("warning: {e}");
                }
                Outcome::Snapshots {
                    times: snapshots::list(root),
                    staged: transfer::staged(root),
                }
            }
            Job::Export { dir, protection } => Outcome::Exported(export(root, &dir, protection)),
            Job::Check { path, secret } => {
                opened = None;
                let checked = transfer::read_backup_file(&path)
                    .and_then(|bytes| transfer::open(&bytes, &secret).map_err(|e| e.to_string()));
                Outcome::Checked(checked.map(|archive| {
                    let summary = transfer::summary(&archive);
                    opened = Some(archive);
                    summary
                }))
            }
            Job::Stage => Outcome::Staged(match opened.take() {
                Some(archive) => transfer::stage(root, &archive),
                None => Err("open the backup again first".to_string()),
            }),
            Job::Cancel => {
                opened = None;
                Outcome::Canceled(transfer::cancel(root))
            }
            Job::Flush { done } => {
                let _ = done.send(());
                continue;
            }
        };
        to_ui(outcome);
    }
}

/// Collects the profile's state while its writers are held, seals it and writes it to
/// `dir`. Returns the file's path, the files left out and the recovery code.
fn export(
    root: &std::path::Path,
    dir: &std::path::Path,
    protection: transfer::Protection,
) -> Result<Exported, String> {
    let (files, left_out) = while_writers_held(|| transfer::collect(root))??;
    for file in &left_out {
        eprintln!("warning: left out of the backup: {file}");
    }
    let archive = Archive {
        created: backup::now(),
        browser: transfer::BROWSER.to_string(),
        entries: files,
    };
    let (bytes, code) = transfer::seal(&archive, protection, &mut OsRandom)?;
    let date = certificate::format_utc(archive.created as i64)
        .and_then(|d| d.get(..10).map(str::to_string))
        .unwrap_or_else(|| archive.created.to_string());
    let path = write_new_private(dir, &format!("profile-backup-{date}.backup"), &bytes)?;
    Ok((
        path.display().to_string(),
        left_out,
        code.map(|c| c.to_display()),
    ))
}

/// Runs `read` while the threads that write keyrings, sealed files and plugins' files
/// wait. A thread that is not running writes nothing and is not waited for.
fn while_writers_held<T>(read: impl FnOnce() -> T) -> Result<T, String> {
    let mut releases = Vec::new();
    let mut holding = Vec::new();
    {
        let (held, answer) = mpsc::channel();
        let (release, released) = mpsc::channel();
        if crate::passwords::keys::submit(crate::passwords::keys::Job::Hold {
            held,
            release: released,
        })
        .is_ok()
        {
            holding.push(("the key vault", answer));
            releases.push(release);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let (held, answer) = mpsc::channel();
        let (release, released) = mpsc::channel();
        if plugin_hosts::hold_store_thread(held, released).is_ok() {
            holding.push(("the plugins' files", answer));
            releases.push(release);
        }
        let (held, answer) = mpsc::channel();
        let (release, released) = mpsc::channel();
        plugin_install::hold_worker(held, released);
        holding.push(("the installed plugins", answer));
        releases.push(release);
    }
    for (what, answer) in holding {
        answer.recv_timeout(HOLD_WAIT).map_err(|_| {
            format!(
                "{what} did not pause within {} s; try again",
                HOLD_WAIT.as_secs()
            )
        })?;
    }
    let out = read();
    // Dropping the senders releases every thread at once.
    drop(releases);
    Ok(out)
}

/// Writes `bytes` to a new file in `dir` named `name` (or a free name like it), private
/// to the user and flushed to the disk; a failed write removes what it wrote.
fn write_new_private(
    dir: &std::path::Path,
    name: &str,
    bytes: &[u8],
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = downloads::unique_path(dir, name, std::path::Path::exists);
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
    };
    // Windows has no modes, and a new file inherits the folder's access control list,
    // which in a folder outside the user's profile lets other users read it: the file
    // gets a list of its own for the user and SYSTEM before anything is written.
    #[cfg(windows)]
    let opened = vault::acl::create_private_file(&path);
    let written = opened.and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&path);
        return Err(format!("cannot write {}: {e}", path.display()));
    }
    Ok(path)
}

wrap_task! {
    struct BackupOutcomeTask {
        // Taken when the task runs.
        outcome: Arc<Mutex<Option<Outcome>>>,
    }

    impl Task {
        fn execute(&self) {
            let outcome = self.outcome.lock().ok().and_then(|mut o| o.take());
            if let Some(outcome) = outcome {
                // The code is shown in the settings of the window the user last
                // activated.
                let w = with_shell(|s| s.focused_window()).unwrap_or_default();
                arrived(w, outcome);
            }
        }
    }
}

fn to_ui(outcome: Outcome) {
    let mut task = BackupOutcomeTask::new(Arc::new(Mutex::new(Some(outcome))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot hand the backups thread's result to the UI thread");
    }
}

/// A job's outcome, on the UI thread.
fn arrived(w: WindowId, outcome: Outcome) {
    // Only an export changes the code; the first snapshot can arrive before the UI page
    // listens.
    let exported = matches!(outcome, Outcome::Exported(_));
    with_shell(|s| {
        let b = &mut s.backups;
        b.busy = None;
        match outcome {
            Outcome::Snapshots { times, staged } => {
                b.snapshots = times;
                b.staged = staged;
            }
            Outcome::Exported(Ok((path, left_out, code))) => {
                b.exported = Some(path);
                b.left_out = left_out;
                b.code = code;
                b.error = None;
            }
            Outcome::Checked(Ok(summary)) => {
                b.checked = Some(summary);
                b.error = None;
            }
            Outcome::Staged(Ok(())) => {
                b.staged = true;
                b.chosen = None;
                b.checked = None;
                b.error = None;
            }
            Outcome::Canceled(Ok(())) => {
                b.staged = false;
                b.error = None;
            }
            Outcome::Exported(Err(e))
            | Outcome::Checked(Err(e))
            | Outcome::Staged(Err(e))
            | Outcome::Canceled(Err(e)) => {
                eprintln!("warning: {e}");
                b.error = Some(capitalized(&e));
            }
        }
    });
    push_state();
    if exported {
        show_code(w);
    }
}

/// Settings, Backups: what the user did.
pub(super) fn run(w: WindowId, action: BackupAction) -> Result<(), String> {
    let result = act(w, action);
    with_shell(|s| s.backups.error = result.as_ref().err().map(|e| capitalized(e)));
    push_state();
    show_code(w);
    result
}

fn act(w: WindowId, action: BackupAction) -> Result<(), String> {
    if with_shell(|s| s.backups.busy.is_some())
        && !matches!(action, BackupAction::DismissCode | BackupAction::CopyCode)
    {
        return Err("a backup is in progress; wait for it to finish".to_string());
    }
    match action {
        BackupAction::Export { passphrase } => {
            let dir = with_shell(|s| s.download_dir.clone())
                .ok_or("there is no download folder to write the backup to; choose one in Settings, General, Downloads & files")?;
            let protection = match passphrase {
                Some(text) => {
                    let secret = text.into_secret().0;
                    if secret.chars().count() < transfer::MIN_PASSPHRASE_CHARS {
                        return Err(format!(
                            "the passphrase needs at least {} characters",
                            transfer::MIN_PASSPHRASE_CHARS
                        ));
                    }
                    transfer::Protection::Passphrase(secret)
                }
                None => transfer::Protection::RecoveryCode,
            };
            with_shell(|s| {
                s.backups.busy = Some(BackupBusy::Export);
                s.backups.exported = None;
                s.backups.left_out.clear();
                s.backups.code = None;
            });
            send_or_idle(Job::Export { dir, protection })
        }
        BackupAction::DismissCode => {
            with_shell(|s| s.backups.code = None);
            Ok(())
        }
        BackupAction::CopyCode => {
            let code = with_shell(|s| s.backups.code.clone())
                .ok_or("there is no recovery code to copy")?;
            passwords::copy_recovery_code(w, &code);
            Ok(())
        }
        BackupAction::Choose { path } => match path {
            Some(path) => {
                if !with_shell(|s| s.throwaway) {
                    return Err(
                        "a backup path is taken only on throwaway profiles; choose the file instead"
                            .to_string(),
                    );
                }
                chosen(std::path::PathBuf::from(path));
                Ok(())
            }
            None => open_chooser(w),
        },
        BackupAction::Check { secret } => {
            let path =
                with_shell(|s| s.backups.chosen.clone()).ok_or("choose a backup file first")?;
            with_shell(|s| {
                s.backups.busy = Some(BackupBusy::Check);
                s.backups.checked = None;
            });
            send_or_idle(Job::Check {
                path,
                secret: text_of(secret),
            })
        }
        BackupAction::Confirm => {
            if with_shell(|s| s.backups.checked.is_none()) {
                return Err("open the backup first".to_string());
            }
            with_shell(|s| s.backups.busy = Some(BackupBusy::Stage));
            send_or_idle(Job::Stage)
        }
        BackupAction::Cancel => {
            with_shell(|s| {
                s.backups.chosen = None;
                s.backups.checked = None;
            });
            send_or_idle(Job::Cancel)
        }
    }
}

fn text_of(secret: commands::SecretText) -> Zeroizing<String> {
    secret.into_secret().0
}

/// Sends `job`, or marks nothing busy when the thread is gone.
fn send_or_idle(job: Job) -> Result<(), String> {
    if submit(job) {
        Ok(())
    } else {
        with_shell(|s| s.backups.busy = None);
        Err("the backups thread is not running".to_string())
    }
}

/// Settings were closed: what was shown once goes.
pub(super) fn settings_closed(w: WindowId) {
    with_shell(|s| {
        s.backups.code = None;
        s.backups.exported = None;
        s.backups.left_out.clear();
        s.backups.error = None;
    });
    show_code(w);
}

fn chosen(path: std::path::PathBuf) {
    with_shell(|s| {
        s.backups.chosen = Some(path);
        s.backups.checked = None;
        s.backups.error = None;
    });
    push_state();
}

fn open_chooser(w: WindowId) -> Result<(), String> {
    let host = with_shell(|s| s.win(w).ui_browser.clone())
        .and_then(|b| b.host())
        .ok_or("the browser's interface has no host to show a file chooser")?;
    let mut filters = CefStringList::new();
    filters.append(".backup");
    let mut callback = BackupChosen::new();
    host.run_file_dialog(
        FileDialogMode::OPEN,
        Some(&CefString::from("Import a backup")),
        None,
        Some(&mut filters),
        Some(&mut callback),
    );
    Ok(())
}

wrap_run_file_dialog_callback! {
    struct BackupChosen {}

    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            let picked = file_paths.and_then(|list| {
                let raw: *mut sys::_cef_string_list_t = list.into();
                CefStringList::from(raw).into_iter().next()
            });
            if let Some(path) = picked {
                chosen(std::path::PathBuf::from(path));
            }
        }
    }
}
