//! Golden test: fixtures written by an independent implementation of the format
//! (`fixtures/make_golden.py`: reference Argon2 and libsodium) must be read exactly.

use vault::{Error, Keyring, KeyringId, MethodKind, Password, SlotId, Zeroizing};

const KEYRING: &[u8] = include_bytes!("fixtures/password-v1.keyring");
const SEALED: &[u8] = include_bytes!("fixtures/sealed-v1.bin");

/// Raw UTF-8, including non-ASCII characters, as password algorithm 1 specifies.
const PASSPHRASE: &str = "correct horse battery staple été";

fn password(passphrase: &str) -> Password {
    Password::new(Zeroizing::new(passphrase.to_owned()))
}

#[test]
fn reads_the_fields_of_the_independently_written_file() {
    let keyring = Keyring::parse(KEYRING).unwrap();
    assert_eq!(
        keyring.id(),
        KeyringId::from_hex("000102030405060708090a0b0c0d0e0f").unwrap()
    );
    assert_eq!(keyring.generation(), 5);
    let slots = keyring.slots();
    assert_eq!(slots.len(), 1);
    assert_eq!(
        slots[0].id,
        SlotId::from_hex("101112131415161718191a1b1c1d1e1f").unwrap()
    );
    assert_eq!(slots[0].method, MethodKind::PASSWORD);
}

#[test]
fn unlocks_the_independently_written_file_and_opens_its_blob() {
    let keyring = Keyring::parse(KEYRING).unwrap();
    let unlocked = keyring.unlock(&mut password(PASSPHRASE)).unwrap();
    // Re-serialization is byte-identical: the parser is canonical and the writer
    // follows the same layout as the independent implementation.
    assert_eq!(unlocked.to_bytes(), KEYRING);
    let plaintext = unlocked.open(b"golden context", SEALED).unwrap();
    assert_eq!(
        plaintext.as_slice(),
        b"sealed by an independent implementation"
    );
}

#[test]
fn the_golden_file_refuses_a_normalized_or_wrong_passphrase() {
    let keyring = Keyring::parse(KEYRING).unwrap();
    // "été" in decomposed form (NFD): this slot uses password algorithm 1, which does
    // not normalize, so it is a different passphrase.
    let decomposed = "correct horse battery staple e\u{301}te\u{301}";
    assert!(matches!(
        keyring.unlock(&mut password(decomposed)),
        Err(Error::UnlockFailed)
    ));
    assert!(matches!(
        keyring.unlock(&mut password("correct horse battery staple")),
        Err(Error::UnlockFailed)
    ));
}

/// Written by the same independent implementation with password algorithm 2: Argon2id
/// over the passphrase in Unicode Normalization Form C, normalized by Python's
/// `unicodedata`.
const NFC_KEYRING: &[u8] = include_bytes!("fixtures/password-nfc-v1.keyring");

#[test]
fn the_nfc_golden_file_opens_with_composed_and_decomposed_passphrases() {
    let keyring = Keyring::parse(NFC_KEYRING).unwrap();
    assert_eq!(
        keyring.id(),
        KeyringId::from_hex("0102030405060708090a0b0c0d0e0f10").unwrap()
    );
    for passphrase in [
        "correct horse battery staple \u{e9}t\u{e9}",
        "correct horse battery staple e\u{301}te\u{301}",
        "correct horse battery staple e\u{301}t\u{e9}",
    ] {
        let unlocked = keyring.unlock(&mut password(passphrase)).unwrap();
        assert_eq!(unlocked.to_bytes(), NFC_KEYRING, "{passphrase:?}");
    }
    assert!(matches!(
        keyring.unlock(&mut password("correct horse battery staple ete")),
        Err(Error::UnlockFailed)
    ));
}
