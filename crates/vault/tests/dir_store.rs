//! `DirStore` against the real filesystem, in temporary directories.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers stop at the failing line like the tests that call them"
)]

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use vault::{DirStore, KeyringId, MAX_FILE_LEN, OsRandom, Random, Store};

/// A fresh directory under the system temporary directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let mut suffix = [0u8; 8];
        OsRandom.fill(&mut suffix).unwrap();
        let name: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("vault-test-{name}"));
        // Private like the store's own directories, whatever the temporary directory
        // lets others do.
        #[cfg(windows)]
        vault::acl::create_private_dir(&path).unwrap();
        #[cfg(not(windows))]
        fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn id(byte: u8) -> KeyringId {
    KeyringId::from_hex(&format!("{byte:02x}").repeat(16)).unwrap()
}

#[test]
fn stores_lists_replaces_and_deletes_keyrings() {
    let temp = TempDir::new();
    let store = DirStore::open(&temp.0.join("vault")).unwrap();
    assert!(store.list().unwrap().is_empty());

    store.create(&id(2), b"second").unwrap();
    store.create(&id(1), b"first").unwrap();
    assert_eq!(store.list().unwrap(), vec![id(1), id(2)]);
    assert_eq!(store.load(&id(1)).unwrap(), b"first");

    let err = store.create(&id(1), b"again").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(store.load(&id(1)).unwrap(), b"first");

    store.replace(&id(1), b"first, rewritten").unwrap();
    assert_eq!(store.load(&id(1)).unwrap(), b"first, rewritten");

    store.delete(&id(1)).unwrap();
    assert_eq!(store.list().unwrap(), vec![id(2)]);
    assert_eq!(store.load(&id(1)).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(
        store.replace(&id(1), b"x").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        store.delete(&id(1)).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn list_ignores_files_that_are_not_keyrings() {
    let temp = TempDir::new();
    let store = DirStore::open(&temp.0).unwrap();
    store.create(&id(1), b"first").unwrap();
    for name in [
        format!("{}.keyring.tmp", id(3)),
        "notes.txt".to_owned(),
        format!("{}.keyring", "AB".repeat(16)),
        "short.keyring".to_owned(),
    ] {
        fs::write(temp.0.join(name), b"x").unwrap();
    }
    assert_eq!(store.list().unwrap(), vec![id(1)]);
}

#[test]
fn refuses_files_larger_than_a_keyring_can_be() {
    let temp = TempDir::new();
    let store = DirStore::open(&temp.0).unwrap();
    store.create(&id(1), &vec![0u8; MAX_FILE_LEN]).unwrap();
    assert_eq!(store.load(&id(1)).unwrap().len(), MAX_FILE_LEN);
    store.replace(&id(1), &vec![0u8; MAX_FILE_LEN + 1]).unwrap();
    assert_eq!(
        store.load(&id(1)).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn a_stale_temporary_file_does_not_block_a_replace() {
    let temp = TempDir::new();
    let store = DirStore::open(&temp.0).unwrap();
    store.create(&id(1), b"first").unwrap();
    fs::write(temp.0.join(format!("{}.keyring.tmp", id(1))), b"stale").unwrap();
    store.replace(&id(1), b"second").unwrap();
    assert_eq!(store.load(&id(1)).unwrap(), b"second");
    assert!(!temp.0.join(format!("{}.keyring.tmp", id(1))).exists());
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn mode(path: &std::path::Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn creates_a_private_directory_and_private_files() {
        let temp = TempDir::new();
        let dir = temp.0.join("nested").join("vault");
        let store = DirStore::open(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        store.create(&id(1), b"first").unwrap();
        let file = dir.join(format!("{}.keyring", id(1)));
        assert_eq!(mode(&file), 0o600);
        store.replace(&id(1), b"second").unwrap();
        assert_eq!(mode(&file), 0o600);
    }

    #[test]
    fn refuses_a_directory_others_can_access() {
        let temp = TempDir::new();
        for open in [0o755, 0o750, 0o701] {
            fs::set_permissions(&temp.0, fs::Permissions::from_mode(open)).unwrap();
            let err = DirStore::open(&temp.0).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::PermissionDenied, "mode {open:o}");
        }
        fs::set_permissions(&temp.0, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(DirStore::open(&temp.0).is_ok());
    }

    #[test]
    fn refuses_a_keyring_file_others_can_read() {
        let temp = TempDir::new();
        fs::set_permissions(&temp.0, fs::Permissions::from_mode(0o700)).unwrap();
        let store = DirStore::open(&temp.0).unwrap();
        store.create(&id(1), b"first").unwrap();
        let file = temp.0.join(format!("{}.keyring", id(1)));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            store.load(&id(1)).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn refuses_a_path_that_is_a_file() {
        let temp = TempDir::new();
        let path = temp.0.join("not-a-dir");
        fs::write(&path, b"x").unwrap();
        assert!(DirStore::open(&path).is_err());
    }
}
