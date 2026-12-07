//! The sync group: the keyring whose master secret is the sync key, and where its copy
//! lives on the storage.
//!
//! The first device creates the keyring with a recovery code as its only slot and
//! writes that file to the storage as [`KEYRING_FILE`]; the file is a vault keyring, so
//! the master secret in it is wrapped under Argon2id of the code (140 random bits) and
//! the storage cannot open it. A device that joins reads the file, opens it with the
//! code, and keeps a copy in its own vault with slots of its own (a password, a
//! security key, the TPM): every device holds the same master secret, unlocked in its
//! own way. The keyring's id is the sync group's id, which every file names.

use vault::{Keyring, MethodKind, Random, RecoveryCode, UnlockedKeyring};

/// The directory the browser owns in the storage the user connects. Only files inside
/// it are ever written or deleted. Frozen: it spells the browser's earlier working name,
/// and every device of a sync group looks for the group there (ADR 0072).
pub const DIR: &str = "northlight-sync";
/// The storage copy of the sync keyring, inside [`DIR`].
pub const KEYRING_FILE: &str = "keyring";

/// Creates the keyring of a new sync group, opened by `code` only.
///
/// # Errors
/// The random generator or the key derivation failed.
pub fn create(
    random: &mut dyn Random,
    code: &RecoveryCode,
) -> Result<UnlockedKeyring, vault::Error> {
    Keyring::create(random, &mut code.to_password())
}

/// Reads the storage copy of a sync keyring before it is opened with a recovery code.
/// The storage is untrusted: the file is bounded in size and must hold only password
/// slots (a recovery code is one), so opening it never asks for a device.
///
/// # Errors
/// The file is too large, malformed, or holds other slots.
pub fn read_storage_copy(bytes: &[u8]) -> Result<Keyring, String> {
    if bytes.len() > vault::MAX_FILE_LEN {
        return Err(format!(
            "the synced keyring is {} bytes, more than {}",
            bytes.len(),
            vault::MAX_FILE_LEN
        ));
    }
    let keyring =
        Keyring::parse(bytes).map_err(|e| format!("the synced keyring is not readable: {e}"))?;
    if keyring.slots().is_empty()
        || keyring
            .slots()
            .iter()
            .any(|slot| slot.method != MethodKind::PASSWORD)
    {
        return Err("the synced keyring is not one a recovery code opens".into());
    }
    Ok(keyring)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault::OsRandom;

    #[test]
    fn the_storage_copy_opens_with_the_code_only() {
        let code = RecoveryCode::generate(&mut OsRandom).unwrap();
        let group = create(&mut OsRandom, &code).unwrap();
        let copy = read_storage_copy(&group.to_bytes()).unwrap();
        assert_eq!(copy.id(), group.id());
        let opened = copy.unlock(&mut code.to_password()).unwrap();
        let sealed = group.seal(&mut OsRandom, b"c", b"same key").unwrap();
        assert_eq!(opened.open(b"c", &sealed).unwrap().as_slice(), b"same key");
        let other = RecoveryCode::generate(&mut OsRandom).unwrap();
        assert!(matches!(
            copy.unlock(&mut other.to_password()),
            Err(vault::Error::UnlockFailed)
        ));
    }

    #[test]
    fn hostile_storage_copies_are_refused() {
        assert!(read_storage_copy(b"").is_err());
        assert!(read_storage_copy(&vec![0u8; vault::MAX_FILE_LEN + 1]).is_err());
        let code = RecoveryCode::generate(&mut OsRandom).unwrap();
        let bytes = create(&mut OsRandom, &code).unwrap().to_bytes();
        assert!(read_storage_copy(&bytes[..bytes.len() - 1]).is_err());
    }
}
