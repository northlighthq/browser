//! The interface every unlock method implements.
//!
//! Design constraint: a method returns key material ([`Kek`]), never a yes/no decision.
//! A decision taken in the browser's process (such as a fingerprint "match" from
//! fprintd) can be skipped by an adversary that reads the browser's files, so it cannot
//! protect a key; a method qualifies only if the secret behind its KEK is unavailable to
//! that adversary without the user (a passphrase in their head, a key inside a hardware
//! device that needs a touch).

use std::fmt;

use crate::id::{KeyringId, SlotId};
use crate::random::Random;
use crate::secret::Kek;

/// The kind of unlock method a key slot was created with, stored in the slot.
///
/// Values are part of the on-disk format and are never reused. Planned values are
/// listed in `docs/adr/0008-vault.md`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MethodKind(u16);

impl MethodKind {
    /// A passphrase stretched with Argon2id ([`crate::Password`]).
    pub const PASSWORD: MethodKind = MethodKind(1);

    /// Wraps a raw value read from a file. Zero is never a valid kind.
    pub(crate) fn from_raw(raw: u16) -> Option<Self> {
        (raw != 0).then_some(Self(raw))
    }

    /// The value stored on disk.
    pub fn raw(self) -> u16 {
        self.0
    }
}

impl fmt::Display for MethodKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            MethodKind::PASSWORD => f.write_str("password"),
            MethodKind(other) => write!(f, "unknown method {other}"),
        }
    }
}

impl fmt::Debug for MethodKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MethodKind({}: {self})", self.0)
    }
}

/// The slot a method is asked to enroll into or derive for. Methods that keep state
/// outside the keyring file (an OS keyring item, a hardware credential) use it to name
/// that state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotContext {
    /// The keyring the slot belongs to.
    pub keyring: KeyringId,
    /// The slot itself.
    pub slot: SlotId,
}

/// What a method returns when a new slot is created.
#[derive(Debug)]
pub struct Enrollment {
    /// Public parameters stored in the slot and handed back to
    /// [`UnlockMethod::derive`]: salts, costs, credential ids. They are authenticated
    /// but not encrypted, so they must not contain secrets. At most
    /// [`crate::MAX_PARAMS_LEN`] bytes, and not empty.
    pub params: Vec<u8>,
    /// The key that will wrap the keyring's master secret in this slot.
    pub kek: Kek,
}

/// A way of producing the key-encryption key for a key slot.
pub trait UnlockMethod {
    /// The kind stored in slots this method creates; [`crate::Keyring::unlock`] only
    /// offers it slots of this kind.
    fn kind(&self) -> MethodKind;

    /// Creates a new slot's parameters and KEK.
    ///
    /// # Errors
    /// Returns [`MethodError`] if the credential is unacceptable or the device or service
    /// behind the method fails.
    fn enroll(
        &mut self,
        slot: &SlotContext,
        random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError>;

    /// Re-derives the KEK of an existing slot from its stored parameters.
    ///
    /// The parameters come from a file the adversary may have modified; the method must
    /// validate them before doing expensive or irreversible work, and refuse parameters
    /// weaker than it would create. A wrong credential is not an error here: it yields a
    /// wrong KEK, which the caller detects when unwrapping.
    ///
    /// # Errors
    /// Returns [`MethodError`] for malformed, weak or excessive parameters, an
    /// unacceptable credential, or a failing device or service.
    fn derive(&mut self, slot: &SlotContext, params: &[u8]) -> Result<Kek, MethodError>;
}

/// An unlock method failed before a key could be tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MethodError {
    /// The stored parameters cannot be parsed.
    MalformedParams(String),
    /// The stored parameters are weaker than this build accepts (a downgrade).
    WeakParams(String),
    /// The stored parameters demand more resources than this build allows.
    ExcessiveParams(String),
    /// The credential is unacceptable before any derivation (for example empty).
    InvalidCredential(String),
    /// The device or service behind the method is not available.
    Unavailable(String),
    /// The user canceled the operation.
    Canceled,
    /// The method failed for another reason.
    Failed(String),
}

impl fmt::Display for MethodError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MethodError::MalformedParams(detail) => {
                write!(f, "key slot parameters are malformed: {detail}")
            }
            MethodError::WeakParams(detail) => write!(
                f,
                "key slot parameters are weaker than this build accepts: {detail}"
            ),
            MethodError::ExcessiveParams(detail) => write!(
                f,
                "key slot parameters exceed what this build allows: {detail}"
            ),
            MethodError::InvalidCredential(detail) => write!(f, "credential refused: {detail}"),
            MethodError::Unavailable(detail) => write!(f, "unlock method unavailable: {detail}"),
            MethodError::Canceled => f.write_str("unlock canceled by the user"),
            MethodError::Failed(detail) => write!(f, "unlock method failed: {detail}"),
        }
    }
}

impl std::error::Error for MethodError {}
