//! The session's files in the profile: the public key sessions are sealed to, this
//! run's sealed session, and the sessions of earlier runs waiting to be restored.
//!
//! ```text
//! <root>/session/                0700
//!   key                          KEY_FILE_LEN bytes, the Passwords keyring's inbox key
//!   key.next                     the next key, staged while the keys are rotated
//!   current                      this run's session, sealed
//!   waiting-<n>                  sessions of earlier runs not restored yet, n = 1, 2, …
//!
//! key file
//!   magic        8   "NLSESKY\0"
//!   version      2   1
//!   keyring     16   the keyring's id
//!   public      32   X25519 public key
//!
//! sealed session
//!   magic        8   "NLSESSF\0"
//!   version      2   1
//!   keyring     16   the keyring it is sealed to
//!   sealed       48 + n   HPKE enc (32), ciphertext of the plaintext (`super`), tag (16)
//!   AAD (HPKE)   = magic | version | keyring
//! ```
//!
//! Design constraints:
//! - A session is never overwritten before it was read: at start the last run's
//!   `current` becomes a `waiting-<n>` file (or is removed, when the setting says it is
//!   not to be restored), and waiting files are removed only once restored or
//!   discarded by the user, or when more than [`MAX_WAITING`] runs left one.
//! - The key file is public and cannot be authenticated while the keyring is locked.
//!   Its own magic keeps it apart from saved passwords' inbox key file (ADR 0027), which
//!   holds the same key but exists only while saving logins while locked is on.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vault::{INBOX_KEY_LEN, INBOX_OVERHEAD, InboxKey, KeyringId, Random, UnlockedKeyring};

use super::{MAX_PLAINTEXT_LEN, SavedSession};
use crate::passwords::logins::queue::read_small;
use crate::passwords::logins::store::{read_private_up_to, write_private};

const KEY_MAGIC: &[u8; 8] = b"NLSESKY\0";
const FILE_MAGIC: &[u8; 8] = b"NLSESSF\0";
const VERSION: u16 = 1;
/// Length of the key file.
pub const KEY_FILE_LEN: usize = 8 + 2 + 16 + INBOX_KEY_LEN;
/// Length of a sealed session's header, which is also its HPKE associated data.
const HEADER_LEN: usize = 8 + 2 + 16;
/// Most sessions of earlier runs kept waiting: each run that ends without its waiting
/// sessions being restored or discarded adds one. Beyond it the oldest are removed,
/// and the window says so.
pub const MAX_WAITING: usize = 8;

/// When the browser offers the tabs of the last run again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    /// At every start: the session is kept when the browser closes.
    #[default]
    EveryStart,
    /// Only after the browser did not close properly: a clean exit removes the session.
    AfterCrash,
    /// Never: nothing is written, and what was written before is removed.
    Never,
}

/// The directory of the session's files.
pub fn dir(root: &Path) -> PathBuf {
    root.join("session")
}

pub fn key_path(root: &Path) -> PathBuf {
    dir(root).join("key")
}

pub fn next_key_path(root: &Path) -> PathBuf {
    dir(root).join("key.next")
}

pub fn current_path(root: &Path) -> PathBuf {
    dir(root).join("current")
}

/// The key file for `key`.
pub fn encode_key(key: &InboxKey) -> Vec<u8> {
    let mut out = Vec::with_capacity(KEY_FILE_LEN);
    out.extend_from_slice(KEY_MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(key.keyring().as_bytes());
    out.extend_from_slice(key.as_bytes());
    out
}

/// Parses a key file, which must name `keyring`.
///
/// # Errors
/// Wrong size, magic, version or keyring.
pub fn decode_key(bytes: &[u8], keyring: KeyringId) -> Result<InboxKey, String> {
    if bytes.len() != KEY_FILE_LEN {
        return Err(format!(
            "the session's key has {} bytes, not {KEY_FILE_LEN}",
            bytes.len()
        ));
    }
    if &bytes[..8] != KEY_MAGIC {
        return Err("the session's key does not start with its magic".into());
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version != VERSION {
        return Err(format!(
            "the session's key has format version {version}, which this build does not read"
        ));
    }
    if &bytes[10..26] != keyring.as_bytes() {
        return Err("the session's key belongs to another keyring".into());
    }
    let mut public = [0u8; INBOX_KEY_LEN];
    public.copy_from_slice(&bytes[26..]);
    Ok(InboxKey::from_bytes(keyring, public))
}

/// Reads the key file at `path` for `keyring`; `Ok(None)` when there is none.
///
/// # Errors
/// The file cannot be read or does not hold a key of `keyring`.
pub fn read_key(path: &Path, keyring: KeyringId) -> Result<Option<InboxKey>, String> {
    match read_small(path, KEY_FILE_LEN) {
        Ok(Some(bytes)) => decode_key(&bytes, keyring).map(Some),
        Ok(None) => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn header(keyring: KeyringId) -> [u8; HEADER_LEN] {
    let mut out = [0u8; HEADER_LEN];
    out[..8].copy_from_slice(FILE_MAGIC);
    out[8..10].copy_from_slice(&VERSION.to_le_bytes());
    out[10..].copy_from_slice(keyring.as_bytes());
    out
}

/// A sealed session file of `plain` (an encoded [`SavedSession`]) for `key`.
///
/// # Errors
/// The random generator fails, or the key is not usable.
pub fn seal(key: &InboxKey, random: &mut dyn Random, plain: &[u8]) -> Result<Vec<u8>, String> {
    let header = header(key.keyring());
    let sealed = key
        .seal(random, &header, plain)
        .map_err(|e| format!("cannot seal the session: {e}"))?;
    let mut out = Vec::with_capacity(HEADER_LEN + sealed.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Opens a sealed session file with the unlocked `keyring` and parses it.
///
/// # Errors
/// Not a session file, sealed to another keyring or another key, changed, or a
/// plaintext that does not parse.
pub fn open(bytes: &[u8], keyring: &UnlockedKeyring) -> Result<SavedSession, String> {
    if bytes.len() < HEADER_LEN + INBOX_OVERHEAD {
        return Err(format!(
            "it has {} bytes, too few for a session",
            bytes.len()
        ));
    }
    let (head, sealed) = bytes.split_at(HEADER_LEN);
    if &head[..8] != FILE_MAGIC {
        return Err("it is not a saved session".into());
    }
    let version = u16::from_le_bytes([head[8], head[9]]);
    if version != VERSION {
        return Err(format!(
            "it has format version {version}, which this build does not read"
        ));
    }
    if &head[10..] != keyring.id().as_bytes() {
        return Err("it was sealed to another keyring".into());
    }
    let plain = keyring.open_inbox(head, sealed).map_err(|e| match e {
        vault::Error::OpenFailed => {
            "it does not open with this keyring: sealed to another key, or changed".to_string()
        }
        other => other.to_string(),
    })?;
    SavedSession::decode(&plain)
}

/// Reads a sealed session file (bounded, private to the user).
///
/// # Errors
/// The file cannot be read, is too large or is readable by other users.
pub fn read_sealed(path: &Path) -> io::Result<Vec<u8>> {
    read_private_up_to(path, MAX_PLAINTEXT_LEN + HEADER_LEN + INBOX_OVERHEAD)
}

/// The number of a waiting file's name (`waiting-<n>`, `n` a positive decimal without
/// leading zeros), and nothing else.
pub fn waiting_number(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("waiting-")?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The waiting sessions of `root`, oldest first.
///
/// # Errors
/// The directory exists but cannot be listed.
pub fn waiting(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    let entries = match fs::read_dir(dir(root)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if let Some(n) = entry.file_name().to_str().and_then(waiting_number) {
            found.push((n, entry.path()));
        }
    }
    found.sort();
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

/// What [`prepare`] found and did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Prepared {
    /// Sessions waiting to be restored.
    pub waiting: usize,
    /// Waiting sessions removed because more than [`MAX_WAITING`] were kept.
    pub dropped: usize,
    pub warnings: Vec<String>,
}

/// What happens to the session the last run left, decided from the setting and how it
/// ended: kept to be offered, or removed.
pub fn keep_last(mode: RestoreMode, unclean: bool) -> bool {
    match mode {
        RestoreMode::EveryStart => true,
        RestoreMode::AfterCrash => unclean,
        RestoreMode::Never => false,
    }
}

/// Run at start, before this run writes anything: the last run's session becomes a
/// waiting one, or is removed (see [`keep_last`]); with [`RestoreMode::Never`] the
/// waiting ones are removed too. Problems are warnings: the browser starts anyway.
pub fn prepare(root: &Path, mode: RestoreMode, unclean: bool) -> Prepared {
    let mut prepared = Prepared::default();
    let current = current_path(root);
    let mut waiting = match waiting(root) {
        Ok(waiting) => waiting,
        Err(e) => {
            prepared.warnings.push(format!(
                "cannot list the saved sessions in {}: {e}",
                dir(root).display()
            ));
            return prepared;
        }
    };
    if current.exists() {
        if keep_last(mode, unclean) {
            let next = waiting
                .last()
                .and_then(|p| p.file_name()?.to_str().and_then(waiting_number))
                .unwrap_or(0)
                + 1;
            let to = dir(root).join(format!("waiting-{next}"));
            match fs::rename(&current, &to) {
                Ok(()) => waiting.push(to),
                Err(e) => prepared.warnings.push(format!(
                    "cannot keep the last session ({e}); it stays in {} and is replaced by this run's",
                    current.display()
                )),
            }
        } else if let Err(e) = fs::remove_file(&current) {
            prepared.warnings.push(format!(
                "cannot remove the last session {}: {e}",
                current.display()
            ));
        }
    }
    let excess = if mode == RestoreMode::Never {
        waiting.len()
    } else {
        waiting.len().saturating_sub(MAX_WAITING)
    };
    for path in waiting.drain(..excess) {
        match fs::remove_file(&path) {
            Ok(()) => {
                if mode != RestoreMode::Never {
                    prepared.dropped += 1;
                }
            }
            Err(e) => prepared.warnings.push(format!(
                "cannot remove the saved session {}: {e}",
                path.display()
            )),
        }
    }
    if prepared.dropped > 0 {
        prepared.warnings.push(format!(
            "{} saved sessions of earlier runs were removed: more than {MAX_WAITING} were waiting to be restored",
            prepared.dropped
        ));
    }
    prepared.waiting = waiting.len();
    prepared
}

/// Writes `bytes` to `path` in the session's directory (temporary file, sync, rename;
/// 0600 in a 0700 directory).
///
/// # Errors
/// The directory cannot be made private or the file cannot be written.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_private(path, bytes)
}

/// Removes `path`; a file that is already gone is not an error.
///
/// # Errors
/// The file exists and cannot be removed.
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
