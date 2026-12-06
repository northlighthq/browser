//! A collection of independent keyrings over a [`Store`].
//!
//! The API other parts of the browser use: create a keyring per purpose (one per
//! container, each with its own passphrase), unlock it, manage its slots, and seal data
//! under it. Every change is written to the store before the in-memory keyring adopts
//! it, so memory and disk never disagree, and a change is refused if the stored file is
//! no longer the one that was unlocked.

use std::io;

use crate::crypto::random::Random;
use crate::error::Error;
use crate::id::{KeyringId, SlotId};
use crate::keyring::format::KeyringFile;
use crate::keyring::{Keyring, PendingRekey, UnlockedKeyring};
use crate::methods::UnlockMethod;
use crate::methods::recovery::RecoveryCode;
use crate::store::Store;

/// Keyrings in a store, with the randomness to create and change them.
#[derive(Debug)]
pub struct Vault<S: Store, R: Random> {
    store: S,
    random: R,
}

fn store_error(action: &'static str) -> impl FnOnce(io::Error) -> Error {
    move |source| Error::Store { action, source }
}

impl<S: Store, R: Random> Vault<S, R> {
    /// A vault over `store`, drawing keys, salts and nonces from `random`.
    pub fn new(store: S, random: R) -> Self {
        Self { store, random }
    }

    /// Creates and stores a new keyring with one slot for `method`.
    ///
    /// # Errors
    /// Fails if the method, the random generator or the store fails.
    pub fn create(&mut self, method: &mut dyn UnlockMethod) -> Result<UnlockedKeyring, Error> {
        let keyring = Keyring::create(&mut self.random, method)?;
        self.store
            .create(&keyring.id(), &keyring.to_bytes())
            .map_err(store_error("store a new keyring"))?;
        Ok(keyring)
    }

    /// Stores a keyring that was created or unlocked elsewhere (a copy read from another
    /// device's storage), so that slots can be added to it here. The copy here and the
    /// one it came from share the master secret; their slots change independently.
    ///
    /// # Errors
    /// Fails if the store fails, including when a keyring with the same id is stored
    /// already.
    pub fn adopt(&mut self, keyring: &UnlockedKeyring) -> Result<(), Error> {
        self.store
            .create(&keyring.id(), &keyring.to_bytes())
            .map_err(store_error("store an adopted keyring"))
    }

    /// The ids of all stored keyrings.
    ///
    /// # Errors
    /// Fails if the store fails.
    pub fn keyrings(&self) -> Result<Vec<KeyringId>, Error> {
        self.store.list().map_err(store_error("list keyrings"))
    }

    /// Loads and parses a keyring without unlocking it.
    ///
    /// # Errors
    /// Fails if the store fails, the file is malformed, or the file holds a different
    /// keyring than its name says ([`Error::WrongKeyring`]: a file was swapped).
    pub fn load(&self, id: KeyringId) -> Result<Keyring, Error> {
        let bytes = self
            .store
            .load(&id)
            .map_err(store_error("read a keyring file"))?;
        let keyring = Keyring::parse(&bytes)?;
        if keyring.id() != id {
            return Err(Error::WrongKeyring {
                expected: id,
                found: keyring.id(),
            });
        }
        Ok(keyring)
    }

    /// Loads and unlocks a keyring; see [`Keyring::unlock`].
    ///
    /// # Errors
    /// The errors of [`Vault::load`] and [`Keyring::unlock`].
    pub fn unlock(
        &self,
        id: KeyringId,
        method: &mut dyn UnlockMethod,
    ) -> Result<UnlockedKeyring, Error> {
        self.load(id)?.unlock(method)
    }

    /// Seals data under `keyring`; see [`UnlockedKeyring::seal`].
    ///
    /// # Errors
    /// Fails if the random generator fails.
    pub fn seal(
        &mut self,
        keyring: &UnlockedKeyring,
        context: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, Error> {
        keyring.seal(&mut self.random, context, plaintext)
    }

    /// Adds a slot for `method` and stores the keyring.
    ///
    /// # Errors
    /// [`Error::Conflict`] if the stored file changed since `keyring` was unlocked, and
    /// the errors of [`UnlockedKeyring::add_slot`] and the store.
    pub fn add_slot(
        &mut self,
        keyring: &mut UnlockedKeyring,
        method: &mut dyn UnlockMethod,
    ) -> Result<SlotId, Error> {
        let (file, slot) = keyring.with_added_slot(&mut self.random, method)?;
        self.persist(keyring, file)?;
        Ok(slot)
    }

    /// Adds a slot for a newly generated recovery code, stores the keyring and returns
    /// the code, which the caller shows to the user once; see
    /// [`UnlockedKeyring::add_recovery_code`].
    ///
    /// # Errors
    /// [`Error::Conflict`] as for [`Vault::add_slot`], and the errors of
    /// [`UnlockedKeyring::add_recovery_code`] and the store.
    pub fn add_recovery_code(
        &mut self,
        keyring: &mut UnlockedKeyring,
    ) -> Result<(SlotId, RecoveryCode), Error> {
        let (file, slot, code) = keyring.with_recovery_code(&mut self.random)?;
        self.persist(keyring, file)?;
        Ok((slot, code))
    }

    /// Removes a slot and stores the keyring.
    ///
    /// # Errors
    /// [`Error::Conflict`] as for [`Vault::add_slot`], and the errors of
    /// [`UnlockedKeyring::remove_slot`] and the store.
    pub fn remove_slot(
        &mut self,
        keyring: &mut UnlockedKeyring,
        slot: SlotId,
    ) -> Result<(), Error> {
        let file = keyring.with_removed_slot(&mut self.random, slot)?;
        self.persist(keyring, file)
    }

    /// Replaces a slot (for example a passphrase change) and stores the keyring.
    ///
    /// # Errors
    /// [`Error::Conflict`] as for [`Vault::add_slot`], and the errors of
    /// [`UnlockedKeyring::replace_slot`] and the store.
    pub fn replace_slot(
        &mut self,
        keyring: &mut UnlockedKeyring,
        old: SlotId,
        method: &mut dyn UnlockMethod,
    ) -> Result<SlotId, Error> {
        let (file, slot) = keyring.with_replaced_slot(&mut self.random, old, method)?;
        self.persist(keyring, file)?;
        Ok(slot)
    }

    /// Prepares a rotation of the keyring's master secret; see
    /// [`UnlockedKeyring::prepare_rekey`] and the commit order in [`PendingRekey`].
    ///
    /// # Errors
    /// The errors of [`UnlockedKeyring::prepare_rekey`].
    pub fn prepare_rekey(
        &mut self,
        keyring: &UnlockedKeyring,
        methods: &mut [&mut dyn UnlockMethod],
        sealed: &[(&[u8], &[u8])],
    ) -> Result<PendingRekey, Error> {
        keyring.prepare_rekey(&mut self.random, methods, sealed)
    }

    /// Stores a prepared rekey and lets `keyring` adopt it.
    ///
    /// # Errors
    /// [`Error::Conflict`] if `keyring` or the stored file changed since the rekey was
    /// prepared (nothing is written then), or a store failure.
    pub fn commit_rekey(
        &mut self,
        keyring: &mut UnlockedKeyring,
        pending: PendingRekey,
    ) -> Result<(), Error> {
        let id = keyring.id();
        let stored = self
            .store
            .load(&id)
            .map_err(store_error("read a keyring file"))?;
        if stored != keyring.to_bytes() || pending.base() != stored.as_slice() {
            return Err(Error::Conflict(id));
        }
        self.store
            .replace(&id, &pending.to_bytes())
            .map_err(store_error("write a keyring file"))?;
        keyring.commit_rekey(pending)
    }

    /// Deletes a keyring's file. Data sealed under it can no longer be opened from this
    /// store; copies of the file made earlier (backups) still open with their old
    /// credentials.
    ///
    /// # Errors
    /// Fails if the store fails.
    pub fn delete(&mut self, id: KeyringId) -> Result<(), Error> {
        self.store
            .delete(&id)
            .map_err(store_error("delete a keyring file"))
    }

    /// Writes `file` if the store still holds what `keyring` was unlocked from, then
    /// lets `keyring` adopt it.
    fn persist(&mut self, keyring: &mut UnlockedKeyring, file: KeyringFile) -> Result<(), Error> {
        let id = keyring.id();
        let stored = self
            .store
            .load(&id)
            .map_err(store_error("read a keyring file"))?;
        if stored != keyring.to_bytes() {
            return Err(Error::Conflict(id));
        }
        self.store
            .replace(&id, &file.to_bytes())
            .map_err(store_error("write a keyring file"))?;
        keyring.commit(file);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::random::OsRandom;
    use crate::methods::password::{Password, TEST_ONLY_WEAK};
    use crate::store::MemoryStore;

    fn weak(passphrase: &str) -> Password {
        Password::with_policy(passphrase, TEST_ONLY_WEAK)
    }

    fn vault() -> Vault<MemoryStore, OsRandom> {
        Vault::new(MemoryStore::default(), OsRandom)
    }

    #[test]
    fn an_adopted_copy_gains_slots_of_its_own_and_keeps_the_master_secret() {
        // A keyring from another store, opened with its recovery code.
        let code = RecoveryCode::generate(&mut OsRandom).unwrap();
        let elsewhere = Keyring::create(&mut OsRandom, &mut code.to_password()).unwrap();
        let sealed = elsewhere.seal(&mut OsRandom, b"ctx", b"shared").unwrap();
        let copy = Keyring::parse(&elsewhere.to_bytes())
            .unwrap()
            .unlock(&mut code.to_password())
            .unwrap();

        let mut vault = vault();
        vault.adopt(&copy).unwrap();
        let mut copy = vault.unlock(copy.id(), &mut code.to_password()).unwrap();
        vault.add_slot(&mut copy, &mut weak("local")).unwrap();
        let reopened = vault.unlock(copy.id(), &mut weak("local")).unwrap();
        assert_eq!(
            reopened.open(b"ctx", &sealed).unwrap().as_slice(),
            b"shared"
        );
        // The original is unchanged: the local passphrase does not open it.
        assert!(matches!(
            Keyring::parse(&elsewhere.to_bytes())
                .unwrap()
                .unlock(&mut weak("local")),
            Err(Error::UnlockFailed)
        ));
        // Adopting the same keyring twice is refused.
        assert!(vault.adopt(&reopened).is_err());
    }

    #[test]
    fn each_keyring_opens_only_with_its_own_passphrase() {
        let mut vault = vault();
        let first = vault.create(&mut weak("first")).unwrap();
        let second = vault.create(&mut weak("second")).unwrap();
        let mut ids = vec![first.id(), second.id()];
        ids.sort();
        assert_eq!(vault.keyrings().unwrap(), ids);

        assert!(vault.unlock(first.id(), &mut weak("first")).is_ok());
        assert!(vault.unlock(second.id(), &mut weak("second")).is_ok());
        assert!(matches!(
            vault.unlock(first.id(), &mut weak("second")),
            Err(Error::UnlockFailed)
        ));
        assert!(matches!(
            vault.unlock(second.id(), &mut weak("first")),
            Err(Error::UnlockFailed)
        ));
    }

    #[test]
    fn slot_changes_are_stored_before_they_take_effect() {
        let mut vault = vault();
        let mut keyring = vault.create(&mut weak("old")).unwrap();
        let sealed = vault.seal(&keyring, b"ctx", b"data").unwrap();
        let old_slot = keyring.slots()[0].id;
        vault.add_slot(&mut keyring, &mut weak("new")).unwrap();
        vault.remove_slot(&mut keyring, old_slot).unwrap();

        let reopened = vault.unlock(keyring.id(), &mut weak("new")).unwrap();
        assert_eq!(reopened.generation(), keyring.generation());
        assert_eq!(reopened.open(b"ctx", &sealed).unwrap().as_slice(), b"data");
        assert!(matches!(
            vault.unlock(keyring.id(), &mut weak("old")),
            Err(Error::UnlockFailed)
        ));
    }

    #[test]
    fn replacing_a_slot_is_stored() {
        let mut vault = vault();
        let mut keyring = vault.create(&mut weak("old")).unwrap();
        let old_slot = keyring.slots()[0].id;
        vault
            .replace_slot(&mut keyring, old_slot, &mut weak("new"))
            .unwrap();
        assert!(vault.unlock(keyring.id(), &mut weak("new")).is_ok());
        assert!(vault.unlock(keyring.id(), &mut weak("old")).is_err());
    }

    #[test]
    fn a_stale_handle_cannot_overwrite_a_newer_file() {
        let mut vault = vault();
        let mut first = vault.create(&mut weak("alpha")).unwrap();
        let mut second = vault.unlock(first.id(), &mut weak("alpha")).unwrap();
        vault.add_slot(&mut first, &mut weak("beta")).unwrap();

        let before = second.to_bytes();
        assert!(matches!(
            vault.add_slot(&mut second, &mut weak("gamma")),
            Err(Error::Conflict(id)) if id == first.id()
        ));
        // Neither memory nor storage changed.
        assert_eq!(second.to_bytes(), before);
        assert!(vault.unlock(first.id(), &mut weak("beta")).is_ok());
        assert!(vault.unlock(first.id(), &mut weak("gamma")).is_err());
    }

    #[test]
    fn a_failed_change_leaves_the_keyring_unchanged() {
        let mut vault = vault();
        let mut keyring = vault.create(&mut weak("alpha")).unwrap();
        let only = keyring.slots()[0].id;
        let before = keyring.to_bytes();
        assert!(matches!(
            vault.remove_slot(&mut keyring, only),
            Err(Error::LastSlot(_))
        ));
        assert_eq!(keyring.to_bytes(), before);
        assert_eq!(vault.load(keyring.id()).unwrap().generation(), 1);
    }

    #[test]
    fn a_file_stored_under_another_keyrings_name_is_refused() {
        let mut vault = vault();
        let first = vault.create(&mut weak("alpha")).unwrap();
        let second = vault.create(&mut weak("beta")).unwrap();
        vault
            .store
            .replace(&second.id(), &first.to_bytes())
            .unwrap();
        assert!(matches!(
            vault.unlock(second.id(), &mut weak("alpha")),
            Err(Error::WrongKeyring { expected, found })
                if expected == second.id() && found == first.id()
        ));
    }

    #[test]
    fn a_committed_rekey_is_stored_and_a_stale_one_is_refused() {
        let mut vault = vault();
        let mut keyring = vault.create(&mut weak("alpha")).unwrap();
        let sealed = vault.seal(&keyring, b"ctx", b"data").unwrap();
        let pending = vault
            .prepare_rekey(
                &keyring,
                &mut [&mut weak("beta")],
                &[(b"ctx".as_slice(), sealed.as_slice())],
            )
            .unwrap();
        let resealed = pending.resealed()[0].clone();
        // Nothing is stored before the commit.
        assert!(vault.unlock(keyring.id(), &mut weak("alpha")).is_ok());
        vault.commit_rekey(&mut keyring, pending).unwrap();

        let reopened = vault.unlock(keyring.id(), &mut weak("beta")).unwrap();
        assert_eq!(reopened.to_bytes(), keyring.to_bytes());
        assert_eq!(
            reopened.open(b"ctx", &resealed).unwrap().as_slice(),
            b"data"
        );
        assert!(matches!(
            vault.unlock(keyring.id(), &mut weak("alpha")),
            Err(Error::UnlockFailed)
        ));

        // A second handle prepared a rekey from the file before the first commit.
        let mut other = vault.unlock(keyring.id(), &mut weak("beta")).unwrap();
        let stale = vault
            .prepare_rekey(&other, &mut [&mut weak("gamma")], &[])
            .unwrap();
        vault.add_slot(&mut keyring, &mut weak("delta")).unwrap();
        assert!(matches!(
            vault.commit_rekey(&mut other, stale),
            Err(Error::Conflict(_))
        ));
        assert!(vault.unlock(keyring.id(), &mut weak("gamma")).is_err());
        assert!(vault.unlock(keyring.id(), &mut weak("delta")).is_ok());
    }

    #[test]
    fn a_deleted_keyring_is_gone() {
        let mut vault = vault();
        let keyring = vault.create(&mut weak("alpha")).unwrap();
        vault.delete(keyring.id()).unwrap();
        assert!(vault.keyrings().unwrap().is_empty());
        match vault.unlock(keyring.id(), &mut weak("alpha")) {
            Err(Error::Store { source, .. }) => {
                assert_eq!(source.kind(), io::ErrorKind::NotFound)
            }
            other => panic!("expected a store error, got {other:?}"),
        }
    }
}
