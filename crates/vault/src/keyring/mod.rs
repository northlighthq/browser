//! Keyrings: creation, unlocking, key slots and sealing.
//!
//! A [`Keyring`] is a parsed file that holds no usable secret; unlocking it with an
//! [`UnlockMethod`] yields an [`UnlockedKeyring`], which holds the master secret in
//! memory (zeroed on drop) and can seal and open caller data and change slots.
//! Unlocking succeeds only if a slot unwraps the master secret *and* the whole file then
//! authenticates under it, so a slot that was added, removed or edited by someone
//! without the master secret is detected even if it is not the slot used.

pub(crate) mod format;
pub(crate) mod inbox;
pub(crate) mod locked;

use std::fmt;

use zeroize::Zeroizing;

use crate::crypto::random::{Random, array};
use crate::crypto::secret::{MASTER_LEN, MasterSecret};
use crate::crypto::{self, NONCE_LEN, TAG_LEN};
use crate::error::Error;
use crate::id::{KeyringId, SlotId};
use crate::keyring::format::{
    KeyringFile, MAX_PARAMS_LEN, MAX_SLOTS, SealedBlob, Slot, WRAPPED_LEN,
};
use crate::keyring::inbox::InboxKey;
use crate::methods::recovery::RecoveryCode;
use crate::methods::{MethodError, MethodKind, SlotContext, UnlockMethod};

/// A slot as shown to callers: enough to list unlock methods, nothing secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotInfo {
    /// The slot's id.
    pub id: SlotId,
    /// The method that created it.
    pub method: MethodKind,
}

/// A locked keyring: a parsed file whose master secret is still wrapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyring {
    file: KeyringFile,
}

impl Keyring {
    /// Parses a keyring file. Checks structure only; authenticity is checked by
    /// [`Keyring::unlock`].
    ///
    /// # Errors
    /// [`Error::Malformed`] or [`Error::UnsupportedVersion`].
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        Ok(Self {
            file: KeyringFile::parse(bytes)?,
        })
    }

    /// Creates a new keyring with a fresh random master secret and one slot for
    /// `method`. The caller persists [`UnlockedKeyring::to_bytes`].
    ///
    /// # Errors
    /// Fails if the random generator or the method fails.
    pub fn create(
        random: &mut dyn Random,
        method: &mut dyn UnlockMethod,
    ) -> Result<UnlockedKeyring, Error> {
        let id = KeyringId::from_bytes(array(random)?);
        let master_bytes = Zeroizing::new(array::<MASTER_LEN>(random)?);
        let master = MasterSecret::from_bytes(&master_bytes);
        let slot = wrap_slot(random, &id, &master, &[], method)?;
        let file = finish(random, id, 1, vec![slot], &master)?;
        Ok(UnlockedKeyring { file, master })
    }

    /// The keyring's id.
    pub fn id(&self) -> KeyringId {
        self.file.id
    }

    /// How many times the file has been rewritten. Authenticated only after unlocking.
    pub fn generation(&self) -> u64 {
        self.file.generation
    }

    /// The keyring's slots in file order. Not authenticated until the keyring is
    /// unlocked; use them to decide which methods to offer, not as a security decision.
    pub fn slots(&self) -> Vec<SlotInfo> {
        slot_infos(&self.file)
    }

    /// Unlocks the keyring with `method`, trying each slot of the method's kind in
    /// file order (a passphrase and a recovery code are both password slots).
    ///
    /// # Errors
    /// - [`Error::NoSlotForMethod`] if no slot has the method's kind.
    /// - [`Error::Method`] as soon as the method refuses a slot's parameters or fails;
    ///   remaining slots are not tried. The exception is
    ///   [`MethodError::NotEnrolledHere`] (the slot belongs to a device that is not
    ///   connected, such as another security key): the next slot is tried, and if every
    ///   slot of the method reports it, that error is returned.
    /// - [`Error::UnlockFailed`] if no slot unwraps with the method's key.
    /// - [`Error::Tampered`] if a slot unwraps but the file fails authentication.
    pub fn unlock(&self, method: &mut dyn UnlockMethod) -> Result<UnlockedKeyring, Error> {
        let kind = method.kind();
        let candidates: Vec<&Slot> = self
            .file
            .slots
            .iter()
            .filter(|slot| slot.method == kind)
            .collect();
        if candidates.is_empty() {
            return Err(Error::NoSlotForMethod(kind));
        }
        let mut not_here = None;
        let mut tried = false;
        for slot in candidates {
            let context = SlotContext {
                keyring: self.file.id,
                slot: slot.id,
            };
            let kek = match method.derive(&context, &slot.params) {
                Ok(kek) => kek,
                Err(MethodError::NotEnrolledHere(detail)) => {
                    not_here = Some(detail);
                    continue;
                }
                Err(err) => return Err(err.into()),
            };
            tried = true;
            let aad = format::slot_aad(&self.file.id, &slot.id, slot.method, &slot.params);
            let mut buffer = Zeroizing::new(slot.wrapped.to_vec());
            if crypto::open(kek.as_bytes(), &slot.nonce, &aad, &mut buffer).is_err() {
                continue;
            }
            let mut master_bytes = Zeroizing::new([0u8; MASTER_LEN]);
            if buffer.len() != MASTER_LEN {
                // Unreachable for a slot that authenticated: the wrapped length is fixed.
                return Err(Error::Malformed(format!(
                    "slot {} unwrapped to {} bytes, expected {MASTER_LEN}",
                    slot.id,
                    buffer.len()
                )));
            }
            master_bytes.copy_from_slice(&buffer);
            let master = MasterSecret::from_bytes(&master_bytes);
            verify_file(&self.file, &master)?;
            return Ok(UnlockedKeyring {
                file: self.file.clone(),
                master,
            });
        }
        match not_here {
            Some(detail) if !tried => Err(Error::Method(MethodError::NotEnrolledHere(detail))),
            _ => Err(Error::UnlockFailed),
        }
    }
}

/// An unlocked keyring. Holds the master secret until dropped.
pub struct UnlockedKeyring {
    file: KeyringFile,
    master: MasterSecret,
}

impl fmt::Debug for UnlockedKeyring {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnlockedKeyring")
            .field("id", &self.file.id)
            .field("generation", &self.file.generation)
            .field("slots", &self.slots())
            .finish_non_exhaustive()
    }
}

impl UnlockedKeyring {
    /// The keyring's id.
    pub fn id(&self) -> KeyringId {
        self.file.id
    }

    /// How many times the file has been rewritten.
    pub fn generation(&self) -> u64 {
        self.file.generation
    }

    /// The keyring's slots in file order (authenticated).
    pub fn slots(&self) -> Vec<SlotInfo> {
        slot_infos(&self.file)
    }

    /// Whether the master secret is locked in RAM (kept out of swap) and left out of core
    /// dumps. `false` when the platform does not support it or the memory-lock limit
    /// (`RLIMIT_MEMLOCK`) is reached; the keyring works either way, and the caller should
    /// say that its key is less protected.
    pub fn memory_protected(&self) -> bool {
        self.master.protected()
    }

    /// The keyring file as it should be stored.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.file.to_bytes()
    }

    /// Encrypts `plaintext` under the keyring's data key. `context` names what the data
    /// is for (for example a container id and a purpose); it is not stored and must be
    /// given again to [`UnlockedKeyring::open`], so a blob cannot be passed off as
    /// another one. Sealing needs no change to the keyring file.
    ///
    /// # Errors
    /// Fails if the random generator fails.
    pub fn seal(
        &self,
        random: &mut dyn Random,
        context: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, Error> {
        seal_under(&self.master, &self.file.id, random, context, plaintext)
    }

    /// Decrypts data sealed by this keyring with the same `context`.
    ///
    /// # Errors
    /// - [`Error::Malformed`] or [`Error::UnsupportedVersion`] for structurally invalid
    ///   input.
    /// - [`Error::WrongKeyring`] if the blob names another keyring.
    /// - [`Error::OpenFailed`] if it was modified or the context differs.
    pub fn open(&self, context: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        let blob = SealedBlob::parse(sealed)?;
        if blob.keyring != self.file.id {
            return Err(Error::WrongKeyring {
                expected: self.file.id,
                found: blob.keyring,
            });
        }
        let mut aad = Vec::with_capacity(blob.header.len() + context.len());
        aad.extend_from_slice(blob.header);
        aad.extend_from_slice(context);
        let mut buffer = Zeroizing::new(blob.ciphertext.to_vec());
        crypto::open(self.master.data_key(), &blob.nonce, &aad, &mut buffer)
            .map_err(|_| Error::OpenFailed)?;
        Ok(buffer)
    }

    /// The public key that seals data to this keyring while it is locked (see
    /// [`crate::keyring::inbox`]). Derived from the master secret, so it changes only with a
    /// rekey; callers compare it with the copy they keep beside the keyring.
    pub fn inbox_key(&self) -> InboxKey {
        inbox::public_key(&self.master, &self.file.id)
    }

    /// Opens data sealed to [`UnlockedKeyring::inbox_key`] with the same `context`.
    ///
    /// # Errors
    /// [`Error::Malformed`] when it is too short to be sealed data, [`Error::OpenFailed`]
    /// when it was sealed to another key, with another context, or modified.
    pub fn open_inbox(&self, context: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        inbox::open(&self.master, &self.file.id, context, sealed)
    }

    /// Adds a slot for `method`. Existing slots and sealed data are untouched.
    ///
    /// # Errors
    /// [`Error::TooManySlots`] at [`MAX_SLOTS`], or a random or method failure.
    pub fn add_slot(
        &mut self,
        random: &mut dyn Random,
        method: &mut dyn UnlockMethod,
    ) -> Result<SlotId, Error> {
        let (file, id) = self.with_added_slot(random, method)?;
        self.commit(file);
        Ok(id)
    }

    /// Adds a slot for a newly generated recovery code and returns the code. The code
    /// exists nowhere else: the caller shows it to the user once and drops it.
    ///
    /// # Errors
    /// [`Error::TooManySlots`] at [`MAX_SLOTS`], or a random or KDF failure.
    pub fn add_recovery_code(
        &mut self,
        random: &mut dyn Random,
    ) -> Result<(SlotId, RecoveryCode), Error> {
        let (file, id, code) = self.with_recovery_code(random)?;
        self.commit(file);
        Ok((id, code))
    }

    /// Removes a slot. Copies of the file taken before still contain it (see
    /// `docs/adr/0008-vault.md`, revocation).
    ///
    /// # Errors
    /// [`Error::UnknownSlot`], or [`Error::LastSlot`] if it is the only slot.
    pub fn remove_slot(&mut self, random: &mut dyn Random, slot: SlotId) -> Result<(), Error> {
        let file = self.with_removed_slot(random, slot)?;
        self.commit(file);
        Ok(())
    }

    /// Replaces a slot with a new one for `method` in a single rewrite: changing a
    /// passphrase, or re-wrapping a slot with stronger parameters.
    ///
    /// # Errors
    /// [`Error::UnknownSlot`], or a random or method failure.
    pub fn replace_slot(
        &mut self,
        random: &mut dyn Random,
        old: SlotId,
        method: &mut dyn UnlockMethod,
    ) -> Result<SlotId, Error> {
        let (file, id) = self.with_replaced_slot(random, old, method)?;
        self.commit(file);
        Ok(id)
    }

    /// Prepares a rotation of the master secret, for after a suspected compromise (a
    /// leaked master secret or a leaked slot credential). Nothing changes until the
    /// result is committed ([`UnlockedKeyring::commit_rekey`] or
    /// [`crate::Vault::commit_rekey`]).
    ///
    /// The new file has the same keyring id, the next generation, a fresh master secret,
    /// and one fresh slot per entry of `methods`, in that order. Slots not re-enrolled
    /// here are gone: a slot's key wraps only the old master secret, and re-deriving it
    /// would reuse the salt or credential the compromise may have exposed. `sealed` lists
    /// every blob sealed under this keyring with its context; each is opened under the
    /// old secret and sealed again under the new one ([`PendingRekey::resealed`], same
    /// order).
    ///
    /// Re-enrolling the same passphrase keeps it working: rekeying protects against a
    /// leaked master secret, not against a leaked passphrase that is enrolled again.
    ///
    /// # Errors
    /// - [`Error::NoMethods`] if `methods` is empty, [`Error::TooManySlots`] if it has
    ///   more than [`MAX_SLOTS`] entries.
    /// - The errors of [`UnlockedKeyring::open`] if any blob does not open; no blob is
    ///   re-sealed then.
    /// - Random or method failures.
    pub fn prepare_rekey(
        &self,
        random: &mut dyn Random,
        methods: &mut [&mut dyn UnlockMethod],
        sealed: &[(&[u8], &[u8])],
    ) -> Result<PendingRekey, Error> {
        if methods.is_empty() {
            return Err(Error::NoMethods);
        }
        if methods.len() > MAX_SLOTS {
            return Err(Error::TooManySlots);
        }
        let plaintexts = sealed
            .iter()
            .map(|(context, blob)| self.open(context, blob))
            .collect::<Result<Vec<_>, Error>>()?;
        let id = self.file.id;
        let master_bytes = Zeroizing::new(array::<MASTER_LEN>(random)?);
        let master = MasterSecret::from_bytes(&master_bytes);
        let mut slots = Vec::with_capacity(methods.len());
        for method in methods.iter_mut() {
            let slot = wrap_slot(random, &id, &master, &slots, &mut **method)?;
            slots.push(slot);
        }
        let generation = self.next_generation()?;
        let file = finish(random, id, generation, slots, &master)?;
        let resealed = plaintexts
            .iter()
            .zip(sealed)
            .map(|(plaintext, (context, _))| seal_under(&master, &id, random, context, plaintext))
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(PendingRekey {
            base: self.to_bytes(),
            file,
            master,
            resealed,
        })
    }

    /// Adopts a rekey prepared from this keyring's current file. After this the old
    /// master secret is gone from memory; data sealed under it no longer opens through
    /// this handle.
    ///
    /// # Errors
    /// [`Error::Conflict`] if the keyring changed since the rekey was prepared.
    pub fn commit_rekey(&mut self, pending: PendingRekey) -> Result<(), Error> {
        if pending.base != self.to_bytes() {
            return Err(Error::Conflict(self.file.id));
        }
        self.file = pending.file;
        self.master = pending.master;
        Ok(())
    }

    /// The file with a slot added, without changing `self`.
    pub(crate) fn with_added_slot(
        &self,
        random: &mut dyn Random,
        method: &mut dyn UnlockMethod,
    ) -> Result<(KeyringFile, SlotId), Error> {
        if self.file.slots.len() >= MAX_SLOTS {
            return Err(Error::TooManySlots);
        }
        let slot = wrap_slot(
            random,
            &self.file.id,
            &self.master,
            &self.file.slots,
            method,
        )?;
        let id = slot.id;
        let mut slots = self.file.slots.clone();
        slots.push(slot);
        Ok((self.rewrite(random, slots)?, id))
    }

    /// The file with a recovery-code slot added, without changing `self`.
    pub(crate) fn with_recovery_code(
        &self,
        random: &mut dyn Random,
    ) -> Result<(KeyringFile, SlotId, RecoveryCode), Error> {
        let code = RecoveryCode::generate(random)?;
        let (file, id) = self.with_added_slot(random, &mut code.to_password())?;
        Ok((file, id, code))
    }

    /// The file with a slot removed, without changing `self`.
    pub(crate) fn with_removed_slot(
        &self,
        random: &mut dyn Random,
        slot: SlotId,
    ) -> Result<KeyringFile, Error> {
        let index = self.slot_index(slot)?;
        if self.file.slots.len() == 1 {
            return Err(Error::LastSlot(slot));
        }
        let mut slots = self.file.slots.clone();
        slots.remove(index);
        self.rewrite(random, slots)
    }

    /// The file with a slot replaced, without changing `self`.
    pub(crate) fn with_replaced_slot(
        &self,
        random: &mut dyn Random,
        old: SlotId,
        method: &mut dyn UnlockMethod,
    ) -> Result<(KeyringFile, SlotId), Error> {
        let index = self.slot_index(old)?;
        let slot = wrap_slot(
            random,
            &self.file.id,
            &self.master,
            &self.file.slots,
            method,
        )?;
        let id = slot.id;
        let mut slots = self.file.slots.clone();
        slots[index] = slot;
        Ok((self.rewrite(random, slots)?, id))
    }

    /// Adopts a file produced by one of the `with_*` functions.
    pub(crate) fn commit(&mut self, file: KeyringFile) {
        self.file = file;
    }

    fn slot_index(&self, slot: SlotId) -> Result<usize, Error> {
        self.file
            .slots
            .iter()
            .position(|candidate| candidate.id == slot)
            .ok_or(Error::UnknownSlot(slot))
    }

    fn rewrite(&self, random: &mut dyn Random, slots: Vec<Slot>) -> Result<KeyringFile, Error> {
        let generation = self.next_generation()?;
        finish(random, self.file.id, generation, slots, &self.master)
    }

    fn next_generation(&self) -> Result<u64, Error> {
        self.file.generation.checked_add(1).ok_or_else(|| {
            Error::Malformed(format!(
                "keyring {} generation counter is exhausted",
                self.file.id
            ))
        })
    }
}

/// A master-secret rotation that is prepared but not in effect yet.
///
/// Committing it and storing the re-sealed blobs cannot be one atomic step, so callers
/// follow this order, which leaves a consistent pair of keyring file and blobs after a
/// crash at any point:
///
/// 1. Store [`PendingRekey::resealed`] next to the old blobs (for example as new files),
///    keeping the old ones.
/// 2. Commit ([`crate::Vault::commit_rekey`]), which writes the new keyring file.
/// 3. Replace the old blobs with the new ones, then delete the old ones.
///
/// A crash before step 2 leaves the old file and old blobs (discard the new blobs); a
/// crash after it leaves the new file, whose blobs are the new ones (finish step 3).
pub struct PendingRekey {
    /// The keyring file the rekey was prepared from.
    base: Vec<u8>,
    file: KeyringFile,
    master: MasterSecret,
    resealed: Vec<Vec<u8>>,
}

impl PendingRekey {
    /// The caller's blobs sealed under the new master secret, in the order given.
    pub fn resealed(&self) -> &[Vec<u8>] {
        &self.resealed
    }

    /// The new file's slots.
    pub fn slots(&self) -> Vec<SlotInfo> {
        slot_infos(&self.file)
    }

    /// The inbox public key under the new master secret, for callers to store beside
    /// the old one before the commit.
    pub fn inbox_key(&self) -> InboxKey {
        inbox::public_key(&self.master, &self.file.id)
    }

    /// The new keyring file.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        self.file.to_bytes()
    }

    /// The keyring file the rekey was prepared from.
    pub(crate) fn base(&self) -> &[u8] {
        &self.base
    }
}

impl fmt::Debug for PendingRekey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingRekey")
            .field("id", &self.file.id)
            .field("generation", &self.file.generation)
            .field("slots", &self.slots())
            .field("resealed", &self.resealed.len())
            .finish_non_exhaustive()
    }
}

/// Seals `plaintext` under `master`'s data key for keyring `id`.
fn seal_under(
    master: &MasterSecret,
    id: &KeyringId,
    random: &mut dyn Random,
    context: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, Error> {
    let header = format::seal_header(id);
    let nonce: [u8; NONCE_LEN] = array(random)?;
    let mut aad = Vec::with_capacity(header.len() + context.len());
    aad.extend_from_slice(&header);
    aad.extend_from_slice(context);
    let mut buffer = Zeroizing::new(Vec::with_capacity(plaintext.len() + TAG_LEN));
    buffer.extend_from_slice(plaintext);
    crypto::seal(master.data_key(), &nonce, &aad, &mut buffer).map_err(|_| Error::Encrypt)?;
    let mut out = Vec::with_capacity(header.len() + NONCE_LEN + buffer.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&buffer);
    Ok(out)
}

fn slot_infos(file: &KeyringFile) -> Vec<SlotInfo> {
    file.slots
        .iter()
        .map(|slot| SlotInfo {
            id: slot.id,
            method: slot.method,
        })
        .collect()
}

/// Creates a slot for `method` that wraps `master`.
fn wrap_slot(
    random: &mut dyn Random,
    keyring: &KeyringId,
    master: &MasterSecret,
    existing: &[Slot],
    method: &mut dyn UnlockMethod,
) -> Result<Slot, Error> {
    let id = SlotId::from_bytes(array(random)?);
    if existing.iter().any(|slot| slot.id == id) {
        // 128 random bits do not collide; a generator that repeats itself is broken.
        return Err(Error::Random(crate::crypto::random::RandomError(
            "the generator repeated a 128-bit slot id".into(),
        )));
    }
    let kind = method.kind();
    let enrollment = method.enroll(
        &SlotContext {
            keyring: *keyring,
            slot: id,
        },
        random,
    )?;
    if enrollment.params.is_empty() || enrollment.params.len() > MAX_PARAMS_LEN {
        return Err(Error::Method(MethodError::Failed(format!(
            "{kind} produced {} bytes of slot parameters, allowed 1..={MAX_PARAMS_LEN}",
            enrollment.params.len()
        ))));
    }
    let nonce: [u8; NONCE_LEN] = array(random)?;
    let aad = format::slot_aad(keyring, &id, kind, &enrollment.params);
    let mut buffer = master.to_wrap_plaintext();
    crypto::seal(enrollment.kek.as_bytes(), &nonce, &aad, &mut buffer)
        .map_err(|_| Error::Encrypt)?;
    let mut wrapped = [0u8; WRAPPED_LEN];
    if buffer.len() != WRAPPED_LEN {
        // Unreachable: a 64-byte plaintext always gains a 16-byte tag.
        return Err(Error::Encrypt);
    }
    wrapped.copy_from_slice(&buffer);
    Ok(Slot {
        id,
        method: kind,
        params: enrollment.params,
        nonce,
        wrapped,
    })
}

/// Builds a file around `slots` and authenticates it with a fresh nonce. A fresh nonce
/// per rewrite matters: Poly1305 under a repeated (key, nonce) pair allows forgeries.
fn finish(
    random: &mut dyn Random,
    id: KeyringId,
    generation: u64,
    slots: Vec<Slot>,
    master: &MasterSecret,
) -> Result<KeyringFile, Error> {
    let mut file = KeyringFile {
        id,
        generation,
        slots,
        header_nonce: array(random)?,
        header_tag: [0u8; TAG_LEN],
    };
    let mut tag = Vec::with_capacity(TAG_LEN);
    crypto::seal(
        master.auth_key(),
        &file.header_nonce,
        &file.authenticated_bytes(),
        &mut tag,
    )
    .map_err(|_| Error::Encrypt)?;
    if tag.len() != TAG_LEN {
        // Unreachable: sealing an empty message yields exactly the tag.
        return Err(Error::Encrypt);
    }
    file.header_tag.copy_from_slice(&tag);
    Ok(file)
}

/// Checks the file's tag under the unwrapped master secret.
fn verify_file(file: &KeyringFile, master: &MasterSecret) -> Result<(), Error> {
    let mut tag = file.header_tag.to_vec();
    crypto::open(
        master.auth_key(),
        &file.header_nonce,
        &file.authenticated_bytes(),
        &mut tag,
    )
    .map_err(|_| Error::Tampered(file.id))
}

#[cfg(test)]
mod tests;
