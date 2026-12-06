//! A local folder as storage: a directory another program may synchronise (Syncthing,
//! a mounted share).
//!
//! Files are written to a temporary name in the same directory and renamed into place,
//! so another program never copies half a file. Symbolic links are never followed
//! inside the sync directory: listing skips them, and reading refuses what is not a
//! regular file.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use super::storage::{
    Browse, Entry, MAX_READ_BYTES, Storage, StorageError, check_browse_path, check_name,
};

/// A temporary file's name starts with this; the format's names never do.
const TEMP_PREFIX: &str = ".tmp-";

pub struct Folder {
    root: PathBuf,
    dir: PathBuf,
}

fn failed(what: &str, path: &Path, err: std::io::Error) -> StorageError {
    let text = format!("cannot {what} {}: {err}", path.display());
    match err.kind() {
        std::io::ErrorKind::NotFound => StorageError::NotFound(text),
        std::io::ErrorKind::PermissionDenied => StorageError::Denied(text),
        _ => StorageError::Failed(text),
    }
}

impl Folder {
    /// The sync directory inside the folder at `path`, which must be an absolute path to
    /// an existing directory.
    ///
    /// # Errors
    /// The path is relative or is not a directory.
    pub fn open(path: &str) -> Result<Folder, StorageError> {
        let root = PathBuf::from(path);
        if !root.is_absolute() {
            return Err(StorageError::Failed(format!(
                "the folder must be an absolute path, not {path:?}"
            )));
        }
        match fs::metadata(&root) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(StorageError::Failed(format!("{path} is not a folder")));
            }
            Err(e) => return Err(failed("open the folder", &root, e)),
        }
        let dir = root.join(::sync::group::DIR);
        Ok(Folder { root, dir })
    }
}

impl Storage for Folder {
    fn prepare(&self) -> Result<(), StorageError> {
        match fs::create_dir(&self.dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                match fs::symlink_metadata(&self.dir) {
                    Ok(meta) if meta.is_dir() => Ok(()),
                    _ => Err(StorageError::Failed(format!(
                        "{} exists and is not a folder",
                        self.dir.display()
                    ))),
                }
            }
            Err(e) => Err(failed("create the sync folder", &self.dir, e)),
        }
    }

    fn list(&self) -> Result<Vec<String>, StorageError> {
        let entries = fs::read_dir(&self.dir).map_err(|e| failed("list", &self.dir, e))?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| failed("list", &self.dir, e))?;
            let is_file = entry.file_type().is_ok_and(|t| t.is_file());
            if let (true, Ok(name)) = (is_file, entry.file_name().into_string()) {
                names.push(name);
            }
        }
        Ok(names)
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, StorageError> {
        check_name(name)?;
        let path = self.dir.join(name);
        let meta = fs::symlink_metadata(&path).map_err(|e| failed("read", &path, e))?;
        if !meta.is_file() {
            return Err(StorageError::Failed(format!(
                "{} is not a file",
                path.display()
            )));
        }
        if meta.len() > MAX_READ_BYTES as u64 {
            return Err(StorageError::Failed(format!(
                "{} is {} bytes, more than {MAX_READ_BYTES}",
                path.display(),
                meta.len()
            )));
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .and_then(|f| f.take(MAX_READ_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| failed("read", &path, e))?;
        if bytes.len() > MAX_READ_BYTES {
            return Err(StorageError::Failed(format!(
                "{} grew while it was read",
                path.display()
            )));
        }
        Ok(bytes)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), StorageError> {
        check_name(name)?;
        let path = self.dir.join(name);
        let temp = self.dir.join(format!("{TEMP_PREFIX}{name}"));
        let result = fs::File::create(&temp)
            .and_then(|mut f| {
                f.write_all(bytes)?;
                f.sync_all()
            })
            .and_then(|()| fs::rename(&temp, &path));
        if let Err(e) = result {
            let _ = fs::remove_file(&temp);
            return Err(failed("write", &path, e));
        }
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), StorageError> {
        check_name(name)?;
        let path = self.dir.join(name);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(failed("delete", &path, e)),
        }
    }

    fn remove_if_empty(&self) -> Result<(), StorageError> {
        // `remove_dir` removes only an empty directory.
        match fs::remove_dir(&self.dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(()),
            Err(e) => Err(failed("remove the sync folder", &self.dir, e)),
        }
    }
}

impl Browse for Folder {
    fn browse(&self, path: &str) -> Result<Vec<Entry>, StorageError> {
        let mut dir = self.root.clone();
        dir.extend(check_browse_path(path)?);
        let entries = fs::read_dir(&dir).map_err(|e| failed("list", &dir, e))?;
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Ok(meta) = entry.metadata() else { continue };
            out.push(Entry {
                name,
                directory: meta.is_dir(),
                size: meta.is_file().then_some(meta.len()),
            });
        }
        Ok(out)
    }

    fn fetch(&self, path: &str, limit: usize) -> Result<Vec<u8>, StorageError> {
        let mut file = self.root.clone();
        file.extend(check_browse_path(path)?);
        let mut bytes = Vec::new();
        fs::File::open(&file)
            .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| failed("read", &file, e))?;
        if bytes.len() > limit {
            return Err(StorageError::Failed(format!(
                "{} is larger than {limit} bytes",
                file.display()
            )));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        let dir =
            std::env::temp_dir().join(format!("sync-folder-test-{}", ::sync::id::hex(&bytes)));
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn name(n: u8) -> String {
        format!("{}.nls", ::sync::id::hex(&[n; 16]))
    }

    #[test]
    fn files_are_written_listed_read_and_deleted_inside_the_sync_folder() {
        let root = temp();
        let folder = Folder::open(root.to_str().unwrap()).unwrap();
        folder.prepare().unwrap();
        folder.prepare().unwrap();
        folder.write(&name(1), b"one").unwrap();
        folder.write("keyring", b"k").unwrap();
        folder.write(&name(1), b"again").unwrap();
        let mut listed = folder.list().unwrap();
        listed.sort();
        let mut expected = vec![name(1), "keyring".to_string()];
        expected.sort();
        assert_eq!(listed, expected);
        assert_eq!(folder.read(&name(1)).unwrap(), b"again");
        assert!(root.join("northlight-sync").join(name(1)).is_file());
        folder.delete(&name(1)).unwrap();
        folder.delete(&name(1)).unwrap();
        folder.remove_if_empty().unwrap();
        assert!(root.join("northlight-sync").is_dir(), "not empty: kept");
        folder.delete("keyring").unwrap();
        folder.remove_if_empty().unwrap();
        assert!(!root.join("northlight-sync").exists());
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn other_names_and_links_are_refused() {
        let root = temp();
        let folder = Folder::open(root.to_str().unwrap()).unwrap();
        folder.prepare().unwrap();
        assert!(folder.write("../escape", b"x").is_err());
        assert!(folder.read("settings.json").is_err());
        assert!(folder.delete("..").is_err());
        let outside = root.join("secret");
        fs::write(&outside, b"user file").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("northlight-sync").join(name(2))).unwrap();
        assert!(folder.list().unwrap().is_empty(), "links are not listed");
        assert!(folder.read(&name(2)).is_err(), "links are not followed");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_absolute_paths_to_folders_open() {
        assert!(Folder::open("relative/path").is_err());
        assert!(Folder::open("/proc/self/status").is_err());
        assert!(matches!(
            Folder::open("/nonexistent-sync-test-folder"),
            Err(StorageError::NotFound(_))
        ));
    }

    #[test]
    fn browsing_lists_the_users_files_and_stays_inside_the_root() {
        let root = temp();
        fs::create_dir(root.join("docs")).unwrap();
        fs::write(root.join("docs").join("a.txt"), b"hello").unwrap();
        let folder = Folder::open(root.to_str().unwrap()).unwrap();
        let entries = folder.browse("").unwrap();
        assert_eq!(
            entries,
            vec![Entry {
                name: "docs".into(),
                directory: true,
                size: None
            }]
        );
        let entries = folder.browse("docs").unwrap();
        assert_eq!(entries[0].size, Some(5));
        assert_eq!(folder.fetch("docs/a.txt", 5).unwrap(), b"hello");
        assert!(folder.fetch("docs/a.txt", 4).is_err());
        assert!(folder.browse("..").is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
