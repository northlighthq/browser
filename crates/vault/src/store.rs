//! Persistence of keyring files, injected into [`crate::Vault`].
//!
//! Keyring files hold no usable secret on their own, but they are what an infostealer
//! takes away to guess passphrases offline, so the filesystem store keeps them private
//! to the user and never leaves a half-written file behind. Sealed caller data is not
//! stored here; callers keep it wherever they need it.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::id::KeyringId;
use crate::keyring::format::MAX_FILE_LEN;

/// Where keyring files live.
pub trait Store {
    /// The ids of all stored keyrings, in ascending order.
    ///
    /// # Errors
    /// Any I/O error.
    fn list(&self) -> io::Result<Vec<KeyringId>>;

    /// The stored file of `id`.
    ///
    /// # Errors
    /// `NotFound` if there is none, `InvalidData` if it is larger than
    /// [`MAX_FILE_LEN`], or any I/O error.
    fn load(&self, id: &KeyringId) -> io::Result<Vec<u8>>;

    /// Stores a new keyring file.
    ///
    /// # Errors
    /// `AlreadyExists` if `id` is already stored, or any I/O error.
    fn create(&self, id: &KeyringId, bytes: &[u8]) -> io::Result<()>;

    /// Replaces the file of `id` atomically: after a crash either the old or the new
    /// file is stored, never a mix.
    ///
    /// # Errors
    /// `NotFound` if there is no file to replace, or any I/O error.
    fn replace(&self, id: &KeyringId, bytes: &[u8]) -> io::Result<()>;

    /// Deletes the file of `id`.
    ///
    /// # Errors
    /// `NotFound` if there is none, or any I/O error.
    fn delete(&self, id: &KeyringId) -> io::Result<()>;
}

/// A store in memory, for tests and for keyrings that must not outlive the session.
#[derive(Debug, Default)]
pub struct MemoryStore {
    files: Mutex<BTreeMap<KeyringId, Vec<u8>>>,
}

impl MemoryStore {
    fn files(&self) -> io::Result<std::sync::MutexGuard<'_, BTreeMap<KeyringId, Vec<u8>>>> {
        self.files
            .lock()
            .map_err(|_| io::Error::other("memory store lock poisoned by a panic"))
    }
}

fn not_found(id: &KeyringId) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no keyring {id}"))
}

impl Store for MemoryStore {
    fn list(&self) -> io::Result<Vec<KeyringId>> {
        Ok(self.files()?.keys().copied().collect())
    }

    fn load(&self, id: &KeyringId) -> io::Result<Vec<u8>> {
        self.files()?.get(id).cloned().ok_or_else(|| not_found(id))
    }

    fn create(&self, id: &KeyringId, bytes: &[u8]) -> io::Result<()> {
        let mut files = self.files()?;
        if files.contains_key(id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("keyring {id} already exists"),
            ));
        }
        files.insert(*id, bytes.to_vec());
        Ok(())
    }

    fn replace(&self, id: &KeyringId, bytes: &[u8]) -> io::Result<()> {
        let mut files = self.files()?;
        let slot = files.get_mut(id).ok_or_else(|| not_found(id))?;
        *slot = bytes.to_vec();
        Ok(())
    }

    fn delete(&self, id: &KeyringId) -> io::Result<()> {
        self.files()?
            .remove(id)
            .map(|_| ())
            .ok_or_else(|| not_found(id))
    }
}

/// File extension of keyring files.
const EXTENSION: &str = "keyring";

/// A directory with one `<keyring id>.keyring` file per keyring.
///
/// On Unix the directory is created with mode 0700 and files with mode 0600; on Windows
/// it is created with an access control list of its own that grants access to the user
/// and SYSTEM only, which the files inherit. Either way an existing directory or file
/// that other users can access is refused rather than used.
#[derive(Debug, Clone)]
pub struct DirStore {
    dir: PathBuf,
}

impl DirStore {
    /// Opens `dir`, creating it (and missing parents) if needed.
    ///
    /// # Errors
    /// Fails if `dir` cannot be created, is not a directory, or is accessible to other
    /// users (on Unix: the group or others).
    pub fn open(dir: &Path) -> io::Result<Self> {
        create_private_dir(dir)?;
        let metadata = fs::symlink_metadata(dir)?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a directory", dir.display()),
            ));
        }
        check_private(dir, &metadata)?;
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    fn path(&self, id: &KeyringId) -> PathBuf {
        self.dir.join(format!("{id}.{EXTENSION}"))
    }

    /// Makes a completed rename or removal durable.
    fn sync_dir(&self) -> io::Result<()> {
        #[cfg(unix)]
        {
            File::open(&self.dir)?.sync_all()
        }
        #[cfg(not(unix))]
        {
            // Windows cannot open a directory as a file to flush it; NTFS journals the
            // rename itself.
            Ok(())
        }
    }

    /// Writes a file that must not exist yet, so its mode is the one set here.
    fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
        #[cfg(windows)]
        let mut file = crate::acl::create_private_file(path)?;
        #[cfg(not(windows))]
        let mut file = {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(path)?
        };
        file.write_all(bytes)?;
        file.sync_all()
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(windows)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    crate::acl::create_private_dir(dir)
}

#[cfg(not(any(unix, windows)))]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "cannot create {} private to the user on {}",
            dir.display(),
            std::env::consts::OS
        ),
    ))
}

#[cfg(unix)]
fn check_private(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} has mode {mode:o}, accessible to other users; expected 700 or 600",
                path.display()
            ),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn check_private(path: &Path, _metadata: &fs::Metadata) -> io::Result<()> {
    crate::acl::check_dir(path)
}

#[cfg(not(any(unix, windows)))]
fn check_private(path: &Path, _metadata: &fs::Metadata) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "cannot check who can access {} on {}",
            path.display(),
            std::env::consts::OS
        ),
    ))
}

/// [`check_private`] for a file opened at `path`.
fn check_private_file(file: &File, path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        let _ = metadata;
        crate::acl::check_file(file, path)
    }
    #[cfg(not(windows))]
    {
        let _ = file;
        check_private(path, metadata)
    }
}

impl Store for DirStore {
    fn list(&self) -> io::Result<Vec<KeyringId>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let name = entry?.file_name();
            // Other files (temporary files of an interrupted write) are not keyrings.
            let Some(stem) = name
                .to_str()
                .and_then(|name| name.strip_suffix(&format!(".{EXTENSION}")))
            else {
                continue;
            };
            if let Some(id) = KeyringId::from_hex(stem) {
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }

    fn load(&self, id: &KeyringId) -> io::Result<Vec<u8>> {
        let path = self.path(id);
        let file = File::open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a regular file", path.display()),
            ));
        }
        check_private_file(&file, &path, &metadata)?;
        let mut bytes = Vec::new();
        // Read one byte more than allowed, so a file that grows while being read is
        // still caught.
        file.take(MAX_FILE_LEN as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_FILE_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} is larger than the maximum keyring file size {MAX_FILE_LEN}",
                    path.display()
                ),
            ));
        }
        Ok(bytes)
    }

    fn create(&self, id: &KeyringId, bytes: &[u8]) -> io::Result<()> {
        Self::write_new(&self.path(id), bytes)?;
        self.sync_dir()
    }

    fn replace(&self, id: &KeyringId, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(id);
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a regular file", path.display()),
            ));
        }
        let temporary = self.dir.join(format!("{id}.{EXTENSION}.tmp"));
        // A temporary file left by an interrupted write is stale; it is never read.
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        Self::write_new(&temporary, bytes)?;
        fs::rename(&temporary, &path)?;
        self.sync_dir()
    }

    fn delete(&self, id: &KeyringId) -> io::Result<()> {
        fs::remove_file(self.path(id))?;
        self.sync_dir()
    }
}
