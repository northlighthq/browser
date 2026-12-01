use super::*;
use crate::crypto::random::{OsRandom, RandomError};
use crate::crypto::secret::{KEK_LEN, Kek};
use crate::methods::Enrollment;
use crate::methods::password::{Password, TEST_ONLY_WEAK};

/// A password method with test-only cheap Argon2 parameters, so sweeps over every byte
/// of a file stay fast. Production parameters are covered by
/// `round_trips_with_production_parameters` and the golden fixture test.
fn weak(passphrase: &str) -> Password {
    Password::with_policy(passphrase, TEST_ONLY_WEAK)
}

/// A keyring with two password slots ("alpha" first, then "beta").
fn two_slot_keyring() -> UnlockedKeyring {
    let mut keyring = Keyring::create(&mut OsRandom, &mut weak("alpha")).unwrap();
    keyring.add_slot(&mut OsRandom, &mut weak("beta")).unwrap();
    keyring
}

fn unlock(bytes: &[u8], passphrase: &str) -> Result<UnlockedKeyring, Error> {
    Keyring::parse(bytes)?.unlock(&mut weak(passphrase))
}

/// A method that returns a fixed outcome, to test how the keyring treats methods.
struct FakeMethod {
    kind: MethodKind,
    params: Vec<u8>,
    error: Option<MethodError>,
}

impl FakeMethod {
    fn new(kind: u16) -> Self {
        Self {
            kind: MethodKind::from_raw(kind).unwrap(),
            params: vec![1],
            error: None,
        }
    }
}

impl UnlockMethod for FakeMethod {
    fn kind(&self) -> MethodKind {
        self.kind
    }

    fn enroll(
        &mut self,
        _slot: &SlotContext,
        _random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError> {
        match &self.error {
            Some(err) => Err(err.clone()),
            None => Ok(Enrollment {
                params: self.params.clone(),
                kek: Kek::from_bytes(Zeroizing::new([0x42; KEK_LEN])),
            }),
        }
    }

    fn derive(&mut self, _slot: &SlotContext, _params: &[u8]) -> Result<Kek, MethodError> {
        match &self.error {
            Some(err) => Err(err.clone()),
            None => Ok(Kek::from_bytes(Zeroizing::new([0x42; KEK_LEN]))),
        }
    }
}

struct ConstantRandom;

impl Random for ConstantRandom {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError> {
        buf.fill(0x07);
        Ok(())
    }
}

struct FailingRandom;

impl Random for FailingRandom {
    fn fill(&mut self, _buf: &mut [u8]) -> Result<(), RandomError> {
        Err(RandomError("no entropy".into()))
    }
}

/// Offset of the first slot in a keyring file (after magic, version, id, generation and
/// count), and the size of a password slot (id, method, params length, 45 bytes of
/// parameters, nonce, wrapped secret).
const FIRST_SLOT: usize = 8 + 2 + 16 + 8 + 2;
const PASSWORD_SLOT_LEN: usize = 16 + 2 + 2 + 45 + 24 + 80;

#[test]
fn round_trips_with_production_parameters() {
    let mut password = Password::new(Zeroizing::new("correct horse battery staple".into()));
    let keyring = Keyring::create(&mut OsRandom, &mut password).unwrap();
    let sealed = keyring.seal(&mut OsRandom, b"ctx", b"payload").unwrap();

    let parsed = Keyring::parse(&keyring.to_bytes()).unwrap();
    let unlocked = parsed.unlock(&mut password).unwrap();
    assert_eq!(unlocked.id(), keyring.id());
    assert_eq!(
        unlocked.open(b"ctx", &sealed).unwrap().as_slice(),
        b"payload"
    );

    let mut wrong = Password::new(Zeroizing::new("correct horse battery stapler".into()));
    assert!(matches!(
        parsed.unlock(&mut wrong),
        Err(Error::UnlockFailed)
    ));
}

#[test]
fn a_new_keyring_has_one_slot_and_generation_one() {
    let keyring = Keyring::create(&mut OsRandom, &mut weak("alpha")).unwrap();
    assert_eq!(keyring.generation(), 1);
    assert_eq!(keyring.slots().len(), 1);
    assert_eq!(keyring.slots()[0].method, MethodKind::PASSWORD);
}

#[test]
fn wrong_passphrase_fails_to_unlock() {
    let keyring = two_slot_keyring();
    for wrong in ["", "Alpha", "alpha ", "gamma", "alphabeta"] {
        let err = unlock(&keyring.to_bytes(), wrong).unwrap_err();
        assert!(
            matches!(
                err,
                Error::UnlockFailed | Error::Method(MethodError::InvalidCredential(_))
            ),
            "{wrong:?}: {err:?}"
        );
    }
}

#[test]
fn every_slot_unlocks_with_its_own_passphrase() {
    let keyring = two_slot_keyring();
    let bytes = keyring.to_bytes();
    for passphrase in ["alpha", "beta"] {
        let unlocked = unlock(&bytes, passphrase).unwrap();
        assert_eq!(unlocked.id(), keyring.id());
        assert_eq!(unlocked.generation(), keyring.generation());
    }
}

#[test]
fn sealed_data_opens_only_with_the_same_context() {
    let keyring = two_slot_keyring();
    let sealed = keyring
        .seal(&mut OsRandom, b"container 1/cookies", b"key")
        .unwrap();
    assert_eq!(
        keyring
            .open(b"container 1/cookies", &sealed)
            .unwrap()
            .as_slice(),
        b"key"
    );
    for other in [&b""[..], b"container 1/cookie", b"container 2/cookies"] {
        assert!(matches!(
            keyring.open(other, &sealed),
            Err(Error::OpenFailed)
        ));
    }
}

#[test]
fn sealing_twice_gives_different_blobs() {
    let keyring = two_slot_keyring();
    let a = keyring.seal(&mut OsRandom, b"ctx", b"same").unwrap();
    let b = keyring.seal(&mut OsRandom, b"ctx", b"same").unwrap();
    assert_ne!(a, b);
}

#[test]
fn empty_plaintext_round_trips() {
    let keyring = two_slot_keyring();
    let sealed = keyring.seal(&mut OsRandom, b"ctx", b"").unwrap();
    assert!(keyring.open(b"ctx", &sealed).unwrap().is_empty());
}

#[test]
fn every_byte_change_of_sealed_data_is_refused() {
    let keyring = two_slot_keyring();
    let sealed = keyring
        .seal(&mut OsRandom, b"ctx", b"secret payload")
        .unwrap();
    for index in 0..sealed.len() {
        for flip in [0x01u8, 0x80] {
            let mut bad = sealed.clone();
            bad[index] ^= flip;
            assert!(
                keyring.open(b"ctx", &bad).is_err(),
                "byte {index} ^ {flip:#x}"
            );
        }
    }
    for len in 0..sealed.len() {
        assert!(keyring.open(b"ctx", &sealed[..len]).is_err(), "len {len}");
    }
    let mut longer = sealed.clone();
    longer.push(0);
    assert!(matches!(
        keyring.open(b"ctx", &longer),
        Err(Error::OpenFailed)
    ));
}

#[test]
fn keyrings_are_independent() {
    let first = Keyring::create(&mut OsRandom, &mut weak("same passphrase")).unwrap();
    let second = Keyring::create(&mut OsRandom, &mut weak("same passphrase")).unwrap();
    assert_ne!(first.id(), second.id());

    let sealed = first
        .seal(&mut OsRandom, b"ctx", b"first's secret")
        .unwrap();
    match second.open(b"ctx", &sealed) {
        Err(Error::WrongKeyring { expected, found }) => {
            assert_eq!(expected, second.id());
            assert_eq!(found, first.id());
        }
        other => panic!("expected WrongKeyring, got {other:?}"),
    }

    // Relabelled to claim the second keyring, it still fails: the keys differ.
    let mut relabelled = sealed.clone();
    relabelled[10..26].copy_from_slice(second.id().as_bytes());
    assert!(matches!(
        second.open(b"ctx", &relabelled),
        Err(Error::OpenFailed)
    ));
}

#[test]
fn a_slot_moved_from_another_keyring_does_not_unlock() {
    let victim = Keyring::create(&mut OsRandom, &mut weak("victim")).unwrap();
    let other = Keyring::create(&mut OsRandom, &mut weak("known")).unwrap();
    let mut bytes = victim.to_bytes();
    let donor = other.to_bytes();
    let slot = FIRST_SLOT..FIRST_SLOT + PASSWORD_SLOT_LEN;
    bytes[slot.clone()].copy_from_slice(&donor[slot]);
    // The donor slot is bound to the other keyring's id, so it does not unwrap here.
    assert!(matches!(unlock(&bytes, "known"), Err(Error::UnlockFailed)));
}

#[test]
fn every_byte_change_of_the_keyring_file_is_refused() {
    let keyring = two_slot_keyring();
    let bytes = keyring.to_bytes();
    assert_eq!(bytes.len(), FIRST_SLOT + 2 * PASSWORD_SLOT_LEN + 24 + 16);
    for index in 0..bytes.len() {
        for flip in [0x01u8, 0x80] {
            let mut bad = bytes.clone();
            bad[index] ^= flip;
            let result = unlock(&bad, "alpha");
            assert!(result.is_err(), "byte {index} ^ {flip:#x} was accepted");
        }
    }
}

#[test]
fn tampering_with_an_unused_slot_is_detected_after_unlocking() {
    let keyring = two_slot_keyring();
    let second_slot = FIRST_SLOT + PASSWORD_SLOT_LEN;
    let fields = [
        ("slot id", second_slot),
        ("method", second_slot + 16),
        ("params", second_slot + 20 + 13),
        ("nonce", second_slot + 20 + 45),
        ("wrapped", second_slot + 20 + 45 + 24),
    ];
    for (field, offset) in fields {
        let mut bad = keyring.to_bytes();
        // 0x02 rather than 0x01 so the method becomes 3 (an unknown method, which parses)
        // instead of 0 (which the parser already refuses).
        bad[offset] ^= 0x02;
        // "alpha" unwraps the untouched first slot; the file tag then fails.
        assert!(
            matches!(unlock(&bad, "alpha"), Err(Error::Tampered(id)) if id == keyring.id()),
            "{field}"
        );
    }
}

#[test]
fn deleting_a_slot_from_the_file_is_detected() {
    let keyring = two_slot_keyring();
    let mut bytes = keyring.to_bytes();
    let second_slot = FIRST_SLOT + PASSWORD_SLOT_LEN;
    bytes.drain(second_slot..second_slot + PASSWORD_SLOT_LEN);
    bytes[34..36].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(unlock(&bytes, "alpha"), Err(Error::Tampered(_))));
}

#[test]
fn changing_the_generation_is_detected() {
    let keyring = two_slot_keyring();
    let mut bytes = keyring.to_bytes();
    bytes[26..34].copy_from_slice(&(keyring.generation() + 1).to_le_bytes());
    assert!(matches!(unlock(&bytes, "alpha"), Err(Error::Tampered(_))));
}

#[test]
fn reordering_slots_is_detected() {
    let keyring = two_slot_keyring();
    let bytes = keyring.to_bytes();
    let first = FIRST_SLOT..FIRST_SLOT + PASSWORD_SLOT_LEN;
    let second = first.end..first.end + PASSWORD_SLOT_LEN;
    let mut swapped = bytes.clone();
    swapped[first.start..first.start + PASSWORD_SLOT_LEN].copy_from_slice(&bytes[second.clone()]);
    swapped[second.start..second.end].copy_from_slice(&bytes[first]);
    assert!(matches!(unlock(&swapped, "beta"), Err(Error::Tampered(_))));
}

#[test]
fn every_truncation_and_trailing_byte_of_the_keyring_file_is_refused() {
    let bytes = two_slot_keyring().to_bytes();
    for len in 0..bytes.len() {
        assert!(
            matches!(Keyring::parse(&bytes[..len]), Err(Error::Malformed(_))),
            "len {len}"
        );
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(matches!(Keyring::parse(&longer), Err(Error::Malformed(_))));
}

#[test]
fn changing_kdf_parameters_within_bounds_breaks_the_unwrap() {
    let keyring = Keyring::create(&mut OsRandom, &mut weak("alpha")).unwrap();
    let params = FIRST_SLOT + 20;
    // Raise t from 1 to 2 and m from 8 to 16 KiB: still inside the bounds, so Argon2
    // runs, but the parameters are part of the slot's AAD.
    for (offset, value) in [(params + 5, 2u8), (params + 1, 16)] {
        let mut bad = keyring.to_bytes();
        bad[offset] = value;
        assert!(matches!(unlock(&bad, "alpha"), Err(Error::UnlockFailed)));
    }
}

#[test]
fn weak_kdf_parameters_are_refused_by_the_production_policy() {
    // A slot created with parameters below the production floor (as an attacker with an
    // older or crafted file would present) is refused before Argon2 runs.
    let keyring = Keyring::create(&mut OsRandom, &mut weak("alpha")).unwrap();
    let parsed = Keyring::parse(&keyring.to_bytes()).unwrap();
    let mut production = Password::new(Zeroizing::new("alpha".into()));
    assert!(matches!(
        parsed.unlock(&mut production),
        Err(Error::Method(MethodError::WeakParams(_)))
    ));
}

#[test]
fn adding_and_removing_slots_keeps_sealed_data_readable() {
    let mut keyring = Keyring::create(&mut OsRandom, &mut weak("old")).unwrap();
    let old_file = keyring.to_bytes();
    let old_slot = keyring.slots()[0].id;
    let sealed = keyring.seal(&mut OsRandom, b"ctx", b"kept").unwrap();

    let new_slot = keyring.add_slot(&mut OsRandom, &mut weak("new")).unwrap();
    keyring.remove_slot(&mut OsRandom, old_slot).unwrap();
    assert_eq!(keyring.generation(), 3);
    assert_eq!(
        keyring.slots(),
        vec![SlotInfo {
            id: new_slot,
            method: MethodKind::PASSWORD
        }]
    );

    let bytes = keyring.to_bytes();
    let reopened = unlock(&bytes, "new").unwrap();
    assert_eq!(reopened.open(b"ctx", &sealed).unwrap().as_slice(), b"kept");
    assert!(matches!(unlock(&bytes, "old"), Err(Error::UnlockFailed)));

    // Documented limit: a copy taken before the removal still opens with the old
    // passphrase, and its master secret still opens the data. Removal is not revocation.
    let stale = unlock(&old_file, "old").unwrap();
    assert_eq!(stale.open(b"ctx", &sealed).unwrap().as_slice(), b"kept");
}

#[test]
fn replacing_a_slot_changes_the_passphrase_in_one_rewrite() {
    let mut keyring = Keyring::create(&mut OsRandom, &mut weak("old")).unwrap();
    let old_slot = keyring.slots()[0].id;
    let sealed = keyring.seal(&mut OsRandom, b"ctx", b"kept").unwrap();
    let new_slot = keyring
        .replace_slot(&mut OsRandom, old_slot, &mut weak("new"))
        .unwrap();
    assert_ne!(new_slot, old_slot);
    assert_eq!(keyring.generation(), 2);
    let bytes = keyring.to_bytes();
    assert!(matches!(unlock(&bytes, "old"), Err(Error::UnlockFailed)));
    let reopened = unlock(&bytes, "new").unwrap();
    assert_eq!(reopened.open(b"ctx", &sealed).unwrap().as_slice(), b"kept");
}

#[test]
fn the_last_slot_cannot_be_removed() {
    let mut keyring = Keyring::create(&mut OsRandom, &mut weak("alpha")).unwrap();
    let only = keyring.slots()[0].id;
    assert!(matches!(
        keyring.remove_slot(&mut OsRandom, only),
        Err(Error::LastSlot(id)) if id == only
    ));
    assert_eq!(keyring.slots().len(), 1);
}

#[test]
fn unknown_slots_cannot_be_removed_or_replaced() {
    let mut keyring = two_slot_keyring();
    let unknown = SlotId::from_bytes([0xEE; 16]);
    assert!(matches!(
        keyring.remove_slot(&mut OsRandom, unknown),
        Err(Error::UnknownSlot(_))
    ));
    assert!(matches!(
        keyring.replace_slot(&mut OsRandom, unknown, &mut weak("x")),
        Err(Error::UnknownSlot(_))
    ));
}

#[test]
fn a_keyring_holds_at_most_the_maximum_number_of_slots() {
    let mut keyring = Keyring::create(&mut OsRandom, &mut weak("p0")).unwrap();
    for i in 1..MAX_SLOTS {
        keyring
            .add_slot(&mut OsRandom, &mut weak(&format!("p{i}")))
            .unwrap();
    }
    assert!(matches!(
        keyring.add_slot(&mut OsRandom, &mut weak("one too many")),
        Err(Error::TooManySlots)
    ));
    // The last slot of a full keyring still unlocks.
    let last = format!("p{}", MAX_SLOTS - 1);
    assert!(unlock(&keyring.to_bytes(), &last).is_ok());
}

#[test]
fn a_method_without_a_matching_slot_is_refused() {
    let keyring = two_slot_keyring();
    let parsed = Keyring::parse(&keyring.to_bytes()).unwrap();
    assert!(matches!(
        parsed.unlock(&mut FakeMethod::new(99)),
        Err(Error::NoSlotForMethod(kind)) if kind.raw() == 99
    ));
}

#[test]
fn slots_of_other_methods_are_skipped_and_work_on_their_own() {
    let mut keyring = Keyring::create(&mut OsRandom, &mut FakeMethod::new(99)).unwrap();
    keyring.add_slot(&mut OsRandom, &mut weak("alpha")).unwrap();
    let bytes = keyring.to_bytes();
    assert!(unlock(&bytes, "alpha").is_ok());
    let parsed = Keyring::parse(&bytes).unwrap();
    assert!(parsed.unlock(&mut FakeMethod::new(99)).is_ok());
}

#[test]
fn method_errors_are_reported_not_skipped() {
    let mut method = FakeMethod::new(99);
    let keyring = Keyring::create(&mut OsRandom, &mut method).unwrap();
    let parsed = Keyring::parse(&keyring.to_bytes()).unwrap();
    method.error = Some(MethodError::Canceled);
    assert!(matches!(
        parsed.unlock(&mut method),
        Err(Error::Method(MethodError::Canceled))
    ));
    method.error = Some(MethodError::Unavailable("no device".into()));
    assert!(matches!(
        Keyring::create(&mut OsRandom, &mut method),
        Err(Error::Method(MethodError::Unavailable(_)))
    ));
}

#[test]
fn methods_must_produce_bounded_non_empty_parameters() {
    for len in [0, MAX_PARAMS_LEN + 1] {
        let mut method = FakeMethod::new(99);
        method.params = vec![0; len];
        assert!(
            matches!(
                Keyring::create(&mut OsRandom, &mut method),
                Err(Error::Method(MethodError::Failed(_)))
            ),
            "len {len}"
        );
    }
    let mut method = FakeMethod::new(99);
    method.params = vec![0; MAX_PARAMS_LEN];
    let keyring = Keyring::create(&mut OsRandom, &mut method).unwrap();
    assert!(Keyring::parse(&keyring.to_bytes()).is_ok());
}

#[test]
fn a_failing_random_generator_is_an_error() {
    assert!(matches!(
        Keyring::create(&mut FailingRandom, &mut weak("alpha")),
        Err(Error::Random(_))
    ));
    let keyring = two_slot_keyring();
    assert!(matches!(
        keyring.seal(&mut FailingRandom, b"ctx", b"x"),
        Err(Error::Random(_))
    ));
}

#[test]
fn a_generator_that_repeats_itself_is_caught_when_adding_a_slot() {
    let mut keyring = Keyring::create(&mut ConstantRandom, &mut weak("alpha")).unwrap();
    assert!(matches!(
        keyring.add_slot(&mut ConstantRandom, &mut weak("beta")),
        Err(Error::Random(_))
    ));
}

#[test]
fn every_rewrite_uses_a_fresh_header_nonce() {
    let mut keyring = Keyring::create(&mut OsRandom, &mut weak("alpha")).unwrap();
    let before = keyring.to_bytes();
    let slot = keyring.add_slot(&mut OsRandom, &mut weak("beta")).unwrap();
    keyring.remove_slot(&mut OsRandom, slot).unwrap();
    let after = keyring.to_bytes();
    // Same slots, different generation and header nonce.
    let nonce = |bytes: &[u8]| bytes[bytes.len() - 40..bytes.len() - 16].to_vec();
    assert_eq!(before.len(), after.len());
    assert_ne!(nonce(&before), nonce(&after));
}

#[test]
fn debug_output_of_an_unlocked_keyring_shows_no_secret() {
    let keyring = two_slot_keyring();
    let printed = format!("{keyring:?} {:?}", weak("alpha"));
    assert!(printed.contains(&keyring.id().to_string()));
    assert!(!printed.contains("alpha"));
    assert!(!printed.contains("master"));
}

#[test]
fn a_recovery_code_unlocks_however_it_is_typed() {
    // The first slot is another method, so only the recovery slot is a password slot
    // and the test runs Argon2 at production cost a few times only.
    let mut keyring = Keyring::create(&mut OsRandom, &mut FakeMethod::new(9)).unwrap();
    let sealed = keyring.seal(&mut OsRandom, b"ctx", b"data").unwrap();
    let (slot, code) = keyring.add_recovery_code(&mut OsRandom).unwrap();
    assert_eq!(
        keyring.slots()[1],
        SlotInfo {
            id: slot,
            method: MethodKind::PASSWORD
        }
    );
    let bytes = keyring.to_bytes();
    let typed = code.to_display().to_lowercase().replace('-', " ");
    let mut typed = RecoveryCode::parse(&typed).unwrap().to_password();
    let unlocked = Keyring::parse(&bytes).unwrap().unlock(&mut typed).unwrap();
    assert_eq!(unlocked.open(b"ctx", &sealed).unwrap().as_slice(), b"data");

    let other = RecoveryCode::generate(&mut OsRandom).unwrap();
    assert!(matches!(
        Keyring::parse(&bytes)
            .unwrap()
            .unlock(&mut other.to_password()),
        Err(Error::UnlockFailed)
    ));
}

/// Two blobs sealed under `keyring` with different contexts.
fn two_blobs(keyring: &UnlockedKeyring) -> [(Vec<u8>, Vec<u8>); 2] {
    [
        (
            b"container 1".to_vec(),
            keyring
                .seal(&mut OsRandom, b"container 1", b"first secret")
                .unwrap(),
        ),
        (
            b"container 2".to_vec(),
            keyring
                .seal(&mut OsRandom, b"container 2", b"second secret")
                .unwrap(),
        ),
    ]
}

fn as_pairs(blobs: &[(Vec<u8>, Vec<u8>)]) -> Vec<(&[u8], &[u8])> {
    blobs
        .iter()
        .map(|(context, blob)| (context.as_slice(), blob.as_slice()))
        .collect()
}

#[test]
fn rekey_rotates_the_master_secret_slots_and_data() {
    let mut keyring = two_slot_keyring();
    let old_bytes = keyring.to_bytes();
    let old_slots = keyring.slots();
    let blobs = two_blobs(&keyring);
    let pending = keyring
        .prepare_rekey(
            &mut OsRandom,
            &mut [&mut weak("gamma"), &mut weak("delta")],
            &as_pairs(&blobs),
        )
        .unwrap();
    // Nothing changes before the commit.
    assert_eq!(keyring.to_bytes(), old_bytes);
    let resealed = pending.resealed().to_vec();
    keyring.commit_rekey(pending).unwrap();

    let new_bytes = keyring.to_bytes();
    assert_eq!(keyring.id(), Keyring::parse(&old_bytes).unwrap().id());
    assert_eq!(keyring.generation(), 3);
    let new_slots = keyring.slots();
    assert_eq!(new_slots.len(), 2);
    for slot in &new_slots {
        assert!(old_slots.iter().all(|old| old.id != slot.id), "{slot:?}");
    }

    // The new file opens with the new methods only, and its data with it.
    for passphrase in ["gamma", "delta"] {
        let unlocked = unlock(&new_bytes, passphrase).unwrap();
        assert_eq!(
            unlocked
                .open(b"container 1", &resealed[0])
                .unwrap()
                .as_slice(),
            b"first secret"
        );
        assert_eq!(
            unlocked
                .open(b"container 2", &resealed[1])
                .unwrap()
                .as_slice(),
            b"second secret"
        );
        // Old blobs were sealed under the old secret.
        assert!(matches!(
            unlocked.open(b"container 1", &blobs[0].1),
            Err(Error::OpenFailed)
        ));
    }
    for passphrase in ["alpha", "beta"] {
        assert!(matches!(
            unlock(&new_bytes, passphrase),
            Err(Error::UnlockFailed)
        ));
    }

    // Someone holding the old master secret (here: a handle unlocked from the old file)
    // cannot open the re-sealed data.
    let old_handle = unlock(&old_bytes, "alpha").unwrap();
    assert!(matches!(
        old_handle.open(b"container 1", &resealed[0]),
        Err(Error::OpenFailed)
    ));
    // Known limit: the old file and old blobs still open together with old credentials.
    assert_eq!(
        old_handle
            .open(b"container 1", &blobs[0].1)
            .unwrap()
            .as_slice(),
        b"first secret"
    );
}

#[test]
fn rekey_keeps_the_contexts_of_resealed_data() {
    let keyring = two_slot_keyring();
    let blobs = two_blobs(&keyring);
    let pending = keyring
        .prepare_rekey(&mut OsRandom, &mut [&mut weak("gamma")], &as_pairs(&blobs))
        .unwrap();
    let resealed = pending.resealed().to_vec();
    let mut keyring = keyring;
    keyring.commit_rekey(pending).unwrap();
    assert!(matches!(
        keyring.open(b"container 2", &resealed[0]),
        Err(Error::OpenFailed)
    ));
}

#[test]
fn rekey_is_refused_without_methods_or_with_too_many() {
    let keyring = two_slot_keyring();
    assert!(matches!(
        keyring.prepare_rekey(&mut OsRandom, &mut [], &[]),
        Err(Error::NoMethods)
    ));
    let mut methods: Vec<FakeMethod> = (0..=MAX_SLOTS).map(|_| FakeMethod::new(9)).collect();
    let mut refs: Vec<&mut dyn UnlockMethod> = methods
        .iter_mut()
        .map(|method| method as &mut dyn UnlockMethod)
        .collect();
    assert!(matches!(
        keyring.prepare_rekey(&mut OsRandom, &mut refs, &[]),
        Err(Error::TooManySlots)
    ));
}

#[test]
fn rekey_is_all_or_nothing() {
    let keyring = two_slot_keyring();
    let before = keyring.to_bytes();
    let blobs = two_blobs(&keyring);

    // A blob given with the wrong context does not open: nothing is prepared.
    let mut wrong = as_pairs(&blobs);
    wrong[1].0 = b"container 1";
    assert!(matches!(
        keyring.prepare_rekey(&mut OsRandom, &mut [&mut weak("gamma")], &wrong),
        Err(Error::OpenFailed)
    ));

    // A failing method aborts the rekey.
    let mut failing = FakeMethod::new(9);
    failing.error = Some(MethodError::Canceled);
    assert!(matches!(
        keyring.prepare_rekey(
            &mut OsRandom,
            &mut [&mut weak("gamma"), &mut failing],
            &as_pairs(&blobs)
        ),
        Err(Error::Method(MethodError::Canceled))
    ));
    assert_eq!(keyring.to_bytes(), before);
}

#[test]
fn a_rekey_prepared_from_an_older_file_is_refused() {
    let mut keyring = two_slot_keyring();
    let pending = keyring
        .prepare_rekey(&mut OsRandom, &mut [&mut weak("gamma")], &[])
        .unwrap();
    keyring.add_slot(&mut OsRandom, &mut weak("delta")).unwrap();
    let before = keyring.to_bytes();
    assert!(matches!(
        keyring.commit_rekey(pending),
        Err(Error::Conflict(_))
    ));
    assert_eq!(keyring.to_bytes(), before);
    assert!(unlock(&before, "delta").is_ok());
}

#[test]
fn debug_output_of_a_pending_rekey_shows_no_secret() {
    let keyring = two_slot_keyring();
    let pending = keyring
        .prepare_rekey(&mut OsRandom, &mut [&mut weak("gamma")], &[])
        .unwrap();
    let printed = format!("{pending:?}");
    assert!(printed.contains("PendingRekey"), "{printed}");
    assert!(!printed.contains("master"), "{printed}");
}

/// A method whose slots are numbered by their parameters; slots listed in `absent`
/// report that their device is not connected.
struct DeviceSlots {
    next: u8,
    absent: Vec<u8>,
    derived: Vec<u8>,
}

impl DeviceSlots {
    fn kek(number: u8) -> Kek {
        Kek::from_bytes(Zeroizing::new([number; KEK_LEN]))
    }
}

impl UnlockMethod for DeviceSlots {
    fn kind(&self) -> MethodKind {
        MethodKind::FIDO2
    }

    fn enroll(
        &mut self,
        _slot: &SlotContext,
        _random: &mut dyn Random,
    ) -> Result<Enrollment, MethodError> {
        self.next += 1;
        Ok(Enrollment {
            params: vec![self.next],
            kek: Self::kek(self.next),
        })
    }

    fn derive(&mut self, _slot: &SlotContext, params: &[u8]) -> Result<Kek, MethodError> {
        let number = params[0];
        self.derived.push(number);
        if self.absent.contains(&number) {
            return Err(MethodError::NotEnrolledHere(format!("device {number}")));
        }
        Ok(Self::kek(number))
    }
}

#[test]
fn slots_of_devices_that_are_not_connected_are_skipped() {
    let mut method = DeviceSlots {
        next: 0,
        absent: vec![],
        derived: vec![],
    };
    let mut keyring = Keyring::create(&mut OsRandom, &mut method).unwrap();
    keyring.add_slot(&mut OsRandom, &mut method).unwrap();
    keyring.add_slot(&mut OsRandom, &mut weak("alpha")).unwrap();
    let parsed = Keyring::parse(&keyring.to_bytes()).unwrap();

    // Only the second device is connected: the first slot is skipped.
    method.absent = vec![1];
    assert!(parsed.unlock(&mut method).is_ok());
    assert_eq!(method.derived, [1, 2]);

    // Neither is connected: the method's own error, not "wrong credential".
    method.absent = vec![1, 2];
    method.derived.clear();
    match parsed.unlock(&mut method) {
        Err(Error::Method(MethodError::NotEnrolledHere(detail))) => assert_eq!(detail, "device 2"),
        other => panic!("expected NotEnrolledHere, got {other:?}"),
    }
    assert_eq!(method.derived, [1, 2]);
}

#[test]
fn a_skipped_slot_does_not_hide_a_wrong_credential() {
    let mut method = DeviceSlots {
        next: 0,
        absent: vec![],
        derived: vec![],
    };
    let mut keyring = Keyring::create(&mut OsRandom, &mut method).unwrap();
    keyring.add_slot(&mut OsRandom, &mut method).unwrap();
    // Slot 2's device is connected but produces another key (a different hmac
    // output); slot 1's device is absent.
    let mut file = keyring.file.clone();
    file.slots[1].wrapped[0] ^= 1;
    let parsed = Keyring::parse(&file.to_bytes()).unwrap();
    method.absent = vec![1];
    assert!(matches!(
        parsed.unlock(&mut method),
        Err(Error::UnlockFailed)
    ));
}
