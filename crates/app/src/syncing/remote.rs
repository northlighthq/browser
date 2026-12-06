//! The user's own files on the sync connection, for the upload menu's
//! "From <storage>…" (ADR 0061, `docs/sync.md`).
//!
//! The connection, with its WebDAV app password, is sealed under the sync keyring and
//! only the vault's thread opens it: every call here asks that thread for it first, so
//! nothing is listed or read while the keyring is locked, and the password never
//! reaches the UI thread. Listing and reading are the read-only [`Browse`] calls rooted
//! at the folder or collection the user connected, which never show or read the
//! browser's own sync folder. Every call blocks and runs on a thread of its own, never
//! on CEF's threads.

use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;

use ::sync::Connection;

use super::storage::{self, Browse, Entry, StorageError};
use crate::passwords::keys::{SyncError, SyncJob};

/// Longest wait for the vault's thread, which answers at once when the keyring is
/// unlocked and may be busy with another keyring's unlock otherwise.
const VAULT_WAIT: Duration = Duration::from_secs(10);

/// Hands a job to the vault's thread.
pub type Vault<'a> = &'a dyn Fn(SyncJob) -> Result<(), String>;

/// The connection of the set-up sync group, from the vault's thread.
fn connection(vault: Vault) -> Result<Connection, String> {
    let (reply, answer) = mpsc::channel();
    vault(SyncJob::Session { reply })?;
    match answer.recv_timeout(VAULT_WAIT) {
        Ok(Ok(session)) => Ok(session.connection),
        Ok(Err(SyncError::Locked)) => Err("unlock sync to take files from its storage".to_string()),
        Ok(Err(SyncError::NotSetUp)) => Err("sync is not set up".to_string()),
        Ok(Err(SyncError::Failed(e))) => Err(e),
        Err(_) => Err("the key vault did not answer in time".to_string()),
    }
}

fn open(vault: Vault, allow_http_loopback: bool) -> Result<Box<dyn Browse>, String> {
    let connection = connection(vault)?;
    storage::open_files(&connection, allow_http_loopback).map_err(|e| e.to_string())
}

/// The entries of the folder at `path` (`/`-separated, `""`: the root the user
/// connected).
///
/// # Errors
/// The keyring is locked, sync is not set up, or the storage refused, in words.
pub fn list(vault: Vault, allow_http_loopback: bool, path: &str) -> Result<Vec<Entry>, String> {
    open(vault, allow_http_loopback)?
        .browse(path)
        .map_err(|e| e.to_string())
}

/// Copies the file at `path` into `out`, at most `limit` bytes; returns its size.
///
/// # Errors
/// As [`list`], and when the file is larger than `limit` or `out` refuses a write.
pub fn fetch(
    vault: Vault,
    allow_http_loopback: bool,
    path: &str,
    limit: u64,
    out: &mut dyn Write,
) -> Result<u64, String> {
    open(vault, allow_http_loopback)?
        .fetch(path, limit, out)
        .map_err(|e| match e {
            StorageError::NotFound(_) => "the file is no longer there".to_string(),
            e => e.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passwords::keys::SyncSession;
    use ::sync::DeviceId;
    use std::path::PathBuf;
    use vault::KeyringId;

    fn temp() -> PathBuf {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        let dir =
            std::env::temp_dir().join(format!("sync-remote-test-{}", ::sync::id::hex(&bytes)));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    /// A vault that answers like the vault's thread: the session with `folder` as the
    /// connection, or `locked`.
    fn vault(folder: Option<PathBuf>) -> impl Fn(SyncJob) -> Result<(), String> {
        move |job| {
            match job {
                SyncJob::Session { reply } => {
                    let answer = match &folder {
                        Some(path) => Ok(SyncSession {
                            group: KeyringId::from_hex(&"ab".repeat(16)).unwrap(),
                            device: DeviceId::from_bytes([1; 16]),
                            public: [2; 32],
                            name: "here".into(),
                            connection: Connection::Folder {
                                path: path.to_string_lossy().into_owned(),
                            },
                        }),
                        None => Err(SyncError::Locked),
                    };
                    reply.send(answer).unwrap();
                }
                _ => panic!("only the session is asked for"),
            }
            Ok(())
        }
    }

    #[test]
    fn the_users_files_are_listed_and_read_without_the_sync_folder() {
        let root = temp();
        std::fs::create_dir(root.join("northlight-sync")).unwrap();
        std::fs::write(root.join("northlight-sync").join("keyring"), b"sealed").unwrap();
        std::fs::write(root.join("cv.pdf"), b"pdf").unwrap();
        let v = vault(Some(root.clone()));
        let names: Vec<String> = list(&v, false, "")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["cv.pdf".to_string()]);
        let mut out = Vec::new();
        assert_eq!(fetch(&v, false, "cv.pdf", 10, &mut out).unwrap(), 3);
        assert_eq!(out, b"pdf");
        assert!(fetch(&v, false, "northlight-sync/keyring", 100, &mut Vec::new()).is_err());
        assert_eq!(
            fetch(&v, false, "gone.pdf", 10, &mut Vec::new()).unwrap_err(),
            "the file is no longer there"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nothing_is_listed_or_read_while_the_keyring_is_locked() {
        let v = vault(None);
        assert!(list(&v, false, "").unwrap_err().contains("unlock sync"));
        let mut out = Vec::new();
        assert!(fetch(&v, false, "a", 10, &mut out).is_err());
        assert!(out.is_empty());
    }
}
