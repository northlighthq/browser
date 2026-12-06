//! Storage connections: where synced files are kept (ADR 0057).
//!
//! A connection gives access to one directory the browser owns inside the storage the
//! user connected (`sync::group::DIR`), and only to files there whose names the sync
//! format uses ([`check_name`]), so nothing the browser does can touch the user's other
//! files. Every call blocks; callers run them on the sync thread, never on CEF's
//! threads. Errors say what failed in words for the settings page; they never carry a
//! password.
//!
//! [`Browse`] is the part a future "from remote storage" upload uses: it lists and reads
//! the user's own files, read only, and is never called by sync.

use std::fmt;

use ::sync::group::KEYRING_FILE;
use ::sync::secrets::Connection;

use super::{folder, webdav};

/// Largest file read from the storage: the largest sync file (16 MiB).
pub const MAX_READ_BYTES: usize = ::sync::file::MAX_FILE_BYTES;

/// Why a storage call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageError {
    /// The file or directory does not exist.
    NotFound(String),
    /// The server refused the user name or password, or the folder is not writable.
    Denied(String),
    /// Anything else, in words.
    Failed(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::NotFound(what)
            | StorageError::Denied(what)
            | StorageError::Failed(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for StorageError {}

/// The sync directory of one connection.
pub trait Storage: Send {
    /// Creates the sync directory if it does not exist yet.
    fn prepare(&self) -> Result<(), StorageError>;
    /// The names of the files in the sync directory (not directories), in any order.
    fn list(&self) -> Result<Vec<String>, StorageError>;
    /// Reads a file, at most [`MAX_READ_BYTES`].
    fn read(&self, name: &str) -> Result<Vec<u8>, StorageError>;
    /// Writes a file, replacing one of the same name.
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), StorageError>;
    /// Deletes a file; one that is already gone is not an error.
    fn delete(&self, name: &str) -> Result<(), StorageError>;
    /// Removes the sync directory if it is empty. Never removes anything else.
    fn remove_if_empty(&self) -> Result<(), StorageError>;
}

/// An entry of the user's files, as an upload's file chooser lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    /// Size in bytes, for files whose size is known.
    pub size: Option<u64>,
}

/// Read-only access to the user's own files in the connected storage.
// Used by the upload menu's "from remote storage", which is built on this later.
#[allow(dead_code)]
pub trait Browse: Send {
    /// The entries of the directory at `path`, relative to the connection's root
    /// (`""`: the root). `path` uses `/` and has no `.` or `..` segments.
    fn browse(&self, path: &str) -> Result<Vec<Entry>, StorageError>;
    /// Reads the file at `path`, at most `limit` bytes.
    fn fetch(&self, path: &str, limit: usize) -> Result<Vec<u8>, StorageError>;
}

/// Refuses every name but the sync keyring's and those the sync format writes, so a
/// connection can never be asked to read, write or delete anything else.
pub fn check_name(name: &str) -> Result<(), StorageError> {
    if name == KEYRING_FILE || ::sync::is_file_name(name) {
        Ok(())
    } else {
        Err(StorageError::Failed(format!(
            "{name:?} is not a name the browser writes in its sync folder"
        )))
    }
}

/// Checks a relative path for [`Browse`]: `/`-separated, no empty, `.` or `..`
/// segments, no control characters or backslashes.
#[allow(dead_code)]
pub fn check_browse_path(path: &str) -> Result<Vec<&str>, StorageError> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let segments: Vec<&str> = path.split('/').collect();
    let bad = |s: &&str| {
        s.is_empty() || *s == "." || *s == ".." || s.chars().any(|c| c.is_control() || c == '\\')
    };
    if segments.iter().any(bad) {
        return Err(StorageError::Failed(format!(
            "{path:?} is not a usable path"
        )));
    }
    Ok(segments)
}

/// Opens `connection`'s sync directory. `allow_http_loopback`: the end-to-end test's
/// switch, which lets WebDAV use plain http to a loopback address on a throwaway profile.
///
/// # Errors
/// The folder is not an absolute path to a directory, or the WebDAV address is not
/// usable (see `webdav::Address`).
pub fn open(
    connection: &Connection,
    allow_http_loopback: bool,
) -> Result<Box<dyn Storage>, StorageError> {
    match connection {
        Connection::Folder { path } => Ok(Box::new(folder::Folder::open(path)?)),
        Connection::WebDav {
            url,
            user,
            password,
        } => Ok(Box::new(webdav::WebDav::open(
            url,
            user,
            password,
            allow_http_loopback,
        )?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_formats_names_pass() {
        assert!(check_name("keyring").is_ok());
        assert!(check_name(&format!("{}.nls", "0a".repeat(16))).is_ok());
        for bad in [
            "",
            ".",
            "..",
            "../keyring",
            "keyring/",
            "Keyring",
            "settings.json",
            &format!("{}.nls", "0A".repeat(16)),
            &format!("../{}.nls", "0a".repeat(16)),
            &format!("{}.nls/x", "0a".repeat(16)),
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn browse_paths_stay_inside_the_root() {
        assert_eq!(check_browse_path("").unwrap(), Vec::<&str>::new());
        assert_eq!(check_browse_path("a/b c").unwrap(), vec!["a", "b c"]);
        for bad in ["/a", "a/", "a//b", "..", "a/../b", "./a", "a\\b", "a\u{0}b"] {
            assert!(check_browse_path(bad).is_err(), "{bad:?}");
        }
    }
}
