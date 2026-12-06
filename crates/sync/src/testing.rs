//! Keyrings for tests, opened by a fixed key instead of a slow key derivation.

use vault::{
    Enrollment, Kek, Keyring, MethodError, MethodKind, OsRandom, Random, SlotContext, UnlockMethod,
    UnlockedKeyring, Zeroizing,
};

/// An unlock method that always produces the same key: for tests only, it protects
/// nothing.
pub struct FixedKey(pub u8);

impl UnlockMethod for FixedKey {
    fn kind(&self) -> MethodKind {
        MethodKind::PASSWORD
    }

    fn enroll(
        &mut self,
        _slot: &SlotContext,
        _random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError> {
        Ok(Enrollment {
            params: vec![self.0],
            kek: Kek::from_bytes(Zeroizing::new([self.0; 32])),
        })
    }

    fn derive(&mut self, _slot: &SlotContext, _params: &[u8]) -> Result<Kek, MethodError> {
        Ok(Kek::from_bytes(Zeroizing::new([self.0; 32])))
    }
}

/// A new keyring: a sync group of its own.
pub fn keyring() -> UnlockedKeyring {
    Keyring::create(&mut OsRandom, &mut FixedKey(1)).unwrap()
}

/// Another keyring: other synced data.
pub fn other_keyring() -> UnlockedKeyring {
    Keyring::create(&mut OsRandom, &mut FixedKey(2)).unwrap()
}

/// A second device's copy of `keyring`.
pub fn copy_of(keyring: &UnlockedKeyring) -> UnlockedKeyring {
    Keyring::parse(&keyring.to_bytes())
        .unwrap()
        .unlock(&mut FixedKey(1))
        .unwrap()
}
