//! Installed plugins on disk (`docs/plugins/packages.md`, section 6): the install
//! records, the packages kept for each plugin, and the files the browser reads and
//! writes for them. Every function here does file I/O and runs on a worker thread.
//!
//! ```text
//! <profile>/plugins/
//!   installed.json             install records (`plugins::install::records`)
//!   seal                       the plugin-set seal, sealed under the Passwords keyring
//!   <id>/<version>.package     the verified package, as chosen, for the installed
//!                              version and the one kept for "Roll back"
//!   <id>/grants.sealed         sensitive grants, sealed under the Passwords keyring
//!   marketplaces.json          the user's marketplaces, their pinned keys and the last
//!                              index accepted from each (`plugins::install::marketplaces`)
//! ```
//!
//! The profile is writable by any program of the user, so nothing read here is trusted:
//! records are parsed strictly and every package is verified again by its caller
//! (`plugins::install`). Files are read without following symbolic links, directories
//! that are links are refused, and everything is written private to the user and
//! atomically (`passwords::logins::store::write_private`).

// Plugins are installed only on Linux (`shell::plugin_install`); elsewhere this code is
// built but not called.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

mod load;

pub use load::*;

use crate::passwords::logins::store::{private_dir, write_private};
use package::container::MAX_PACKAGE;
use plugins::install::marketplaces;
use plugins::install::records::{self, MAX_FILE, Record, Records};
use plugins::install::seal;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// The directory of installed plugins in the profile root.
pub const DIR: &str = "plugins";
/// The install records' file name.
pub const RECORDS: &str = "installed.json";
/// The plugin-set seal's file name.
pub const SEAL: &str = "seal";
/// A plugin's sealed sensitive grants, in its directory.
pub const GRANTS: &str = "grants.sealed";
/// The user's marketplaces' file name.
pub const MARKETPLACES: &str = "marketplaces.json";
/// The install records as last sealed, kept unsealed beside them
/// (`plugins::install::seal`). The underscore keeps it apart from plugin ids.
pub const SEALED_RECORDS: &str = "sealed_records.json";
/// A plugin's sensitive grants revoked while the keyring was locked, in its directory.
pub const REVOKED: &str = "grants.revoked";

/// The installed plugins of one profile.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// The store of the profile whose root is `profile`.
    pub fn of_profile(profile: &Path) -> Store {
        Store {
            root: profile.join(DIR),
        }
    }

    #[cfg(test)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory of plugin `id`, which must have passed `manifest::check_id` (a
    /// reverse-DNS name: no `/`, no `..`).
    fn dir_of(&self, id: &str) -> Result<PathBuf, String> {
        package::manifest::check_id(id).map_err(|e| format!("plugin id {id:?} {e}"))?;
        Ok(self.root.join(id))
    }

    /// The file of `id`'s package of `version` (a version `Version::parse` accepted:
    /// only `[0-9A-Za-z.-]`).
    pub fn package_file(&self, id: &str, version: &str) -> Result<PathBuf, String> {
        if version.is_empty()
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            || version.starts_with('.')
        {
            return Err(format!("{version:?} is not a version"));
        }
        Ok(self.dir_of(id)?.join(format!("{version}.package")))
    }

    /// The file of `id`'s sealed sensitive grants.
    pub fn grants_file(&self, id: &str) -> Result<PathBuf, String> {
        Ok(self.dir_of(id)?.join(GRANTS))
    }

    pub fn seal_file(&self) -> PathBuf {
        self.root.join(SEAL)
    }

    /// The install records and the bytes they were read from; none (and no bytes) when
    /// nothing is installed. Fails when the file cannot be read or its outer shape is
    /// wrong, in which case no plugin is loaded.
    pub fn read_records(&self) -> Result<(Vec<u8>, Records), String> {
        refuse_link(&self.root)?;
        let file = self.root.join(RECORDS);
        let bytes = match read_no_follow(&file, MAX_FILE) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok((Vec::new(), Records::default()));
            }
            Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
        };
        let records = records::parse(&bytes).map_err(|e| format!("{} {e}", file.display()))?;
        Ok((bytes, records))
    }

    /// Writes the install records; returns the bytes written, for the seal.
    pub fn write_records(&self, list: &[&Record]) -> Result<Vec<u8>, String> {
        let bytes = records::serialize(list)?;
        self.ensure_root()?;
        let file = self.root.join(RECORDS);
        write_private(&file, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
        Ok(bytes)
    }

    /// The copy of the install records as last sealed; `None` when none was kept.
    pub fn read_sealed_records(&self) -> Result<Option<Vec<u8>>, String> {
        refuse_link(&self.root)?;
        let file = self.root.join(SEALED_RECORDS);
        match read_no_follow(&file, MAX_FILE) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", file.display())),
        }
    }

    /// Keeps `bytes`, the install records just sealed, as their copy.
    pub fn write_sealed_records(&self, bytes: &[u8]) -> Result<(), String> {
        self.ensure_root()?;
        let file = self.root.join(SEALED_RECORDS);
        write_private(&file, bytes).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }

    /// Plugin `id`'s tombstone of revoked sensitive grants; `None` when it has none.
    pub fn read_revoked(&self, id: &str) -> Result<Option<Vec<u8>>, String> {
        refuse_link(&self.root)?;
        refuse_link(&self.dir_of(id)?)?;
        let file = self.dir_of(id)?.join(REVOKED);
        match read_no_follow(&file, seal::MAX_PLAIN) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", file.display())),
        }
    }

    /// Writes plugin `id`'s tombstone, or removes it when `bytes` is `None`.
    pub fn write_revoked(&self, id: &str, bytes: Option<&[u8]>) -> Result<(), String> {
        let file = self.dir_of(id)?.join(REVOKED);
        match bytes {
            Some(bytes) => {
                self.prepare(Some(id))?;
                write_private(&file, bytes)
                    .map_err(|e| format!("cannot write {}: {e}", file.display()))
            }
            None => {
                refuse_link(&self.root)?;
                refuse_link(&self.dir_of(id)?)?;
                match fs::remove_file(&file) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(format!("cannot delete {}: {e}", file.display())),
                }
            }
        }
    }

    /// The user's marketplaces; none when the file does not exist. Fails when the file
    /// cannot be read or does not validate.
    pub fn read_marketplaces(&self) -> Result<marketplaces::List, String> {
        refuse_link(&self.root)?;
        let file = self.root.join(MARKETPLACES);
        let bytes = match read_no_follow(&file, marketplaces::MAX_FILE) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(marketplaces::List::default());
            }
            Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
        };
        marketplaces::parse(&bytes).map_err(|e| format!("{} {e}", file.display()))
    }

    /// Writes the user's marketplaces.
    pub fn write_marketplaces(&self, list: &marketplaces::List) -> Result<(), String> {
        let bytes = marketplaces::serialize(list)?;
        self.ensure_root()?;
        let file = self.root.join(MARKETPLACES);
        write_private(&file, &bytes).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }

    /// Reads `id`'s package of `version`, at most a package's size.
    pub fn read_package(&self, id: &str, version: &str) -> Result<Vec<u8>, String> {
        refuse_link(&self.root)?;
        refuse_link(&self.dir_of(id)?)?;
        let file = self.package_file(id, version)?;
        read_no_follow(&file, MAX_PACKAGE)
            .map_err(|e| format!("cannot read {}: {e}", file.display()))
    }

    /// Keeps `bytes` as `id`'s package of `version`.
    pub fn write_package(&self, id: &str, version: &str, bytes: &[u8]) -> Result<(), String> {
        self.prepare(Some(id))?;
        let file = self.package_file(id, version)?;
        write_private(&file, bytes).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }

    /// Deletes `id`'s packages of versions other than `keep` (what the records name: the
    /// installed version and the one kept for "Roll back").
    pub fn prune_packages(&self, id: &str, keep: &[&str]) -> Result<(), String> {
        let dir = self.dir_of(id)?;
        refuse_link(&dir)?;
        let listed = match fs::read_dir(&dir) {
            Ok(listed) => listed,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("cannot list {}: {e}", dir.display())),
        };
        for item in listed {
            let item = item.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
            let name = item.file_name();
            let Some(version) = name.to_str().and_then(|n| n.strip_suffix(".package")) else {
                continue;
            };
            if !keep.contains(&version) {
                let file = dir.join(&name);
                fs::remove_file(&file)
                    .map_err(|e| format!("cannot delete {}: {e}", file.display()))?;
            }
        }
        Ok(())
    }

    /// Deletes everything of plugin `id`: its packages, its sealed grants and any store
    /// kept in its directory. A link in place of the directory is removed, not followed.
    pub fn remove_plugin(&self, id: &str) -> Result<(), String> {
        let dir = self.dir_of(id)?;
        let meta = match fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
        };
        let removed = if meta.is_dir() {
            fs::remove_dir_all(&dir)
        } else {
            fs::remove_file(&dir)
        };
        removed.map_err(|e| format!("cannot delete {}: {e}", dir.display()))
    }

    /// Creates the plugins directory, and `id`'s directory when given, private to the
    /// user, refusing either when it is a symbolic link.
    pub fn prepare(&self, id: Option<&str>) -> Result<(), String> {
        self.ensure_root()?;
        if let Some(id) = id {
            let dir = self.dir_of(id)?;
            refuse_link(&dir)?;
            private_dir(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        Ok(())
    }

    fn ensure_root(&self) -> Result<(), String> {
        refuse_link(&self.root)?;
        private_dir(&self.root).map_err(|e| format!("cannot create {}: {e}", self.root.display()))
    }
}

/// Refuses `path` when it is a symbolic link; a missing path is fine.
fn refuse_link(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "{} is a symbolic link; the browser does not follow links there",
            path.display()
        )),
        _ => Ok(()),
    }
}

/// Reads the regular file `file` without following a symbolic link, refusing one
/// larger than `limit` bytes before reading more than one byte past it.
pub fn read_no_follow(file: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let handle = options.open(file)?;
    read_regular(handle, file, limit)
}

/// Reads a package file the user chose: a regular file (the user may choose a link,
/// which is followed: the choice was theirs), at most a package's size.
pub fn read_chosen(file: &Path) -> io::Result<Vec<u8>> {
    let handle = File::open(file)?;
    read_regular(handle, file, MAX_PACKAGE)
}

fn read_regular(handle: File, file: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let meta = handle.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular file", file.display()),
        ));
    }
    if meta.len() > limit as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is larger than {} KiB", file.display(), limit / 1024),
        ));
    }
    let mut bytes = Vec::new();
    // One byte more than allowed, to tell a file at the limit from one that grew.
    handle.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is larger than {} KiB", file.display(), limit / 1024),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
#[cfg(unix)]
mod tests;
