//! The password unlock method: Argon2id over the passphrase.
//!
//! Against an attacker who copied the keyring file, the passphrase's entropy and the
//! Argon2id cost are the only protection; there is no rate limit offline. The design
//! constraint is therefore that the cost can never go down: parameters read from a file
//! are checked against a floor (refusing a downgrade) and a ceiling (refusing a hostile
//! file that would make the browser allocate or spin without bound) before Argon2 runs.

use std::fmt;

use argon2::{Algorithm, Argon2, Block, Params, Version};
use zeroize::Zeroizing;

use crate::method::{Enrollment, MethodError, MethodKind, SlotContext, UnlockMethod};
use crate::random::{Random, array};
use crate::secret::{KEK_LEN, Kek};

/// Argon2id cost parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    /// Memory in KiB.
    pub m_cost_kib: u32,
    /// Number of passes over the memory.
    pub t_cost: u32,
    /// Number of lanes.
    pub p_cost: u32,
}

/// Parameters for new slots: RFC 9106 section 4, "second recommended option"
/// (t=3, p=4, 64 MiB), chosen over the first option (2 GiB) for the browser's
/// low-memory goal.
pub const DEFAULT_PARAMS: KdfParams = KdfParams {
    m_cost_kib: 64 * 1024,
    t_cost: 3,
    p_cost: 4,
};

/// The weakest parameters accepted from a file. Anything below is a downgrade and is
/// refused. Lanes do not add attacker cost, so only one is required.
pub const MIN_PARAMS: KdfParams = KdfParams {
    m_cost_kib: 64 * 1024,
    t_cost: 3,
    p_cost: 1,
};

/// The most expensive parameters accepted from a file, so a hostile file cannot make
/// the browser allocate more than 1 GiB or run for minutes.
pub const MAX_PARAMS: KdfParams = KdfParams {
    m_cost_kib: 1024 * 1024,
    t_cost: 16,
    p_cost: 8,
};

/// Bounds and defaults applied by a [`Password`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KdfPolicy {
    pub(crate) min: KdfParams,
    pub(crate) max: KdfParams,
    pub(crate) new_slots: KdfParams,
}

/// The policy every public constructor uses.
pub(crate) const PRODUCTION: KdfPolicy = KdfPolicy {
    min: MIN_PARAMS,
    max: MAX_PARAMS,
    new_slots: DEFAULT_PARAMS,
};

/// A deliberately weak policy so tests can run thousands of unlocks. Only compiled into
/// this crate's unit tests; no public API can select it.
#[cfg(test)]
pub(crate) const TEST_ONLY_WEAK: KdfPolicy = KdfPolicy {
    min: KdfParams {
        m_cost_kib: 8,
        t_cost: 1,
        p_cost: 1,
    },
    max: MAX_PARAMS,
    new_slots: KdfParams {
        m_cost_kib: 8,
        t_cost: 1,
        p_cost: 1,
    },
};

/// Parameters algorithm byte: Argon2id version 0x13 over the passphrase's raw UTF-8
/// bytes (no Unicode normalization), 32-byte output. A different treatment of the
/// passphrase would get a new value so existing slots keep working.
const ALGORITHM_ARGON2ID_RAW_UTF8: u8 = 1;

/// Salt length; RFC 9106 asks for at least 128 bits.
const SALT_LEN: usize = 32;

/// algorithm, m, t, p, salt.
const PARAMS_LEN: usize = 1 + 4 + 4 + 4 + SALT_LEN;

/// A passphrase used to create or unlock password slots.
pub struct Password {
    passphrase: Zeroizing<String>,
    policy: KdfPolicy,
}

impl Password {
    /// A password method for `passphrase`, used exactly as given (no trimming, no
    /// Unicode normalization). New slots use [`DEFAULT_PARAMS`]; slots below
    /// [`MIN_PARAMS`] or above [`MAX_PARAMS`] are refused.
    pub fn new(passphrase: Zeroizing<String>) -> Self {
        Self {
            passphrase,
            policy: PRODUCTION,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_policy(passphrase: &str, policy: KdfPolicy) -> Self {
        Self {
            passphrase: Zeroizing::new(passphrase.to_owned()),
            policy,
        }
    }

    fn check_passphrase(&self) -> Result<(), MethodError> {
        if self.passphrase.is_empty() {
            return Err(MethodError::InvalidCredential(
                "the passphrase is empty".into(),
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password([redacted])")
    }
}

impl UnlockMethod for Password {
    fn kind(&self) -> MethodKind {
        MethodKind::PASSWORD
    }

    fn enroll(
        &mut self,
        _slot: &SlotContext,
        random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError> {
        self.check_passphrase()?;
        let params = self.policy.new_slots;
        check_bounds(&self.policy, &params)?;
        let salt: [u8; SALT_LEN] = array(random).map_err(|err| MethodError::Failed(err.0))?;
        let kek = argon2id(self.passphrase.as_bytes(), &salt, &params)?;
        Ok(Enrollment {
            params: encode_params(&params, &salt),
            kek,
        })
    }

    fn derive(&mut self, _slot: &SlotContext, params: &[u8]) -> Result<Kek, MethodError> {
        let (kdf, salt) = decode_params(params)?;
        check_bounds(&self.policy, &kdf)?;
        self.check_passphrase()?;
        argon2id(self.passphrase.as_bytes(), &salt, &kdf)
    }
}

fn encode_params(params: &KdfParams, salt: &[u8; SALT_LEN]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PARAMS_LEN);
    out.push(ALGORITHM_ARGON2ID_RAW_UTF8);
    out.extend_from_slice(&params.m_cost_kib.to_le_bytes());
    out.extend_from_slice(&params.t_cost.to_le_bytes());
    out.extend_from_slice(&params.p_cost.to_le_bytes());
    out.extend_from_slice(salt);
    out
}

fn decode_params(bytes: &[u8]) -> Result<(KdfParams, [u8; SALT_LEN]), MethodError> {
    if bytes.len() != PARAMS_LEN {
        return Err(MethodError::MalformedParams(format!(
            "password parameters are {} bytes, expected {PARAMS_LEN}",
            bytes.len()
        )));
    }
    if bytes[0] != ALGORITHM_ARGON2ID_RAW_UTF8 {
        return Err(MethodError::MalformedParams(format!(
            "unknown password algorithm {}",
            bytes[0]
        )));
    }
    let u32_at = |offset: usize| {
        let mut word = [0u8; 4];
        word.copy_from_slice(&bytes[offset..offset + 4]);
        u32::from_le_bytes(word)
    };
    let params = KdfParams {
        m_cost_kib: u32_at(1),
        t_cost: u32_at(5),
        p_cost: u32_at(9),
    };
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&bytes[13..]);
    Ok((params, salt))
}

/// Refuses parameters outside the policy, before any expensive work.
fn check_bounds(policy: &KdfPolicy, params: &KdfParams) -> Result<(), MethodError> {
    let KdfParams {
        m_cost_kib: m,
        t_cost: t,
        p_cost: p,
    } = *params;
    let (min, max) = (policy.min, policy.max);
    if m < min.m_cost_kib || t < min.t_cost || p < min.p_cost {
        return Err(MethodError::WeakParams(format!(
            "argon2id m={m} KiB t={t} p={p} is below the minimum m={} KiB t={} p={}",
            min.m_cost_kib, min.t_cost, min.p_cost
        )));
    }
    if m > max.m_cost_kib || t > max.t_cost || p > max.p_cost {
        return Err(MethodError::ExcessiveParams(format!(
            "argon2id m={m} KiB t={t} p={p} is above the maximum m={} KiB t={} p={}",
            max.m_cost_kib, max.t_cost, max.p_cost
        )));
    }
    Ok(())
}

/// Runs Argon2id into a zeroing output, with working memory the vault allocates (so
/// failure is an error, not an abort) and zeroes afterwards (the `argon2` crate frees
/// its own working memory without zeroing it).
fn argon2id(passphrase: &[u8], salt: &[u8], params: &KdfParams) -> Result<Kek, MethodError> {
    let argon_params = Params::new(
        params.m_cost_kib,
        params.t_cost,
        params.p_cost,
        Some(KEK_LEN),
    )
    .map_err(|err| MethodError::MalformedParams(format!("argon2id rejected {params:?}: {err}")))?;
    let blocks_len = argon_params.block_count();
    let mut blocks: Zeroizing<Vec<Block>> = Zeroizing::new(Vec::new());
    blocks.try_reserve_exact(blocks_len).map_err(|err| {
        MethodError::Failed(format!(
            "cannot allocate {} KiB for argon2id: {err}",
            params.m_cost_kib
        ))
    })?;
    blocks.resize(blocks_len, Block::new());
    let mut out = Zeroizing::new([0u8; KEK_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params)
        .hash_password_into_with_memory(passphrase, salt, out.as_mut(), blocks.as_mut_slice())
        .map_err(|err| MethodError::Failed(format!("argon2id failed: {err}")))?;
    Ok(Kek::from_bytes(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{KeyringId, SlotId};
    use crate::random::OsRandom;

    fn context() -> SlotContext {
        SlotContext {
            keyring: KeyringId::from_bytes([1; 16]),
            slot: SlotId::from_bytes([2; 16]),
        }
    }

    fn params_bytes(params: KdfParams) -> Vec<u8> {
        encode_params(&params, &[0x5a; SALT_LEN])
    }

    #[test]
    fn production_policy_is_rfc_9106_second_option_with_a_floor_below_it() {
        assert_eq!(PRODUCTION.new_slots, DEFAULT_PARAMS);
        assert_eq!(
            (
                DEFAULT_PARAMS.m_cost_kib,
                DEFAULT_PARAMS.t_cost,
                DEFAULT_PARAMS.p_cost
            ),
            (65536, 3, 4)
        );
        assert!(check_bounds(&PRODUCTION, &DEFAULT_PARAMS).is_ok());
        assert!(check_bounds(&PRODUCTION, &MIN_PARAMS).is_ok());
        assert!(check_bounds(&PRODUCTION, &MAX_PARAMS).is_ok());
    }

    #[test]
    fn production_policy_refuses_every_parameter_below_the_floor() {
        let weaker = [
            KdfParams {
                m_cost_kib: MIN_PARAMS.m_cost_kib - 1,
                ..MIN_PARAMS
            },
            KdfParams {
                t_cost: MIN_PARAMS.t_cost - 1,
                ..MIN_PARAMS
            },
            KdfParams {
                p_cost: 0,
                ..MIN_PARAMS
            },
            KdfParams {
                m_cost_kib: 8,
                t_cost: 1,
                p_cost: 1,
            },
        ];
        for params in weaker {
            // Refused by `derive` itself, before Argon2 runs: with the floor at 64 MiB a
            // run would take noticeable time, these return immediately.
            let mut password = Password::new(Zeroizing::new("passphrase".into()));
            assert!(
                matches!(
                    password.derive(&context(), &params_bytes(params)),
                    Err(MethodError::WeakParams(_))
                ),
                "{params:?}"
            );
        }
    }

    #[test]
    fn production_policy_refuses_every_parameter_above_the_ceiling() {
        let excessive = [
            KdfParams {
                m_cost_kib: MAX_PARAMS.m_cost_kib + 1,
                ..MIN_PARAMS
            },
            KdfParams {
                t_cost: MAX_PARAMS.t_cost + 1,
                ..MIN_PARAMS
            },
            KdfParams {
                p_cost: MAX_PARAMS.p_cost + 1,
                ..MIN_PARAMS
            },
            KdfParams {
                m_cost_kib: u32::MAX,
                t_cost: u32::MAX,
                p_cost: u32::MAX,
            },
        ];
        for params in excessive {
            let mut password = Password::new(Zeroizing::new("passphrase".into()));
            assert!(
                matches!(
                    password.derive(&context(), &params_bytes(params)),
                    Err(MethodError::ExcessiveParams(_))
                ),
                "{params:?}"
            );
        }
    }

    #[test]
    fn refuses_parameters_of_the_wrong_length_or_algorithm() {
        let mut password = Password::with_policy("passphrase", TEST_ONLY_WEAK);
        let good = params_bytes(TEST_ONLY_WEAK.new_slots);
        for len in [0, 1, PARAMS_LEN - 1, PARAMS_LEN + 1, 1024] {
            let mut bytes = good.clone();
            bytes.resize(len, 0);
            assert!(
                matches!(
                    password.derive(&context(), &bytes),
                    Err(MethodError::MalformedParams(_))
                ),
                "len {len}"
            );
        }
        for algorithm in [0u8, 2, 0xff] {
            let mut bytes = good.clone();
            bytes[0] = algorithm;
            assert!(
                matches!(
                    password.derive(&context(), &bytes),
                    Err(MethodError::MalformedParams(_))
                ),
                "algorithm {algorithm}"
            );
        }
    }

    #[test]
    fn refuses_an_empty_passphrase() {
        let mut password = Password::with_policy("", TEST_ONLY_WEAK);
        assert!(matches!(
            password.enroll(&context(), &mut OsRandom),
            Err(MethodError::InvalidCredential(_))
        ));
        assert!(matches!(
            password.derive(&context(), &params_bytes(TEST_ONLY_WEAK.new_slots)),
            Err(MethodError::InvalidCredential(_))
        ));
    }

    #[test]
    fn enrollment_parameters_round_trip_to_the_same_key() {
        let mut password = Password::with_policy("passphrase", TEST_ONLY_WEAK);
        let enrollment = password.enroll(&context(), &mut OsRandom).unwrap();
        assert_eq!(enrollment.params.len(), PARAMS_LEN);
        let (params, _) = decode_params(&enrollment.params).unwrap();
        assert_eq!(params, TEST_ONLY_WEAK.new_slots);
        let again = password.derive(&context(), &enrollment.params).unwrap();
        assert_eq!(again.as_bytes(), enrollment.kek.as_bytes());
    }

    #[test]
    fn every_byte_of_the_passphrase_and_salt_changes_the_key() {
        let params = TEST_ONLY_WEAK.new_slots;
        let base = argon2id(b"passphrase", &[0x5a; SALT_LEN], &params).unwrap();
        let other_pass = argon2id(b"passphrasE", &[0x5a; SALT_LEN], &params).unwrap();
        let mut salt = [0x5a; SALT_LEN];
        salt[SALT_LEN - 1] ^= 1;
        let other_salt = argon2id(b"passphrase", &salt, &params).unwrap();
        assert_ne!(base.as_bytes(), other_pass.as_bytes());
        assert_ne!(base.as_bytes(), other_salt.as_bytes());
    }

    /// RFC 9106 section 5.3 has no vector without a secret and associated data, so the
    /// Argon2id output is checked against the reference implementation instead (Python
    /// `argon2-cffi` 25.1.0, which wraps the RFC authors' C code):
    ///
    /// ```text
    /// argon2.low_level.hash_secret_raw(b"password", b"somesaltsomesalt", time_cost=1,
    ///     memory_cost=8, parallelism=1, hash_len=32, type=argon2.low_level.Type.ID).hex()
    /// ```
    #[test]
    fn matches_the_reference_argon2id_implementation() {
        let kek = argon2id(
            b"password",
            b"somesaltsomesalt",
            &KdfParams {
                m_cost_kib: 8,
                t_cost: 1,
                p_cost: 1,
            },
        )
        .unwrap();
        assert_eq!(hex(kek.as_bytes()), REFERENCE_ARGON2ID_HEX);
    }

    const REFERENCE_ARGON2ID_HEX: &str =
        "05b6ca8f8038b683887ad4916533858b49cb52040126c134f4c6e9d8711b8c09";

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}
