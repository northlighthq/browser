//! FIDO2 security keys as an unlock method, through the CTAP2 `hmac-secret` extension.
//!
//! The key derives a 32-byte secret from a per-credential key that never leaves the
//! device, over a salt stored in the slot, and releases it only after a touch (and the
//! key's PIN, when the slot was enrolled with one). That secret is the slot's KEK. An
//! infostealer that copies the profile gets the credential id and the salt, which are
//! useless without the device; one that stays resident must make the user touch the key.
//!
//! Design constraints:
//! - `hmac-secret` derives different secrets with and without user verification (PIN),
//!   so whether a slot uses the PIN is fixed at enrolment, stored in the slot, and
//!   honored at unlock whatever the key's state is now.
//! - Credentials are not resident (not stored on the key): the credential id in the slot
//!   is the key's own encrypted handle, so enrolling uses none of the key's limited
//!   storage and nothing on the key reveals which keyrings it opens.
//! - Each security key is its own slot. With several keys connected, the one holding a
//!   slot's credential is found with a silent check (no touch, no secret released); a
//!   slot whose key is not connected reports [`MethodError::NotEnrolledHere`] so the
//!   keyring tries its next slot.
//! - Device access sits behind [`Authenticators`] (libfido2 in production, a fake in the
//!   tests), so the logic here is tested without hardware.

#[cfg(target_os = "linux")]
mod libfido2;
#[cfg(test)]
mod tests;

use std::fmt;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::crypto::random::Random;
use crate::crypto::secret::{KEK_LEN, Kek};
use crate::methods::{Enrollment, MethodError, MethodKind, SlotContext, UnlockMethod};
use crate::prompt::{CONNECT_TIMEOUT, POLL_INTERVAL, PinKind, PinRequest, Prompter, Status};

/// Relying-party id of new credentials. It ends in `.invalid`, a top-level domain that
/// can never be registered (RFC 2606), so no website can ask a browser for assertions
/// with it. The id is stored in each slot, so renaming it later does not break existing
/// slots. It still spells the browser's earlier working name, on purpose: it is part of
/// every credential made so far (ADR 0072).
pub const RP_ID: &str = "vault.northlight-browser.invalid";

/// Version byte of the slot parameters.
const PARAMS_VERSION: u8 = 1;

/// Flag: the slot's secret was derived with the key's PIN (user verification).
const FLAG_PIN: u8 = 0x01;

/// Length of the `hmac-secret` salt (CTAP allows 32 or 64 bytes).
pub(crate) const SALT_LEN: usize = 32;

/// Length of the `hmac-secret` output for one salt.
pub(crate) const SECRET_LEN: usize = 32;

/// Longest relying-party id accepted from a slot.
const MAX_RP_ID_LEN: usize = 64;

/// Longest credential id accepted, from a key or a slot. Authenticators report their
/// own maximum (`maxCredentialIdLength`); 128 bytes is common, and the slot stays well
/// within [`crate::MAX_PARAMS_LEN`].
pub(crate) const MAX_CREDENTIAL_LEN: usize = 512;

const _: () = assert!(SECRET_LEN == KEK_LEN);
const _: () =
    assert!(2 + SALT_LEN + 1 + MAX_RP_ID_LEN + 2 + MAX_CREDENTIAL_LEN <= crate::MAX_PARAMS_LEN);

/// What a FIDO2 slot stores, all public: whether the PIN was used, the salt, the
/// relying-party id and the credential id.
///
/// ```text
/// version        1   1
/// flags          1   bit 0: PIN used; other bits zero
/// salt          32
/// rp_id_len      1   1..=64
/// rp_id          rp_id_len   [a-z0-9.-], ending in ".invalid"
/// credential_len 2   1..=512, little-endian
/// credential     credential_len
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotParams {
    pub(crate) pin: bool,
    pub(crate) salt: [u8; SALT_LEN],
    pub(crate) rp_id: String,
    pub(crate) credential: Vec<u8>,
}

impl SlotParams {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(2 + SALT_LEN + 1 + self.rp_id.len() + 2 + self.credential.len());
        out.push(PARAMS_VERSION);
        out.push(if self.pin { FLAG_PIN } else { 0 });
        out.extend_from_slice(&self.salt);
        // Lengths are bounded by `check`, which every constructor runs.
        out.push(self.rp_id.len() as u8);
        out.extend_from_slice(self.rp_id.as_bytes());
        out.extend_from_slice(&(self.credential.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.credential);
        out
    }

    /// Parses slot parameters strictly: known version, no unknown flags, bounded and
    /// exact lengths, no trailing bytes, a relying-party id of the allowed form.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, MethodError> {
        let malformed = |detail: String| MethodError::MalformedParams(detail);
        let mut rest = bytes;
        let mut take = |len: usize, field: &str| -> Result<&[u8], MethodError> {
            if rest.len() < len {
                return Err(malformed(format!(
                    "FIDO2 parameters are truncated at {field}"
                )));
            }
            let (head, tail) = rest.split_at(len);
            rest = tail;
            Ok(head)
        };
        let version = take(1, "version")?[0];
        if version != PARAMS_VERSION {
            return Err(malformed(format!(
                "unknown FIDO2 parameters version {version}"
            )));
        }
        let flags = take(1, "flags")?[0];
        if flags & !FLAG_PIN != 0 {
            return Err(malformed(format!("unknown FIDO2 flags {flags:#04x}")));
        }
        let mut salt = [0u8; SALT_LEN];
        salt.copy_from_slice(take(SALT_LEN, "salt")?);
        let rp_id_len = usize::from(take(1, "relying-party id length")?[0]);
        let rp_id = take(rp_id_len, "relying-party id")?;
        let rp_id = String::from_utf8(rp_id.to_vec())
            .map_err(|_| malformed("the relying-party id is not UTF-8".into()))?;
        let credential_len = take(2, "credential length")?;
        let credential_len =
            usize::from(u16::from_le_bytes([credential_len[0], credential_len[1]]));
        let credential = take(credential_len, "credential id")?.to_vec();
        if !rest.is_empty() {
            return Err(malformed(format!(
                "{} trailing bytes after the FIDO2 parameters",
                rest.len()
            )));
        }
        let params = Self {
            pin: flags & FLAG_PIN != 0,
            salt,
            rp_id,
            credential,
        };
        params.check()?;
        Ok(params)
    }

    fn check(&self) -> Result<(), MethodError> {
        if !valid_rp_id(&self.rp_id) {
            return Err(MethodError::MalformedParams(format!(
                "relying-party id of {} bytes is not 1..={MAX_RP_ID_LEN} characters of \
                 [a-z0-9.-] ending in \".invalid\"",
                self.rp_id.len()
            )));
        }
        if self.credential.is_empty() || self.credential.len() > MAX_CREDENTIAL_LEN {
            return Err(MethodError::MalformedParams(format!(
                "credential id of {} bytes is outside 1..={MAX_CREDENTIAL_LEN}",
                self.credential.len()
            )));
        }
        Ok(())
    }
}

/// Relying-party ids this method uses: short, lowercase ASCII, and under `.invalid` so
/// that a modified slot cannot point the method at a website's credential.
fn valid_rp_id(rp_id: &str) -> bool {
    (1..=MAX_RP_ID_LEN).contains(&rp_id.len())
        && rp_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && rp_id.ends_with(".invalid")
        && !rp_id.starts_with('.')
        && !rp_id.contains("..")
}

/// A connected authenticator, as the backend reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    /// How the backend finds the device again (a hidraw path for libfido2).
    pub(crate) path: String,
    /// Product name, for messages.
    pub(crate) name: String,
    /// The device supports the `hmac-secret` extension.
    pub(crate) hmac_secret: bool,
    /// The device has a PIN set.
    pub(crate) has_pin: bool,
}

/// How a device operation failed.
// Only the libfido2 backend (Linux) and the tests report most of these.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeviceError {
    /// The device does not hold the credential.
    NoCredential,
    /// The PIN is wrong.
    PinInvalid,
    /// The PIN is blocked; the device must be reset.
    PinBlocked,
    /// Too many wrong PINs in a row; the device must be reconnected.
    PinAuthBlocked,
    /// The operation needs the PIN (or user verification) but none was given.
    PinRequired,
    /// The user did not touch the device in time.
    Timeout,
    /// The device went away during the operation.
    Disconnected(String),
    /// The device or the backend cannot do what was asked.
    Unsupported(String),
    /// Any other failure, with the backend's description.
    Failed(String),
}

/// Access to the FIDO2 authenticators connected to the machine. Every call blocks the
/// calling (worker) thread; operations that need a touch return after the touch or
/// after [`crate::TOUCH_TIMEOUT`].
pub(crate) trait Authenticators {
    /// The connected FIDO2 authenticators the user can access.
    ///
    /// # Errors
    /// [`MethodError::Unavailable`] if the backend cannot work at all (library missing,
    /// no access to any connected key, unsupported platform).
    fn devices(&mut self) -> Result<Vec<Device>, MethodError>;

    /// Sleeps between checks for a newly connected device.
    fn wait(&mut self, duration: Duration);

    /// How many wrong PINs the device still accepts.
    fn pin_retries(&mut self, device: &Device) -> Result<u32, DeviceError>;

    /// Creates a non-resident credential with `hmac-secret` for `rp_id` and returns its
    /// id. Needs a touch, and the PIN if the device has one.
    fn make_credential(
        &mut self,
        device: &Device,
        rp_id: &str,
        user_id: &[u8],
        pin: Option<&str>,
    ) -> Result<Vec<u8>, DeviceError>;

    /// Whether the device holds `credential`, asked without user presence: no touch,
    /// and no secret is released. Devices that refuse to answer without the PIN return
    /// [`DeviceError::PinRequired`].
    fn has_credential(
        &mut self,
        device: &Device,
        rp_id: &str,
        credential: &[u8],
    ) -> Result<bool, DeviceError>;

    /// The `hmac-secret` output of `credential` over `salt`, with user presence (a
    /// touch) and, if `pin` is given, user verification through the PIN.
    fn hmac_secret(
        &mut self,
        device: &Device,
        rp_id: &str,
        credential: &[u8],
        salt: &[u8; SALT_LEN],
        pin: Option<&str>,
    ) -> Result<Zeroizing<[u8; SECRET_LEN]>, DeviceError>;
}

impl<T: Authenticators + ?Sized> Authenticators for &mut T {
    fn devices(&mut self) -> Result<Vec<Device>, MethodError> {
        (**self).devices()
    }
    fn wait(&mut self, duration: Duration) {
        (**self).wait(duration)
    }
    fn pin_retries(&mut self, device: &Device) -> Result<u32, DeviceError> {
        (**self).pin_retries(device)
    }
    fn make_credential(
        &mut self,
        device: &Device,
        rp_id: &str,
        user_id: &[u8],
        pin: Option<&str>,
    ) -> Result<Vec<u8>, DeviceError> {
        (**self).make_credential(device, rp_id, user_id, pin)
    }
    fn has_credential(
        &mut self,
        device: &Device,
        rp_id: &str,
        credential: &[u8],
    ) -> Result<bool, DeviceError> {
        (**self).has_credential(device, rp_id, credential)
    }
    fn hmac_secret(
        &mut self,
        device: &Device,
        rp_id: &str,
        credential: &[u8],
        salt: &[u8; SALT_LEN],
        pin: Option<&str>,
    ) -> Result<Zeroizing<[u8; SECRET_LEN]>, DeviceError> {
        (**self).hmac_secret(device, rp_id, credential, salt, pin)
    }
}

/// The FIDO2 unlock method. Every operation blocks the calling thread until the user
/// has connected and touched the key; run it on a worker thread (see
/// [`crate::Prompter`]).
pub struct Fido2<'a> {
    prompter: &'a mut dyn Prompter,
    authenticators: Box<dyn Authenticators + 'a>,
}

impl fmt::Debug for Fido2<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Fido2")
    }
}

impl<'a> Fido2<'a> {
    /// Uses the FIDO2 security keys connected to this machine (through libfido2, loaded
    /// when first needed) and asks the user through `prompter`.
    ///
    /// On platforms other than Linux every operation fails with
    /// [`MethodError::Unavailable`].
    pub fn new(prompter: &'a mut dyn Prompter) -> Self {
        Self {
            prompter,
            authenticators: system_authenticators(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_authenticators(
        prompter: &'a mut dyn Prompter,
        authenticators: Box<dyn Authenticators + 'a>,
    ) -> Self {
        Self {
            prompter,
            authenticators,
        }
    }

    /// The connected devices, waiting for one to be connected if there is none.
    fn connected(&mut self) -> Result<Vec<Device>, MethodError> {
        let polls = CONNECT_TIMEOUT.as_millis() / POLL_INTERVAL.as_millis();
        let mut announced = false;
        for _ in 0..=polls {
            if self.prompter.canceled() {
                return Err(MethodError::Canceled);
            }
            let devices = self.authenticators.devices()?;
            if !devices.is_empty() {
                return Ok(devices);
            }
            if !announced {
                self.prompter.status(Status::ConnectKey);
                announced = true;
            }
            self.authenticators.wait(POLL_INTERVAL);
        }
        Err(MethodError::NoDevice(format!(
            "no security key was connected within {} s",
            CONNECT_TIMEOUT.as_secs()
        )))
    }

    /// Runs `op` on `device`, asking for the PIN first when `pin_required` and asking
    /// again after a wrong PIN. A PIN in `pin` (one that just worked) is tried first; the
    /// PIN that worked is left there.
    fn with_pin<T>(
        &mut self,
        device: &Device,
        pin_required: bool,
        pin: &mut Option<Zeroizing<String>>,
        mut op: impl FnMut(&mut dyn Authenticators, Option<&str>) -> Result<T, DeviceError>,
    ) -> Result<T, MethodError> {
        let mut retry = false;
        loop {
            if pin_required && pin.is_none() {
                // The counter is shown to the user; a key that cannot report it still
                // checks the PIN.
                let retries_left = self.authenticators.pin_retries(device).ok();
                if retries_left == Some(0) {
                    return Err(device_error(DeviceError::PinBlocked, device));
                }
                let request = PinRequest {
                    kind: PinKind::SecurityKey,
                    retries_left,
                    retry,
                };
                let entered = self.prompter.pin(&request).ok_or(MethodError::Canceled)?;
                if entered.is_empty() {
                    return Err(MethodError::InvalidCredential("the PIN is empty".into()));
                }
                *pin = Some(entered);
            }
            if self.prompter.canceled() {
                return Err(MethodError::Canceled);
            }
            self.prompter.status(Status::TouchKey);
            let given = if pin_required {
                pin.as_ref().map(|pin| pin.as_str())
            } else {
                None
            };
            match op(&mut *self.authenticators, given) {
                Ok(value) => return Ok(value),
                Err(DeviceError::PinInvalid) if pin_required => {
                    *pin = None;
                    retry = true;
                }
                Err(DeviceError::PinRequired) if !pin_required => {
                    return Err(MethodError::Unavailable(format!(
                        "this slot was enrolled without a PIN, but the security key {} now \
                         requires one for every use (its \"always require user verification\" \
                         setting); turn that setting off or unlock with another method",
                        device.name
                    )));
                }
                Err(err) => return Err(device_error(err, device)),
            }
        }
    }
}

/// Describes a device failure for the user.
fn device_error(err: DeviceError, device: &Device) -> MethodError {
    let name = &device.name;
    match err {
        DeviceError::NoCredential => MethodError::NotEnrolledHere(format!(
            "the security key {name} does not hold this slot's credential"
        )),
        DeviceError::PinInvalid => {
            MethodError::Failed(format!("the security key {name} refused the PIN"))
        }
        DeviceError::PinBlocked => MethodError::PinBlocked(format!(
            "the PIN of the security key {name} is blocked after too many wrong attempts; \
             only resetting the key unblocks it, and that deletes its credentials"
        )),
        DeviceError::PinAuthBlocked => MethodError::ReconnectKey(format!(
            "the security key {name} refuses PINs after three wrong ones in a row"
        )),
        DeviceError::PinRequired => MethodError::Failed(format!(
            "the security key {name} asked for a PIN although it has none set"
        )),
        DeviceError::Timeout => MethodError::Timeout(format!(
            "the security key {name} was not touched within {} s",
            crate::prompt::TOUCH_TIMEOUT.as_secs()
        )),
        DeviceError::Disconnected(detail) => MethodError::NoDevice(format!(
            "the security key {name} was disconnected: {detail}"
        )),
        DeviceError::Unsupported(detail) => {
            MethodError::Unavailable(format!("the security key {name}: {detail}"))
        }
        DeviceError::Failed(detail) => {
            MethodError::Failed(format!("the security key {name}: {detail}"))
        }
    }
}

impl UnlockMethod for Fido2<'_> {
    fn kind(&self) -> MethodKind {
        MethodKind::FIDO2
    }

    fn enroll(
        &mut self,
        slot: &SlotContext,
        random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError> {
        let devices = self.connected()?;
        let device = match devices.as_slice() {
            [one] => one.clone(),
            several => {
                return Err(MethodError::Unavailable(format!(
                    "{} security keys are connected; leave only the one to add connected",
                    several.len()
                )));
            }
        };
        if !device.hmac_secret {
            return Err(MethodError::Unavailable(format!(
                "the security key {} does not support the hmac-secret extension, which \
                 unlocking needs",
                device.name
            )));
        }
        let pin_required = device.has_pin;
        if !pin_required {
            self.prompter.status(Status::EnrollingWithoutPin);
        }
        let mut salt = [0u8; SALT_LEN];
        random
            .fill(&mut salt)
            .map_err(|err| MethodError::Failed(err.0))?;
        let mut pin = None;
        let credential = self.with_pin(&device, pin_required, &mut pin, |keys, pin| {
            keys.make_credential(&device, RP_ID, slot.slot.as_bytes(), pin)
        })?;
        let params = SlotParams {
            pin: pin_required,
            salt,
            rp_id: RP_ID.to_owned(),
            credential,
        };
        params.check().map_err(|_| {
            MethodError::Failed(format!(
                "the security key {} returned a credential id of {} bytes, allowed 1..={}",
                device.name,
                params.credential.len(),
                MAX_CREDENTIAL_LEN
            ))
        })?;
        // A second touch: the secret comes from an assertion, as at unlock, which also
        // proves that the new credential really answers `hmac-secret`.
        let secret = self.with_pin(&device, pin_required, &mut pin, |keys, pin| {
            keys.hmac_secret(&device, RP_ID, &params.credential, &params.salt, pin)
        })?;
        Ok(Enrollment {
            params: params.encode(),
            kek: Kek::from_bytes(secret),
        })
    }

    fn derive(&mut self, _slot: &SlotContext, params: &[u8]) -> Result<Kek, MethodError> {
        let params = SlotParams::decode(params)?;
        let devices = self.connected()?;
        let count = devices.len();
        let mut problems = Vec::new();
        let mut answered = false;
        let mut holder = None;
        for device in devices {
            match self
                .authenticators
                .has_credential(&device, &params.rp_id, &params.credential)
            {
                // A key that will not answer without its PIN may still hold it.
                Ok(true) | Err(DeviceError::PinRequired) => {
                    holder = Some(device);
                    break;
                }
                Ok(false) => answered = true,
                Err(err) => problems.push(device_error(err, &device)),
            }
        }
        let Some(device) = holder else {
            // If no key could answer at all, that failure is the news, not "another key".
            if !answered && !problems.is_empty() {
                return Err(problems.swap_remove(0));
            }
            let mut detail =
                format!("none of the {count} connected security keys holds this slot's credential");
            if !problems.is_empty() {
                let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
                detail.push_str(&format!(" ({})", problems.join("; ")));
            }
            return Err(MethodError::NotEnrolledHere(detail));
        };
        let mut pin = None;
        let secret = self.with_pin(&device, params.pin, &mut pin, |keys, pin| {
            keys.hmac_secret(
                &device,
                &params.rp_id,
                &params.credential,
                &params.salt,
                pin,
            )
        })?;
        Ok(Kek::from_bytes(secret))
    }
}

#[cfg(target_os = "linux")]
fn system_authenticators() -> Box<dyn Authenticators> {
    Box::new(libfido2::Libfido2)
}

#[cfg(not(target_os = "linux"))]
fn system_authenticators() -> Box<dyn Authenticators> {
    Box::new(Unsupported)
}

/// Every operation fails: FIDO2 keys are not supported on this platform yet.
///
/// On Windows 10 1903 and later, programs that are not elevated cannot open FIDO
/// devices directly, so libfido2 cannot reach them; Windows' WebAuthn API
/// (`webauthn.dll`) can, but it shows its own dialogs for choosing the key, the PIN
/// and the touch, and cannot ask a key silently whether it holds a credential, so it
/// does not fit [`Authenticators`] (see `docs/adr/0008-vault.md`).
#[cfg(not(target_os = "linux"))]
struct Unsupported;

#[cfg(not(target_os = "linux"))]
impl Unsupported {
    fn detail() -> String {
        format!(
            "FIDO2 security keys are not supported on {} yet; use a password or a \
             recovery code",
            std::env::consts::OS
        )
    }
}

#[cfg(not(target_os = "linux"))]
impl Authenticators for Unsupported {
    fn devices(&mut self) -> Result<Vec<Device>, MethodError> {
        Err(MethodError::Unavailable(Self::detail()))
    }
    fn wait(&mut self, _duration: Duration) {}
    fn pin_retries(&mut self, _device: &Device) -> Result<u32, DeviceError> {
        Err(DeviceError::Unsupported(Self::detail()))
    }
    fn make_credential(
        &mut self,
        _device: &Device,
        _rp_id: &str,
        _user_id: &[u8],
        _pin: Option<&str>,
    ) -> Result<Vec<u8>, DeviceError> {
        Err(DeviceError::Unsupported(Self::detail()))
    }
    fn has_credential(
        &mut self,
        _device: &Device,
        _rp_id: &str,
        _credential: &[u8],
    ) -> Result<bool, DeviceError> {
        Err(DeviceError::Unsupported(Self::detail()))
    }
    fn hmac_secret(
        &mut self,
        _device: &Device,
        _rp_id: &str,
        _credential: &[u8],
        _salt: &[u8; SALT_LEN],
        _pin: Option<&str>,
    ) -> Result<Zeroizing<[u8; SECRET_LEN]>, DeviceError> {
        Err(DeviceError::Unsupported(Self::detail()))
    }
}
