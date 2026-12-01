use std::collections::VecDeque;

use super::*;
use crate::crypto::random::OsRandom;
use crate::error::Error;
use crate::id::{KeyringId, SlotId};
use crate::keyring::Keyring;
use crate::methods::password::{KdfParams, Password, TEST_ONLY_WEAK, argon2id};

/// A simulated security key. Its `hmac-secret` is a keyed function of its own secret,
/// the credential, the salt and whether the PIN was used, as on real keys (CTAP 2.1
/// derives different secrets with and without user verification).
#[derive(Clone)]
struct FakeKey {
    secret: [u8; 32],
    pin: Option<&'static str>,
    retries: u32,
    wrong_in_a_row: u32,
    credentials: Vec<Vec<u8>>,
    hmac_secret: bool,
    /// The user touches the key when asked.
    touched: bool,
    /// The key refuses any request without the PIN (CTAP 2.1 `alwaysUv`).
    always_uv: bool,
    /// The silent credential check fails with this error (the key went away).
    probe_error: Option<DeviceError>,
}

impl FakeKey {
    fn new(seed: u8) -> Self {
        Self {
            secret: [seed; 32],
            pin: None,
            retries: 8,
            wrong_in_a_row: 0,
            credentials: Vec::new(),
            hmac_secret: true,
            touched: true,
            always_uv: false,
            probe_error: None,
        }
    }

    fn with_pin(mut self, pin: &'static str) -> Self {
        self.pin = Some(pin);
        self
    }

    fn check_pin(&mut self, given: Option<&str>) -> Result<(), DeviceError> {
        let Some(expected) = self.pin else {
            return Ok(());
        };
        let Some(given) = given else {
            return Ok(());
        };
        if self.retries == 0 {
            return Err(DeviceError::PinBlocked);
        }
        if self.wrong_in_a_row >= 3 {
            return Err(DeviceError::PinAuthBlocked);
        }
        if given == expected {
            self.retries = 8;
            self.wrong_in_a_row = 0;
            return Ok(());
        }
        self.retries -= 1;
        self.wrong_in_a_row += 1;
        if self.retries == 0 {
            return Err(DeviceError::PinBlocked);
        }
        if self.wrong_in_a_row >= 3 {
            return Err(DeviceError::PinAuthBlocked);
        }
        Err(DeviceError::PinInvalid)
    }

    fn output(&self, credential: &[u8], salt: &[u8; SALT_LEN], uv: bool) -> [u8; SECRET_LEN] {
        let mut input = self.secret.to_vec();
        input.extend_from_slice(credential);
        input.push(u8::from(uv));
        let kek = argon2id(
            &input,
            salt,
            &KdfParams {
                m_cost_kib: 8,
                t_cost: 1,
                p_cost: 1,
            },
        )
        .unwrap();
        *kek.as_bytes()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    MakeCredential { pin: bool },
    HasCredential,
    HmacSecret { pin: bool, salt: [u8; SALT_LEN] },
}

/// Connected keys, possibly appearing only after a number of polls.
struct FakeKeys {
    keys: Vec<FakeKey>,
    /// `devices()` reports nothing until it has been called this many times.
    hidden_for: usize,
    polls: usize,
    calls: Vec<(usize, Call)>,
    next_credential: u8,
}

impl FakeKeys {
    fn new(keys: Vec<FakeKey>) -> Self {
        Self {
            keys,
            hidden_for: 0,
            polls: 0,
            calls: Vec::new(),
            next_credential: 0,
        }
    }

    fn index(device: &Device) -> usize {
        device.path.parse().unwrap()
    }
}

impl Authenticators for FakeKeys {
    fn devices(&mut self) -> Result<Vec<Device>, MethodError> {
        self.polls += 1;
        if self.polls <= self.hidden_for {
            return Ok(Vec::new());
        }
        Ok(self
            .keys
            .iter()
            .enumerate()
            .map(|(i, key)| Device {
                path: i.to_string(),
                name: format!("fake key {i}"),
                hmac_secret: key.hmac_secret,
                has_pin: key.pin.is_some(),
            })
            .collect())
    }

    fn wait(&mut self, _duration: Duration) {}

    fn pin_retries(&mut self, device: &Device) -> Result<u32, DeviceError> {
        Ok(self.keys[Self::index(device)].retries)
    }

    fn make_credential(
        &mut self,
        device: &Device,
        rp_id: &str,
        _user_id: &[u8],
        pin: Option<&str>,
    ) -> Result<Vec<u8>, DeviceError> {
        assert_eq!(rp_id, RP_ID);
        let index = Self::index(device);
        self.calls
            .push((index, Call::MakeCredential { pin: pin.is_some() }));
        let key = &mut self.keys[index];
        if key.pin.is_some() && pin.is_none() {
            return Err(DeviceError::PinRequired);
        }
        key.check_pin(pin)?;
        if !key.touched {
            return Err(DeviceError::Timeout);
        }
        self.next_credential += 1;
        let credential = vec![self.next_credential; 48];
        key.credentials.push(credential.clone());
        Ok(credential)
    }

    fn has_credential(
        &mut self,
        device: &Device,
        _rp_id: &str,
        credential: &[u8],
    ) -> Result<bool, DeviceError> {
        let index = Self::index(device);
        self.calls.push((index, Call::HasCredential));
        let key = &self.keys[index];
        if let Some(err) = &key.probe_error {
            return Err(err.clone());
        }
        if key.always_uv {
            return Err(DeviceError::PinRequired);
        }
        Ok(key.credentials.iter().any(|c| c == credential))
    }

    fn hmac_secret(
        &mut self,
        device: &Device,
        _rp_id: &str,
        credential: &[u8],
        salt: &[u8; SALT_LEN],
        pin: Option<&str>,
    ) -> Result<Zeroizing<[u8; SECRET_LEN]>, DeviceError> {
        let index = Self::index(device);
        self.calls.push((
            index,
            Call::HmacSecret {
                pin: pin.is_some(),
                salt: *salt,
            },
        ));
        let key = &mut self.keys[index];
        if !key.credentials.iter().any(|c| c == credential) {
            return Err(DeviceError::NoCredential);
        }
        if key.always_uv && pin.is_none() {
            return Err(DeviceError::PinRequired);
        }
        key.check_pin(pin)?;
        if !key.touched {
            return Err(DeviceError::Timeout);
        }
        Ok(Zeroizing::new(key.output(credential, salt, pin.is_some())))
    }
}

/// Answers PIN requests from a script and records everything it was shown.
#[derive(Default)]
struct ScriptedUser {
    pins: VecDeque<Option<&'static str>>,
    requests: Vec<PinRequest>,
    statuses: Vec<Status>,
    /// Cancel once this many statuses were shown.
    cancel_after: Option<usize>,
}

impl ScriptedUser {
    fn with_pins(pins: &[Option<&'static str>]) -> Self {
        Self {
            pins: pins.iter().copied().collect(),
            ..Self::default()
        }
    }
}

impl Prompter for ScriptedUser {
    fn status(&mut self, status: Status) {
        self.statuses.push(status);
    }

    fn canceled(&self) -> bool {
        self.cancel_after
            .is_some_and(|after| self.statuses.len() >= after)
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

fn enroll(keys: &mut FakeKeys, user: &mut ScriptedUser) -> Result<Enrollment, MethodError> {
    Fido2::with_authenticators(user, Box::new(keys)).enroll(&context(), &mut OsRandom)
}

fn derive(keys: &mut FakeKeys, user: &mut ScriptedUser, params: &[u8]) -> Result<Kek, MethodError> {
    Fido2::with_authenticators(user, Box::new(keys)).derive(&context(), params)
}

#[test]
fn enrolling_with_a_pin_round_trips_salt_credential_and_key() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1).with_pin("1234")]);
    let mut user = ScriptedUser::with_pins(&[Some("1234")]);
    let enrollment = enroll(&mut keys, &mut user).unwrap();

    let params = SlotParams::decode(&enrollment.params).unwrap();
    assert!(params.pin);
    assert_eq!(params.rp_id, RP_ID);
    assert_eq!(params.credential, keys.keys[0].credentials[0]);
    // The KEK is the key's hmac-secret output over the stored salt, with the PIN.
    let expected = keys.keys[0].output(&params.credential, &params.salt, true);
    assert_eq!(enrollment.kek.as_bytes(), &expected);
    // One PIN prompt (reused for the second request), two touches.
    assert_eq!(user.requests.len(), 1);
    assert_eq!(user.statuses, [Status::TouchKey, Status::TouchKey]);
    assert_eq!(
        keys.calls,
        [
            (0, Call::MakeCredential { pin: true }),
            (
                0,
                Call::HmacSecret {
                    pin: true,
                    salt: params.salt
                }
            ),
        ]
    );

    let mut user = ScriptedUser::with_pins(&[Some("1234")]);
    let kek = derive(&mut keys, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
    assert_eq!(
        user.requests,
        [PinRequest {
            kind: PinKind::SecurityKey,
            retries_left: Some(8),
            retry: false
        }]
    );
}

#[test]
fn every_enrolment_draws_a_new_salt() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let first = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    let second = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    let (first_params, second_params) = (
        SlotParams::decode(&first.params).unwrap(),
        SlotParams::decode(&second.params).unwrap(),
    );
    assert_ne!(first_params.salt, second_params.salt);
    assert_ne!(first.kek.as_bytes(), second.kek.as_bytes());
}

#[test]
fn a_key_without_a_pin_enrolls_with_presence_only_and_says_so() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let mut user = ScriptedUser::default();
    let enrollment = enroll(&mut keys, &mut user).unwrap();
    assert!(!SlotParams::decode(&enrollment.params).unwrap().pin);
    assert_eq!(
        user.statuses,
        [
            Status::EnrollingWithoutPin,
            Status::TouchKey,
            Status::TouchKey
        ]
    );
    assert!(user.requests.is_empty());

    // The user can refuse a slot without a PIN.
    let mut user = ScriptedUser {
        cancel_after: Some(1),
        ..ScriptedUser::default()
    };
    assert_eq!(
        enroll(&mut keys, &mut user).unwrap_err(),
        MethodError::Canceled
    );
}

#[test]
fn unlocking_keeps_the_pin_choice_made_at_enrolment() {
    // Enrolled without a PIN...
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    // ...then the user sets a PIN on the key. The slot still derives without it: the
    // secret without user verification is the one that wraps the master secret.
    keys.keys[0].pin = Some("1234");
    let mut user = ScriptedUser::default();
    let kek = derive(&mut keys, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
    assert!(user.requests.is_empty());
    assert!(matches!(
        keys.calls.last(),
        Some((0, Call::HmacSecret { pin: false, .. }))
    ));

    // Flipping the stored flag asks for the PIN and yields the other secret, so the
    // slot cannot be unwrapped (and the flag is authenticated as part of the slot).
    let mut flipped = enrollment.params.clone();
    flipped[1] ^= FLAG_PIN;
    let mut user = ScriptedUser::with_pins(&[Some("1234")]);
    let other = derive(&mut keys, &mut user, &flipped).unwrap();
    assert_ne!(other.as_bytes(), enrollment.kek.as_bytes());
}

#[test]
fn a_key_that_now_requires_a_pin_for_every_use_is_reported() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    keys.keys[0].pin = Some("1234");
    keys.keys[0].always_uv = true;
    match derive(&mut keys, &mut ScriptedUser::default(), &enrollment.params) {
        Err(MethodError::Unavailable(detail)) => assert!(detail.contains("without a PIN")),
        other => panic!("expected Unavailable, got {other:?}"),
    }
}

#[test]
fn a_wrong_pin_is_asked_again_with_the_retries_left() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1).with_pin("1234")]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::with_pins(&[Some("1234")])).unwrap();
    let mut user = ScriptedUser::with_pins(&[Some("0000"), Some("1111"), Some("1234")]);
    let kek = derive(&mut keys, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
    let shown: Vec<_> = user
        .requests
        .iter()
        .map(|r| (r.retries_left, r.retry))
        .collect();
    assert_eq!(shown, [(Some(8), false), (Some(7), true), (Some(6), true)]);
    assert!(user.requests.iter().all(|r| r.kind == PinKind::SecurityKey));
}

#[test]
fn three_wrong_pins_in_a_row_ask_to_reconnect_the_key() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1).with_pin("1234")]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::with_pins(&[Some("1234")])).unwrap();
    let mut user = ScriptedUser::with_pins(&[Some("0"), Some("1"), Some("2")]);
    assert!(matches!(
        derive(&mut keys, &mut user, &enrollment.params),
        Err(MethodError::ReconnectKey(_))
    ));
}

#[test]
fn a_blocked_pin_is_reported_without_asking() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1).with_pin("1234")]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::with_pins(&[Some("1234")])).unwrap();
    keys.keys[0].retries = 0;
    let mut user = ScriptedUser::default();
    assert!(matches!(
        derive(&mut keys, &mut user, &enrollment.params),
        Err(MethodError::PinBlocked(_))
    ));
    assert!(user.requests.is_empty());

    // The last retry used up blocks the PIN.
    keys.keys[0].retries = 1;
    let mut user = ScriptedUser::with_pins(&[Some("0000")]);
    assert!(matches!(
        derive(&mut keys, &mut user, &enrollment.params),
        Err(MethodError::PinBlocked(_))
    ));
}

#[test]
fn canceling_the_pin_prompt_cancels_and_an_empty_pin_is_refused() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1).with_pin("1234")]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::with_pins(&[Some("1234")])).unwrap();
    let calls = keys.calls.len();
    assert_eq!(
        derive(
            &mut keys,
            &mut ScriptedUser::with_pins(&[None]),
            &enrollment.params
        )
        .unwrap_err(),
        MethodError::Canceled
    );
    assert!(matches!(
        derive(
            &mut keys,
            &mut ScriptedUser::with_pins(&[Some("")]),
            &enrollment.params
        ),
        Err(MethodError::InvalidCredential(_))
    ));
    // Neither reached the key's PIN check (only the silent credential checks).
    assert!(
        keys.calls[calls..]
            .iter()
            .all(|(_, call)| *call == Call::HasCredential)
    );
    assert_eq!(keys.keys[0].retries, 8);
}

#[test]
fn waits_for_a_key_to_be_connected() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();

    keys.hidden_for = keys.polls + 5;
    let mut user = ScriptedUser::default();
    let kek = derive(&mut keys, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
    // "Connect your key" once, then "touch it".
    assert_eq!(user.statuses, [Status::ConnectKey, Status::TouchKey]);

    // The user cancels while the method waits.
    keys.hidden_for = keys.polls + 1000;
    let mut user = ScriptedUser {
        cancel_after: Some(1),
        ..ScriptedUser::default()
    };
    assert_eq!(
        derive(&mut keys, &mut user, &enrollment.params).unwrap_err(),
        MethodError::Canceled
    );

    // Nobody connects a key: the wait ends after CONNECT_TIMEOUT.
    let before = keys.polls;
    keys.hidden_for = keys.polls + 100_000;
    assert!(matches!(
        derive(&mut keys, &mut ScriptedUser::default(), &enrollment.params),
        Err(MethodError::NoDevice(_))
    ));
    let polls = keys.polls - before;
    assert_eq!(
        polls as u128,
        CONNECT_TIMEOUT.as_millis() / POLL_INTERVAL.as_millis() + 1
    );
}

#[test]
fn finds_the_key_that_holds_the_credential_among_several() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(2)]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    let enrolled = keys.keys.remove(0);
    keys.keys = vec![FakeKey::new(1), FakeKey::new(3), enrolled];
    keys.calls.clear();
    let mut user = ScriptedUser::default();
    let kek = derive(&mut keys, &mut user, &enrollment.params).unwrap();
    assert_eq!(kek.as_bytes(), enrollment.kek.as_bytes());
    // Only the holder was asked for a touch.
    let touched: Vec<usize> = keys
        .calls
        .iter()
        .filter(|(_, call)| matches!(call, Call::HmacSecret { .. }))
        .map(|(index, _)| *index)
        .collect();
    assert_eq!(touched, [2]);
    assert_eq!(user.statuses, [Status::TouchKey]);
}

#[test]
fn another_key_is_not_enrolled_here() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    keys.keys = vec![FakeKey::new(9)];
    let mut user = ScriptedUser::default();
    assert!(matches!(
        derive(&mut keys, &mut user, &enrollment.params),
        Err(MethodError::NotEnrolledHere(_))
    ));
    // Nothing was asked of the user.
    assert!(user.statuses.is_empty());
}

#[test]
fn a_key_that_cannot_answer_is_reported_as_such_not_as_another_key() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    keys.keys[0].probe_error = Some(DeviceError::Disconnected("unplugged".into()));
    assert!(matches!(
        derive(&mut keys, &mut ScriptedUser::default(), &enrollment.params),
        Err(MethodError::NoDevice(_))
    ));

    // With another key that answered "not mine", the slot is not here; the failing
    // key is named in the message.
    keys.keys.push(FakeKey::new(2));
    match derive(&mut keys, &mut ScriptedUser::default(), &enrollment.params) {
        Err(MethodError::NotEnrolledHere(detail)) => {
            assert!(detail.contains("unplugged"), "{detail}")
        }
        other => panic!("expected NotEnrolledHere, got {other:?}"),
    }
}

#[test]
fn a_touch_that_never_comes_times_out() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let enrollment = enroll(&mut keys, &mut ScriptedUser::default()).unwrap();
    keys.keys[0].touched = false;
    assert!(matches!(
        derive(&mut keys, &mut ScriptedUser::default(), &enrollment.params),
        Err(MethodError::Timeout(_))
    ));
}

#[test]
fn enrolment_needs_exactly_one_key_with_hmac_secret() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1), FakeKey::new(2)]);
    match enroll(&mut keys, &mut ScriptedUser::default()) {
        Err(MethodError::Unavailable(detail)) => assert!(detail.contains("2 security keys")),
        other => panic!("expected Unavailable, got {other:?}"),
    }
    let mut old = FakeKey::new(1);
    old.hmac_secret = false;
    let mut keys = FakeKeys::new(vec![old]);
    match enroll(&mut keys, &mut ScriptedUser::default()) {
        Err(MethodError::Unavailable(detail)) => assert!(detail.contains("hmac-secret")),
        other => panic!("expected Unavailable, got {other:?}"),
    }
    assert!(keys.calls.is_empty());
}

/// A valid parameter block written field by field from the layout in the docs.
fn handmade_params() -> Vec<u8> {
    let mut out = vec![1, 1];
    out.extend_from_slice(&[0x5a; 32]);
    out.push(RP_ID.len() as u8);
    out.extend_from_slice(RP_ID.as_bytes());
    out.extend_from_slice(&[3, 0]);
    out.extend_from_slice(&[7, 8, 9]);
    out
}

#[test]
fn parameters_follow_the_documented_layout() {
    let bytes = handmade_params();
    let params = SlotParams::decode(&bytes).unwrap();
    assert_eq!(
        params,
        SlotParams {
            pin: true,
            salt: [0x5a; 32],
            rp_id: RP_ID.into(),
            credential: vec![7, 8, 9],
        }
    );
    assert_eq!(params.encode(), bytes);
}

#[test]
fn hostile_parameters_are_refused_before_any_device_is_used() {
    let good = handmade_params();
    let rp_end = 2 + 32 + 1 + RP_ID.len();
    let mut hostile: Vec<Vec<u8>> = Vec::new();
    // Every truncation and a trailing byte.
    for len in 0..good.len() {
        hostile.push(good[..len].to_vec());
    }
    hostile.push([good.as_slice(), &[0]].concat());
    // Unknown version and flags.
    for (index, value) in [(0, 0u8), (0, 2), (1, 0x02), (1, 0x80)] {
        let mut bytes = good.clone();
        bytes[index] = value;
        hostile.push(bytes);
    }
    // Credential length zero, beyond the data, and above the maximum.
    for len in [0u16, 4, MAX_CREDENTIAL_LEN as u16 + 1, u16::MAX] {
        let mut bytes = good.clone();
        bytes[rp_end..rp_end + 2].copy_from_slice(&len.to_le_bytes());
        hostile.push(bytes);
    }
    // Relying-party ids outside the allowed form: a website's, uppercase, empty, too
    // long, not UTF-8, path-like.
    for rp in [
        &b"example.com"[..],
        b"VAULT.NORTHLIGHT-BROWSER.INVALID",
        b"",
        &[b'a'; 65],
        b"\xff\xfe.invalid",
        b"../.invalid",
        b".invalid",
        b"a..b.invalid",
        b"vault.invalid.example.com",
    ] {
        let mut bytes = good[..34].to_vec();
        bytes.push(rp.len() as u8);
        bytes.extend_from_slice(rp);
        bytes.extend_from_slice(&good[rp_end..]);
        hostile.push(bytes);
    }

    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    for bytes in hostile {
        let mut user = ScriptedUser::default();
        assert!(
            matches!(
                derive(&mut keys, &mut user, &bytes),
                Err(MethodError::MalformedParams(_))
            ),
            "{bytes:02x?}"
        );
        assert!(user.statuses.is_empty());
    }
    assert_eq!(keys.polls, 0, "no device was even listed");
}

#[test]
fn a_credential_id_longer_than_the_maximum_is_refused_at_enrolment() {
    struct LongIds(FakeKeys);
    impl Authenticators for LongIds {
        fn devices(&mut self) -> Result<Vec<Device>, MethodError> {
            self.0.devices()
        }
        fn wait(&mut self, _duration: Duration) {}
        fn pin_retries(&mut self, device: &Device) -> Result<u32, DeviceError> {
            self.0.pin_retries(device)
        }
        fn make_credential(
            &mut self,
            _device: &Device,
            _rp_id: &str,
            _user_id: &[u8],
            _pin: Option<&str>,
        ) -> Result<Vec<u8>, DeviceError> {
            Ok(vec![1; MAX_CREDENTIAL_LEN + 1])
        }
        fn has_credential(&mut self, _: &Device, _: &str, _: &[u8]) -> Result<bool, DeviceError> {
            unreachable!()
        }
        fn hmac_secret(
            &mut self,
            _: &Device,
            _: &str,
            _: &[u8],
            _: &[u8; SALT_LEN],
            _: Option<&str>,
        ) -> Result<Zeroizing<[u8; SECRET_LEN]>, DeviceError> {
            unreachable!("no secret is asked for with an oversized credential")
        }
    }
    let mut keys = LongIds(FakeKeys::new(vec![FakeKey::new(1)]));
    let mut user = ScriptedUser::default();
    let result = Fido2::with_authenticators(&mut user, Box::new(&mut keys))
        .enroll(&context(), &mut OsRandom);
    assert!(matches!(result, Err(MethodError::Failed(_))));
}

// Keyring-level behaviour: several keys, each its own slot, mixed with other methods.

#[test]
fn each_security_key_is_its_own_slot_and_any_one_unlocks() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1).with_pin("1111")]);
    let mut user = ScriptedUser::with_pins(&[Some("1111")]);
    let mut keyring = Keyring::create(
        &mut OsRandom,
        &mut Fido2::with_authenticators(&mut user, Box::new(&mut keys)),
    )
    .unwrap();
    let sealed = keyring.seal(&mut OsRandom, b"ctx", b"data").unwrap();
    let first = keys.keys.remove(0);

    keys.keys = vec![FakeKey::new(2)];
    let mut user = ScriptedUser::default();
    keyring
        .add_slot(
            &mut OsRandom,
            &mut Fido2::with_authenticators(&mut user, Box::new(&mut keys)),
        )
        .unwrap();
    keyring
        .add_slot(
            &mut OsRandom,
            &mut Password::with_policy("passphrase", TEST_ONLY_WEAK),
        )
        .unwrap();
    let second = keys.keys.remove(0);
    let bytes = keyring.to_bytes();
    let parsed = Keyring::parse(&bytes).unwrap();

    // Only the second key connected: the first slot is skipped, the second opens.
    keys.keys = vec![second.clone()];
    let mut user = ScriptedUser::default();
    let unlocked = parsed
        .unlock(&mut Fido2::with_authenticators(
            &mut user,
            Box::new(&mut keys),
        ))
        .unwrap();
    assert_eq!(unlocked.open(b"ctx", &sealed).unwrap().as_slice(), b"data");

    // Only the first key, with its PIN.
    keys.keys = vec![first.clone()];
    let mut user = ScriptedUser::with_pins(&[Some("1111")]);
    assert!(
        parsed
            .unlock(&mut Fido2::with_authenticators(
                &mut user,
                Box::new(&mut keys)
            ))
            .is_ok()
    );

    // A key enrolled in neither slot.
    keys.keys = vec![FakeKey::new(7)];
    let mut user = ScriptedUser::default();
    assert!(matches!(
        parsed.unlock(&mut Fido2::with_authenticators(
            &mut user,
            Box::new(&mut keys)
        )),
        Err(Error::Method(MethodError::NotEnrolledHere(_)))
    ));

    // The passphrase slot works on its own.
    assert!(
        parsed
            .unlock(&mut Password::with_policy("passphrase", TEST_ONLY_WEAK))
            .is_ok()
    );
}

#[test]
fn a_different_hmac_output_does_not_unlock() {
    let mut keys = FakeKeys::new(vec![FakeKey::new(1)]);
    let mut user = ScriptedUser::default();
    let keyring = Keyring::create(
        &mut OsRandom,
        &mut Fido2::with_authenticators(&mut user, Box::new(&mut keys)),
    )
    .unwrap();
    let parsed = Keyring::parse(&keyring.to_bytes()).unwrap();
    // Same credential id, but the key derives other secrets (another device answering
    // for the id, or a key reset and re-created).
    keys.keys[0].secret = [9; 32];
    let mut user = ScriptedUser::default();
    assert!(matches!(
        parsed.unlock(&mut Fido2::with_authenticators(
            &mut user,
            Box::new(&mut keys)
        )),
        Err(Error::UnlockFailed)
    ));
}
