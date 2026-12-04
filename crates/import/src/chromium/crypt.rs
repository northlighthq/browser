//! Chromium's encrypted values on Linux (passwords and cookie values).
//!
//! A value starts with a three-byte tag that says which key encrypted it
//! (`components/os_crypt/async/browser/`):
//! - `v10`: the fixed key Chromium uses when it stores values without a keyring
//!   (`posix_key_provider.cc`: PBKDF2-HMAC-SHA1 of the password `peanuts`). Anyone can
//!   decrypt these; this is the one fixed key the importer knows, and it is used only for
//!   values that carry this tag.
//! - `v11`: a key derived from a random secret Chromium keeps in the system keyring
//!   (`freedesktop_secret_key_provider.cc`), which the importer asks the keyring for
//!   (`keyring`), only when a value needs it.
//! - `v12`: a key from the XDG secret portal (Flatpak installations,
//!   `secret_portal_key_provider.cc`), which the importer cannot ask for.
//!
//! Both known keys are AES-128 in CBC mode with an IV of sixteen spaces, derived with
//! one iteration of PBKDF2-HMAC-SHA1 and the salt `saltysalt`. A value without a tag was
//! stored unencrypted by Chromium versions before encryption existed.

use crate::Error;
use crate::decrypt::{self, Cipher};
use std::cell::OnceCell;
use std::num::NonZeroU32;
use zeroize::Zeroizing;

const SALT: &[u8] = b"saltysalt";
const IV: [u8; 16] = [b' '; 16];
/// Chromium's documented key for values stored without a keyring (`v10`).
const NO_KEYRING_PASSWORD: &[u8] = b"peanuts";

/// Where the keyring secret comes from: the system keyring in the browser, a fixed
/// secret in tests.
pub trait KeySource {
    /// The secret Chromium keeps in the keyring for this browser.
    ///
    /// # Errors
    /// The keyring is unavailable, locked and not unlocked, or holds no such secret.
    fn keyring_secret(&self) -> Result<Zeroizing<Vec<u8>>, Error>;
}

/// Why a value could not be decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The key for this value cannot be had; no other value with the same tag will
    /// decrypt either.
    Key(Error),
    /// This value does not decrypt with its key (damaged, or written with another key).
    Value,
}

fn derive(password: &[u8]) -> Zeroizing<[u8; 16]> {
    let mut key = Zeroizing::new([0u8; 16]);
    // One iteration, as Chromium derives it; the constant is non-zero.
    let iterations = NonZeroU32::MIN;
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA1,
        iterations,
        SALT,
        password,
        &mut *key,
    );
    key
}

/// Decrypts the values of one profile, asking `keys` for the keyring secret at most
/// once and only when a `v11` value comes up.
pub struct Decryptor<'a> {
    keys: &'a dyn KeySource,
    v10: Zeroizing<[u8; 16]>,
    v11: OnceCell<Result<Zeroizing<[u8; 16]>, Error>>,
}

impl<'a> Decryptor<'a> {
    pub fn new(keys: &'a dyn KeySource) -> Self {
        Decryptor {
            keys,
            v10: derive(NO_KEYRING_PASSWORD),
            v11: OnceCell::new(),
        }
    }

    /// Whether the keyring was asked (successfully or not).
    pub fn asked_keyring(&self) -> bool {
        self.v11.get().is_some()
    }

    /// The plaintext of `value`.
    pub fn decrypt(&self, value: &[u8]) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let (tag, data) = value.split_at(value.len().min(3));
        let key: &[u8; 16] = match tag {
            b"v10" => &self.v10,
            b"v11" => match self
                .v11
                .get_or_init(|| self.keys.keyring_secret().map(|secret| derive(&secret)))
            {
                Ok(key) => key,
                Err(e) => return Err(Failure::Key(e.clone())),
            },
            b"v12" => {
                return Err(Failure::Key(Error(
                    "these values are protected by a key from the desktop's secret portal \
                     (Flatpak installations), which the importer cannot ask for yet"
                        .into(),
                )));
            }
            _ if value.len() >= 3
                && value[0] == b'v'
                && value[1..3].iter().all(u8::is_ascii_digit) =>
            {
                return Err(Failure::Key(Error(
                    "these values are encrypted in a format the importer does not know".into(),
                )));
            }
            // Stored before Chromium encrypted values.
            _ => return Ok(Zeroizing::new(value.to_vec())),
        };
        decrypt::cbc(Cipher::Aes128, key, &IV, data).ok_or(Failure::Value)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::decrypt::tests::encrypt;
    use std::cell::Cell;

    /// A keyring holding `secret`, counting how often it is asked.
    pub(crate) struct FakeKeyring {
        pub(crate) secret: Option<&'static [u8]>,
        pub(crate) asked: Cell<u32>,
    }

    impl FakeKeyring {
        pub(crate) fn holding(secret: &'static [u8]) -> Self {
            FakeKeyring {
                secret: Some(secret),
                asked: Cell::new(0),
            }
        }
    }

    impl KeySource for FakeKeyring {
        fn keyring_secret(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
            self.asked.set(self.asked.get() + 1);
            self.secret
                .map(|s| Zeroizing::new(s.to_vec()))
                .ok_or_else(|| Error("no key in the keyring".into()))
        }
    }

    /// Encrypts `plain` as Chromium does with `tag` and the key from `password`.
    pub(crate) fn seal(tag: &[u8], password: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend(encrypt(Cipher::Aes128, &*derive(password), &IV, plain));
        out
    }

    #[test]
    fn the_v10_key_is_chromiums_documented_one() {
        // PBKDF2-HMAC-SHA1("peanuts", "saltysalt", 1, 16), as published in Chromium's
        // os_crypt sources and every independent importer.
        assert_eq!(
            *derive(b"peanuts"),
            [
                0xfd, 0x62, 0x1f, 0xe5, 0xa2, 0xb4, 0x02, 0x53, 0x9d, 0xfa, 0x14, 0x7c, 0xa9, 0x27,
                0x27, 0x78
            ]
        );
    }

    #[test]
    fn v10_values_decrypt_without_asking_the_keyring() {
        let keyring = FakeKeyring::holding(b"unused");
        let d = Decryptor::new(&keyring);
        let plain = d.decrypt(&seal(b"v10", b"peanuts", b"hunter2")).unwrap();
        assert_eq!(&**plain, b"hunter2");
        assert_eq!(keyring.asked.get(), 0);
        assert!(!d.asked_keyring());
    }

    #[test]
    fn v11_values_ask_the_keyring_once() {
        let keyring = FakeKeyring::holding(b"random-secret");
        let d = Decryptor::new(&keyring);
        for _ in 0..3 {
            let plain = d.decrypt(&seal(b"v11", b"random-secret", b"pw")).unwrap();
            assert_eq!(&**plain, b"pw");
        }
        assert_eq!(keyring.asked.get(), 1);
        // A v11 value under another secret does not decrypt; peanuts is never tried.
        assert_eq!(
            d.decrypt(&seal(b"v11", b"peanuts", b"pw")),
            Err(Failure::Value)
        );
    }

    #[test]
    fn a_missing_keyring_secret_fails_every_v11_value_after_one_question() {
        let keyring = FakeKeyring {
            secret: None,
            asked: Cell::new(0),
        };
        let d = Decryptor::new(&keyring);
        for _ in 0..2 {
            assert!(matches!(
                d.decrypt(&seal(b"v11", b"x", b"pw")),
                Err(Failure::Key(_))
            ));
        }
        assert_eq!(keyring.asked.get(), 1);
    }

    #[test]
    fn unknown_and_portal_tags_are_refused_and_untagged_values_are_plain() {
        let keyring = FakeKeyring::holding(b"s");
        let d = Decryptor::new(&keyring);
        assert!(matches!(
            d.decrypt(b"v12abcdefabcdefabcdef"),
            Err(Failure::Key(_))
        ));
        assert!(matches!(
            d.decrypt(b"v99abcdefabcdefabcdef"),
            Err(Failure::Key(_))
        ));
        assert_eq!(&**d.decrypt(b"legacy").unwrap(), b"legacy");
        assert_eq!(&**d.decrypt(b"").unwrap(), b"");
        // Damaged ciphertext.
        assert_eq!(d.decrypt(b"v10short"), Err(Failure::Value));
        let mut sealed = seal(b"v10", b"peanuts", b"some longer value here");
        sealed.truncate(sealed.len() - 3);
        assert_eq!(d.decrypt(&sealed), Err(Failure::Value));
        assert_eq!(keyring.asked.get(), 0);
    }
}
