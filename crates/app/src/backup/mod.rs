//! Profile backups (`docs/adr/0049-profile-backups.md`): local snapshots of the plain
//! state files, restored when one fails its check at start, and encrypted backup files
//! for moving the profile's state to another machine.
//!
//! The design constraint is the browser's: nothing that exists only in memory (history,
//! tab lists, private sessions) is ever written by either, and what is sealed in the
//! profile stays sealed in a backup. `format` and `inventory` are pure; `snapshots`
//! and `transfer` do the file I/O and run before CEF starts or on a worker thread.

pub mod format;
pub mod inventory;
pub mod snapshots;
pub mod transfer;

/// The current time in Unix seconds; 0 if the clock is before 1970, which only names
/// snapshots and kept files.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
