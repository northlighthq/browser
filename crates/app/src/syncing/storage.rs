//! Storage connections: where synced files are kept (ADR 0057).
//!
//! A connection gives access to one directory the browser owns inside the storage the
//! user connected (`sync::group::DIR`), and only to files there whose names the sync
//! format uses ([`check_name`]), so nothing the browser does can touch the user's other
//! files. Every call blocks; callers run them on the sync thread, never on CEF's
//! threads. Errors say what failed in words for the settings page; they never carry a
//! password.
//!
//! [`Browse`] is the part the upload menu's "From <storage>…" uses (ADR 0061): it lists
//! and reads the user's own files, read only, from the folder or collection the user
//! connected, and is never called by sync. The browser's own sync folder inside it is
//! neither listed nor readable through it ([`check_user_path`], [`shown`]), so a page
//! can never be handed the sync format's files.

use std::fmt;
use std::io::Write;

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
pub trait Browse: Send {
    /// The entries of the directory at `path`, relative to the connection's root
    /// (`""`: the root), without the browser's sync folder, links, and entries whose
    /// names are not one usable file name ([`shown`]). `path` is checked with
    /// [`check_user_path`].
    fn browse(&self, path: &str) -> Result<Vec<Entry>, StorageError>;
    /// Copies the file at `path` (checked with [`check_user_path`]) into `out` and
    /// returns how many bytes it has. Fails, after writing at most `limit` bytes, when
    /// it holds more than `limit`; also fails when `out` refuses a write (which is how
    /// the caller stops a fetch).
    fn fetch(&self, path: &str, limit: u64, out: &mut dyn Write) -> Result<u64, StorageError>;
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

/// Checks a path into the user's files ([`check_browse_path`]) and refuses one inside the
/// browser's sync folder, in any case: case-insensitive file systems and servers would
/// serve it under another spelling.
pub fn check_user_path(path: &str) -> Result<Vec<&str>, StorageError> {
    let segments = check_browse_path(path)?;
    if segments
        .first()
        .is_some_and(|first| first.eq_ignore_ascii_case(::sync::group::DIR))
    {
        return Err(StorageError::NotFound(
            "the browser's sync folder is not one of your files".into(),
        ));
    }
    Ok(segments)
}

/// Whether an entry named `name`, listed in the directory at `path`, is shown: one
/// usable file name (not empty, `.` or `..`, no `/`, backslash or control character),
/// and not the browser's sync folder at the root.
pub fn shown(path: &str, name: &str) -> bool {
    let usable = !name.is_empty()
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\');
    usable && !(path.is_empty() && name.eq_ignore_ascii_case(::sync::group::DIR))
}

/// Copies `from` into `out`, failing as soon as more than `limit` bytes arrived (none of
/// those past the limit are written); `what` names the file in errors.
pub fn copy_limited(
    from: &mut dyn std::io::Read,
    limit: u64,
    out: &mut dyn Write,
    what: &str,
) -> Result<u64, StorageError> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = from
            .read(&mut buffer)
            .map_err(|e| StorageError::Failed(format!("cannot read {what}: {}", e.kind())))?;
        if n == 0 {
            return Ok(total);
        }
        total += n as u64;
        if total > limit {
            return Err(StorageError::Failed(format!(
                "{what} is larger than {limit} bytes"
            )));
        }
        out.write_all(&buffer[..n])
            .map_err(|e| StorageError::Failed(format!("cannot keep {what}: {}", e.kind())))?;
    }
}

/// How the upload menu names a connection, without any secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// The folder's own name, or the WebDAV server's host.
    pub name: String,
    /// A server rather than a folder on this computer.
    pub web: bool,
}

/// The [`Label`] of `connection`.
pub fn label(connection: &Connection) -> Label {
    match connection {
        Connection::Folder { path } => Label {
            name: std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path.clone()),
            web: false,
        },
        Connection::WebDav { url, .. } => {
            let rest = url.split_once("://").map_or(url.as_str(), |(_, r)| r);
            let authority = rest.split('/').next().unwrap_or(rest);
            let host = match authority.strip_prefix('[') {
                Some(v6) => v6.split(']').next().unwrap_or(v6),
                None => authority.split(':').next().unwrap_or(authority),
            };
            Label {
                name: host.to_string(),
                web: true,
            }
        }
    }
}

/// Opens the user's files of `connection`, read only, rooted at the folder or collection
/// the user connected; `allow_http_loopback` as for [`open`].
///
/// # Errors
/// As [`open`].
pub fn open_files(
    connection: &Connection,
    allow_http_loopback: bool,
) -> Result<Box<dyn Browse>, StorageError> {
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

    #[test]
    fn the_sync_folder_is_never_a_path_into_the_users_files() {
        assert!(check_user_path("").is_ok());
        assert!(check_user_path("docs/northlight-sync").is_ok());
        for bad in [
            "northlight-sync",
            "northlight-sync/keyring",
            "Northlight-Sync/keyring",
            "NORTHLIGHT-SYNC",
            "../northlight-sync",
        ] {
            assert!(check_user_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_usable_names_are_shown_and_never_the_sync_folder_at_the_root() {
        assert!(shown("", "report.pdf"));
        assert!(shown("docs", "northlight-sync"));
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "a\nb",
            "northlight-sync",
            "NorthLight-Sync",
        ] {
            assert!(!shown("", bad), "{bad:?}");
        }
    }

    #[test]
    fn a_copy_stops_past_its_limit_without_writing_beyond_it() {
        let mut out = Vec::new();
        assert_eq!(
            copy_limited(&mut &b"hello"[..], 5, &mut out, "f").unwrap(),
            5
        );
        assert_eq!(out, b"hello");
        let mut out = Vec::new();
        assert!(copy_limited(&mut &b"hello"[..], 4, &mut out, "f").is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn labels_hold_no_secret() {
        let dav = Connection::WebDav {
            url: "https://cloud.example:8443/remote.php/dav/files/me/".into(),
            user: "me".into(),
            password: vault::Zeroizing::new("app password".into()),
        };
        assert_eq!(
            label(&dav),
            Label {
                name: "cloud.example".into(),
                web: true
            }
        );
        let v6 = Connection::WebDav {
            url: "https://[2001:db8::1]:8443/dav/".into(),
            user: "me".into(),
            password: vault::Zeroizing::new("pw".into()),
        };
        assert_eq!(label(&v6).name, "2001:db8::1");
        let folder = Connection::Folder {
            path: "/home/me/Sync".into(),
        };
        assert_eq!(
            label(&folder),
            Label {
                name: "Sync".into(),
                web: false
            }
        );
    }
}
