//! The browser's side of end-to-end encrypted sync (ADR 0057, `docs/sync.md`): the
//! storage connections, what syncs out of the settings, and the thread that runs sync
//! rounds. The format and the merge are the `sync` crate's; the keys stay on the vault's
//! thread (`passwords::keys`), which seals and opens every file.
//!
//! Design constraints:
//! - No request before the user turns sync on, and none while the sync keyring is
//!   locked: without the keyring nothing can be read or written, and nothing falls back
//!   to unencrypted data.
//! - All storage I/O runs on the `sync` thread, never on CEF's threads.
//! - What another device wrote is input: it is checked by the `sync` crate (signatures,
//!   counters) and by the settings' own checks before it is applied.

pub mod folder;
pub mod records;
pub mod remote;
pub mod storage;
pub mod tabs;
pub mod webdav;
pub mod worker;
