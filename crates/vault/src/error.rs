//! Errors of the vault.
//!
//! Every failure is an error; nothing falls back to a weaker key, a default or
//! plaintext. Messages name the failing field and ids only, never key material,
//! passphrases or plaintext.

use std::{fmt, io};

use crate::crypto::random::RandomError;
use crate::id::{KeyringId, SlotId};
use crate::methods::{MethodError, MethodKind};

/// A vault operation failed.
#[derive(Debug)]
pub enum Error {
    /// The keyring file or sealed data is structurally invalid (truncated, trailing
    /// bytes, bad magic, out-of-range length or count).
    Malformed(String),
    /// The data was written in a format version this build does not read.
    UnsupportedVersion {
        /// What was being read: "keyring file" or "sealed data".
        what: &'static str,
        /// The version found.
        version: u16,
    },
    /// No slot of the keyring accepted the credential: it is wrong, or the slot was
    /// modified. The two are indistinguishable by design.
    UnlockFailed,
    /// A slot unwrapped the master secret but the keyring file failed authentication:
    /// the file was modified outside the vault (a slot added, removed or edited, or the
    /// generation changed).
    Tampered(KeyringId),
    /// The keyring has no slot of the method's kind.
    NoSlotForMethod(MethodKind),
    /// The keyring has no slot with this id.
    UnknownSlot(SlotId),
    /// Removing the slot would leave the keyring without any way to unlock it.
    LastSlot(SlotId),
    /// The keyring already has the maximum number of slots.
    TooManySlots,
    /// A rekey was asked for without any unlock method, which would leave the keyring
    /// without a way to unlock it.
    NoMethods,
    /// Sealed data failed authentication: it was modified, or the context differs from
    /// the one it was sealed with.
    OpenFailed,
    /// Data or a file belongs to a different keyring than the one expected.
    WrongKeyring {
        /// The keyring that was expected.
        expected: KeyringId,
        /// The keyring the data names.
        found: KeyringId,
    },
    /// The keyring file changed in the store since it was unlocked; the update was not
    /// written so the other change is not lost.
    Conflict(KeyringId),
    /// An unlock method failed.
    Method(MethodError),
    /// The random number generator failed.
    Random(RandomError),
    /// The store failed.
    Store {
        /// What the vault was doing.
        action: &'static str,
        /// The underlying error.
        source: io::Error,
    },
    /// Encryption failed for a reason other than authentication (input too long for the
    /// cipher). Never expected for the sizes the vault uses.
    Encrypt,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Malformed(detail) => write!(f, "vault data is malformed: {detail}"),
            Error::UnsupportedVersion { what, version } => write!(
                f,
                "{what} has format version {version}, which this build does not read"
            ),
            Error::UnlockFailed => f.write_str(
                "cannot unlock the keyring: the credential is wrong or the key slot was modified",
            ),
            Error::Tampered(id) => write!(
                f,
                "keyring {id} failed authentication after unlocking: \
                 its file was modified outside the browser"
            ),
            Error::NoSlotForMethod(kind) => write!(f, "the keyring has no {kind} slot"),
            Error::UnknownSlot(id) => write!(f, "the keyring has no slot {id}"),
            Error::LastSlot(id) => write!(
                f,
                "slot {id} is the keyring's last way to unlock; add another before removing it"
            ),
            Error::TooManySlots => write!(
                f,
                "the keyring already has {} slots, the maximum",
                crate::MAX_SLOTS
            ),
            Error::NoMethods => {
                f.write_str("a rekeyed keyring needs at least one unlock method; none was given")
            }
            Error::OpenFailed => f.write_str(
                "sealed data failed authentication: it was modified or the context differs",
            ),
            Error::WrongKeyring { expected, found } => {
                write!(f, "data belongs to keyring {found}, not {expected}")
            }
            Error::Conflict(id) => write!(
                f,
                "keyring {id} changed in storage since it was unlocked; unlock it again"
            ),
            Error::Method(err) => err.fmt(f),
            Error::Random(err) => err.fmt(f),
            Error::Store { action, source } => write!(f, "cannot {action}: {source}"),
            Error::Encrypt => f.write_str("encryption failed: input too long for the cipher"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Method(err) => Some(err),
            Error::Random(err) => Some(err),
            Error::Store { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<MethodError> for Error {
    fn from(err: MethodError) -> Self {
        Error::Method(err)
    }
}

impl From<RandomError> for Error {
    fn from(err: RandomError) -> Self {
        Error::Random(err)
    }
}
