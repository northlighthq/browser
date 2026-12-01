//! Sealing data to a keyring while it is locked.
//!
//! A locked keyring has no usable secret, yet the browser wants to keep what the user
//! asks it to save meanwhile (a login submitted while the saved passwords are locked)
//! without asking for an unlock. Each keyring therefore has an X25519 key pair: anyone
//! can seal to its public key ([`InboxKey::seal`]), only an unlock can open
//! ([`crate::UnlockedKeyring::open_inbox`]).
//!
//! Design constraints:
//! - The private key is never stored. It is derived from the keyring's master secret
//!   whenever it is needed and dropped (zeroed) after use: a subkey of its own,
//!   `HKDF-SHA256(ikm = the whole master secret, salt = keyring id, info = "vault inbox
//!   key v1")`, then HPKE's `DeriveKeyPair`. Neither half of the master secret is used
//!   as a key here, so the data key keeps its one use (sealing) and the auth key its own
//!   (the file tag). Only an unlock can produce it, and rotating the master secret
//!   (`rekey`) rotates the key pair with it, with nothing else to re-encrypt in the
//!   keyring.
//! - The public key must be readable while the keyring is locked, so callers keep a copy
//!   beside the keyring. Nothing can authenticate that copy without the master secret;
//!   callers compare it with [`crate::UnlockedKeyring::inbox_key`] at every unlock and
//!   treat a difference as tampering.
//! - Sealing is RFC 9180 HPKE in base mode (`hpke`): the sender is not authenticated,
//!   since a sender holding no secret cannot be. Whoever can write the caller's files can
//!   also seal data of its own choosing to the key; callers must not trust what they open
//!   more than they trust that.
//! - `info` binds the keyring id, and the caller's `context` is the AEAD's associated
//!   data, so sealed data cannot be moved to another keyring or another purpose.

use std::fmt;

use zeroize::Zeroizing;

use crate::crypto::TAG_LEN;
use crate::crypto::hpke::{self, ENC_LEN, PUBLIC_LEN};
use crate::crypto::random::Random;
use crate::crypto::secret::MasterSecret;
use crate::error::Error;
use crate::id::KeyringId;

/// Length of an inbox public key.
pub const INBOX_KEY_LEN: usize = PUBLIC_LEN;

/// What [`InboxKey::seal`] adds to the plaintext: the encapsulated key and the tag.
pub const INBOX_OVERHEAD: usize = ENC_LEN + TAG_LEN;

/// HKDF `info` of the inbox subkey: domain separation from any other key derived from
/// the master secret.
const KEY_LABEL: &[u8] = b"vault inbox key v1";

/// HPKE `info` prefix; the keyring id follows.
const INFO_LABEL: &[u8] = b"vault inbox v1";

/// The public key of a keyring's inbox. Not secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct InboxKey {
    keyring: KeyringId,
    public: [u8; INBOX_KEY_LEN],
}

impl fmt::Debug for InboxKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "InboxKey({} ", self.keyring)?;
        for byte in self.public {
            write!(f, "{byte:02x}")?;
        }
        f.write_str(")")
    }
}

fn info(keyring: &KeyringId) -> Vec<u8> {
    let mut info = Vec::with_capacity(INFO_LABEL.len() + 16);
    info.extend_from_slice(INFO_LABEL);
    info.extend_from_slice(keyring.as_bytes());
    info
}

impl InboxKey {
    /// The public key `public` of keyring `keyring`, as read from a caller's file.
    pub fn from_bytes(keyring: KeyringId, public: [u8; INBOX_KEY_LEN]) -> InboxKey {
        InboxKey { keyring, public }
    }

    /// The keyring the key belongs to.
    pub fn keyring(&self) -> KeyringId {
        self.keyring
    }

    /// The key's bytes.
    pub fn as_bytes(&self) -> &[u8; INBOX_KEY_LEN] {
        &self.public
    }

    /// Seals `plaintext` so that only the keyring, once unlocked, can open it with the
    /// same `context`. Returns the encapsulated key followed by the ciphertext
    /// ([`INBOX_OVERHEAD`] bytes longer than `plaintext`).
    ///
    /// # Errors
    /// The random generator fails, or the key is not a usable X25519 public key
    /// ([`Error::Encrypt`]).
    pub fn seal(
        &self,
        random: &mut dyn Random,
        context: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let mut buffer = Zeroizing::new(Vec::with_capacity(plaintext.len() + TAG_LEN));
        buffer.extend_from_slice(plaintext);
        let enc = hpke::seal(
            random,
            &self.public,
            &info(&self.keyring),
            context,
            &mut buffer,
        )?;
        let mut out = Vec::with_capacity(ENC_LEN + buffer.len());
        out.extend_from_slice(&enc);
        out.extend_from_slice(&buffer);
        Ok(out)
    }
}

/// The inbox subkey of keyring `id` under `master`: HKDF-SHA256 over the whole master
/// secret, salted with the keyring id, with its own label.
fn subkey(master: &MasterSecret, id: &KeyringId) -> Zeroizing<[u8; 32]> {
    let ikm = master.to_wrap_plaintext();
    let prk = hpke::extract(id.as_bytes(), &[&ikm]);
    let mut subkey = Zeroizing::new([0u8; 32]);
    hpke::expand(&prk, &[KEY_LABEL], subkey.as_mut());
    subkey
}

/// The inbox key pair of keyring `id` under `master`.
fn key_pair(master: &MasterSecret, id: &KeyringId) -> (x25519_dalek::StaticSecret, InboxKey) {
    let (secret, public) = hpke::derive_key_pair(subkey(master, id).as_ref());
    (
        secret,
        InboxKey {
            keyring: *id,
            public,
        },
    )
}

/// The inbox public key of keyring `id` under `master`.
pub(crate) fn public_key(master: &MasterSecret, id: &KeyringId) -> InboxKey {
    key_pair(master, id).1
}

/// Opens what [`InboxKey::seal`] sealed to keyring `id` under `master`.
pub(crate) fn open(
    master: &MasterSecret,
    id: &KeyringId,
    context: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Error> {
    if sealed.len() < INBOX_OVERHEAD {
        return Err(Error::Malformed(format!(
            "inbox data of {} bytes is shorter than its {INBOX_OVERHEAD}-byte overhead",
            sealed.len()
        )));
    }
    let (enc, ciphertext) = sealed.split_at(ENC_LEN);
    let mut enc_bytes = [0u8; ENC_LEN];
    enc_bytes.copy_from_slice(enc);
    let (secret, _) = key_pair(master, id);
    let mut buffer = Zeroizing::new(ciphertext.to_vec());
    hpke::open(&secret, &enc_bytes, &info(id), context, &mut buffer)
        .map_err(|_| Error::OpenFailed)?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::random::OsRandom;
    use crate::methods::password::{Password, TEST_ONLY_WEAK};
    use crate::{MemoryStore, Vault};

    fn weak(passphrase: &str) -> Password {
        Password::with_policy(passphrase, TEST_ONLY_WEAK)
    }

    #[test]
    fn only_the_unlocked_keyring_opens_what_was_sealed_to_it() {
        let mut vault = Vault::new(MemoryStore::default(), OsRandom);
        let keyring = vault.create(&mut weak("alpha")).unwrap();
        let other = vault.create(&mut weak("beta")).unwrap();
        let public = keyring.inbox_key();
        assert_eq!(public.keyring(), keyring.id());

        // A locked keyring only needs the public key.
        let sealed = public.seal(&mut OsRandom, b"ctx", b"a login").unwrap();
        assert_eq!(sealed.len(), b"a login".len() + INBOX_OVERHEAD);

        let reopened = vault.unlock(keyring.id(), &mut weak("alpha")).unwrap();
        assert_eq!(reopened.inbox_key(), public);
        assert_eq!(
            reopened.open_inbox(b"ctx", &sealed).unwrap().as_slice(),
            b"a login"
        );
        assert!(matches!(
            reopened.open_inbox(b"other", &sealed),
            Err(Error::OpenFailed)
        ));
        assert!(matches!(
            other.open_inbox(b"ctx", &sealed),
            Err(Error::OpenFailed)
        ));
        assert_ne!(other.inbox_key().as_bytes(), public.as_bytes());
    }

    #[test]
    fn data_sealed_to_another_keyrings_id_does_not_open() {
        let mut vault = Vault::new(MemoryStore::default(), OsRandom);
        let keyring = vault.create(&mut weak("alpha")).unwrap();
        let other = vault.create(&mut weak("beta")).unwrap();
        // The right public key, but labelled with another keyring: info differs.
        let mislabelled = InboxKey::from_bytes(other.id(), *keyring.inbox_key().as_bytes());
        let sealed = mislabelled.seal(&mut OsRandom, b"ctx", b"x").unwrap();
        assert!(matches!(
            keyring.open_inbox(b"ctx", &sealed),
            Err(Error::OpenFailed)
        ));
    }

    #[test]
    fn truncated_or_modified_inbox_data_is_refused() {
        let mut vault = Vault::new(MemoryStore::default(), OsRandom);
        let keyring = vault.create(&mut weak("alpha")).unwrap();
        let sealed = keyring
            .inbox_key()
            .seal(&mut OsRandom, b"ctx", b"payload")
            .unwrap();
        for len in [0, 1, ENC_LEN, INBOX_OVERHEAD - 1] {
            assert!(matches!(
                keyring.open_inbox(b"ctx", &sealed[..len]),
                Err(Error::Malformed(_))
            ));
        }
        assert!(matches!(
            keyring.open_inbox(b"ctx", &sealed[..sealed.len() - 1]),
            Err(Error::OpenFailed)
        ));
        for i in 0..sealed.len() {
            let mut bad = sealed.clone();
            bad[i] ^= 0x80;
            assert!(
                keyring.open_inbox(b"ctx", &bad).is_err(),
                "byte {i} was not authenticated"
            );
        }
    }

    #[test]
    fn rotating_the_master_secret_rotates_the_key_pair() {
        let mut vault = Vault::new(MemoryStore::default(), OsRandom);
        let mut keyring = vault.create(&mut weak("alpha")).unwrap();
        let before = keyring.inbox_key();
        let sealed = before.seal(&mut OsRandom, b"ctx", b"old").unwrap();
        let pending = vault
            .prepare_rekey(&keyring, &mut [&mut weak("beta")], &[])
            .unwrap();
        let next = pending.inbox_key();
        assert_ne!(next, before);
        vault.commit_rekey(&mut keyring, pending).unwrap();
        assert_eq!(keyring.inbox_key(), next);
        // What was sealed to the old key no longer opens: callers open it first.
        assert!(keyring.open_inbox(b"ctx", &sealed).is_err());
        // Other slot changes keep the key pair.
        vault.add_slot(&mut keyring, &mut weak("gamma")).unwrap();
        assert_eq!(keyring.inbox_key(), next);
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Golden values from an independent implementation (Python's `hmac`/`hashlib` for
    /// HKDF, `cryptography`'s X25519 for the public key) over master secret 0..64 and
    /// keyring id 04..04.
    #[test]
    fn the_inbox_key_is_derived_from_a_subkey_as_documented() {
        let master: [u8; 64] = std::array::from_fn(|i| i as u8);
        let master = MasterSecret::from_bytes(&master);
        let id = KeyringId::from_bytes([4; 16]);
        assert_eq!(
            hex(subkey(&master, &id).as_ref()),
            "4e0b7e2b1265ef4870fed578e4a968f1543ac81a11edd6d9e69ce30944d90f61"
        );
        assert_eq!(
            hex(public_key(&master, &id).as_bytes()),
            "43825f25eb768a1992dd2252b2d967bf366877d3fddb8f0206a9d60c7fa8c366"
        );
        // Not the earlier derivation, which keyed HMAC-SHA256 with the data key itself
        // (HMAC(data key, label || id) = f5c00d28…).
        let (_, earlier) = hpke::derive_key_pair(
            &(0..32)
                .map(|i| {
                    u8::from_str_radix(
                        &"f5c00d286f29ebe5c91f79faa165862658518b42059b67ec3778f4b72e1b2064"
                            [2 * i..2 * i + 2],
                        16,
                    )
                    .unwrap()
                })
                .collect::<Vec<u8>>(),
        );
        assert_ne!(public_key(&master, &id).as_bytes(), &earlier);
    }

    #[test]
    fn the_key_pair_is_a_function_of_the_master_secret_and_id_only() {
        let master = MasterSecret::from_bytes(&[3; 64]);
        let id = KeyringId::from_bytes([4; 16]);
        assert_eq!(public_key(&master, &id), public_key(&master, &id));
        let other_id = KeyringId::from_bytes([5; 16]);
        assert_ne!(
            public_key(&master, &id).as_bytes(),
            public_key(&master, &other_id).as_bytes()
        );
        let other_master = MasterSecret::from_bytes(&[6; 64]);
        assert_ne!(
            public_key(&master, &id).as_bytes(),
            public_key(&other_master, &id).as_bytes()
        );
    }
}
