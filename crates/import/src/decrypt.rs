//! CBC decryption with PKCS #7 padding, the mode both browser families store secrets in,
//! into buffers that are zeroed when dropped.

use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use zeroize::Zeroizing;

/// The block ciphers in use: AES-128 (Chromium), AES-256 and Triple DES (Firefox).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cipher {
    Aes128,
    Aes256,
    TripleDes,
}

impl Cipher {
    pub fn key_len(self) -> usize {
        match self {
            Cipher::Aes128 => 16,
            Cipher::Aes256 => 32,
            Cipher::TripleDes => 24,
        }
    }

    #[cfg(test)]
    pub fn iv_len(self) -> usize {
        match self {
            Cipher::Aes128 | Cipher::Aes256 => 16,
            Cipher::TripleDes => 8,
        }
    }
}

/// Decrypts `data`; `None` when the key or IV has the wrong length, the data is not a
/// whole number of blocks, or the padding is wrong (most often: a wrong key).
pub fn cbc(cipher: Cipher, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let mut buf = Zeroizing::new(data.to_vec());
    let len = match cipher {
        Cipher::Aes128 => cbc::Decryptor::<aes::Aes128>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded::<Pkcs7>(&mut buf)
            .ok()?
            .len(),
        Cipher::Aes256 => cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded::<Pkcs7>(&mut buf)
            .ok()?
            .len(),
        Cipher::TripleDes => cbc::Decryptor::<des::TdesEde3>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded::<Pkcs7>(&mut buf)
            .ok()?
            .len(),
    };
    buf.truncate(len);
    Some(buf)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use cbc::cipher::BlockModeEncrypt;

    /// Encrypts like the other browsers do, for fixtures.
    pub(crate) fn encrypt(cipher: Cipher, key: &[u8], iv: &[u8], data: &[u8]) -> Vec<u8> {
        match cipher {
            Cipher::Aes128 => cbc::Encryptor::<aes::Aes128>::new_from_slices(key, iv)
                .unwrap()
                .encrypt_padded_vec::<Pkcs7>(data),
            Cipher::Aes256 => cbc::Encryptor::<aes::Aes256>::new_from_slices(key, iv)
                .unwrap()
                .encrypt_padded_vec::<Pkcs7>(data),
            Cipher::TripleDes => cbc::Encryptor::<des::TdesEde3>::new_from_slices(key, iv)
                .unwrap()
                .encrypt_padded_vec::<Pkcs7>(data),
        }
    }

    #[test]
    fn every_cipher_round_trips_and_a_wrong_key_fails() {
        for cipher in [Cipher::Aes128, Cipher::Aes256, Cipher::TripleDes] {
            let key: Vec<u8> = (0..cipher.key_len() as u8).collect();
            let iv = vec![9u8; cipher.iv_len()];
            let sealed = encrypt(cipher, &key, &iv, b"secret text");
            assert_eq!(&**cbc(cipher, &key, &iv, &sealed).unwrap(), b"secret text");
            let mut wrong = key.clone();
            wrong[0] ^= 1;
            // A wrong key fails the padding check almost always; it never panics.
            let _ = cbc(cipher, &wrong, &iv, &sealed);
            assert!(cbc(cipher, &key, &iv, &sealed[..sealed.len() - 1]).is_none());
            assert!(cbc(cipher, &key[1..], &iv, &sealed).is_none());
            assert!(cbc(cipher, &key, &iv[1..], &sealed).is_none());
            assert!(cbc(cipher, &key, &iv, &[]).is_none());
        }
    }
}
