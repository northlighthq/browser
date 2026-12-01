//! The interface every unlock method implements.
//!
//! Design constraint: a method returns key material ([`Kek`]), never a yes/no decision.
//! A decision taken in the browser's process (such as a fingerprint "match" from
//! fprintd) can be skipped by an adversary that reads the browser's files, so it cannot
//! protect a key; a method qualifies only if the secret behind its KEK is unavailable to
//! that adversary without the user (a passphrase in their head, a key inside a hardware
//! device that needs a touch).

pub(crate) mod fido2;
pub(crate) mod password;
pub(crate) mod recovery;
pub(crate) mod tpm;

use std::fmt;

use crate::crypto::random::Random;
use crate::crypto::secret::Kek;
use crate::id::{KeyringId, SlotId};

/// The kind of unlock method a key slot was created with, stored in the slot.
///
/// Values are part of the on-disk format and are never reused. Planned values are
/// listed in `docs/adr/0008-vault.md`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MethodKind(u16);

impl MethodKind {
    /// A passphrase stretched with Argon2id ([`crate::Password`]).
    pub const PASSWORD: MethodKind = MethodKind(1);

    /// A FIDO2 security key's `hmac-secret` output ([`crate::Fido2`]).
    pub const FIDO2: MethodKind = MethodKind(2);

    /// A secret sealed by this machine's TPM 2.0 under a PIN ([`crate::Tpm`]).
    pub const TPM: MethodKind = MethodKind(5);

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
            MethodKind::FIDO2 => f.write_str("FIDO2 security key"),
            MethodKind::TPM => f.write_str("TPM"),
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
    /// The device or service behind the method cannot be used: a library is missing,
    /// the user has no access to the device, the device lacks a needed feature, or the
    /// platform is not supported. The message says what to do.
    Unavailable(String),
    /// The device the method needs is not connected or not present (no security key
    /// plugged in, no TPM in the machine).
    NoDevice(String),
    /// Devices are present, but none holds this slot's credential: another security
    /// key, another machine's TPM, or a TPM that was cleared since the slot was created.
    /// [`crate::Keyring::unlock`] moves on to the method's next slot.
    NotEnrolledHere(String),
    /// The PIN is blocked after too many wrong attempts; only a reset of the device
    /// (which destroys its credentials) unblocks it.
    PinBlocked(String),
    /// The security key refuses further PIN attempts until it is unplugged and
    /// connected again (after three wrong PINs in a row).
    ReconnectKey(String),
    /// The TPM's dictionary-attack protection is in lockout: it refuses PINs until its
    /// recovery time has passed.
    LockedOut(String),
    /// The user did not touch the security key in time.
    Timeout(String),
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
            MethodError::NoDevice(detail) => write!(f, "device not present: {detail}"),
            MethodError::NotEnrolledHere(detail) => {
                write!(f, "no connected device holds this key slot: {detail}")
            }
            MethodError::PinBlocked(detail) => write!(f, "PIN blocked: {detail}"),
            MethodError::ReconnectKey(detail) => {
                write!(f, "unplug and reconnect the security key: {detail}")
            }
            MethodError::LockedOut(detail) => write!(f, "TPM lockout: {detail}"),
            MethodError::Timeout(detail) => write!(f, "timed out: {detail}"),
            MethodError::Canceled => f.write_str("unlock canceled by the user"),
            MethodError::Failed(detail) => write!(f, "unlock method failed: {detail}"),
        }
    }
}

impl std::error::Error for MethodError {}
