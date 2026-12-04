//! Local snapshots of the profile's plain state files, and their restoration when a file
//! fails its check at start (ADR 0049).
//!
//! Every state file is written atomically (a temporary file, synced, renamed), so a
//! crash or a full disk leaves the old file or the new one. What remains is a file
//! damaged on disk, changed by another program, or written wrong by a bad version. At
//! start, before anything reads them, each plain state file ([`Kind::snapshotted`]) is
//! checked with the parser the browser loads it with; one that fails is moved to
//! `backups/broken/` and replaced by its newest snapshot that passes, and the browser
//! says so on standard error and in the window. Restoring rather than offering to: the
//! settings writer would otherwise replace the broken file with the defaults at the
//! next change, and nothing would be left to restore by the time the user answered.
//!
//! After start, when a checked file differs from the newest snapshot's copy, or is new
//! or gone, a new one is taken: a directory named after its time in Unix seconds,
//! written as `<time>.partial` and renamed when complete. Files that did not change since the newest snapshot are
//! hard links to its copy. [`retained`] decides which snapshots stay.
//!
//! Left out on purpose: keyring files and sealed files. A copy of a keyring file taken
//! before a method was removed or the keys were rotated still opens with the old
//! credentials (ADR 0008), so keeping old copies in the profile would undo the removal
//! for anyone who copies the profile; and the plugin-set seal and sealed grants restored
//! to an older version would bring back a sensitive grant the user revoked. Keyrings and
//! sealed stores have their own crash safety (two-phase rekey, `.next` files).
//! Nothing that lives only in memory (history, tab lists, private sessions) is ever on
//! disk to be copied.

use super::format::EntryName;
use super::inventory::{self, Kind};
use crate::installed::read_no_follow;
use crate::passwords::logins::store::{private_dir, write_private};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The directory of backups in the profile root.
pub const DIR: &str = "backups";
/// Snapshots, in [`DIR`].
const SNAPSHOTS: &str = "snapshots";
/// Files that failed their check at start, in [`DIR`].
const BROKEN: &str = "broken";
/// Suffix of a snapshot being written.
const PARTIAL: &str = ".partial";

/// The newest snapshots always kept.
pub const KEEP_NEWEST: usize = 5;
/// Ages for which the newest snapshot at least that old is kept too, in seconds: a
/// version that writes valid but wrong files (bookmarks lost, say) replaces the newest
/// snapshots within a few starts, and these still hold what was there days before.
pub const KEEP_AGES: [u64; 6] = [DAY, 2 * DAY, 3 * DAY, 7 * DAY, 14 * DAY, 30 * DAY];
const DAY: u64 = 24 * 60 * 60;
/// Most files kept in `broken/`; older ones are removed.
pub const KEEP_BROKEN: usize = 20;

/// The snapshot directory of the profile at `root`.
pub fn snapshots_dir(root: &Path) -> PathBuf {
    root.join(DIR).join(SNAPSHOTS)
}

/// Which of the snapshots taken at `times` (Unix seconds) stay at `now`: the
/// [`KEEP_NEWEST`] newest, and for each age in [`KEEP_AGES`] the newest at least that
/// old.
pub fn retained(times: &[u64], now: u64) -> BTreeSet<u64> {
    let mut sorted: Vec<u64> = times.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    sorted.dedup();
    let mut keep: BTreeSet<u64> = sorted.iter().take(KEEP_NEWEST).copied().collect();
    for age in KEEP_AGES {
        if let Some(t) = sorted.iter().find(|t| now.saturating_sub(**t) >= age) {
            keep.insert(*t);
        }
    }
    keep
}

/// A file that failed its check at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    pub name: EntryName,
    /// Why it failed.
    pub problem: String,
    /// The snapshot (its time) it was restored from; `None`: no snapshot of it passes,
    /// and the file was left in place.
    pub restored_from: Option<u64>,
    /// Where its bytes are kept.
    pub kept: Option<PathBuf>,
}

impl Broken {
    /// One sentence for standard error and the window.
    pub fn message(&self) -> String {
        let when = |t: u64| {
            crate::security::certificate::format_utc(t as i64).unwrap_or_else(|| t.to_string())
        };
        let kept = match &self.kept {
            Some(path) => format!("; the damaged file is kept as {}", path.display()),
            None => "; the damaged file could not be kept".to_string(),
        };
        match self.restored_from {
            Some(t) => format!(
                "{} could not be read ({}); it was restored from the snapshot of {}{kept}",
                self.name,
                self.problem,
                when(t)
            ),
            None => format!(
                "{} could not be read ({}); it was not restored{kept}",
                self.name, self.problem
            ),
        }
    }
}

/// The plain state files of the profile at `root` that exist: the fixed ones and each
/// plugin directory's kept files. Directories that are links are not followed.
pub fn state_files(root: &Path) -> Vec<EntryName> {
    let mut names: Vec<EntryName> = [
        "settings.json",
        "site-permissions.json",
        "plugins/installed.json",
        "plugins/marketplaces.json",
    ]
    .iter()
    .filter_map(|n| EntryName::parse(n).ok())
    .collect();
    let plugins = root.join(crate::installed::DIR);
    if is_real_dir(&plugins)
        && let Ok(listed) = fs::read_dir(&plugins)
    {
        let mut ids: Vec<String> = listed
            .filter_map(|e| e.ok())
            .filter(|e| is_real_dir(&e.path()))
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|id| package::manifest::check_id(id).is_ok())
            .collect();
        ids.sort();
        for id in ids {
            for file in ["config.json", "store.json"] {
                if let Ok(name) = EntryName::parse(&format!("plugins/{id}/{file}")) {
                    names.push(name);
                }
            }
        }
    }
    // Regular files only: a link (a settings file kept elsewhere by the user) is read
    // by the browser as it always was, and never replaced here.
    names
        .into_iter()
        .filter(|n| inventory::kind_of(n).is_ok_and(Kind::snapshotted))
        .filter(|n| fs::symlink_metadata(path_of(root, n)).is_ok_and(|m| m.is_file()))
        .collect()
}

/// Where `name` is under `root`, built from its checked components.
pub fn path_of(root: &Path, name: &EntryName) -> PathBuf {
    name.components().fold(root.to_path_buf(), |p, c| p.join(c))
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Reads `name` under `root` (a regular file, not a link, at most its kind's limit) and
/// checks it.
fn read_checked(root: &Path, name: &EntryName) -> Result<(Kind, Vec<u8>), String> {
    let kind = inventory::kind_of(name)?;
    let bytes =
        read_no_follow(&path_of(root, name), kind.max_len() as usize).map_err(|e| e.to_string())?;
    inventory::validate(name, kind, &bytes)?;
    Ok((kind, bytes))
}

/// The snapshots of the profile at `root`, newest first. Partial ones and anything that
/// is not a snapshot's directory are left out.
pub fn list(root: &Path) -> Vec<u64> {
    let mut times: Vec<u64> = match fs::read_dir(snapshots_dir(root)) {
        Ok(listed) => listed
            .filter_map(|e| e.ok())
            .filter(|e| is_real_dir(&e.path()))
            .filter_map(|e| e.file_name().to_str().and_then(parse_time))
            .collect(),
        Err(_) => Vec::new(),
    };
    times.sort_unstable_by(|a, b| b.cmp(a));
    times
}

/// A snapshot's time from its directory name: decimal digits only.
fn parse_time(name: &str) -> Option<u64> {
    if name.is_empty() || name.len() > 20 || !name.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    name.parse().ok()
}

/// Checks every plain state file of the profile at `root` and restores each one that
/// fails from its newest snapshot that passes. Runs at start, before anything reads the
/// files; `now` names the kept damaged files. Returns what failed, for the caller to
/// report.
pub fn restore_broken(root: &Path, now: u64) -> Vec<Broken> {
    let mut broken = Vec::new();
    for name in state_files(root) {
        let problem = match read_checked(root, &name) {
            Ok(_) => continue,
            Err(e) => e,
        };
        let snapshot = list(root).into_iter().find_map(|t| {
            let dir = snapshots_dir(root).join(t.to_string());
            read_checked(&dir, &name).ok().map(|(_, bytes)| (t, bytes))
        });
        let live = path_of(root, &name);
        let failed = |problem: String, kept: Option<PathBuf>| Broken {
            name: name.clone(),
            problem,
            restored_from: None,
            kept,
        };
        let kept_as = match broken_dir(root) {
            Ok(dir) => dir.join(format!("{now}-{}", flat(&name))),
            Err(e) => {
                broken.push(failed(format!("{problem}; {e}"), None));
                continue;
            }
        };
        broken.push(match snapshot {
            Some((time, bytes)) => {
                if let Err(e) = fs::rename(&live, &kept_as) {
                    broken.push(failed(
                        format!("{problem}; cannot move it aside: {e}"),
                        None,
                    ));
                    continue;
                }
                match write_private(&live, &bytes) {
                    Ok(()) => Broken {
                        name: name.clone(),
                        problem,
                        restored_from: Some(time),
                        kept: Some(kept_as),
                    },
                    Err(e) => failed(
                        format!("{problem}; the snapshot's copy cannot be written: {e}"),
                        Some(kept_as),
                    ),
                }
            }
            // Nothing to restore: the file stays for the browser to report as it does,
            // and a copy is kept in case the browser replaces it.
            None => match fs::copy(&live, &kept_as) {
                Ok(_) => failed(
                    format!("{problem}; no snapshot of it can be read"),
                    Some(kept_as),
                ),
                Err(e) => failed(format!("{problem}; cannot copy it aside: {e}"), None),
            },
        });
    }
    if !broken.is_empty() {
        prune_broken(root);
    }
    broken
}

/// `name` as one file name: `/` becomes `~`, which no component contains.
fn flat(name: &EntryName) -> String {
    name.as_str().replace('/', "~")
}

fn broken_dir(root: &Path) -> Result<PathBuf, String> {
    let dir = root.join(DIR).join(BROKEN);
    private_dir(&root.join(DIR))
        .and_then(|()| private_dir(&dir))
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Removes all but the [`KEEP_BROKEN`] newest damaged files.
fn prune_broken(root: &Path) {
    let dir = root.join(DIR).join(BROKEN);
    let Ok(listed) = fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(u64, PathBuf)> = listed
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let time = parse_time(name.split('-').next()?)?;
            Some((time, e.path()))
        })
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    for (_, path) in files.into_iter().skip(KEEP_BROKEN) {
        if let Err(e) = fs::remove_file(&path) {
            eprintln!("warning: cannot remove {}: {e}", path.display());
        }
    }
}

/// Takes a snapshot of the plain state files of the profile at `root` at `now`, unless
/// they are the same as in the newest snapshot, and removes the snapshots [`retained`]
/// no longer keeps. A file that fails its check is left out (it was restored at start
/// or is reported there). Returns the new snapshot's time, `None` when nothing changed.
///
/// # Errors
/// The snapshot directory cannot be created or written; nothing is left half-written
/// under a snapshot's name.
pub fn take(root: &Path, now: u64) -> Result<Option<u64>, String> {
    let mut files: Vec<(EntryName, Vec<u8>)> = Vec::new();
    for name in state_files(root) {
        match read_checked(root, &name) {
            Ok((_, bytes)) => files.push((name, bytes)),
            Err(e) => eprintln!("warning: {name} is left out of the snapshot: {e}"),
        }
    }
    let dir = snapshots_dir(root);
    remove_partial(&dir);
    let newest = list(root).first().copied();
    let newest_dir = newest.map(|t| dir.join(t.to_string()));
    let unchanged = |name: &EntryName, bytes: &[u8]| {
        newest_dir.as_ref().is_some_and(|d| {
            read_no_follow(&path_of(d, name), bytes.len() + 1).is_ok_and(|b| b == bytes)
        })
    };
    let same = newest_dir.as_ref().is_some_and(|d| {
        let kept: BTreeSet<EntryName> = state_files(d).into_iter().collect();
        let live: BTreeSet<EntryName> = files.iter().map(|(n, _)| n.clone()).collect();
        kept == live && files.iter().all(|(n, b)| unchanged(n, b))
    });
    if files.is_empty() || same || newest.is_some_and(|t| t >= now) {
        return Ok(None);
    }
    private_dir(&root.join(DIR))
        .and_then(|()| private_dir(&dir))
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let partial = dir.join(format!("{now}{PARTIAL}"));
    let written = (|| -> io::Result<()> {
        for (name, bytes) in &files {
            let target = path_of(&partial, name);
            if let Some(parent) = target.parent() {
                private_dir(parent)?;
            }
            let linked = unchanged(name, bytes)
                && newest_dir
                    .as_ref()
                    .is_some_and(|d| fs::hard_link(path_of(d, name), &target).is_ok());
            if !linked {
                write_private(&target, bytes)?;
            }
        }
        fs::rename(&partial, dir.join(now.to_string()))?;
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = fs::remove_dir_all(&partial);
        return Err(format!("cannot write a snapshot in {}: {e}", dir.display()));
    }
    let times = list(root);
    let keep = retained(&times, now);
    for t in times.into_iter().filter(|t| !keep.contains(t)) {
        let old = dir.join(t.to_string());
        if let Err(e) = fs::remove_dir_all(&old) {
            eprintln!("warning: cannot remove the snapshot {}: {e}", old.display());
        }
    }
    Ok(Some(now))
}

/// Removes snapshots left half-written by an earlier run.
fn remove_partial(dir: &Path) {
    let Ok(listed) = fs::read_dir(dir) else {
        return;
    };
    for entry in listed.filter_map(|e| e.ok()) {
        let partial = entry
            .file_name()
            .to_str()
            .and_then(|n| n.strip_suffix(PARTIAL))
            .is_some_and(|t| parse_time(t).is_some());
        if partial && let Err(e) = fs::remove_dir_all(entry.path()) {
            eprintln!(
                "warning: cannot remove the unfinished snapshot {}: {e}",
                entry.path().display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!(
                "backup-snapshots-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            // A profile root is private to the user, as `profile` creates it.
            private_dir(&dir).unwrap();
            TempDir(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn the_newest_five_are_kept() {
        let times: Vec<u64> = (0..9).map(|i| NOW - i * 60).collect();
        let keep = retained(&times, NOW);
        assert_eq!(keep.len(), KEEP_NEWEST);
        assert!(keep.iter().all(|t| *t >= NOW - 4 * 60));
    }

    #[test]
    fn older_snapshots_survive_a_burst_of_new_ones() {
        // One snapshot a day for 40 days, then twenty starts in one afternoon.
        let mut times: Vec<u64> = (1..=40).map(|d| NOW - d * DAY).collect();
        times.extend((0..20).map(|i| NOW - i * 600));
        let keep = retained(&times, NOW);
        // The burst's five newest, and the newest at least 1, 2, 3, 7, 14 and 30 days old.
        let expected: BTreeSet<u64> = (0..5)
            .map(|i| NOW - i * 600)
            .chain([1, 2, 3, 7, 14, 30].map(|d| NOW - d * DAY))
            .collect();
        assert_eq!(keep, expected);
    }

    #[test]
    fn nothing_is_kept_of_nothing_and_a_clock_set_back_keeps_the_newest() {
        assert!(retained(&[], NOW).is_empty());
        // Snapshots "from the future" (the clock went back) are still the newest.
        let keep = retained(&[NOW + 100, NOW + 50], NOW);
        assert_eq!(keep, BTreeSet::from([NOW + 50, NOW + 100]));
    }

    fn settings_with_bookmark(url: &str) -> String {
        format!(r#"{{"bookmarks":[{{"url":"{url}","title":"T"}}]}}"#)
    }

    #[test]
    fn a_snapshot_is_taken_only_when_something_changed() {
        let profile = TempDir::new("change");
        let root = &profile.0;
        assert_eq!(take(root, NOW), Ok(None), "nothing to keep yet");
        fs::write(
            root.join("settings.json"),
            settings_with_bookmark("https://a.test/"),
        )
        .unwrap();
        assert_eq!(take(root, NOW), Ok(Some(NOW)));
        assert_eq!(take(root, NOW + 10), Ok(None), "unchanged");
        fs::write(
            root.join("settings.json"),
            settings_with_bookmark("https://b.test/"),
        )
        .unwrap();
        assert_eq!(take(root, NOW + 20), Ok(Some(NOW + 20)));
        assert_eq!(list(root), [NOW + 20, NOW]);
        let kept = fs::read_to_string(
            snapshots_dir(root)
                .join(NOW.to_string())
                .join("settings.json"),
        )
        .unwrap();
        assert!(kept.contains("a.test"));
    }

    #[cfg(unix)]
    #[test]
    fn snapshots_are_private_and_unchanged_files_are_shared() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let profile = TempDir::new("private");
        let root = &profile.0;
        fs::write(root.join("settings.json"), "{}").unwrap();
        take(root, NOW).unwrap();
        let empty = crate::security::permissions::Decisions::default().to_file(|_| true);
        fs::write(root.join("site-permissions.json"), empty).unwrap();
        take(root, NOW + 1).unwrap();
        let dir = snapshots_dir(root);
        for d in [root.join(DIR), dir.clone(), dir.join(NOW.to_string())] {
            assert_eq!(
                fs::metadata(&d).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        let a = fs::metadata(dir.join(NOW.to_string()).join("settings.json")).unwrap();
        let b = fs::metadata(dir.join((NOW + 1).to_string()).join("settings.json")).unwrap();
        assert_eq!(a.permissions().mode() & 0o777, 0o600);
        assert_eq!(a.ino(), b.ino(), "the unchanged file is linked, not copied");
    }

    #[test]
    fn a_broken_file_is_restored_from_the_newest_snapshot_that_reads() {
        let profile = TempDir::new("restore");
        let root = &profile.0;
        let file = root.join("settings.json");
        fs::write(&file, settings_with_bookmark("https://old.test/")).unwrap();
        take(root, NOW).unwrap();
        fs::write(&file, settings_with_bookmark("https://new.test/")).unwrap();
        take(root, NOW + 1).unwrap();
        // A snapshot damaged too is skipped for the one before it.
        fs::write(
            snapshots_dir(root)
                .join((NOW + 1).to_string())
                .join("settings.json"),
            "{",
        )
        .unwrap();
        fs::write(&file, "{\"bookmarks\":[").unwrap();
        let broken = restore_broken(root, NOW + 2);
        assert_eq!(broken.len(), 1);
        assert_eq!(
            broken[0].restored_from,
            Some(NOW),
            "{}",
            broken[0].message()
        );
        assert!(fs::read_to_string(&file).unwrap().contains("old.test"));
        let kept = broken[0].kept.clone().unwrap();
        assert_eq!(fs::read_to_string(&kept).unwrap(), "{\"bookmarks\":[");
        assert!(kept.starts_with(root.join(DIR).join(BROKEN)));
        assert!(
            broken[0]
                .message()
                .contains("restored from the snapshot of")
        );
        // Checked again, nothing is broken.
        assert!(restore_broken(root, NOW + 3).is_empty());
    }

    #[test]
    fn without_a_snapshot_the_broken_file_stays_and_a_copy_is_kept() {
        let profile = TempDir::new("nosnap");
        let root = &profile.0;
        let file = root.join("settings.json");
        fs::write(&file, "garbage").unwrap();
        let broken = restore_broken(root, NOW);
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].restored_from, None);
        assert_eq!(fs::read_to_string(&file).unwrap(), "garbage");
        assert_eq!(
            fs::read_to_string(broken[0].kept.as_ref().unwrap()).unwrap(),
            "garbage"
        );
        assert!(
            take(root, NOW + 1).unwrap().is_none(),
            "a broken file is never snapshotted"
        );
    }

    #[test]
    fn missing_files_are_not_restored() {
        let profile = TempDir::new("missing");
        let root = &profile.0;
        fs::write(root.join("settings.json"), "{}").unwrap();
        take(root, NOW).unwrap();
        fs::remove_file(root.join("settings.json")).unwrap();
        assert!(restore_broken(root, NOW + 1).is_empty());
        assert!(!root.join("settings.json").exists());
    }

    #[test]
    fn plugin_kept_files_are_checked_and_stray_directories_ignored() {
        let profile = TempDir::new("plugins");
        let root = &profile.0;
        let plugin = root.join("plugins").join("org.example.a");
        fs::create_dir_all(&plugin).unwrap();
        fs::create_dir_all(root.join("plugins").join("Not An Id")).unwrap();
        fs::write(
            root.join("plugins").join("Not An Id").join("config.json"),
            "x",
        )
        .unwrap();
        fs::write(plugin.join("config.json"), "{").unwrap();
        let names: Vec<String> = state_files(root).iter().map(|n| n.to_string()).collect();
        assert_eq!(names, ["plugins/org.example.a/config.json"]);
        let broken = restore_broken(root, NOW);
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].name.as_str(), "plugins/org.example.a/config.json");
    }

    #[test]
    fn half_written_snapshots_are_removed_and_never_listed() {
        let profile = TempDir::new("partial");
        let root = &profile.0;
        let partial = snapshots_dir(root).join(format!("{NOW}{PARTIAL}"));
        private_dir(&partial).unwrap();
        fs::write(partial.join("settings.json"), "{}").unwrap();
        assert!(list(root).is_empty());
        fs::write(root.join("settings.json"), "{}").unwrap();
        assert_eq!(take(root, NOW + 1), Ok(Some(NOW + 1)));
        assert!(!partial.exists());
        // Odd names in the directory are not snapshots.
        fs::create_dir_all(snapshots_dir(root).join("x1")).unwrap();
        assert_eq!(list(root), [NOW + 1]);
    }

    #[test]
    fn old_snapshots_are_pruned_to_the_retained_ones() {
        let profile = TempDir::new("prune");
        let root = &profile.0;
        for i in 0..8u64 {
            fs::write(
                root.join("settings.json"),
                settings_with_bookmark(&format!("https://{i}.test/")),
            )
            .unwrap();
            take(root, NOW + i).unwrap();
        }
        assert_eq!(
            list(root),
            (3..8).rev().map(|i| NOW + i).collect::<Vec<_>>()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_state_file_is_not_read() {
        let profile = TempDir::new("link");
        let root = &profile.0;
        let elsewhere = root.join("elsewhere.json");
        fs::write(&elsewhere, "{}").unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("settings.json")).unwrap();
        assert!(take(root, NOW).unwrap().is_none());
    }
}
