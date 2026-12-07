//! Whether the browser closed properly last time, and whether it keeps failing to start.
//!
//! Each run records that it started (`run-state.json` in the profile) and clears that
//! when it closes cleanly; a run that finds the record of a run still "running" knows
//! that run did not close properly (a crash, `kill -9`, power loss). Runs that ended so
//! before they had run for [`STABLE_AFTER`] are failed starts; [`LOOP_FAILURES`] of
//! them within [`LOOP_WINDOW`] start the browser in safe mode (`guard::safe_mode`)
//! until a run is stable again or the user asks for a normal start.
//!
//! Design constraints:
//! - Only one browser runs on a profile (Chromium refuses a second one when CEF
//!   initializes). A second launch must not read the first one's record as a crash:
//!   the record is touched only by the process holding the lock on `run.lock` for its
//!   whole life ([`begin`]); the kernel releases the lock when the process ends,
//!   however it ends.
//! - The decision is pure ([`on_start`], [`on_stable`], [`on_clean_exit`]) with the
//!   time injected; the file and the lock are at the edge.
//! - The record is a profile file and therefore external input: one that does not
//!   parse counts as no record, with a warning. The most it can do is force safe mode,
//!   which only takes power away from plugins and themes.
//! - A run started with `--safe-mode` neither counts as a failed start nor clears the
//!   failed starts: the user chose safe mode, it says nothing about a normal start.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How long a run must last to count as started properly.
pub const STABLE_AFTER: Duration = Duration::from_secs(180);
/// Failed starts closer together than this make a crash loop.
pub const LOOP_WINDOW: Duration = Duration::from_secs(15 * 60);
/// How many failed starts within [`LOOP_WINDOW`] start the browser in safe mode.
pub const LOOP_FAILURES: usize = 3;

const RECORD_FILE: &str = "run-state.json";
const LOCK_FILE: &str = "run.lock";
/// Largest record read: a few runs' times.
const MAX_RECORD_LEN: u64 = 4096;

/// A run of the browser on the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// When it started, in seconds since the Unix epoch.
    pub started: i64,
    /// It ran for [`STABLE_AFTER`].
    pub stable: bool,
    /// It was started with `--safe-mode`.
    pub safe_mode: bool,
}

/// What the profile records about its runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// The run in progress, or the last one if it did not close properly.
    pub running: Option<Run>,
    /// Start times of the recent runs that ended without closing properly before they
    /// were stable, oldest first.
    pub failed: Vec<i64>,
}

/// What a start learns from the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    /// The last run did not close properly.
    pub unclean: bool,
    /// Failed starts in a row within [`LOOP_WINDOW`], when there are enough of them to
    /// start in safe mode.
    pub crash_loop: Option<usize>,
}

/// A start at `now` (seconds since the Unix epoch), with `--safe-mode` or without:
/// what the last runs say, and the record to write for this run.
pub fn on_start(record: Option<Record>, now: i64, safe_mode: bool) -> (Start, Record) {
    let record = record.unwrap_or_default();
    let mut failed = record.failed;
    let unclean = record.running.is_some();
    if let Some(last) = record.running
        && !last.safe_mode
    {
        if last.stable {
            failed.clear();
        } else {
            failed.push(last.started);
        }
    }
    let window = LOOP_WINDOW.as_secs() as i64;
    failed.retain(|&t| t <= now && now - t <= window);
    failed.sort_unstable();
    let keep = failed.len().saturating_sub(LOOP_FAILURES);
    failed.drain(..keep);
    let crash_loop = (!safe_mode && failed.len() >= LOOP_FAILURES).then_some(failed.len());
    (
        Start {
            unclean,
            crash_loop,
        },
        Record {
            running: Some(Run {
                started: now,
                stable: false,
                safe_mode,
            }),
            failed,
        },
    )
}

/// The run lasted [`STABLE_AFTER`]: it started properly, and so the failed starts
/// before it no longer make a loop (unless it runs in safe mode the user chose).
pub fn on_stable(mut record: Record) -> Record {
    if let Some(run) = &mut record.running {
        run.stable = true;
        if !run.safe_mode {
            record.failed.clear();
        }
    }
    record
}

/// The run closed properly.
pub fn on_clean_exit(record: Record) -> Record {
    let safe_mode = record.running.is_some_and(|r| r.safe_mode);
    Record {
        running: None,
        failed: if safe_mode { record.failed } else { Vec::new() },
    }
}

/// The user asked to start normally next time: the failed starts are forgotten.
pub fn on_start_normally(mut record: Record) -> Record {
    record.failed.clear();
    record
}

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

/// The lock on the profile's runs, held until the process ends.
pub struct Marker {
    // Held for its lock: the kernel releases it when the process ends.
    _lock: File,
}

/// What [`begin`] found.
pub enum Begin {
    /// This process owns the profile's record.
    Owned { marker: Marker, start: Start },
    /// Another process holds the lock: another browser runs on the profile. Nothing was
    /// read or written.
    Busy,
}

/// Records are read and written by the main thread and by short-lived threads
/// (stable mark, normal start): one at a time.
static RECORD: Mutex<()> = Mutex::new(());

fn record_path(root: &Path) -> PathBuf {
    root.join(RECORD_FILE)
}

/// Reads the record; a missing one is `None`, an unreadable or invalid one too, with a
/// warning.
fn read(root: &Path) -> Option<Record> {
    use std::io::Read;
    let path = record_path(root);
    let mut bytes = Vec::new();
    let read = File::open(&path).and_then(|f| f.take(MAX_RECORD_LEN + 1).read_to_end(&mut bytes));
    match read {
        Ok(_) if bytes.len() as u64 > MAX_RECORD_LEN => {
            eprintln!(
                "warning: {} is larger than {MAX_RECORD_LEN} bytes; the last runs are not known",
                path.display()
            );
            return None;
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!(
                "warning: cannot read {}: {e}; the last runs are not known",
                path.display()
            );
            return None;
        }
    }
    match serde_json::from_slice(&bytes) {
        Ok(record) => Some(record),
        Err(e) => {
            eprintln!(
                "warning: {} is not a valid record ({e}); the last runs are not known",
                path.display()
            );
            None
        }
    }
}

/// Writes the record through a temporary file, flushed to the disk, and a rename, as
/// `settings::save` does: a crash never leaves half a record. It holds only times.
fn write(root: &Path, record: &Record) -> Result<(), String> {
    use std::io::Write;
    let path = record_path(root);
    let text =
        serde_json::to_vec(record).map_err(|e| format!("cannot encode the run record: {e}"))?;
    let temp = path.with_extension("json.tmp");
    File::create(&temp)
        .and_then(|mut f| {
            f.write_all(&text)?;
            f.sync_all()
        })
        .map_err(|e| format!("cannot write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    #[cfg(unix)]
    File::open(root)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("cannot flush {}: {e}", root.display()))?;
    Ok(())
}

/// Takes the lock on the profile's runs at `now` and records this run's start. With
/// the lock taken by another process (a second launch on the same profile), touches
/// nothing.
///
/// # Errors
/// The lock file cannot be opened or locked for another reason than another holder,
/// or the record cannot be written.
pub fn begin(root: &Path, now: i64, safe_mode: bool) -> Result<Begin, String> {
    let lock_path = root.join(LOCK_FILE);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options
        .open(&lock_path)
        .map_err(|e| format!("cannot open {}: {e}", lock_path.display()))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(Begin::Busy),
        Err(std::fs::TryLockError::Error(e)) => {
            return Err(format!("cannot lock {}: {e}", lock_path.display()));
        }
    }
    let _guard = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    let (start, record) = on_start(read(root), now, safe_mode);
    write(root, &record)?;
    Ok(Begin::Owned {
        marker: Marker { _lock: lock },
        start,
    })
}

/// Takes the run lock of the profile at `root` when it has a lock file, without creating
/// anything: `Ok(None)` without one. The lock is held until the returned file is
/// dropped, so no browser starts on the profile meanwhile.
///
/// # Errors
/// Another process holds the lock (a browser runs on the profile), or the lock file
/// cannot be opened or locked.
pub fn hold_if_present(root: &Path) -> Result<Option<File>, String> {
    let lock_path = root.join(LOCK_FILE);
    let lock = match OpenOptions::new().read(true).open(&lock_path) {
        Ok(lock) => lock,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot open {}: {e}", lock_path.display())),
    };
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "a browser is running on {}; close it first",
            root.display()
        )),
        Err(std::fs::TryLockError::Error(e)) => {
            Err(format!("cannot lock {}: {e}", lock_path.display()))
        }
    }
}

/// Applies `change` to the record of the run that holds the lock (the caller).
///
/// # Errors
/// The record cannot be written.
pub fn update(root: &Path, change: fn(Record) -> Record) -> Result<(), String> {
    let _guard = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    let record = read(root).unwrap_or_default();
    write(root, &change(record))
}

/// Seconds since the Unix epoch now; 0 for a clock before it.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The error of the lock file's I/O, for tests of the lock.
#[cfg(test)]
fn lock_holder_error(root: &Path) -> std::io::Result<()> {
    let file = File::open(root.join(LOCK_FILE))?;
    file.try_lock().map_err(std::io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000;

    fn run(started: i64, stable: bool) -> Option<Run> {
        Some(Run {
            started,
            stable,
            safe_mode: false,
        })
    }

    /// A throwaway profile directory, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!(
                "exits-test-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_first_start_is_clean_and_records_the_run() {
        let (start, record) = on_start(None, T, false);
        assert_eq!(
            start,
            Start {
                unclean: false,
                crash_loop: None
            }
        );
        assert_eq!(record.running, run(T, false));
        assert!(record.failed.is_empty());
    }

    #[test]
    fn a_run_still_recorded_as_running_did_not_close_properly() {
        let (start, record) = on_start(
            Some(Record {
                running: run(T - 60, false),
                failed: vec![],
            }),
            T,
            false,
        );
        assert!(start.unclean);
        assert_eq!(start.crash_loop, None);
        assert_eq!(record.failed, vec![T - 60]);
    }

    #[test]
    fn three_failed_starts_within_the_window_start_in_safe_mode() {
        let mut record = None;
        let mut now = T;
        let mut starts = Vec::new();
        // Four starts a minute apart, each killed before it was stable.
        for _ in 0..4 {
            let (start, next) = on_start(record, now, false);
            starts.push(start);
            record = Some(next);
            now += 60;
        }
        assert_eq!(starts[0].crash_loop, None);
        assert_eq!(starts[1].crash_loop, None);
        assert_eq!(starts[2].crash_loop, None);
        assert_eq!(starts[3].crash_loop, Some(LOOP_FAILURES));
        assert!(starts[1..].iter().all(|s| s.unclean));
    }

    #[test]
    fn failed_starts_older_than_the_window_do_not_make_a_loop() {
        let window = LOOP_WINDOW.as_secs() as i64;
        let (start, record) = on_start(
            Some(Record {
                running: run(T - 10, false),
                failed: vec![T - window - 1, T - window - 5],
            }),
            T,
            false,
        );
        assert_eq!(start.crash_loop, None);
        assert_eq!(record.failed, vec![T - 10]);
        // Exactly at the window's edge still counts.
        let (start, _) = on_start(
            Some(Record {
                running: run(T - 10, false),
                failed: vec![T - window, T - 100],
            }),
            T,
            false,
        );
        assert_eq!(start.crash_loop, Some(3));
    }

    #[test]
    fn a_stable_run_that_crashed_later_clears_the_failed_starts() {
        let (start, record) = on_start(
            Some(Record {
                running: run(T - 600, true),
                failed: vec![T - 700, T - 650],
            }),
            T,
            false,
        );
        assert!(start.unclean, "it still did not close properly");
        assert_eq!(start.crash_loop, None);
        assert!(record.failed.is_empty());
    }

    #[test]
    fn becoming_stable_or_closing_cleanly_ends_a_loop() {
        let looping = Record {
            running: run(T, false),
            failed: vec![T - 120, T - 60, T - 30],
        };
        let stable = on_stable(looping.clone());
        assert!(stable.failed.is_empty());
        assert_eq!(stable.running, run(T, true));
        let closed = on_clean_exit(looping.clone());
        assert_eq!(closed, Record::default());
        let normal = on_start_normally(looping);
        assert!(normal.failed.is_empty());
        assert_eq!(normal.running, run(T, false));
        let (start, _) = on_start(Some(normal), T + 1, false);
        assert_eq!(start.crash_loop, None, "only this run's own failure counts");
    }

    #[test]
    fn a_chosen_safe_mode_neither_counts_nor_clears() {
        let failed = vec![T - 120, T - 60];
        let chosen = Record {
            running: Some(Run {
                started: T - 30,
                stable: false,
                safe_mode: true,
            }),
            failed: failed.clone(),
        };
        let (start, record) = on_start(Some(chosen.clone()), T, false);
        assert!(start.unclean);
        assert_eq!(
            record.failed, failed,
            "the chosen safe-mode run did not count"
        );
        assert_eq!(on_stable(chosen.clone()).failed, failed);
        assert_eq!(on_clean_exit(chosen).failed, failed);
        // Started with --safe-mode, the loop is not reported: it runs in safe mode anyway.
        let (start, record) = on_start(
            Some(Record {
                running: run(T - 30, false),
                failed: failed.clone(),
            }),
            T,
            true,
        );
        assert_eq!(start.crash_loop, None);
        assert_eq!(record.failed.len(), 3);
        assert!(record.running.is_some_and(|r| r.safe_mode));
    }

    #[test]
    fn times_from_the_future_or_too_many_do_not_count() {
        let (start, record) = on_start(
            Some(Record {
                running: None,
                failed: vec![T + 10, T + 20, T + 30, T - 1, T - 2, T - 3, T - 4],
            }),
            T,
            false,
        );
        assert_eq!(record.failed, vec![T - 3, T - 2, T - 1]);
        assert_eq!(start.crash_loop, Some(3));
        assert!(!start.unclean);
    }

    #[test]
    fn an_invalid_record_counts_as_none() {
        let dir = Scratch::new("invalid");
        let long = format!("{{\"running\":null,\"failed\":[{}1]}}", "1,".repeat(3000));
        for text in [
            "",
            "{",
            "[]",
            "{\"running\":null,\"failed\":[],\"extra\":1}",
            "\u{0}\u{1}",
            &long,
        ] {
            std::fs::write(dir.path().join(RECORD_FILE), text).unwrap();
            assert_eq!(read(dir.path()), None, "{text:?}");
        }
        std::fs::write(
            dir.path().join(RECORD_FILE),
            "{\"running\":null,\"failed\":[1]}",
        )
        .unwrap();
        assert_eq!(read(dir.path()).map(|r| r.failed), Some(vec![1]));
    }

    #[test]
    fn a_second_process_on_the_profile_touches_nothing() {
        let dir = Scratch::new("second");
        let first = begin(dir.path(), T, false).unwrap();
        assert!(matches!(first, Begin::Owned { .. }));
        let written = std::fs::read(dir.path().join(RECORD_FILE)).unwrap();
        // The lock is per open file: a second open of the file cannot take it.
        assert!(lock_holder_error(dir.path()).is_err());
        assert!(matches!(
            begin(dir.path(), T + 5, false).unwrap(),
            Begin::Busy
        ));
        assert_eq!(
            std::fs::read(dir.path().join(RECORD_FILE)).unwrap(),
            written
        );
        drop(first);
        // Released (as when the process ends): the next start sees the unclean run.
        let Begin::Owned { start, .. } = begin(dir.path(), T + 10, false).unwrap() else {
            panic!("the lock was not released");
        };
        assert!(start.unclean);
    }

    #[test]
    fn a_clean_exit_is_seen_by_the_next_start() {
        let dir = Scratch::new("clean");
        let first = begin(dir.path(), T, false).unwrap();
        update(dir.path(), on_clean_exit).unwrap();
        drop(first);
        let Begin::Owned { start, .. } = begin(dir.path(), T + 10, false).unwrap() else {
            panic!("the lock was not released");
        };
        assert!(!start.unclean);
    }

    #[test]
    fn holding_an_existing_lock_creates_nothing_and_fails_while_a_browser_runs() {
        let dir = Scratch::new("hold");
        assert!(hold_if_present(dir.path()).unwrap().is_none());
        assert!(!dir.path().join(LOCK_FILE).exists());
        let running = begin(dir.path(), T, false).unwrap();
        let error = hold_if_present(dir.path()).unwrap_err();
        assert!(error.contains("a browser is running on"), "{error}");
        drop(running);
        let held = hold_if_present(dir.path()).unwrap();
        assert!(held.is_some());
        assert!(matches!(
            begin(dir.path(), T + 5, false).unwrap(),
            Begin::Busy
        ));
    }
}
