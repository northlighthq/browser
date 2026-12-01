//! Encrypted keyrings for browser secrets.
//!
//! The vault exists so that secrets the browser keeps (container keys now, saved
//! credentials later) are worthless to an infostealer that copies the profile: they are
//! encrypted under random keys that only an unlock method can release.
//!
//! Design constraint: unlock methods only *wrap* keys. Each [`Keyring`] has a random
//! master secret; each of its key slots holds that secret encrypted under a
//! key-encryption key ([`Kek`]) produced by one [`UnlockMethod`] (a password through
//! Argon2id today, hardware keys later). Methods can therefore be added and removed
//! without re-encrypting any data, and a method must produce key material, never a
//! yes/no decision that the adversary could skip. Keyrings are independent: each has
//! its own master secret and its own slots.
//!
//! The core is pure: it works on byte slices, takes randomness through [`Random`] and
//! persistence through [`Store`], and performs no I/O itself. [`DirStore`] is the
//! filesystem edge. The format and threat model are described in
//! `docs/adr/0008-vault.md`.
//!
//! # Example
//!
//! ```
//! use vault::{MemoryStore, OsRandom, Password, Vault, Zeroizing};
//!
//! # fn main() -> Result<(), vault::Error> {
//! let mut vault = Vault::new(MemoryStore::default(), OsRandom);
//! let mut password = Password::new(Zeroizing::new("correct horse battery staple".into()));
//! let keyring = vault.create(&mut password)?;
//! let sealed = vault.seal(&keyring, b"container 7: cookie key", b"secret bytes")?;
//!
//! // Later, possibly in another session:
//! let keyring = vault.unlock(keyring.id(), &mut password)?;
//! let plain = keyring.open(b"container 7: cookie key", &sealed)?;
//! assert_eq!(plain.as_slice(), b"secret bytes");
//! # Ok(())
//! # }
//! ```

#![deny(unsafe_code)]

#[cfg(windows)]
pub mod acl;
mod crypto;
mod error;
mod fido2;
mod format;
mod hpke;
mod id;
mod inbox;
mod keyring;
mod locked;
mod lookup;
mod method;
mod password;
mod prompt;
mod random;
mod recovery;
mod secret;
mod store;
mod tpm;
mod vault;

pub use error::Error;
pub use fido2::{Fido2, RP_ID as FIDO2_RP_ID};
pub use format::{MAX_FILE_LEN, MAX_PARAMS_LEN, MAX_SLOTS};
pub use id::{KeyringId, SlotId};
pub use inbox::{INBOX_KEY_LEN, INBOX_OVERHEAD, InboxKey};
pub use keyring::{Keyring, PendingRekey, SlotInfo, UnlockedKeyring};
pub use lookup::{LOOKUP_NAME_LEN, LOOKUP_OVERHEAD, LOOKUP_PARAMS, LOOKUP_SALT_LEN, LookupKey};
pub use method::{Enrollment, MethodError, MethodKind, SlotContext, UnlockMethod};
pub use password::{DEFAULT_PARAMS, KdfParams, MAX_PARAMS, MIN_PARAMS, Password};
pub use prompt::{
    CONNECT_TIMEOUT, POLL_INTERVAL, PinKind, PinRequest, Prompter, Status, TOUCH_TIMEOUT,
};
pub use random::{OsRandom, Random, RandomError};
pub use recovery::{RECOVERY_CODE_CHARS, RecoveryCode};
pub use secret::{KEK_LEN, Kek};
pub use store::{DirStore, MemoryStore, Store};
pub use tpm::{
    AUTH_LEN as TPM_AUTH_LEN, DictionaryAttack, MAX_PRIVATE_LEN as TPM_MAX_PRIVATE_LEN,
    MAX_PUBLIC_LEN as TPM_MAX_PUBLIC_LEN, SECRET_LEN as TPM_SECRET_LEN, Sealed, Tpm, Tpm2,
    TpmError, wire as tpm_wire,
};
pub use vault::Vault;
pub use zeroize::Zeroizing;
