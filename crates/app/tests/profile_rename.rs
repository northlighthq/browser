//! The profile moves from the data directory the browser had under its earlier name,
//! `northlight-browser`, to `nyzuri-browser`, with one rename and before anything reads
//! it; it never moves while a browser runs on it, never over a profile that exists
//! under the new name, and never for a `--user-data-dir`.
//!
//! The real executable runs with an empty environment apart from a home and data
//! directory of the test's own (never the user's), a session bus address that leads
//! nowhere and no display. Every profile carries the format stamp of a newer build, so
//! the browser stops at its generation check (`system::generation`), which comes right
//! after the move: the test sees the move and the refusal, and CEF never starts.

#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const OLD: &str = "northlight-browser";
const NEW: &str = "nyzuri-browser";
const STAMP: &str = "profile-generation";
/// A file only the test's profile holds, to tell which profile is where.
const MARKER: &str = "marker";
/// Far longer than the refusal takes; the browser is killed past it.
const LIMIT: Duration = Duration::from_secs(60);
const REFUSAL: &str = "error: this profile was used by a newer version of the browser";

/// A directory of its own with a home and a data directory, removed on drop.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!(
            "profile-rename-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("home/data")).unwrap();
        Temp(dir)
    }

    fn data(&self) -> PathBuf {
        self.0.join("home/data")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A profile at `root` that a newer build stamped, holding `marker`.
fn profile(root: &Path, marker: &str) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join(STAMP), "999999\n").unwrap();
    std::fs::write(root.join(MARKER), marker).unwrap();
}

fn marker(root: &Path) -> Option<String> {
    std::fs::read_to_string(root.join(MARKER)).ok()
}

/// Runs the browser with `args`; its exit code and standard error.
fn run_browser(temp: &Temp, args: &[String]) -> (Option<i32>, String) {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_browser"));
    let home = temp.0.join("home");
    let mut child = Command::new(&exe)
        .args(args)
        .arg("about:blank")
        .env_clear()
        .env("HOME", &home)
        .env("XDG_DATA_HOME", temp.data())
        .env("LD_LIBRARY_PATH", exe.parent().unwrap())
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", temp.0.join("no-bus").display()),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > LIMIT {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the browser was still running after {LIMIT:?} on a refused profile");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
    (status.code(), stderr)
}

#[test]
fn an_old_profile_moves_to_the_new_name_before_anything_reads_it() {
    let temp = Temp::new("moves");
    let (old, new) = (temp.data().join(OLD), temp.data().join(NEW));
    profile(&old, "old");

    let (code, stderr) = run_browser(&temp, &[]);

    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "warning: the browser was renamed: its profile moved from {} to {}",
            old.display(),
            new.display()
        )),
        "{stderr}"
    );
    // The generation check ran on the moved profile, at its new place.
    assert!(stderr.contains(REFUSAL), "{stderr}");
    assert!(std::fs::symlink_metadata(&old).is_err(), "{stderr}");
    assert_eq!(marker(&new).as_deref(), Some("old"));
}

#[test]
fn with_both_profiles_the_new_one_is_used_and_the_old_one_left_alone() {
    let temp = Temp::new("both");
    let (old, new) = (temp.data().join(OLD), temp.data().join(NEW));
    profile(&old, "old");
    profile(&new, "new");

    let (code, stderr) = run_browser(&temp, &[]);

    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "warning: {} holds the profile of the browser under its earlier name, and {} exists too",
            old.display(),
            new.display()
        )),
        "{stderr}"
    );
    assert!(stderr.contains(REFUSAL), "{stderr}");
    assert_eq!(marker(&old).as_deref(), Some("old"));
    assert_eq!(marker(&new).as_deref(), Some("new"));
}

#[test]
fn an_old_profile_a_browser_runs_on_does_not_move() {
    let temp = Temp::new("running");
    let (old, new) = (temp.data().join(OLD), temp.data().join(NEW));
    profile(&old, "old");
    // What a browser running on the profile holds (`system::exits`).
    let lock = std::fs::File::create(old.join("run.lock")).unwrap();
    lock.try_lock().unwrap();

    let (code, stderr) = run_browser(&temp, &[]);

    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "error: the profile of the browser under its earlier name, {}, was not moved to {}: a browser is running on {}",
            old.display(),
            new.display(),
            old.display()
        )),
        "{stderr}"
    );
    assert_eq!(marker(&old).as_deref(), Some("old"));
    assert!(std::fs::symlink_metadata(&new).is_err(), "{stderr}");
    drop(lock);
}

#[test]
fn an_old_profile_behind_a_link_moves_as_the_link() {
    let temp = Temp::new("link");
    let (old, new) = (temp.data().join(OLD), temp.data().join(NEW));
    let elsewhere = temp.0.join("elsewhere");
    profile(&elsewhere, "old");
    std::os::unix::fs::symlink(&elsewhere, &old).unwrap();

    let (code, stderr) = run_browser(&temp, &[]);

    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains(REFUSAL), "{stderr}");
    assert!(std::fs::symlink_metadata(&old).is_err(), "{stderr}");
    assert_eq!(std::fs::read_link(&new).unwrap(), elsewhere);
    assert_eq!(marker(&elsewhere).as_deref(), Some("old"));
}

#[test]
fn a_throwaway_profile_moves_nothing() {
    let temp = Temp::new("throwaway");
    let (old, new) = (temp.data().join(OLD), temp.data().join(NEW));
    profile(&old, "old");
    let throwaway = temp.0.join("throwaway");
    profile(&throwaway, "throwaway");

    let (code, stderr) = run_browser(&temp, &[format!("--user-data-dir={}", throwaway.display())]);

    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains(REFUSAL), "{stderr}");
    assert!(!stderr.contains("renamed"), "{stderr}");
    assert_eq!(marker(&old).as_deref(), Some("old"));
    assert!(std::fs::symlink_metadata(&new).is_err(), "{stderr}");
}

#[test]
fn the_old_profile_is_not_a_throwaway_one() {
    let temp = Temp::new("guarded");
    let old = temp.data().join(OLD);
    profile(&old, "old");
    profile(&temp.data().join(NEW), "new");

    let (code, stderr) = run_browser(
        &temp,
        &[
            format!("--user-data-dir={}", old.display()),
            "--remote-debugging-port=9222".to_string(),
        ],
    );

    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("--remote-debugging-port are not allowed on the real profile"),
        "{stderr}"
    );
    assert!(!stderr.contains(REFUSAL), "{stderr}");
    assert_eq!(marker(&old).as_deref(), Some("old"));
}
