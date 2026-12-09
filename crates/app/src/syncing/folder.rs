//! A local folder as storage: a directory another program may synchronise (Syncthing,
//! a mounted share).
//!
//! Files are written to a temporary name in the same directory and renamed into place,
//! so another program never copies half a file. Symbolic links are never followed
//! inside the sync directory: listing skips them, reading refuses what it opened if that
//! is not a regular file, and writing removes whatever has the temporary name and
//! creates it new. Browsing the user's files for an upload follows none either below the
//! folder the user chose: a program that synchronises the folder could otherwise plant
//! a link named like a document that points at a key elsewhere on the disk.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use super::storage::{
    Browse, Entry, MAX_READ_BYTES, Storage, StorageError, check_name, check_user_path,
    copy_limited, shown,
};

/// A temporary file's name starts with this; the format's names never do.
const TEMP_PREFIX: &str = ".tmp-";

/// Win32 `FILE_FLAG_OPEN_REPARSE_POINT`: open a symbolic link or junction itself
/// rather than what it points at, as `O_NOFOLLOW` does on Unix (`CreateFileW`).
#[cfg(windows)]
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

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
        let mut options = fs::OpenOptions::new();
        options.read(true);
        // Not through a link, and not waiting for a writer if the name is a pipe: what
        // was opened is checked below, so nothing can be swapped in after the check.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(
            &mut options,
            libc::O_NOFOLLOW | libc::O_NONBLOCK,
        );
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, OPEN_REPARSE_POINT);
        let file = options.open(&path).map_err(|e| failed("read", &path, e))?;
        let meta = file.metadata().map_err(|e| failed("read", &path, e))?;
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
        file.take(MAX_READ_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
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
        // Whoever can write to the folder (another device through Syncthing, a share)
        // can put a link under the temporary name; opening it would truncate the file
        // it points at. Removing it removes the link, never its target, and the file is
        // then created new, never through a link.
        match fs::remove_file(&temp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed("replace", &temp, e)),
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, OPEN_REPARSE_POINT);
        let result = options
            .open(&temp)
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

impl Folder {
    /// The path of `segments` below the root, refusing any part of it that is not a
    /// directory or, for the last one, `last` (a directory or a regular file): links
    /// are never followed below the folder the user chose.
    fn below_root(
        &self,
        segments: &[&str],
        last: fn(&fs::FileType) -> bool,
    ) -> Result<PathBuf, StorageError> {
        let mut path = self.root.clone();
        for (i, segment) in segments.iter().enumerate() {
            path.push(segment);
            let kind = fs::symlink_metadata(&path)
                .map_err(|e| failed("open", &path, e))?
                .file_type();
            let fits = if i + 1 == segments.len() {
                last(&kind)
            } else {
                kind.is_dir()
            };
            if !fits {
                return Err(StorageError::Failed(format!(
                    "{} is a link or not what was asked for; it is not opened",
                    path.display()
                )));
            }
        }
        Ok(path)
    }
}

impl Browse for Folder {
    fn browse(&self, path: &str) -> Result<Vec<Entry>, StorageError> {
        let segments = check_user_path(path)?;
        let dir = self.below_root(&segments, fs::FileType::is_dir)?;
        let entries = fs::read_dir(&dir).map_err(|e| failed("list", &dir, e))?;
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // `file_type` does not follow links: they are left out.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !(kind.is_dir() || kind.is_file()) || !shown(path, &name) {
                continue;
            }
            let size = if kind.is_file() {
                entry.metadata().ok().map(|m| m.len())
            } else {
                None
            };
            out.push(Entry {
                name,
                directory: kind.is_dir(),
                size,
            });
        }
        Ok(out)
    }

    fn fetch(&self, path: &str, limit: u64, out: &mut dyn Write) -> Result<u64, StorageError> {
        let segments = check_user_path(path)?;
        if segments.is_empty() {
            return Err(StorageError::Failed("no file was named".into()));
        }
        let file = self.below_root(&segments, fs::FileType::is_file)?;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        // The last part was checked just above; this refuses a link put there since.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
        let mut opened = options.open(&file).map_err(|e| failed("read", &file, e))?;
        let name = segments.last().copied().unwrap_or_default();
        copy_limited(&mut opened, limit, out, name)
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

    #[cfg(unix)]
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

    #[cfg(unix)]
    #[test]
    fn a_link_planted_under_the_temporary_name_is_replaced_not_followed() {
        let root = temp();
        let folder = Folder::open(root.to_str().unwrap()).unwrap();
        folder.prepare().unwrap();
        let outside = root.join("authorized_keys");
        fs::write(&outside, b"user file").unwrap();
        let sync = root.join("northlight-sync");
        std::os::unix::fs::symlink(&outside, sync.join(format!("{TEMP_PREFIX}{}", name(3))))
            .unwrap();
        folder.write(&name(3), b"sealed").unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"user file");
        assert_eq!(fs::read(sync.join(name(3))).unwrap(), b"sealed");
        assert!(
            fs::symlink_metadata(sync.join(name(3)))
                .unwrap()
                .file_type()
                .is_file()
        );
        assert!(!sync.join(format!("{TEMP_PREFIX}{}", name(3))).exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn reading_refuses_a_link_or_a_pipe_in_place_of_a_file() {
        let root = temp();
        let folder = Folder::open(root.to_str().unwrap()).unwrap();
        folder.prepare().unwrap();
        let outside = root.join("secret");
        fs::write(&outside, b"user file").unwrap();
        let sync = root.join("northlight-sync");
        std::os::unix::fs::symlink(&outside, sync.join("keyring")).unwrap();
        assert!(folder.read("keyring").is_err(), "a link is not followed");
        // A pipe is refused without waiting for a writer.
        let pipe = std::ffi::CString::new(sync.join(name(4)).to_str().unwrap()).unwrap();
        // SAFETY: `pipe` is a NUL-terminated path that lives across the call.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert!(folder.read(&name(4)).is_err(), "a pipe is not a file");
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
        let mut out = Vec::new();
        assert_eq!(folder.fetch("docs/a.txt", 5, &mut out).unwrap(), 5);
        assert_eq!(out, b"hello");
        assert!(folder.fetch("docs/a.txt", 4, &mut Vec::new()).is_err());
        assert!(folder.fetch("docs", 5, &mut Vec::new()).is_err());
        assert!(folder.fetch("", 5, &mut Vec::new()).is_err());
        assert!(folder.browse("..").is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn browsing_never_shows_or_reads_the_sync_folder() {
        let root = temp();
        let folder = Folder::open(root.to_str().unwrap()).unwrap();
        folder.prepare().unwrap();
        folder.write("keyring", b"sealed").unwrap();
        fs::write(root.join("notes.txt"), b"mine").unwrap();
        let names: Vec<String> = folder
            .browse("")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["notes.txt".to_string()]);
        assert!(folder.browse("northlight-sync").is_err());
        assert!(
            folder
                .fetch("northlight-sync/keyring", 100, &mut Vec::new())
                .is_err()
        );
        assert!(
            folder
                .fetch("NORTHLIGHT-SYNC/keyring", 100, &mut Vec::new())
                .is_err()
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn browsing_follows_no_link_below_the_chosen_folder() {
        let root = temp();
        let outside = temp();
        fs::write(outside.join("id_ed25519"), b"secret key").unwrap();
        fs::create_dir(outside.join("dir")).unwrap();
        fs::write(outside.join("dir").join("x.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.join("id_ed25519"), root.join("report.pdf")).unwrap();
        std::os::unix::fs::symlink(outside.join("dir"), root.join("linked")).unwrap();
        fs::write(root.join("real.txt"), b"real").unwrap();
        let folder = Folder::open(root.to_str().unwrap()).unwrap();
        let names: Vec<String> = folder
            .browse("")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["real.txt".to_string()]);
        let mut out = Vec::new();
        assert!(folder.fetch("report.pdf", 100, &mut out).is_err());
        assert!(out.is_empty());
        assert!(folder.browse("linked").is_err());
        assert!(folder.fetch("linked/x.txt", 100, &mut Vec::new()).is_err());
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }
}
