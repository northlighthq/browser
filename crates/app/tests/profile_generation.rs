//! A build does not open a profile that a newer build used, and changes nothing in it
//! (`system::generation`, ADR 0066): the real executable, on a copy of the upgrade
//! fixture's profile whose format stamp a newer build wrote.
//!
//! The browser runs with an empty environment apart from a home of its own, a session
//! bus address that leads nowhere (so no notification reaches the desktop) and no
//! display: a guard that let it through would fail to start CEF instead of opening a
//! window, and the tree comparison would show what it wrote.

#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/profile-8ca9e486/profile"
);
const STAMP: &str = "profile-generation";
/// Far longer than the refusal takes; the browser is killed past it.
const LIMIT: Duration = Duration::from_secs(60);

/// A directory of its own, removed on drop.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!(
            "profile-generation-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copies `from` to `to`, private to the user as the browser writes its profile.
fn copy_private(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_private(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
}

/// Everything about one entry of the tree that a write would change.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    kind: &'static str,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
    content: Vec<u8>,
}

/// Every entry below `root` (the root included), by path relative to it, without
/// following links.
fn tree(root: &Path) -> BTreeMap<PathBuf, Entry> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let meta = std::fs::symlink_metadata(&path).unwrap();
        let (kind, content) = if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&path).unwrap();
            ("link", target.into_os_string().into_encoded_bytes())
        } else if meta.is_dir() {
            let mut names: Vec<_> = std::fs::read_dir(&path)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            names.sort();
            pending.extend(names);
            ("directory", Vec::new())
        } else {
            ("file", std::fs::read(&path).unwrap())
        };
        let relative = path.strip_prefix(root).unwrap().to_path_buf();
        entries.insert(
            relative,
            Entry {
                kind,
                mode: meta.mode(),
                modified: (meta.mtime(), meta.mtime_nsec()),
                changed: (meta.ctime(), meta.ctime_nsec()),
                content,
            },
        );
    }
    entries
}

/// Runs the browser on profile `profile`; its exit code and standard error.
fn run_browser(temp: &Temp, profile: &Path) -> (Option<i32>, String) {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_browser"));
    let home = temp.0.join("home");
    let mut child = Command::new(&exe)
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("about:blank")
        .env_clear()
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join("data"))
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

/// A copy of the fixture's profile with `stamp` as its format stamp; the browser
/// refuses it with `expected` in its standard error and leaves every entry as it was.
fn refuses_without_a_change(name: &str, stamp: &str, expected: &str) {
    let temp = Temp::new(name);
    let profile = temp.0.join("profile");
    copy_private(Path::new(FIXTURE), &profile);
    std::fs::write(profile.join(STAMP), stamp).unwrap();
    // Files of a run, which a start that got further would open or rewrite.
    std::fs::write(profile.join("run.lock"), "").unwrap();
    let before = tree(&profile);

    let (code, stderr) = run_browser(&temp, &profile);

    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains(expected), "{stderr}");
    let after = tree(&profile);
    for (path, entry) in &before {
        assert_eq!(
            after.get(path),
            Some(entry),
            "{} changed: {stderr}",
            path.display()
        );
    }
    let added: Vec<_> = after.keys().filter(|p| !before.contains_key(*p)).collect();
    assert!(added.is_empty(), "added {added:?}: {stderr}");
    // Nothing was put next to the profile or in the home either.
    let mut beside: Vec<_> = std::fs::read_dir(&temp.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    beside.sort();
    assert_eq!(beside, ["home", "profile"]);
    assert_eq!(std::fs::read_dir(temp.0.join("home")).unwrap().count(), 0);
}

#[test]
fn a_profile_a_newer_build_used_is_refused_without_a_change() {
    refuses_without_a_change(
        "newer",
        "999999\n",
        "error: this profile was used by a newer version of the browser (profile format \
         999999; this version reads up to format ",
    );
}

#[test]
fn a_profile_with_an_unreadable_stamp_is_refused_without_a_change() {
    refuses_without_a_change(
        "malformed",
        "-3\n",
        "error: cannot read the profile's format stamp ",
    );
}
