//! A secret sealed by this machine's TPM 2.0 under a PIN, as an unlock method.
//!
//! Enrolment draws a random 32-byte secret (the slot's KEK) and has the TPM seal it
//! under its storage hierarchy, with an authorization value derived from the user's PIN.
//! The sealed blob in the slot can only be loaded by this TPM, and unsealed only with
//! the PIN, which the TPM checks under its dictionary-attack protection: wrong PINs
//! count, and after the TPM's limit it refuses every PIN for its recovery time. A copy
//! of the profile is useless on another machine, and a resident infostealer must guess
//! the PIN against the TPM's limit (or capture it as it is typed).
//!
//! Design constraints:
//! - Binding to the TPM is the point and the risk: clearing the TPM, a firmware reset or
//!   update that resets it, or a new motherboard loses the slot. A keyring must keep
//!   another slot (a recovery code, a security key).
//! - The PIN goes through the same Argon2id as passphrases (NFC, then the slot's salt
//!   and costs), so the authorization value reveals nothing practical about the PIN to
//!   anyone who records TPM traffic or the TSS's logs, and the cost is the password
//!   method's floor.
//! - TPM access sits behind [`Tpm2`] (tpm2-tss through `tss-esapi` in production, a fake
//!   in the tests).

#[cfg(all(target_os = "linux", feature = "tpm"))]
mod esapi;
#[cfg(test)]
mod tests;

use std::fmt;

use zeroize::Zeroizing;

use crate::method::{Enrollment, MethodError, MethodKind, SlotContext, UnlockMethod};
use crate::password::{
    KDF_LEN, KdfParams, KdfPolicy, PRODUCTION, SALT_LEN, argon2id, check_bounds, decode_kdf,
    encode_kdf, nfc,
};
use crate::prompt::{PinKind, PinRequest, Prompter};
use crate::random::{Random, array};
use crate::secret::{KEK_LEN, Kek};

/// Length of the sealed secret, which is the slot's KEK.
pub(crate) const SECRET_LEN: usize = KEK_LEN;

/// Length of the authorization value (the TPM's SHA-256 name algorithm digest size).
pub(crate) const AUTH_LEN: usize = 32;

/// Version byte of the slot parameters.
const PARAMS_VERSION: u8 = 1;

/// Longest marshalled `TPMT_PUBLIC` accepted. A sealed data object's public area is
/// about 50 bytes.
const MAX_PUBLIC_LEN: usize = 256;

/// Longest `TPM2B_PRIVATE` buffer accepted. A sealed 32-byte secret's private area is
/// about 120 bytes.
const MAX_PRIVATE_LEN: usize = 512;

const _: () =
    assert!(1 + KDF_LEN + 2 + MAX_PUBLIC_LEN + 2 + MAX_PRIVATE_LEN <= crate::MAX_PARAMS_LEN);

/// The TPM's two halves of a sealed object: its public area (marshalled `TPMT_PUBLIC`)
/// and its private area (`TPM2B_PRIVATE` contents, encrypted by the TPM under the
/// storage key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sealed {
    pub(crate) public: Vec<u8>,
    pub(crate) private: Vec<u8>,
}

/// What a TPM slot stores.
///
/// ```text
/// version        1   1
/// m_cost_kib     4   Argon2id costs and salt for the PIN, as in password slots
/// t_cost         4
/// p_cost         4
/// salt          32
/// public_len     2   1..=256, little-endian
/// public             marshalled TPMT_PUBLIC of the sealed object
/// private_len    2   1..=512, little-endian
/// private            TPM2B_PRIVATE buffer of the sealed object
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotParams {
    pub(crate) kdf: KdfParams,
    pub(crate) salt: [u8; SALT_LEN],
    pub(crate) sealed: Sealed,
}

impl SlotParams {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            1 + KDF_LEN + 2 + self.sealed.public.len() + 2 + self.sealed.private.len(),
        );
        out.push(PARAMS_VERSION);
        encode_kdf(&self.kdf, &self.salt, &mut out);
        // Lengths are bounded by `check`, which every constructor runs.
        out.extend_from_slice(&(self.sealed.public.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.sealed.public);
        out.extend_from_slice(&(self.sealed.private.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.sealed.private);
        out
    }

    /// Parses slot parameters strictly: known version, bounded and exact lengths, no
    /// trailing bytes. The KDF costs are checked separately against the policy.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, MethodError> {
        let mut rest = bytes;
        let mut take = |len: usize, field: &str| -> Result<&[u8], MethodError> {
            if rest.len() < len {
                return Err(MethodError::MalformedParams(format!(
                    "TPM parameters are truncated at {field}"
                )));
            }
            let (head, tail) = rest.split_at(len);
            rest = tail;
            Ok(head)
        };
        let version = take(1, "version")?[0];
        if version != PARAMS_VERSION {
            return Err(MethodError::MalformedParams(format!(
                "unknown TPM parameters version {version}"
            )));
        }
        let mut kdf = [0u8; KDF_LEN];
        kdf.copy_from_slice(take(KDF_LEN, "PIN key derivation")?);
        let (kdf, salt) = decode_kdf(&kdf);
        let len = take(2, "public area length")?;
        let len = usize::from(u16::from_le_bytes([len[0], len[1]]));
        let public = take(len, "public area")?.to_vec();
        let len = take(2, "private area length")?;
        let len = usize::from(u16::from_le_bytes([len[0], len[1]]));
        let private = take(len, "private area")?.to_vec();
        if !rest.is_empty() {
            return Err(MethodError::MalformedParams(format!(
                "{} trailing bytes after the TPM parameters",
                rest.len()
            )));
        }
        let params = Self {
            kdf,
            salt,
            sealed: Sealed { public, private },
        };
        params.check()?;
        Ok(params)
    }

    fn check(&self) -> Result<(), MethodError> {
        let (public, private) = (self.sealed.public.len(), self.sealed.private.len());
        if !(1..=MAX_PUBLIC_LEN).contains(&public) || !(1..=MAX_PRIVATE_LEN).contains(&private) {
            return Err(MethodError::MalformedParams(format!(
                "sealed object of {public} + {private} bytes is outside \
                 1..={MAX_PUBLIC_LEN} + 1..={MAX_PRIVATE_LEN}"
            )));
        }
        Ok(())
    }
}

/// The TPM's dictionary-attack state, shared by every object the TPM protects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DictionaryAttack {
    /// Authorization failures counted now (`TPM_PT_LOCKOUT_COUNTER`).
    pub(crate) failures: u32,
    /// Failures at which the TPM locks out (`TPM_PT_MAX_AUTH_FAIL`).
    pub(crate) max_failures: u32,
    /// Seconds after which one failure is forgotten (`TPM_PT_LOCKOUT_INTERVAL`).
    pub(crate) recovery_seconds: u32,
}

/// How a TPM operation failed.
// Builds without the tpm2-tss backend construct only some variants; the method logic
// handles all of them either way.
#[cfg_attr(not(all(target_os = "linux", feature = "tpm")), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TpmError {
    /// The machine has no TPM 2.0.
    NoDevice(String),
    /// The TPM cannot be used: no access, a password on the owner hierarchy, no support
    /// in this build. The message says what to do.
    Unavailable(String),
    /// The authorization value (the PIN) is wrong; the TPM counted a failure.
    AuthFail,
    /// The TPM is in dictionary-attack lockout.
    Lockout,
    /// The sealed object does not load: it belongs to another TPM, or this TPM was
    /// cleared since.
    NotThisTpm(String),
    /// The stored public area cannot be read.
    Malformed(String),
    /// Any other failure.
    Failed(String),
}

/// Access to a TPM 2.0. Every call blocks the calling (worker) thread for the duration
/// of the TPM commands, typically a fraction of a second.
pub(crate) trait Tpm2 {
    /// Seals `secret` under the storage hierarchy with authorization value `auth`.
    fn seal(
        &mut self,
        auth: &[u8; AUTH_LEN],
        secret: &[u8; SECRET_LEN],
    ) -> Result<Sealed, TpmError>;

    /// Checks that `sealed` loads under this TPM's storage hierarchy, without
    /// authorization and without touching the dictionary-attack counter.
    fn check_loads(&mut self, sealed: &Sealed) -> Result<(), TpmError>;

    /// Unseals `sealed` with authorization value `auth`.
    fn unseal(
        &mut self,
        sealed: &Sealed,
        auth: &[u8; AUTH_LEN],
    ) -> Result<Zeroizing<Vec<u8>>, TpmError>;

    /// The dictionary-attack counters.
    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError>;
}

impl<T: Tpm2 + ?Sized> Tpm2 for &mut T {
    fn seal(
        &mut self,
        auth: &[u8; AUTH_LEN],
        secret: &[u8; SECRET_LEN],
    ) -> Result<Sealed, TpmError> {
        (**self).seal(auth, secret)
    }
    fn check_loads(&mut self, sealed: &Sealed) -> Result<(), TpmError> {
        (**self).check_loads(sealed)
    }
    fn unseal(
        &mut self,
        sealed: &Sealed,
        auth: &[u8; AUTH_LEN],
    ) -> Result<Zeroizing<Vec<u8>>, TpmError> {
        (**self).unseal(sealed, auth)
    }
    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError> {
        (**self).dictionary_attack()
    }
}

/// The TPM unlock method. Every operation blocks the calling thread for the TPM
/// commands, one Argon2id run per PIN attempt, and the PIN prompt; run it on a worker
/// thread (see [`crate::Prompter`]).
pub struct Tpm<'a> {
    prompter: &'a mut dyn Prompter,
    tpm: Box<dyn Tpm2 + 'a>,
    policy: KdfPolicy,
}

impl fmt::Debug for Tpm<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Tpm")
    }
}

impl<'a> Tpm<'a> {
    /// Uses this machine's TPM through the kernel's resource manager (`/dev/tpmrm0`)
    /// and asks for PINs through `prompter`.
    ///
    /// Without the `tpm` feature, or on platforms other than Linux, every operation
    /// fails with [`MethodError::Unavailable`].
    pub fn new(prompter: &'a mut dyn Prompter) -> Self {
        Self {
            prompter,
            tpm: kernel_tpm(),
            policy: PRODUCTION,
        }
    }

    /// Uses the `swtpm` TPM simulator listening on `127.0.0.1:port` (its control
    /// channel on `port + 1`). For tests and manual checks only: a simulator protects
    /// nothing.
    pub fn with_simulator(prompter: &'a mut dyn Prompter, port: u16) -> Self {
        Self {
            prompter,
            tpm: simulator_tpm(port),
            policy: PRODUCTION,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_tpm(
        prompter: &'a mut dyn Prompter,
        tpm: Box<dyn Tpm2 + 'a>,
        policy: KdfPolicy,
    ) -> Self {
        Self {
            prompter,
            tpm,
            policy,
        }
    }

    fn auth_value(
        pin: &str,
        salt: &[u8; SALT_LEN],
        kdf: &KdfParams,
    ) -> Result<Zeroizing<[u8; AUTH_LEN]>, MethodError> {
        let key = argon2id(nfc(pin).as_bytes(), salt, kdf)?;
        Ok(Zeroizing::new(*key.as_bytes()))
    }

    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, MethodError> {
        let state = self.tpm.dictionary_attack().map_err(tpm_error)?;
        if state.failures >= state.max_failures {
            return Err(locked_out(Some(state)));
        }
        Ok(state)
    }
}

/// Describes a TPM failure for the user.
fn tpm_error(err: TpmError) -> MethodError {
    match err {
        TpmError::NoDevice(detail) => MethodError::NoDevice(detail),
        TpmError::Unavailable(detail) => MethodError::Unavailable(detail),
        TpmError::AuthFail => MethodError::Failed("the TPM refused the PIN".into()),
        TpmError::Lockout => locked_out(None),
        TpmError::NotThisTpm(detail) => MethodError::NotEnrolledHere(format!(
            "this slot belongs to another TPM, or this TPM was cleared since the slot was \
             created ({detail})"
        )),
        TpmError::Malformed(detail) => MethodError::MalformedParams(detail),
        TpmError::Failed(detail) => MethodError::Failed(detail),
    }
}

fn locked_out(state: Option<DictionaryAttack>) -> MethodError {
    match state {
        Some(state) => MethodError::LockedOut(format!(
            "the TPM refuses PINs after {} failed attempts; it forgets one failure every \
             {} s",
            state.failures, state.recovery_seconds
        )),
        None => MethodError::LockedOut(
            "the TPM refuses PINs after too many failed attempts; try again later".into(),
        ),
    }
}

impl UnlockMethod for Tpm<'_> {
    fn kind(&self) -> MethodKind {
        MethodKind::TPM
    }

    fn enroll(
        &mut self,
        _slot: &SlotContext,
        random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError> {
        // Fails here, before the user chooses a PIN, if the TPM cannot be used.
        self.tpm.dictionary_attack().map_err(tpm_error)?;
        let request = PinRequest {
            kind: PinKind::NewTpm,
            retries_left: None,
            retry: false,
        };
        let pin = self.prompter.pin(&request).ok_or(MethodError::Canceled)?;
        if pin.is_empty() {
            return Err(MethodError::InvalidCredential("the PIN is empty".into()));
        }
        let kdf = self.policy.new_slots;
        check_bounds(&self.policy, &kdf)?;
        let salt: [u8; SALT_LEN] = array(random).map_err(|err| MethodError::Failed(err.0))?;
        let secret =
            Zeroizing::new(array::<SECRET_LEN>(random).map_err(|err| MethodError::Failed(err.0))?);
        let auth = Self::auth_value(&pin, &salt, &kdf)?;
        let sealed = self.tpm.seal(&auth, &secret).map_err(tpm_error)?;
        let params = SlotParams { kdf, salt, sealed };
        params.check().map_err(|err| {
            MethodError::Failed(format!(
                "the TPM returned an unexpected sealed object: {err}"
            ))
        })?;
        Ok(Enrollment {
            params: params.encode(),
            kek: Kek::from_bytes(secret),
        })
    }

    fn derive(&mut self, _slot: &SlotContext, params: &[u8]) -> Result<Kek, MethodError> {
        let params = SlotParams::decode(params)?;
        check_bounds(&self.policy, &params.kdf)?;
        self.dictionary_attack()?;
        // A slot of another machine is skipped before the user types a PIN.
        self.tpm.check_loads(&params.sealed).map_err(tpm_error)?;
        let mut retry = false;
        loop {
            let state = self.dictionary_attack()?;
            let request = PinRequest {
                kind: PinKind::Tpm,
                retries_left: Some(state.max_failures - state.failures),
                retry,
            };
            let pin = self.prompter.pin(&request).ok_or(MethodError::Canceled)?;
            if pin.is_empty() {
                return Err(MethodError::InvalidCredential("the PIN is empty".into()));
            }
            let auth = Self::auth_value(&pin, &params.salt, &params.kdf)?;
            match self.tpm.unseal(&params.sealed, &auth) {
                Ok(secret) => {
                    if secret.len() != SECRET_LEN {
                        return Err(MethodError::Failed(format!(
                            "the TPM unsealed {} bytes, expected {SECRET_LEN}",
                            secret.len()
                        )));
                    }
                    let mut key = Zeroizing::new([0u8; SECRET_LEN]);
                    key.copy_from_slice(&secret);
                    return Ok(Kek::from_bytes(key));
                }
                Err(TpmError::AuthFail) => retry = true,
                Err(err) => return Err(tpm_error(err)),
            }
        }
    }
}

#[cfg(all(target_os = "linux", feature = "tpm"))]
fn kernel_tpm() -> Box<dyn Tpm2> {
    Box::new(esapi::Esapi::kernel())
}

#[cfg(all(target_os = "linux", feature = "tpm"))]
fn simulator_tpm(port: u16) -> Box<dyn Tpm2> {
    Box::new(esapi::Esapi::simulator(port))
}

#[cfg(not(all(target_os = "linux", feature = "tpm")))]
fn kernel_tpm() -> Box<dyn Tpm2> {
    Box::new(Unsupported)
}

#[cfg(not(all(target_os = "linux", feature = "tpm")))]
fn simulator_tpm(_port: u16) -> Box<dyn Tpm2> {
    Box::new(Unsupported)
}

/// Every operation fails: this build has no TPM backend.
#[cfg(not(all(target_os = "linux", feature = "tpm")))]
struct Unsupported;

#[cfg(not(all(target_os = "linux", feature = "tpm")))]
impl Unsupported {
    fn error() -> TpmError {
        if cfg!(target_os = "linux") {
            TpmError::Unavailable(
                "this build has no TPM support (the vault crate's \"tpm\" feature is off)".into(),
            )
        } else {
            TpmError::Unavailable(format!(
                "TPM unlock is not supported on {} yet",
                std::env::consts::OS
            ))
        }
    }
}

#[cfg(not(all(target_os = "linux", feature = "tpm")))]
impl Tpm2 for Unsupported {
    fn seal(&mut self, _: &[u8; AUTH_LEN], _: &[u8; SECRET_LEN]) -> Result<Sealed, TpmError> {
        Err(Self::error())
    }
    fn check_loads(&mut self, _: &Sealed) -> Result<(), TpmError> {
        Err(Self::error())
    }
    fn unseal(&mut self, _: &Sealed, _: &[u8; AUTH_LEN]) -> Result<Zeroizing<Vec<u8>>, TpmError> {
        Err(Self::error())
    }
    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError> {
        Err(Self::error())
    }
}
