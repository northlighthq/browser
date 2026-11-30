//! What hardware unlock methods need from the user, and on which thread they run.
//!
//! Design constraint: unlock methods block. A security key waits up to
//! [`TOUCH_TIMEOUT`] for a touch, a method waits up to [`CONNECT_TIMEOUT`] for a device
//! to be connected, Argon2id and TPM commands take a noticeable fraction of a second,
//! and a PIN prompt waits for the user. Every vault call that takes an
//! [`crate::UnlockMethod`] (creating, unlocking, adding slots, rekeying) must therefore
//! run on a worker thread of its own, never on CEF's UI or IO thread.
//!
//! Methods call their [`Prompter`] on that same worker thread. The browser's prompter
//! posts each [`Status`] to the UI and returns at once, reports a Cancel button through
//! [`Prompter::canceled`], and for [`Prompter::pin`] posts the request to the UI and
//! blocks the worker until the user answers (a channel is enough). Nothing in the vault
//! ever waits on the UI thread.

use std::time::Duration;

use zeroize::Zeroizing;

/// How long a security key waits for a touch before the operation fails with
/// [`crate::MethodError::Timeout`]. Set on the device itself; CTAP authenticators
/// commonly give up after about 30 seconds as well.
pub const TOUCH_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a method waits for a device to be connected before it fails with
/// [`crate::MethodError::NoDevice`]. The user can cancel earlier.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

/// How often a method checks for a newly connected device and for
/// [`Prompter::canceled`] while it waits.
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// The user side of an unlock method: shows what the method waits for and asks for PINs.
///
/// Called only on the worker thread that runs the vault operation (see the module
/// documentation).
pub trait Prompter {
    /// Tells the user what the method waits for now. Must return promptly: post the
    /// status to the UI and return.
    fn status(&mut self, status: Status);

    /// Whether the user asked to stop. Checked at least every [`POLL_INTERVAL`] while a
    /// method waits for a device, and before each step that needs the user. A touch
    /// that is already requested cannot be withdrawn: the key gives up after
    /// [`TOUCH_TIMEOUT`] or when it is unplugged.
    fn canceled(&self) -> bool;

    /// Asks the user for a PIN and blocks until they answer. Returns `None` if the user
    /// canceled. The PIN is not checked here; a wrong PIN leads to another request with
    /// [`PinRequest::retry`] set.
    fn pin(&mut self, request: &PinRequest) -> Option<Zeroizing<String>>;
}

/// What a method is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// No security key is connected: "Connect your security key". The method waits up
    /// to [`CONNECT_TIMEOUT`] or until [`Prompter::canceled`].
    ConnectKey,
    /// "Touch your security key": the key is blinking and waits up to
    /// [`TOUCH_TIMEOUT`].
    TouchKey,
    /// The security key being enrolled has no PIN, so the new slot will need only the
    /// key and a touch, not a PIN. The browser should say so; returning `true` from
    /// [`Prompter::canceled`] now stops the enrolment.
    EnrollingWithoutPin,
}

/// Which PIN a method asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinKind {
    /// The PIN of a FIDO2 security key, checked by the key: "Enter your security key's
    /// PIN".
    SecurityKey,
    /// The PIN of an existing TPM slot, checked by the TPM: "Enter the PIN for this
    /// computer's TPM".
    Tpm,
    /// A new PIN for a TPM slot being created. The browser should ask for it twice and
    /// compare, since a typo here locks the slot.
    NewTpm,
}

/// A request for a PIN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinRequest {
    /// Which PIN.
    pub kind: PinKind,
    /// How many more wrong PINs the device accepts before it blocks, when it reports
    /// that. For a security key this is the key's own PIN counter (a correct PIN resets
    /// it). For a TPM it is the dictionary-attack counter, which the whole TPM shares:
    /// failures of other software that uses the TPM count too, and it recovers over
    /// time rather than on success.
    pub retries_left: Option<u32>,
    /// The previous PIN entered for this operation was wrong.
    pub retry: bool,
}
