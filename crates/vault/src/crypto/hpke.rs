//! HPKE (RFC 9180), base mode, single-shot, for one cipher suite:
//! DHKEM(X25519, HKDF-SHA256), HKDF-SHA256 and ChaCha20-Poly1305 (KEM 0x0020, KDF
//! 0x0001, AEAD 0x0003).
//!
//! Only what [`crate::keyring::inbox`] needs: `SealBase` and `OpenBase` with sequence number 0,
//! and `DeriveKeyPair`. No PSK or authenticated modes and no exporter. The ephemeral key
//! is `DeriveKeyPair` over 32 bytes from the injected [`Random`], which RFC 9180 allows
//! for `GenerateKeyPair` and which lets the tests reproduce the RFC's own test vectors
//! (appendix A.2.1) byte for byte.
//!
//! HKDF is written on top of `ring`'s HMAC-SHA256 because HPKE needs the raw output of
//! `Extract` (`psk_id_hash` and `info_hash` enter the key schedule as data), which
//! `ring::hkdf` keeps opaque.

use ring::hmac;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::crypto::random::{Random, array};
use crate::crypto::{self, AeadError};
use crate::error::Error;

/// Length of the encapsulated key (`enc`): an X25519 public key.
pub(crate) const ENC_LEN: usize = 32;

/// Length of an X25519 public key.
pub(crate) const PUBLIC_LEN: usize = 32;

/// Length of the input keying material for [`derive_key_pair`].
pub(crate) const IKM_LEN: usize = 32;

/// `"KEM" || I2OSP(kem_id, 2)`: the KEM's suite id.
const KEM_SUITE: &[u8] = b"KEM\x00\x20";

/// `"HPKE" || I2OSP(kem_id, 2) || I2OSP(kdf_id, 2) || I2OSP(aead_id, 2)`.
const HPKE_SUITE: &[u8] = b"HPKE\x00\x20\x00\x01\x00\x03";

/// RFC 9180 section 5: mode_base.
const MODE_BASE: u8 = 0;

const NK: usize = 32;
const NN: usize = 12;
const NSECRET: usize = 32;

/// HKDF-Extract (RFC 5869) with HMAC-SHA256 over the concatenation of `ikm`.
pub(crate) fn extract(salt: &[u8], ikm: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, salt);
    let mut context = hmac::Context::with_key(&key);
    for part in ikm {
        context.update(part);
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(context.sign().as_ref());
    out
}

/// HKDF-Expand (RFC 5869) with HMAC-SHA256 over the concatenation of `info`, filling
/// `out` (at most 255 blocks; the callers here ask for at most 32 bytes).
pub(crate) fn expand(prk: &[u8; 32], info: &[&[u8]], out: &mut [u8]) {
    let key = hmac::Key::new(hmac::HMAC_SHA256, prk);
    let mut previous = Zeroizing::new([0u8; 32]);
    let mut previous_len = 0;
    for (counter, chunk) in (1u8..=255).zip(out.chunks_mut(32)) {
        let mut context = hmac::Context::with_key(&key);
        context.update(&previous[..previous_len]);
        for part in info {
            context.update(part);
        }
        context.update(&[counter]);
        previous.copy_from_slice(context.sign().as_ref());
        previous_len = 32;
        chunk.copy_from_slice(&previous[..chunk.len()]);
    }
}

/// `LabeledExtract(salt, label, ikm)` under `suite`.
fn labeled_extract(suite: &[u8], salt: &[u8], label: &[u8], ikm: &[u8]) -> Zeroizing<[u8; 32]> {
    extract(salt, &[b"HPKE-v1", suite, label, ikm])
}

/// `LabeledExpand(prk, label, info, out.len())` under `suite`.
fn labeled_expand(suite: &[u8], prk: &[u8; 32], label: &[u8], info: &[u8], out: &mut [u8]) {
    // Every length asked for here is at most 32, so it fits I2OSP(L, 2).
    let length = (out.len() as u16).to_be_bytes();
    expand(prk, &[&length, b"HPKE-v1", suite, label, info], out);
}

/// `DeriveKeyPair(ikm)` for X25519 (RFC 9180 section 7.1.3).
pub(crate) fn derive_key_pair(ikm: &[u8]) -> (StaticSecret, [u8; PUBLIC_LEN]) {
    let dkp_prk = labeled_extract(KEM_SUITE, b"", b"dkp_prk", ikm);
    let mut sk = Zeroizing::new([0u8; 32]);
    labeled_expand(KEM_SUITE, &dkp_prk, b"sk", b"", sk.as_mut());
    let secret = StaticSecret::from(*sk);
    let public = PublicKey::from(&secret).to_bytes();
    (secret, public)
}

/// The DHKEM's `ExtractAndExpand(dh, enc || pkRm)`; refuses an all-zero `dh`, as RFC
/// 9180 section 7.1.4 asks for X25519 (a low-order point was given as a public key).
fn shared_secret(
    secret: &StaticSecret,
    public: &[u8; PUBLIC_LEN],
    enc: &[u8; ENC_LEN],
    recipient: &[u8; PUBLIC_LEN],
) -> Result<Zeroizing<[u8; NSECRET]>, AeadError> {
    let dh = secret.diffie_hellman(&PublicKey::from(*public));
    if !dh.was_contributory() {
        return Err(AeadError);
    }
    let eae_prk = labeled_extract(KEM_SUITE, b"", b"eae_prk", dh.as_bytes());
    let mut kem_context = [0u8; ENC_LEN + PUBLIC_LEN];
    kem_context[..ENC_LEN].copy_from_slice(enc);
    kem_context[ENC_LEN..].copy_from_slice(recipient);
    let mut out = Zeroizing::new([0u8; NSECRET]);
    labeled_expand(
        KEM_SUITE,
        &eae_prk,
        b"shared_secret",
        &kem_context,
        out.as_mut(),
    );
    Ok(out)
}

/// The base mode's key schedule: the AEAD key and base nonce.
fn key_schedule(shared: &[u8; NSECRET], info: &[u8]) -> (Zeroizing<[u8; NK]>, [u8; NN]) {
    let psk_id_hash = labeled_extract(HPKE_SUITE, b"", b"psk_id_hash", b"");
    let info_hash = labeled_extract(HPKE_SUITE, b"", b"info_hash", info);
    let mut context = [0u8; 1 + 32 + 32];
    context[0] = MODE_BASE;
    context[1..33].copy_from_slice(psk_id_hash.as_ref());
    context[33..].copy_from_slice(info_hash.as_ref());
    let secret = labeled_extract(HPKE_SUITE, shared, b"secret", b"");
    let mut key = Zeroizing::new([0u8; NK]);
    labeled_expand(HPKE_SUITE, &secret, b"key", &context, key.as_mut());
    let mut nonce = [0u8; NN];
    labeled_expand(HPKE_SUITE, &secret, b"base_nonce", &context, &mut nonce);
    (key, nonce)
}

/// `SealBase(pkR, info, aad, pt)`: encrypts `buffer` in place for the holder of the
/// private key of `recipient` and returns `enc`.
///
/// # Errors
/// The random generator fails, or `recipient` is a low-order point ([`Error::Encrypt`]).
pub(crate) fn seal(
    random: &mut dyn Random,
    recipient: &[u8; PUBLIC_LEN],
    info: &[u8],
    aad: &[u8],
    buffer: &mut Vec<u8>,
) -> Result<[u8; ENC_LEN], Error> {
    let ikm = Zeroizing::new(array::<IKM_LEN>(random)?);
    let (ephemeral, enc) = derive_key_pair(ikm.as_ref());
    let shared =
        shared_secret(&ephemeral, recipient, &enc, recipient).map_err(|_| Error::Encrypt)?;
    let (key, nonce) = key_schedule(&shared, info);
    crypto::seal_ietf(&key, &nonce, aad, buffer).map_err(|_| Error::Encrypt)?;
    Ok(enc)
}

/// `OpenBase(enc, skR, info, aad, ct)`: verifies and decrypts `buffer` in place.
///
/// # Errors
/// The ciphertext, `enc`, `info` or `aad` differ from what was sealed, or the key is not
/// the recipient's. Indistinguishable by design.
pub(crate) fn open(
    secret: &StaticSecret,
    enc: &[u8; ENC_LEN],
    info: &[u8],
    aad: &[u8],
    buffer: &mut Vec<u8>,
) -> Result<(), AeadError> {
    let recipient = PublicKey::from(secret).to_bytes();
    let shared = shared_secret(secret, enc, enc, &recipient)?;
    let (key, nonce) = key_schedule(&shared, info);
    crypto::open_ietf(&key, &nonce, aad, buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::random::RandomError;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn hex32(s: &str) -> [u8; 32] {
        hex(s).try_into().unwrap()
    }

    /// Hands out fixed bytes, so the ephemeral key is the test vector's.
    struct Fixed(Vec<u8>);

    impl Random for Fixed {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError> {
            if self.0.len() < buf.len() {
                return Err(RandomError("out of fixed bytes".into()));
            }
            let rest = self.0.split_off(buf.len());
            buf.copy_from_slice(&self.0);
            self.0 = rest;
            Ok(())
        }
    }

    // RFC 9180, appendix A.2.1: DHKEM(X25519, HKDF-SHA256), HKDF-SHA256,
    // ChaCha20Poly1305, base mode.
    const INFO: &str = "4f6465206f6e2061204772656369616e2055726e";
    const IKM_E: &str = "909a9b35d3dc4713a5e72a4da274b55d3d3821a37e5d099e74a647db583a904b";
    const PK_E: &str = "1afa08d3dec047a643885163f1180476fa7ddb54c6a8029ea33f95796bf2ac4a";
    const SK_E: &str = "f4ec9b33b792c372c1d2c2063507b684ef925b8c75a42dbcbf57d63ccd381600";
    const IKM_R: &str = "1ac01f181fdf9f352797655161c58b75c656a6cc2716dcb66372da835542e1df";
    const PK_R: &str = "4310ee97d88cc1f088a5576c77ab0cf5c3ac797f3d95139c6c84b5429c59662a";
    const SK_R: &str = "8057991eef8f1f1af18f4a9491d16a1ce333f695d4db8e38da75975c4478e0fb";
    const SHARED: &str = "0bbe78490412b4bbea4812666f7916932b828bba79942424abb65244930d69a7";
    const KEY: &str = "ad2744de8e17f4ebba575b3f5f5a8fa1f69c2a07f6e7500bc60ca6e3e3ec1c91";
    const BASE_NONCE: &str = "5c4d98150661b848853b547f";
    const PT: &str = "4265617574792069732074727574682c20747275746820626561757479";
    const AAD: &str = "436f756e742d30";
    const CT: &str = "1c5250d8034ec2b784ba2cfd69dbdb8af406cfe3ff938e131f0def8c8b60b4db
                      21993c62ce81883d2dd1b51a28";

    #[test]
    fn derives_the_rfc_9180_key_pairs() {
        let (sk_e, pk_e) = derive_key_pair(&hex(IKM_E));
        assert_eq!(sk_e.to_bytes(), hex32(SK_E));
        assert_eq!(pk_e, hex32(PK_E));
        let (sk_r, pk_r) = derive_key_pair(&hex(IKM_R));
        assert_eq!(sk_r.to_bytes(), hex32(SK_R));
        assert_eq!(pk_r, hex32(PK_R));
    }

    #[test]
    fn computes_the_rfc_9180_shared_secret_key_and_nonce() {
        let (sk_e, enc) = derive_key_pair(&hex(IKM_E));
        let pk_r = hex32(PK_R);
        let shared = shared_secret(&sk_e, &pk_r, &enc, &pk_r).unwrap();
        assert_eq!(*shared, hex32(SHARED));
        // The recipient computes the same secret from enc.
        let (sk_r, _) = derive_key_pair(&hex(IKM_R));
        assert_eq!(
            *shared_secret(&sk_r, &enc, &enc, &pk_r).unwrap(),
            hex32(SHARED)
        );
        let (key, nonce) = key_schedule(&shared, &hex(INFO));
        assert_eq!(*key, hex32(KEY));
        assert_eq!(nonce.to_vec(), hex(BASE_NONCE));
    }

    #[test]
    fn seals_and_opens_the_rfc_9180_first_encryption() {
        let mut random = Fixed(hex(IKM_E));
        let mut buffer = hex(PT);
        let enc = seal(
            &mut random,
            &hex32(PK_R),
            &hex(INFO),
            &hex(AAD),
            &mut buffer,
        )
        .unwrap();
        assert_eq!(enc, hex32(PK_E));
        assert_eq!(buffer, hex(CT));

        let (sk_r, _) = derive_key_pair(&hex(IKM_R));
        open(&sk_r, &enc, &hex(INFO), &hex(AAD), &mut buffer).unwrap();
        assert_eq!(buffer, hex(PT));
    }

    #[test]
    fn open_refuses_another_key_info_aad_enc_or_ciphertext() {
        let (sk_r, pk_r) = derive_key_pair(&[7; 32]);
        let mut sealed = b"a login".to_vec();
        let enc = seal(
            &mut crate::crypto::random::OsRandom,
            &pk_r,
            b"info",
            b"aad",
            &mut sealed,
        )
        .unwrap();
        let attempt =
            |secret: &StaticSecret, enc: &[u8; 32], info: &[u8], aad: &[u8], ct: &[u8]| {
                let mut buffer = ct.to_vec();
                open(secret, enc, info, aad, &mut buffer)
            };
        assert!(attempt(&sk_r, &enc, b"info", b"aad", &sealed).is_ok());
        let (other, _) = derive_key_pair(&[8; 32]);
        assert_eq!(
            attempt(&other, &enc, b"info", b"aad", &sealed),
            Err(AeadError)
        );
        assert_eq!(
            attempt(&sk_r, &enc, b"other", b"aad", &sealed),
            Err(AeadError)
        );
        assert_eq!(
            attempt(&sk_r, &enc, b"info", b"other", &sealed),
            Err(AeadError)
        );
        let mut bad_enc = enc;
        bad_enc[0] ^= 1;
        assert_eq!(
            attempt(&sk_r, &bad_enc, b"info", b"aad", &sealed),
            Err(AeadError)
        );
        let mut bad_ct = sealed.clone();
        bad_ct[0] ^= 1;
        assert_eq!(
            attempt(&sk_r, &enc, b"info", b"aad", &bad_ct),
            Err(AeadError)
        );
        assert_eq!(
            attempt(&sk_r, &enc, b"info", b"aad", &sealed[..4]),
            Err(AeadError)
        );
    }

    #[test]
    fn a_low_order_public_key_is_refused() {
        // The all-zero point and the point of order 2 (u = 1) give an all-zero result.
        for point in [[0u8; 32], {
            let mut one = [0u8; 32];
            one[0] = 1;
            one
        }] {
            let mut buffer = b"x".to_vec();
            assert!(matches!(
                seal(
                    &mut crate::crypto::random::OsRandom,
                    &point,
                    b"",
                    b"",
                    &mut buffer
                ),
                Err(Error::Encrypt)
            ));
            let (sk, _) = derive_key_pair(&[1; 32]);
            assert_eq!(open(&sk, &point, b"", b"", &mut buffer), Err(AeadError));
        }
    }

    /// RFC 5869, appendix A.1 (test case 1): the HKDF the labels are built on.
    #[test]
    fn hkdf_matches_rfc_5869_test_case_1() {
        let prk = extract(&hex("000102030405060708090a0b0c"), &[&[0x0b; 22]]);
        assert_eq!(
            prk.to_vec(),
            hex("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5")
        );
        let mut okm = [0u8; 42];
        expand(&prk, &[&hex("f0f1f2f3f4f5f6f7f8f9")], &mut okm);
        assert_eq!(
            okm.to_vec(),
            hex(
                "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
            )
        );
    }
}
