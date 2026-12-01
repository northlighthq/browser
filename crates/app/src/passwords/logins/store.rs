//! Where saved logins live on disk: one sealed file per store.
//!
//! A store is the logins of one keyring and one scope: the "Passwords" keyring holds the
//! main store (default tabs) and one store per unprotected container, so a container's
//! logins are never offered in another session; a protected container's keyring holds
//! that container's store. Each file is the record format (`record`) sealed whole under
//! its keyring with a context naming the scope, so a file cannot be passed off as
//! another scope's or another keyring's.
//!
//! Files are written to a temporary file, synced and renamed, with mode 0600 in a
//! directory with mode 0700 (on Windows, in a directory whose access control list,
//! inherited by the files, admits the user and SYSTEM only). Rotating a keyring's master secret writes the re-sealed
//! file beside the old one (`.next`) before the keyring changes and renames it after
//! (the vault's two-phase rekey); [`load`] finishes or discards an interrupted rotation.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use vault::{Error, KeyringId, OsRandom, UnlockedKeyring, Vault, Zeroizing};

use super::record::{Logins, MAX_PLAINTEXT_LEN};

/// Which logins of a keyring a store holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// Default tabs.
    Main,
    /// Tabs of one container.
    Container(u32),
}

impl Scope {
    fn stem(self) -> String {
        match self {
            Scope::Main => "main".into(),
            Scope::Container(id) => format!("container-{id}"),
        }
    }

    /// The sealing context: binds the file to its scope (the vault binds it to the
    /// keyring).
    pub fn context(self) -> Vec<u8> {
        format!("saved logins v1|{}", self.stem()).into_bytes()
    }
}

/// The file of a store.
pub fn path(dir: &Path, keyring: KeyringId, scope: Scope) -> PathBuf {
    dir.join(format!("{keyring}.{}.logins", scope.stem()))
}

/// The files of every store of `keyring` in `dir`, with their scopes.
///
/// # Errors
/// The directory cannot be read.
pub fn stores_of(dir: &Path, keyring: KeyringId) -> io::Result<Vec<(Scope, PathBuf)>> {
    let mut found = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(e) => return Err(e),
    };
    let prefix = format!("{keyring}.");
    for entry in entries {
        let name = entry?.file_name();
        let Some(stem) = name
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix))
            .and_then(|n| n.strip_suffix(".logins"))
        else {
            continue;
        };
        let scope = match stem {
            "main" => Scope::Main,
            other => match other.strip_prefix("container-").and_then(|digits| {
                digits
                    .parse::<u32>()
                    .ok()
                    .filter(|id| id.to_string() == digits)
            }) {
                Some(id) => Scope::Container(id),
                None => continue,
            },
        };
        found.push((scope, path(dir, keyring, scope)));
    }
    found.sort();
    Ok(found)
}

fn next_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".next");
    PathBuf::from(name)
}

/// Reads a file that is private to the user, refusing anything larger than a sealed
/// maximal plaintext.
pub fn read_private(file: &Path) -> io::Result<Vec<u8>> {
    read_private_up_to(file, MAX_PLAINTEXT_LEN)
}

/// Reads a file that is private to the user, refusing anything larger than a sealed
/// plaintext of `max_plaintext` bytes.
pub fn read_private_up_to(file: &Path, max_plaintext: usize) -> io::Result<Vec<u8>> {
    let handle = File::open(file)?;
    let meta = handle.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular file", file.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} has mode {mode:o}, accessible to other users",
                    file.display()
                ),
            ));
        }
    }
    #[cfg(windows)]
    vault::acl::check_file(&handle, file)?;
    let limit = (max_plaintext + 1024) as u64;
    let mut bytes = Vec::new();
    handle.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is larger than any sealed file of its kind",
                file.display()
            ),
        ));
    }
    Ok(bytes)
}

/// Creates `dir` with mode 0700 (on Windows: an access control list for the user and
/// SYSTEM only) if it is missing, and refuses one others can access.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        match fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
        {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let mode = fs::symlink_metadata(dir)?.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} has mode {mode:o}, accessible to other users",
                    dir.display()
                ),
            ));
        }
        Ok(())
    }
    // The directory gets an access control list of its own that the files inherit.
    #[cfg(windows)]
    {
        vault::acl::create_private_dir(dir)?;
        vault::acl::check_dir(dir)
    }
    #[cfg(not(any(unix, windows)))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "cannot create {} private to the user on {}",
            dir.display(),
            std::env::consts::OS
        ),
    ))
}

/// Writes `bytes` to `file` atomically: a temporary file with mode 0600, synced, then
/// renamed over `file`, and the directory synced.
pub fn write_private(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = file
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a file needs a directory"))?;
    private_dir(dir)?;
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    #[cfg(windows)]
    let mut handle = vault::acl::create_private_file(&temporary)?;
    #[cfg(not(windows))]
    let mut handle = {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&temporary)?
    };
    handle.write_all(bytes)?;
    handle.sync_all()?;
    drop(handle);
    fs::rename(&temporary, file)?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// Why a store could not be read or written.
#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    /// The file does not open under the keyring and scope: it was modified, moved from
    /// another keyring or scope, or the keyring was replaced.
    Vault(Error),
    /// The plaintext does not follow the format.
    Format(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "cannot read or write the saved logins: {e}"),
            StoreError::Vault(e) => write!(f, "the saved logins cannot be opened: {e}"),
            StoreError::Format(e) => write!(f, "the saved logins are damaged: {e}"),
        }
    }
}

/// Opens the store in `file` (empty if there is none). If a rotation of the keyring was
/// interrupted, the file that opens under the keyring now is kept and the other is
/// removed.
///
/// # Errors
/// See [`StoreError`]. A file that fails to open is never replaced by an empty store.
pub fn load(file: &Path, keyring: &UnlockedKeyring, scope: Scope) -> Result<Logins, StoreError> {
    match open_sealed(file, keyring, &scope.context())? {
        Some(plain) => Logins::decode(&plain).map_err(StoreError::Format),
        None => Ok(Logins::default()),
    }
}

/// Opens the file `file` sealed under `keyring` with `context`; `None` when there is
/// none. Finishes or discards an interrupted rotation as [`load`] does, so every file a
/// rotation re-seals can be read with it.
///
/// # Errors
/// See [`StoreError`].
pub fn open_sealed(
    file: &Path,
    keyring: &UnlockedKeyring,
    context: &[u8],
) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
    let next = next_path(file);
    let open = |bytes: &[u8]| keyring.open(context, bytes).map_err(StoreError::Vault);
    let current = match read_private(file) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(StoreError::Io(e)),
    };
    let pending = match read_private(&next) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(StoreError::Io(e)),
    };
    match (current, pending) {
        (None, None) => Ok(None),
        (Some(bytes), None) => open(&bytes).map(Some),
        (current, Some(next_bytes)) => {
            // The rotation was interrupted. Before its commit, the current file still
            // opens and the next one is stale; after it, only the next one opens.
            if let Some(bytes) = &current
                && let Ok(plain) = open(bytes)
            {
                fs::remove_file(&next).map_err(StoreError::Io)?;
                return Ok(Some(plain));
            }
            let plain = open(&next_bytes)?;
            fs::rename(&next, file).map_err(StoreError::Io)?;
            Ok(Some(plain))
        }
    }
}

/// Seals `plain` under `keyring` with `context` and writes it to `file`.
///
/// # Errors
/// See [`StoreError`].
pub fn save_sealed(
    file: &Path,
    vault: &mut Vault<vault::DirStore, OsRandom>,
    keyring: &UnlockedKeyring,
    context: &[u8],
    plain: &[u8],
) -> Result<(), StoreError> {
    let sealed = vault
        .seal(keyring, context, plain)
        .map_err(StoreError::Vault)?;
    write_private(file, &sealed).map_err(StoreError::Io)
}

/// Seals `logins` under `keyring` for `scope` and writes them to `file`.
///
/// # Errors
/// See [`StoreError`].
pub fn save(
    file: &Path,
    vault: &mut Vault<vault::DirStore, OsRandom>,
    keyring: &UnlockedKeyring,
    scope: Scope,
    logins: &Logins,
) -> Result<(), StoreError> {
    let plain = logins.encode().map_err(StoreError::Format)?;
    let sealed = vault
        .seal(keyring, &scope.context(), &plain)
        .map_err(StoreError::Vault)?;
    write_private(file, &sealed).map_err(StoreError::Io)
}

/// Every store of `keyring` as (context, sealed bytes), for a rekey.
///
/// # Errors
/// A file cannot be read.
pub fn sealed_stores(dir: &Path, keyring: KeyringId) -> io::Result<Vec<(Scope, PathBuf, Vec<u8>)>> {
    let mut out = Vec::new();
    for (scope, file) in stores_of(dir, keyring)? {
        let bytes = read_private(&file)?;
        out.push((scope, file, bytes));
    }
    Ok(out)
}

/// The first phase of a rekey's file side: the re-sealed files beside the old ones.
///
/// # Errors
/// A file cannot be written.
pub fn stage(file: &Path, resealed: &[u8]) -> io::Result<()> {
    write_private(&next_path(file), resealed)
}

/// The last phase: the re-sealed file replaces the old one.
///
/// # Errors
/// The rename fails; [`load`] finishes it later.
pub fn finish(file: &Path) -> io::Result<()> {
    fs::rename(next_path(file), file)
}

/// Removes a staged file after a rekey that was not committed.
pub fn unstage(file: &Path) {
    let _ = fs::remove_file(next_path(file));
}
