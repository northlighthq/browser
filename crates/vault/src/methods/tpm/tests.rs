use std::collections::VecDeque;

use super::*;
use crate::crypto::random::OsRandom;
use crate::error::Error;
use crate::id::{KeyringId, SlotId};
use crate::keyring::Keyring;
use crate::methods::password::TEST_ONLY_WEAK;
use crate::methods::recovery::RecoveryCode;
use crate::prompt::Status;

/// A simulated TPM: objects it sealed load only on it, and wrong authorization values
/// count towards a lockout, as the TPM's dictionary-attack protection does.
struct FakeTpm {
    id: u8,
    failures: u32,
    max_failures: u32,
    objects: Vec<(Sealed, [u8; AUTH_LEN], [u8; SECRET_LEN])>,
    /// Every operation fails with this error (no device, no access).
    broken: Option<TpmError>,
    unseals: usize,
}

impl FakeTpm {
    fn new(id: u8) -> Self {
        Self {
            id,
            failures: 0,
            max_failures: 32,
            objects: Vec::new(),
            broken: None,
            unseals: 0,
        }
    }

    fn check(&self) -> Result<(), TpmError> {
        match &self.broken {
            Some(err) => Err(err.clone()),
            None => Ok(()),
        }
    }

    fn find(&self, sealed: &Sealed) -> Result<usize, TpmError> {
        self.objects
            .iter()
            .position(|(object, _, _)| object == sealed)
            .ok_or_else(|| TpmError::NotThisTpm("integrity check failed".into()))
    }
}

impl Tpm2 for FakeTpm {
    fn seal(
        &mut self,
        auth: &[u8; AUTH_LEN],
        secret: &[u8; SECRET_LEN],
    ) -> Result<Sealed, TpmError> {
        self.check()?;
        let n = self.objects.len() as u8;
        let sealed = Sealed {
            public: vec![self.id, n, 0x50],
            private: vec![self.id, n, 0x70, 0x71],
        };
        self.objects.push((sealed.clone(), *auth, *secret));
        Ok(sealed)
    }

    fn check_loads(&mut self, sealed: &Sealed) -> Result<(), TpmError> {
        self.check()?;
        self.find(sealed).map(|_| ())
    }

    fn unseal(
        &mut self,
        sealed: &Sealed,
        auth: &[u8; AUTH_LEN],
    ) -> Result<Zeroizing<Vec<u8>>, TpmError> {
        self.check()?;
        self.unseals += 1;
        let index = self.find(sealed)?;
        if self.failures >= self.max_failures {
            return Err(TpmError::Lockout);
        }
        let (_, expected, secret) = &self.objects[index];
        if auth != expected {
            self.failures += 1;
            return Err(TpmError::AuthFail);
        }
        Ok(Zeroizing::new(secret.to_vec()))
    }

    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError> {
        self.check()?;
        Ok(DictionaryAttack {
            failures: self.failures,
            max_failures: self.max_failures,
            recovery_seconds: 600,
        })
    }
}

#[derive(Default)]
struct ScriptedUser {
    pins: VecDeque<Option<&'static str>>,
    requests: Vec<PinRequest>,
}

impl ScriptedUser {
    fn with_pins(pins: &[Option<&'static str>]) -> Self {
        Self {
            pins: pins.iter().copied().collect(),
            requests: Vec::new(),
        }
    }
}

impl Prompter for ScriptedUser {
    fn status(&mut self, status: Status) {
        panic!("the TPM method shows no status, got {status:?}");
    }

    fn canceled(&self) -> bool {
        false
    }

    fn pin(&mut self, request: &PinRequest) -> Option<Zeroizing<String>> {
        self.requests.push(*request);
        let answer = self.pins.pop_front().expect("unexpected PIN request");
        answer.map(|pin| Zeroizing::new(pin.to_owned()))
    }
}

fn context() -> SlotContext {
    SlotContext {
        keyring: KeyringId::from_bytes([1; 16]),
        slot: SlotId::from_bytes([2; 16]),
    }
}

fn tpm<'a>(user: &'a mut ScriptedUser, fake: &'a mut FakeTpm) -> Tpm<'a> {
    Tpm::with_tpm(user, Box::new(fake), TEST_ONLY_WEAK)
}

fn enroll(fake: &mut FakeTpm, pin: &'static str) -> Enrollment {
    let mut user = ScriptedUser::with_pins(&[Some(pin)]);
    let enrollment = tpm(&mut user, fake)
        .enroll(&context(), &mut OsRandom)
        .unwrap();
    assert_eq!(
        user.requests,
        [PinRequest {
            kind: PinKind::NewTpm,
            retries_left: None,
            retry: false
        }]
    );
    enrollment
}

fn derive(fake: &mut FakeTpm, user: &mut ScriptedUser, params: &[u8]) -> Result<Kek, MethodError> {
    tpm(user, fake).derive(&context(), params)
}

#[test]
fn the_sealed_secret_is_the_key_and_round_trips_with_the_pin() {
    let mut fake = FakeTpm::new(1);
    let enrollment = enroll(&mut fake, "2468");
    let params = SlotParams::decode(&enrollment.params).unwrap();
    assert_eq!(params.kdf, TEST_ONLY_WEAK.new_slots);
    assert_eq!(params.sealed, fake.objects[0].0);
    // The KEK is the secret the TPM sealed.
    assert_eq!(enrollment.kek.as_bytes(), &fake.objects[0].2);
    // The authorization value is Argon2id over the PIN with the slot's salt and costs.
    let expected_auth = Tpm::auth_value("2468", &params.salt, &TEST_ONLY_WEAK.new_slots).unwrap();
    assert_eq!(*expected_auth, fake.objects[0].1);

    let mut user = ScriptedUser::with_pins(&[Some("2468")]);
    let kek = derive(&mut fake, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
    assert_eq!(
        user.requests,
        [PinRequest {
            kind: PinKind::Tpm,
            retries_left: Some(32),
            retry: false
        }]
    );
}

#[test]
fn every_enrolment_seals_a_new_secret_with_a_new_salt() {
    let mut fake = FakeTpm::new(1);
    let first = enroll(&mut fake, "2468");
    let second = enroll(&mut fake, "2468");
    assert_ne!(first.kek.as_bytes(), second.kek.as_bytes());
    assert_ne!(
        SlotParams::decode(&first.params).unwrap().salt,
        SlotParams::decode(&second.params).unwrap().salt
    );
    assert_ne!(fake.objects[0].1, fake.objects[1].1);
}

#[test]
fn the_pin_is_normalized_like_a_passphrase() {
    let mut fake = FakeTpm::new(1);
    let enrollment = enroll(&mut fake, "caf\u{e9}");
    let mut user = ScriptedUser::with_pins(&[Some("cafe\u{301}")]);
    let kek = derive(&mut fake, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
}

#[test]
fn a_wrong_pin_is_asked_again_with_the_tpm_counter() {
    let mut fake = FakeTpm::new(1);
    fake.failures = 2;
    let enrollment = enroll(&mut fake, "2468");
    let mut user = ScriptedUser::with_pins(&[Some("0000"), Some("1111"), Some("2468")]);
    let kek = derive(&mut fake, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
    let shown: Vec<_> = user
        .requests
        .iter()
        .map(|r| (r.kind, r.retries_left, r.retry))
        .collect();
    assert_eq!(
        shown,
        [
            (PinKind::Tpm, Some(30), false),
            (PinKind::Tpm, Some(29), true),
            (PinKind::Tpm, Some(28), true),
        ]
    );
}

#[test]
fn a_locked_out_tpm_is_reported_without_asking() {
    let mut fake = FakeTpm::new(1);
    let enrollment = enroll(&mut fake, "2468");
    fake.failures = fake.max_failures;
    let mut user = ScriptedUser::default();
    match derive(&mut fake, &mut user, &enrollment.params) {
        Err(MethodError::LockedOut(detail)) => assert!(detail.contains("600 s"), "{detail}"),
        other => panic!("expected LockedOut, got {other:?}"),
    }
    assert!(user.requests.is_empty());
    assert_eq!(fake.unseals, 0);
}

#[test]
fn wrong_pins_end_in_lockout() {
    let mut fake = FakeTpm::new(1);
    fake.max_failures = 3;
    let enrollment = enroll(&mut fake, "2468");
    let mut user = ScriptedUser::with_pins(&[Some("1"), Some("2"), Some("3")]);
    assert!(matches!(
        derive(&mut fake, &mut user, &enrollment.params),
        Err(MethodError::LockedOut(_))
    ));
    let retries: Vec<_> = user.requests.iter().map(|r| r.retries_left).collect();
    assert_eq!(retries, [Some(3), Some(2), Some(1)]);
}

#[test]
fn a_slot_of_another_tpm_is_skipped_before_asking_for_the_pin() {
    let mut fake = FakeTpm::new(1);
    let enrollment = enroll(&mut fake, "2468");
    let mut other = FakeTpm::new(2);
    let mut user = ScriptedUser::default();
    match derive(&mut other, &mut user, &enrollment.params) {
        Err(MethodError::NotEnrolledHere(detail)) => {
            assert!(detail.contains("another TPM"), "{detail}")
        }
        other => panic!("expected NotEnrolledHere, got {other:?}"),
    }
    assert!(user.requests.is_empty());
    assert_eq!(other.failures, 0);
}

#[test]
fn an_unusable_tpm_fails_before_asking_for_a_pin() {
    for (broken, expected) in [
        (
            TpmError::NoDevice("no /dev/tpmrm0".into()),
            MethodError::NoDevice("no /dev/tpmrm0".into()),
        ),
        (
            TpmError::Unavailable("add your user to the tss group".into()),
            MethodError::Unavailable("add your user to the tss group".into()),
        ),
    ] {
        let mut fake = FakeTpm::new(1);
        let enrollment = enroll(&mut fake, "2468");
        fake.broken = Some(broken.clone());
        let mut user = ScriptedUser::default();
        assert_eq!(
            derive(&mut fake, &mut user, &enrollment.params).unwrap_err(),
            expected
        );
        let result = tpm(&mut user, &mut fake).enroll(&context(), &mut OsRandom);
        assert_eq!(result.unwrap_err(), expected);
        assert!(user.requests.is_empty());
    }
}

#[test]
fn canceling_or_an_empty_pin_stops_without_a_tpm_attempt() {
    let mut fake = FakeTpm::new(1);
    let enrollment = enroll(&mut fake, "2468");
    assert_eq!(
        derive(
            &mut fake,
            &mut ScriptedUser::with_pins(&[None]),
            &enrollment.params
        )
        .unwrap_err(),
        MethodError::Canceled
    );
    assert!(matches!(
        derive(
            &mut fake,
            &mut ScriptedUser::with_pins(&[Some("")]),
            &enrollment.params
        ),
        Err(MethodError::InvalidCredential(_))
    ));
    let mut user = ScriptedUser::with_pins(&[None]);
    assert_eq!(
        tpm(&mut user, &mut fake)
            .enroll(&context(), &mut OsRandom)
            .unwrap_err(),
        MethodError::Canceled
    );
    assert_eq!(fake.unseals, 0);
    assert_eq!(fake.objects.len(), 1);
}

/// A valid parameter block written field by field from the layout in the docs.
fn handmade_params(m: u32, t: u32, p: u32) -> Vec<u8> {
    let mut out = vec![1];
    out.extend_from_slice(&m.to_le_bytes());
    out.extend_from_slice(&t.to_le_bytes());
    out.extend_from_slice(&p.to_le_bytes());
    out.extend_from_slice(&[0x5a; 32]);
    out.extend_from_slice(&[3, 0, 0xa1, 0xa2, 0xa3]);
    out.extend_from_slice(&[2, 0, 0xb1, 0xb2]);
    out
}

#[test]
fn parameters_follow_the_documented_layout() {
    let bytes = handmade_params(8, 1, 1);
    let params = SlotParams::decode(&bytes).unwrap();
    assert_eq!(
        params,
        SlotParams {
            kdf: KdfParams {
                m_cost_kib: 8,
                t_cost: 1,
                p_cost: 1
            },
            salt: [0x5a; 32],
            sealed: Sealed {
                public: vec![0xa1, 0xa2, 0xa3],
                private: vec![0xb1, 0xb2],
            },
        }
    );
    assert_eq!(params.encode(), bytes);
}

#[test]
fn hostile_parameters_are_refused_before_the_tpm_is_used() {
    let good = handmade_params(8, 1, 1);
    let public_len_at = 1 + KDF_LEN;
    let private_len_at = public_len_at + 2 + 3;
    let mut hostile: Vec<Vec<u8>> = Vec::new();
    for len in 0..good.len() {
        hostile.push(good[..len].to_vec());
    }
    hostile.push([good.as_slice(), &[0]].concat());
    for version in [0u8, 2, 0xff] {
        let mut bytes = good.clone();
        bytes[0] = version;
        hostile.push(bytes);
    }
    for (at, len) in [
        (public_len_at, 0u16),
        (public_len_at, MAX_PUBLIC_LEN as u16 + 1),
        (public_len_at, u16::MAX),
        (private_len_at, 0),
        (private_len_at, 3),
        (private_len_at, MAX_PRIVATE_LEN as u16 + 1),
        (private_len_at, u16::MAX),
    ] {
        let mut bytes = good.clone();
        bytes[at..at + 2].copy_from_slice(&len.to_le_bytes());
        hostile.push(bytes);
    }
    let mut fake = FakeTpm::new(1);
    for bytes in hostile {
        let mut user = ScriptedUser::default();
        assert!(
            matches!(
                derive(&mut fake, &mut user, &bytes),
                Err(MethodError::MalformedParams(_))
            ),
            "{bytes:02x?}"
        );
    }

    // KDF costs outside the policy are refused before the TPM or the user is asked.
    fake.broken = Some(TpmError::Failed("must not be reached".into()));
    let mut user = ScriptedUser::default();
    let mut production = Tpm::with_tpm(&mut user, Box::new(&mut fake), PRODUCTION);
    assert!(matches!(
        production.derive(&context(), &handmade_params(8, 1, 1)),
        Err(MethodError::WeakParams(_))
    ));
    assert!(matches!(
        production.derive(&context(), &handmade_params(u32::MAX, 3, 4)),
        Err(MethodError::ExcessiveParams(_))
    ));
}

// Keyring-level behaviour: a TPM slot combined with other methods.

#[test]
fn a_recovery_code_outlives_the_tpm() {
    let mut fake = FakeTpm::new(1);
    let mut user = ScriptedUser::with_pins(&[Some("2468")]);
    let mut keyring = Keyring::create(&mut OsRandom, &mut tpm(&mut user, &mut fake)).unwrap();
    let sealed = keyring.seal(&mut OsRandom, b"ctx", b"data").unwrap();
    let tpm_slot = keyring.slots()[0].id;
    let (code_slot, code) = keyring.add_recovery_code(&mut OsRandom).unwrap();
    let parsed = Keyring::parse(&keyring.to_bytes()).unwrap();

    let mut user = ScriptedUser::with_pins(&[Some("2468")]);
    let unlocked = parsed.unlock(&mut tpm(&mut user, &mut fake)).unwrap();
    assert_eq!(unlocked.open(b"ctx", &sealed).unwrap().as_slice(), b"data");

    // The motherboard is replaced: the TPM slot no longer opens, without a PIN prompt.
    let mut new_tpm = FakeTpm::new(2);
    let mut user = ScriptedUser::default();
    assert!(matches!(
        parsed.unlock(&mut tpm(&mut user, &mut new_tpm)),
        Err(Error::Method(MethodError::NotEnrolledHere(_)))
    ));
    assert!(user.requests.is_empty());

    // The recovery code, typed by hand, still opens the keyring; the dead TPM slot can
    // then be removed, and the code's slot, now the last one, cannot.
    let typed = code.to_display().to_lowercase();
    let mut unlocked = parsed
        .unlock(&mut RecoveryCode::parse(&typed).unwrap().to_password())
        .unwrap();
    assert_eq!(unlocked.open(b"ctx", &sealed).unwrap().as_slice(), b"data");
    unlocked.remove_slot(&mut OsRandom, tpm_slot).unwrap();
    assert!(matches!(
        unlocked.remove_slot(&mut OsRandom, code_slot),
        Err(Error::LastSlot(id)) if id == code_slot
    ));
}
