//! The tpm2-tss backend of the vault's [`Tpm2`], through the `tss-esapi` crate.
//!
//! Every operation opens its own ESYS context, recreates the storage primary key, runs
//! its commands in a salted HMAC session with parameter encryption, and closes the
//! context (which flushes every handle). Nothing persists in the TPM:
//!
//! - The storage primary key is an ECC NIST P-256 restricted decryption key with
//!   AES-128-CFB for its children, created under the owner hierarchy from a fixed
//!   template. The TPM derives it from the hierarchy's seed, so the same key comes back
//!   every time until the TPM is cleared; no persistent handle is needed, so no owner
//!   authorization is spent on `EvictControl` and no handle can collide with other
//!   software's. It costs one key creation per operation.
//! - The sealed object is a keyed-hash object holding the secret, `fixedTPM` and
//!   `fixedParent` (it never leaves this TPM's storage hierarchy), `userWithAuth` (its
//!   authorization value unseals it), and subject to dictionary-attack protection
//!   (`noDA` clear). No PCR policy: PCRs change with firmware and kernel updates, and
//!   against the vault's adversary, malware running as the user on the booted system,
//!   they are already in their expected state.
//! - The session is salted with the primary key and encrypts the first command and
//!   response parameters (AES-128-CFB), so the sealed secret, the authorization value
//!   and the unsealed secret do not cross the bus in the clear, and the authorization
//!   HMAC is keyed with a session key a bus observer does not know.

use std::fs::OpenOptions;
use std::io;
use std::str::FromStr;

use tss_esapi::attributes::{ObjectAttributesBuilder, SessionAttributesBuilder};
use tss_esapi::constants::{PropertyTag, SessionType, Tss2ResponseCodeKind};
use tss_esapi::handles::KeyHandle;
use tss_esapi::interface_types::algorithm::{HashingAlgorithm, PublicAlgorithm};
use tss_esapi::interface_types::ecc::EccCurve;
use tss_esapi::interface_types::resource_handles::Hierarchy;
use tss_esapi::interface_types::session_handles::AuthSession;
use tss_esapi::structures::{
    Auth, Digest, EccPoint, KeyedHashScheme, Private, Public, PublicBuilder,
    PublicEccParametersBuilder, PublicKeyedHashParameters, SensitiveData, SymmetricDefinition,
    SymmetricDefinitionObject,
};
use tss_esapi::tcti_ldr::{DeviceConfig, NetworkTPMConfig, TctiNameConf};
use tss_esapi::traits::{Marshall, UnMarshall};
use tss_esapi::{Context, Error};
use zeroize::Zeroizing;

use vault::{
    DictionaryAttack, Sealed, TPM_AUTH_LEN as AUTH_LEN, TPM_SECRET_LEN as SECRET_LEN, Tpm2,
    TpmError,
};

/// The kernel's TPM resource manager. Using it (rather than `/dev/tpm0`) lets several
/// programs share the TPM; on most distributions it belongs to group `tss`.
const KERNEL_DEVICE: &str = "/dev/tpmrm0";

/// tpm2-tss through tss-esapi, on the kernel's TPM or the swtpm simulator.
pub struct Esapi {
    tcti: Tcti,
}

enum Tcti {
    Kernel,
    Simulator(u16),
}

impl Esapi {
    /// This machine's TPM through the kernel's resource manager (`/dev/tpmrm0`).
    pub fn kernel() -> Self {
        Self { tcti: Tcti::Kernel }
    }

    /// The `swtpm` simulator on `127.0.0.1:port` (control channel on `port + 1`). For
    /// tests and manual checks only: a simulator protects nothing.
    pub fn simulator(port: u16) -> Self {
        Self {
            tcti: Tcti::Simulator(port),
        }
    }

    /// A fresh ESYS context. For the kernel TPM, checks first that the device exists
    /// and that the user may open it, so those two problems are named as such.
    fn context(&self) -> Result<Context, TpmError> {
        let config = match self.tcti {
            Tcti::Kernel => {
                match OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(KERNEL_DEVICE)
                {
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {
                        return Err(TpmError::NoDevice(format!(
                            "this machine has no TPM 2.0 ({KERNEL_DEVICE} does not exist; \
                             it may be disabled in the firmware settings)"
                        )));
                    }
                    Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                        return Err(TpmError::Unavailable(format!(
                            "no access to {KERNEL_DEVICE}: add your user to the tss group \
                             (sudo usermod -aG tss $USER), then log out and back in"
                        )));
                    }
                    Err(err) => {
                        return Err(TpmError::Failed(format!(
                            "cannot open {KERNEL_DEVICE}: {err}"
                        )));
                    }
                }
                DeviceConfig::from_str(KERNEL_DEVICE).map(TctiNameConf::Device)
            }
            Tcti::Simulator(port) => {
                NetworkTPMConfig::from_str(&format!("host=127.0.0.1,port={port}"))
                    .map(TctiNameConf::Swtpm)
            }
        }
        .map_err(|err| TpmError::Failed(format!("invalid TPM connection settings: {err}")))?;
        Context::new(config).map_err(|err| match self.tcti {
            Tcti::Kernel => TpmError::Failed(format!("cannot connect to the TPM: {err}")),
            Tcti::Simulator(port) => TpmError::NoDevice(format!(
                "cannot connect to the TPM simulator on 127.0.0.1:{port}: {err}"
            )),
        })
    }
}

/// The storage primary key's template: ECC NIST P-256, restricted decryption,
/// AES-128-CFB for children, SHA-256 names, empty unique field.
fn storage_template() -> Result<Public, Error> {
    let attributes = ObjectAttributesBuilder::new()
        .with_fixed_tpm(true)
        .with_fixed_parent(true)
        .with_sensitive_data_origin(true)
        .with_user_with_auth(true)
        .with_no_da(true)
        .with_restricted(true)
        .with_decrypt(true)
        .build()?;
    PublicBuilder::new()
        .with_public_algorithm(PublicAlgorithm::Ecc)
        .with_name_hashing_algorithm(HashingAlgorithm::Sha256)
        .with_object_attributes(attributes)
        .with_ecc_parameters(
            PublicEccParametersBuilder::new_restricted_decryption_key(
                SymmetricDefinitionObject::AES_128_CFB,
                EccCurve::NistP256,
            )
            .build()?,
        )
        .with_ecc_unique_identifier(EccPoint::default())
        .build()
}

/// The sealed object's template: a keyed-hash data object that only this TPM's
/// storage hierarchy can load, opened by its authorization value, under
/// dictionary-attack protection.
fn sealed_template() -> Result<Public, Error> {
    let attributes = ObjectAttributesBuilder::new()
        .with_fixed_tpm(true)
        .with_fixed_parent(true)
        .with_user_with_auth(true)
        .with_no_da(false)
        .build()?;
    PublicBuilder::new()
        .with_public_algorithm(PublicAlgorithm::KeyedHash)
        .with_name_hashing_algorithm(HashingAlgorithm::Sha256)
        .with_object_attributes(attributes)
        .with_keyed_hash_parameters(PublicKeyedHashParameters::new(KeyedHashScheme::Null))
        .with_keyed_hash_unique_identifier(Digest::default())
        .build()
}

fn kind(err: &Error) -> Option<Tss2ResponseCodeKind> {
    match err {
        Error::Tss2Error(code) => code.kind(),
        Error::WrapperError(_) => None,
    }
}

fn failed(what: &str) -> impl FnOnce(Error) -> TpmError + '_ {
    move |err| TpmError::Failed(format!("{what}: {err}"))
}

/// Recreates the storage primary key under the owner hierarchy.
fn storage_key(context: &mut Context) -> Result<KeyHandle, TpmError> {
    let template = storage_template().map_err(failed("cannot build the storage key template"))?;
    context
        .execute_with_session(Some(AuthSession::Password), |context| {
            context.create_primary(Hierarchy::Owner, template, None, None, None, None)
        })
        .map(|result| result.key_handle)
        .map_err(storage_key_error)
}

/// Classifies a failure to create the storage key.
fn storage_key_error(err: Error) -> TpmError {
    match kind(&err) {
        Some(
            Tss2ResponseCodeKind::AuthFail
            | Tss2ResponseCodeKind::BadAuth
            | Tss2ResponseCodeKind::AuthMissing,
        ) => TpmError::Unavailable(format!(
            "the TPM's owner hierarchy is protected by a password, which this method does \
             not use ({err})"
        )),
        Some(Tss2ResponseCodeKind::Lockout) => TpmError::Lockout,
        _ => TpmError::Failed(format!("cannot create the TPM storage key: {err}")),
    }
}

/// Classifies a failure to load a sealed object. Only the TPM's verdicts that the
/// object was not made under this storage key mean the slot belongs elsewhere: the
/// private area's integrity value is keyed by the parent's seed, so another parent or a
/// cleared hierarchy fails with `TPM_RC_INTEGRITY`, and a public area that does not
/// match the private one fails with `TPM_RC_BINDING` (TPM 2.0 Part 1, protected
/// storage). Everything else (connection, memory, resource manager) is a failure, so a
/// good slot is never reported as foreign.
fn load_error(err: Error) -> TpmError {
    match kind(&err) {
        Some(Tss2ResponseCodeKind::Integrity | Tss2ResponseCodeKind::Binding) => {
            TpmError::NotThisTpm(err.to_string())
        }
        _ => TpmError::Failed(format!("cannot load the sealed object: {err}")),
    }
}

/// Classifies a failure to unseal.
fn unseal_error(err: Error) -> TpmError {
    match kind(&err) {
        Some(Tss2ResponseCodeKind::AuthFail | Tss2ResponseCodeKind::BadAuth) => TpmError::AuthFail,
        Some(Tss2ResponseCodeKind::Lockout) => TpmError::Lockout,
        _ => TpmError::Failed(format!("the TPM cannot unseal the secret: {err}")),
    }
}

/// A salted HMAC session bound to nothing, encrypting the first command and response
/// parameters.
fn encrypted_session(context: &mut Context, salt_key: KeyHandle) -> Result<AuthSession, TpmError> {
    let session = context
        .start_auth_session(
            Some(salt_key),
            None,
            None,
            SessionType::Hmac,
            SymmetricDefinition::AES_128_CFB,
            HashingAlgorithm::Sha256,
        )
        .map_err(failed("cannot start a TPM session"))?
        .ok_or_else(|| TpmError::Failed("the TPM returned no session".into()))?;
    let (attributes, mask) = SessionAttributesBuilder::new()
        .with_continue_session(true)
        .with_decrypt(true)
        .with_encrypt(true)
        .build();
    context
        .tr_sess_set_attributes(session, attributes, mask)
        .map_err(failed("cannot set the TPM session attributes"))?;
    Ok(session)
}

/// Opens a context with the storage key and a session.
fn prepare(esapi: &Esapi) -> Result<(Context, KeyHandle, AuthSession), TpmError> {
    let mut context = esapi.context()?;
    let storage = storage_key(&mut context)?;
    let session = encrypted_session(&mut context, storage)?;
    Ok((context, storage, session))
}

/// Loads a sealed object under the storage key.
fn load(
    context: &mut Context,
    storage: KeyHandle,
    session: AuthSession,
    sealed: &Sealed,
) -> Result<KeyHandle, TpmError> {
    let public = Public::unmarshall(&sealed.public).map_err(|err| {
        TpmError::Malformed(format!("the slot's TPM public area cannot be read: {err}"))
    })?;
    let private = Private::try_from(sealed.private.clone()).map_err(|err| {
        TpmError::Malformed(format!("the slot's TPM private area cannot be read: {err}"))
    })?;
    if public.object_attributes().no_da() || !public.object_attributes().fixed_tpm() {
        // A modified public area could drop dictionary-attack protection; the TPM would
        // then refuse to load it anyway (its name is bound into the private area), but
        // refuse it here without asking.
        return Err(TpmError::Malformed(
            "the slot's TPM object is not protected against PIN guessing".into(),
        ));
    }
    context
        .execute_with_session(Some(session), |context| {
            context.load(storage, private, public)
        })
        .map_err(load_error)
}

impl Tpm2 for Esapi {
    fn seal(
        &mut self,
        auth: &[u8; AUTH_LEN],
        secret: &[u8; SECRET_LEN],
    ) -> Result<Sealed, TpmError> {
        let (mut context, storage, session) = prepare(self)?;
        let template =
            sealed_template().map_err(failed("cannot build the sealed object template"))?;
        let auth = Auth::try_from(auth.to_vec()).map_err(failed("invalid authorization value"))?;
        let data = SensitiveData::try_from(secret.to_vec()).map_err(failed("invalid secret"))?;
        let created = context
            .execute_with_session(Some(session), |context| {
                context.create(storage, template, Some(auth), Some(data), None, None)
            })
            .map_err(failed("the TPM cannot seal the secret"))?;
        let public = created
            .out_public
            .marshall()
            .map_err(failed("cannot encode the sealed object's public area"))?;
        Ok(Sealed {
            public,
            private: created.out_private.value().to_vec(),
        })
    }

    fn check_loads(&mut self, sealed: &Sealed) -> Result<(), TpmError> {
        let (mut context, storage, session) = prepare(self)?;
        load(&mut context, storage, session, sealed).map(|_| ())
    }

    fn unseal(
        &mut self,
        sealed: &Sealed,
        auth: &[u8; AUTH_LEN],
    ) -> Result<Zeroizing<Vec<u8>>, TpmError> {
        let (mut context, storage, session) = prepare(self)?;
        let object = load(&mut context, storage, session, sealed)?;
        let auth = Auth::try_from(auth.to_vec()).map_err(failed("invalid authorization value"))?;
        context
            .tr_set_auth(object.into(), auth)
            .map_err(failed("cannot set the authorization value"))?;
        let data = context
            .execute_with_session(Some(session), |context| context.unseal(object.into()))
            .map_err(unseal_error)?;
        Ok(Zeroizing::new(data.value().to_vec()))
    }

    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError> {
        let mut context = self.context()?;
        let mut property = |tag: PropertyTag, name: &str| {
            context
                .get_tpm_property(tag)
                .map_err(|err| TpmError::Failed(format!("cannot read {name}: {err}")))?
                .ok_or_else(|| TpmError::Failed(format!("the TPM does not report {name}")))
        };
        Ok(DictionaryAttack {
            failures: property(PropertyTag::LockoutCounter, "TPM_PT_LOCKOUT_COUNTER")?,
            max_failures: property(PropertyTag::MaxAuthFail, "TPM_PT_MAX_AUTH_FAIL")?,
            recovery_seconds: property(PropertyTag::LockoutInterval, "TPM_PT_LOCKOUT_INTERVAL")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use tss_esapi::constants::Tss2ResponseCode;

    use super::*;

    /// A response code as the TSS returns it. Values are encoded by hand from TPM 2.0
    /// Part 2, section 6.6 (format-one errors: bit 7 set, error number in bits 0-5,
    /// bit 6 for a parameter and its number in bits 8-11, a session as 8 + n in bits
    /// 8-11; warnings: bits 8 and 11 set), and the TSS layer in bits 16-23.
    fn code(raw: u32) -> Error {
        Error::Tss2Error(Tss2ResponseCode::from(raw))
    }

    /// TPM_RC_AUTH_FAIL (0x08E) on session 1.
    const AUTH_FAIL_SESSION_1: u32 = 0x98E;
    /// TPM_RC_BAD_AUTH (0x0A2) on session 1.
    const BAD_AUTH_SESSION_1: u32 = 0x9A2;
    /// TPM_RC_LOCKOUT, warning 0x921.
    const LOCKOUT: u32 = 0x921;
    /// TPM_RC_INTEGRITY (0x09F) on parameter 1 (inPrivate of TPM2_Load).
    const INTEGRITY_PARAMETER_1: u32 = 0x1DF;
    /// TPM_RC_BINDING (0x0A5) on parameter 2 (inPublic of TPM2_Load).
    const BINDING_PARAMETER_2: u32 = 0x2E5;
    /// TPM_RC_OBJECT_MEMORY, warning 0x902.
    const OBJECT_MEMORY: u32 = 0x902;
    /// TSS2_TCTI_RC_IO_ERROR: TCTI layer (10) in bits 16-23, base code 10.
    const TCTI_IO_ERROR: u32 = 0x000A_000A;

    #[test]
    fn the_hand_encoded_codes_have_the_kinds_they_stand_for() {
        use Tss2ResponseCodeKind::*;
        for (raw, expected) in [
            (AUTH_FAIL_SESSION_1, AuthFail),
            (BAD_AUTH_SESSION_1, BadAuth),
            (LOCKOUT, Lockout),
            (INTEGRITY_PARAMETER_1, Integrity),
            (BINDING_PARAMETER_2, Binding),
            (OBJECT_MEMORY, ObjectMemory),
        ] {
            assert_eq!(kind(&code(raw)), Some(expected), "{raw:#x}");
        }
    }

    #[test]
    fn only_integrity_and_binding_failures_mean_another_tpm() {
        for raw in [INTEGRITY_PARAMETER_1, BINDING_PARAMETER_2] {
            assert!(
                matches!(load_error(code(raw)), TpmError::NotThisTpm(_)),
                "{raw:#x}"
            );
        }
        for raw in [OBJECT_MEMORY, TCTI_IO_ERROR, LOCKOUT, AUTH_FAIL_SESSION_1] {
            assert!(
                matches!(load_error(code(raw)), TpmError::Failed(_)),
                "{raw:#x}"
            );
        }
    }

    #[test]
    fn unseal_failures_are_a_wrong_pin_a_lockout_or_a_failure() {
        assert_eq!(unseal_error(code(AUTH_FAIL_SESSION_1)), TpmError::AuthFail);
        assert_eq!(unseal_error(code(BAD_AUTH_SESSION_1)), TpmError::AuthFail);
        assert_eq!(unseal_error(code(LOCKOUT)), TpmError::Lockout);
        for raw in [OBJECT_MEMORY, TCTI_IO_ERROR, INTEGRITY_PARAMETER_1] {
            assert!(
                matches!(unseal_error(code(raw)), TpmError::Failed(_)),
                "{raw:#x}"
            );
        }
    }

    #[test]
    fn an_owner_password_is_named_and_other_storage_key_failures_are_not() {
        for raw in [AUTH_FAIL_SESSION_1, BAD_AUTH_SESSION_1] {
            match storage_key_error(code(raw)) {
                TpmError::Unavailable(detail) => assert!(detail.contains("password"), "{detail}"),
                other => panic!("{raw:#x}: expected Unavailable, got {other:?}"),
            }
        }
        assert_eq!(storage_key_error(code(LOCKOUT)), TpmError::Lockout);
        for raw in [OBJECT_MEMORY, TCTI_IO_ERROR] {
            assert!(
                matches!(storage_key_error(code(raw)), TpmError::Failed(_)),
                "{raw:#x}"
            );
        }
    }
}
