//! XChaCha20-Poly1305, the cipher the vault uses for everything it seals itself, and
//! ChaCha20-Poly1305 for HPKE (`hpke`), whose suite names that variant.
//!
//! Kept in one place so every caller encrypts in place in buffers it controls (and can
//! zero), and so nonce and tag sizes are defined once. XChaCha20's 192-bit nonce makes
//! random nonces safe, so no counter has to be stored.

pub(crate) mod hpke;
pub(crate) mod lookup;
pub(crate) mod random;
pub(crate) mod secret;

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce, XChaCha20Poly1305, XNonce};

/// Length of an XChaCha20-Poly1305 nonce.
pub(crate) const NONCE_LEN: usize = 24;

/// Length of a Poly1305 tag.
pub(crate) const TAG_LEN: usize = 16;

/// Encryption or authentication failed. Deliberately carries no detail: a wrong key, a
/// wrong AAD and a modified ciphertext are indistinguishable by design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AeadError;

/// Encrypts `buffer` in place and appends the tag.
pub(crate) fn seal(
    key: &[u8; 32],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    buffer: &mut Vec<u8>,
) -> Result<(), AeadError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .encrypt_in_place(&XNonce::from(*nonce), aad, buffer)
        .map_err(|_| AeadError)
}

/// Verifies the tag at the end of `buffer`, then decrypts in place and removes the tag.
/// On failure the buffer holds no plaintext: the tag is checked before decryption.
pub(crate) fn open(
    key: &[u8; 32],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    buffer: &mut Vec<u8>,
) -> Result<(), AeadError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt_in_place(&XNonce::from(*nonce), aad, buffer)
        .map_err(|_| AeadError)
}

/// Encrypts `buffer` in place with ChaCha20-Poly1305 (RFC 8439, 96-bit nonce) and
/// appends the tag. Only for HPKE (`hpke`), whose nonces come from its key schedule and
/// are never reused under one key; everything else uses [`seal`].
pub(crate) fn seal_ietf(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    buffer: &mut Vec<u8>,
) -> Result<(), AeadError> {
    let cipher = ChaCha20Poly1305::new(key.into());
    cipher
        .encrypt_in_place(&Nonce::from(*nonce), aad, buffer)
        .map_err(|_| AeadError)
}

/// Verifies and decrypts what [`seal_ietf`] produced, in place.
pub(crate) fn open_ietf(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    buffer: &mut Vec<u8>,
) -> Result<(), AeadError> {
    let cipher = ChaCha20Poly1305::new(key.into());
    cipher
        .decrypt_in_place(&Nonce::from(*nonce), aad, buffer)
        .map_err(|_| AeadError)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Test vector from draft-irtf-cfrg-xchacha-03, appendix A.3.1 (AEAD_XChaCha20_Poly1305).
    #[test]
    fn matches_the_xchacha20_poly1305_draft_vector() {
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let aad = hex("50515253c0c1c2c3c4c5c6c7");
        let key: [u8; 32] = hex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f")
            .try_into()
            .unwrap();
        let nonce: [u8; 24] = hex("404142434445464748494a4b4c4d4e4f5051525354555657")
            .try_into()
            .unwrap();
        let expected = hex(
            "bd6d179d3e83d43b9576579493c0e939572a1700252bfaccbed2902c21396cbb
             731c7f1b0b4aa6440bf3a82f4eda7e39ae64c6708c54c216cb96b72e1213b452
             2f8c9ba40db5d945b11b69b982c1bb9e3f3fac2bc369488f76b2383565d3fff9
             21f9664c97637da9768812f615c68b13b52e
             c0875924c1c7987947deafd8780acf49",
        );

        let mut buffer = plaintext.to_vec();
        seal(&key, &nonce, &aad, &mut buffer).unwrap();
        assert_eq!(buffer, expected);

        open(&key, &nonce, &aad, &mut buffer).unwrap();
        assert_eq!(buffer, plaintext);
    }

    #[test]
    fn open_refuses_a_different_aad() {
        let key = [7u8; 32];
        let nonce = [9u8; NONCE_LEN];
        let mut buffer = b"secret".to_vec();
        seal(&key, &nonce, b"context a", &mut buffer).unwrap();
        assert_eq!(
            open(&key, &nonce, b"context b", &mut buffer),
            Err(AeadError)
        );
    }
}
