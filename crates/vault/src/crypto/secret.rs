//! Types that hold key material.
//!
//! Every type here zeroes its memory when dropped, is not `Clone` (so copies are
//! explicit), and prints `[redacted]` under `Debug` so a stray `{:?}` in a log cannot
//! leak a key.

use std::fmt;

use zeroize::Zeroizing;

use crate::keyring::locked::LockedArray;

/// Length of a key-encryption key in bytes.
pub const KEK_LEN: usize = 32;

/// Length of a keyring's master secret: a 32-byte data key followed by a 32-byte key
/// that authenticates the keyring file.
pub(crate) const MASTER_LEN: usize = 64;

/// A key-encryption key: what an unlock method produces to wrap or unwrap a keyring's
/// master secret.
pub struct Kek(Zeroizing<[u8; KEK_LEN]>);

impl Kek {
    /// Wraps key material derived by an unlock method. The method must derive it from a
    /// secret the adversary cannot obtain without the user (a passphrase, a hardware
    /// device), never return a constant or a value stored next to the keyring.
    pub fn from_bytes(bytes: Zeroizing<[u8; KEK_LEN]>) -> Self {
        Self(bytes)
    }

    pub(crate) fn as_bytes(&self) -> &[u8; KEK_LEN] {
        &self.0
    }
}

impl fmt::Debug for Kek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Kek([redacted])")
    }
}

/// A keyring's master secret: the data key and the file authentication key, generated
/// together and always wrapped together. It lives as long as the keyring is unlocked,
/// so each key sits on a locked page left out of core dumps (see `locked`).
pub(crate) struct MasterSecret {
    data: LockedArray<32>,
    auth: LockedArray<32>,
}

impl MasterSecret {
    /// Splits the 64 bytes unwrapped from a key slot: data key first, then auth key.
    pub(crate) fn from_bytes(bytes: &[u8; MASTER_LEN]) -> Self {
        let mut data = LockedArray::new();
        let mut auth = LockedArray::new();
        data.copy_from_slice(&bytes[..32]);
        auth.copy_from_slice(&bytes[32..]);
        Self { data, auth }
    }

    /// Whether both keys are locked in RAM and left out of core dumps.
    pub(crate) fn protected(&self) -> bool {
        self.data.protected() && self.auth.protected()
    }

    /// The 64 bytes that key slots wrap, in a buffer that is zeroed on drop.
    pub(crate) fn to_wrap_plaintext(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(MASTER_LEN));
        out.extend_from_slice(&*self.data);
        out.extend_from_slice(&*self.auth);
        out
    }

    /// The key that seals caller data.
    pub(crate) fn data_key(&self) -> &[u8; 32] {
        &self.data
    }

    /// The key that authenticates the keyring file.
    pub(crate) fn auth_key(&self) -> &[u8; 32] {
        &self.auth
    }
}

impl fmt::Debug for MasterSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterSecret([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_contains_key_bytes() {
        let kek = Kek::from_bytes(Zeroizing::new([0xAB; KEK_LEN]));
        let master = MasterSecret::from_bytes(&[0xCD; MASTER_LEN]);
        let printed = format!("{kek:?} {master:?}");
        assert!(!printed.to_lowercase().contains("ab"), "{printed}");
        assert!(!printed.contains("171"), "{printed}");
        assert!(printed.contains("[redacted]"));
    }

    #[test]
    fn master_secret_splits_into_distinct_halves() {
        let mut bytes = [0u8; MASTER_LEN];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = i as u8;
        }
        let master = MasterSecret::from_bytes(&bytes);
        assert_eq!(master.to_wrap_plaintext().as_slice(), &bytes[..]);
        assert_eq!(master.data_key()[0], 0);
        assert_eq!(master.data_key()[31], 31);
        assert_eq!(master.auth_key()[0], 32);
        assert_eq!(master.auth_key()[31], 63);
    }
}
