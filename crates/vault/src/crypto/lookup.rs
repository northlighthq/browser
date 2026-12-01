//! Keys that only a caller who already knows a name can find: a slow, salted hash of
//! the name gives both the name of a record and the key that encrypts it.
//!
//! Used for data that must be readable while a keyring is locked but must not tell an
//! infostealer which names it belongs to (the user-name hints of saved logins, under
//! the site's origin). Reading a record needs its name; finding which names have
//! records needs a guess per name at Argon2id cost.
//!
//! Design constraints:
//! - This only slows down a dictionary attack: names such as popular sites' origins are
//!   few, and each guess costs one lookup's time. It never protects a name that is easy
//!   to guess.
//! - A lookup runs when the user focuses a login field, so the cost is tens of
//!   milliseconds and half a password slot's memory ([`crate::DEFAULT_PARAMS`]).
//!   The parameters are stored by the caller and bounded here before Argon2 runs, so a
//!   hostile file cannot make every lookup slow or large.
//! - One Argon2id run gives 48 bytes: the first 16 name the record, the other 32 are an
//!   XChaCha20-Poly1305 key for it, so the name reveals nothing about the key.

use std::fmt;

use zeroize::Zeroizing;

use crate::crypto::random::{Random, array};
use crate::crypto::{self, NONCE_LEN, TAG_LEN};
use crate::error::Error;
use crate::methods::password::{KdfParams, KdfPolicy, argon2id_into, check_bounds};

/// Length of a lookup salt.
pub const LOOKUP_SALT_LEN: usize = 32;

/// Length of a record's name.
pub const LOOKUP_NAME_LEN: usize = 16;

/// What [`LookupKey::seal`] adds to the plaintext: the nonce and the tag.
pub const LOOKUP_OVERHEAD: usize = NONCE_LEN + TAG_LEN;

/// Parameters for new lookup salts: 32 MiB, six passes, one lane. A derivation took
/// 75 ms (median; 95th percentile 82 ms) on the machine it was measured on
/// (`results/lookup-kdf-2026-12-01`), inside the 50 to 100 ms a lookup on focusing a
/// login field may cost. More passes over less memory would cost the same time with
/// less memory-hardness against GPU guessing; more memory would make every lookup
/// allocate more than the browser's own heaps grow in a page load.
pub const LOOKUP_PARAMS: KdfParams = KdfParams {
    m_cost_kib: 32 * 1024,
    t_cost: 6,
    p_cost: 1,
};

/// The bounds parameters read from a file must be within. The floor is
/// [`LOOKUP_PARAMS`]: whoever can write the file could otherwise lower the cost of the
/// records written next under it (a downgrade). The ceiling bounds what a hostile file
/// can make a lookup cost (64 MiB, about a third of a second at 16 passes).
const POLICY: KdfPolicy = KdfPolicy {
    min: LOOKUP_PARAMS,
    max: KdfParams {
        m_cost_kib: 64 * 1024,
        t_cost: 16,
        p_cost: 4,
    },
    new_slots: LOOKUP_PARAMS,
};

/// The name and key of one record.
pub struct LookupKey {
    name: [u8; LOOKUP_NAME_LEN],
    key: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for LookupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LookupKey([redacted])")
    }
}

impl LookupKey {
    /// Derives the record name and key of `input` under `salt`.
    ///
    /// # Errors
    /// [`Error::Method`] when `params` are outside the bounds, or Argon2id cannot
    /// allocate its memory.
    pub fn derive(
        params: &KdfParams,
        salt: &[u8; LOOKUP_SALT_LEN],
        input: &[u8],
    ) -> Result<LookupKey, Error> {
        check_bounds(&POLICY, params)?;
        let mut out = Zeroizing::new([0u8; LOOKUP_NAME_LEN + 32]);
        argon2id_into(input, salt, params, out.as_mut())?;
        let mut name = [0u8; LOOKUP_NAME_LEN];
        name.copy_from_slice(&out[..LOOKUP_NAME_LEN]);
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&out[LOOKUP_NAME_LEN..]);
        Ok(LookupKey { name, key })
    }

    /// The record's name.
    pub fn name(&self) -> &[u8; LOOKUP_NAME_LEN] {
        &self.name
    }

    /// Encrypts `plaintext` with associated data `aad`: a random nonce followed by the
    /// ciphertext.
    ///
    /// # Errors
    /// The random generator fails.
    pub fn seal(
        &self,
        random: &mut dyn Random,
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let nonce = array::<NONCE_LEN>(random)?;
        let mut buffer = Zeroizing::new(plaintext.to_vec());
        crypto::seal(&self.key, &nonce, aad, &mut buffer).map_err(|_| Error::Encrypt)?;
        let mut out = Vec::with_capacity(NONCE_LEN + buffer.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&buffer);
        Ok(out)
    }

    /// Decrypts what [`LookupKey::seal`] produced with the same `aad`.
    ///
    /// # Errors
    /// [`Error::Malformed`] when it is too short, [`Error::OpenFailed`] when it was
    /// modified, sealed under another key or with other associated data.
    pub fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        if sealed.len() < LOOKUP_OVERHEAD {
            return Err(Error::Malformed(format!(
                "a lookup record of {} bytes is shorter than its {LOOKUP_OVERHEAD}-byte overhead",
                sealed.len()
            )));
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&sealed[..NONCE_LEN]);
        let mut buffer = Zeroizing::new(sealed[NONCE_LEN..].to_vec());
        crypto::open(&self.key, &nonce, aad, &mut buffer).map_err(|_| Error::OpenFailed)?;
        Ok(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::random::OsRandom;
    use crate::methods::MethodError;

    const SMALL: KdfParams = LOOKUP_PARAMS;

    #[test]
    fn the_same_input_and_salt_find_the_same_record_and_nothing_else_does() {
        let salt = [1u8; LOOKUP_SALT_LEN];
        let a = LookupKey::derive(&SMALL, &salt, b"main|https://example.com").unwrap();
        let again = LookupKey::derive(&SMALL, &salt, b"main|https://example.com").unwrap();
        assert_eq!(a.name(), again.name());
        let other_input = LookupKey::derive(&SMALL, &salt, b"main|https://example.org").unwrap();
        assert_ne!(a.name(), other_input.name());
        let other_salt = LookupKey::derive(&SMALL, &[2; 32], b"main|https://example.com").unwrap();
        assert_ne!(a.name(), other_salt.name());

        let sealed = a.seal(&mut OsRandom, b"aad", b"hint").unwrap();
        assert_eq!(sealed.len(), 4 + LOOKUP_OVERHEAD);
        assert_eq!(again.open(b"aad", &sealed).unwrap().as_slice(), b"hint");
        assert!(matches!(
            other_input.open(b"aad", &sealed),
            Err(Error::OpenFailed)
        ));
        assert!(matches!(
            other_salt.open(b"aad", &sealed),
            Err(Error::OpenFailed)
        ));
        assert!(matches!(a.open(b"other", &sealed), Err(Error::OpenFailed)));
        assert!(matches!(
            a.open(b"aad", &sealed[..LOOKUP_OVERHEAD - 1]),
            Err(Error::Malformed(_))
        ));
    }

    /// Golden value from Python's `argon2-cffi` (`hash_secret_raw`, Argon2id v1.3,
    /// t=6, m=32768 KiB, p=1, 48-byte output) over the same input and salt, so the split
    /// into name and key and the parameters are those the format describes.
    #[test]
    fn the_name_is_the_first_16_bytes_of_argon2id() {
        let key = LookupKey::derive(&SMALL, &[1u8; 32], b"main|https://example.com").unwrap();
        let golden = "0772294200e3269911b67f473b0ce648\
                      4a5cbe6c1db48f5c75cab6afb0e78a1892e9cdc85c63f1d565b92524097e5220";
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(key.name()), golden[..32]);
        assert_eq!(hex(key.key.as_slice()), golden[32..]);
    }

    #[test]
    fn parameters_outside_the_bounds_are_refused_before_argon2_runs() {
        let salt = [0u8; LOOKUP_SALT_LEN];
        let too_weak = [
            KdfParams {
                m_cost_kib: SMALL.m_cost_kib - 1,
                ..SMALL
            },
            KdfParams {
                t_cost: SMALL.t_cost - 1,
                ..SMALL
            },
            KdfParams {
                m_cost_kib: 8 * 1024,
                t_cost: 1,
                p_cost: 1,
            },
        ];
        for params in too_weak {
            assert!(matches!(
                LookupKey::derive(&params, &salt, b"x"),
                Err(Error::Method(MethodError::WeakParams(_)))
            ));
        }
        let too_big = [
            KdfParams {
                m_cost_kib: 64 * 1024 + 1,
                ..SMALL
            },
            KdfParams {
                t_cost: 17,
                ..SMALL
            },
            KdfParams { p_cost: 5, ..SMALL },
            KdfParams {
                m_cost_kib: u32::MAX,
                t_cost: u32::MAX,
                p_cost: u32::MAX,
            },
        ];
        for params in too_big {
            assert!(matches!(
                LookupKey::derive(&params, &salt, b"x"),
                Err(Error::Method(MethodError::ExcessiveParams(_)))
            ));
        }
        assert!(check_bounds(&POLICY, &LOOKUP_PARAMS).is_ok());
    }
}
