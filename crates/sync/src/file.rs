//! The files a device writes to the storage: signed, padded, then sealed under the sync
//! keyring.
//!
//! The storage is untrusted. It sees only sealed files of a few fixed sizes under random
//! names; it cannot read them, and it cannot change, forge or reorder one undetected:
//! - sealing (the vault's XChaCha20-Poly1305 under the sync key) means only a device
//!   holding the sync key can write a file that opens;
//! - inside, every file names its sync group, key epoch, device, the device's public
//!   key, a counter that grows by one with each file the device writes, and the hash of
//!   the device's previous file, and is signed with the device's Ed25519 key, so even a
//!   device holding the sync key cannot write in another device's name, and a device's
//!   files form one chain;
//! - the plaintext is padded with zeros so that the sealed file is exactly one of the
//!   sizes in [`BUCKETS`]; the storage learns roughly how much changed, not what.
//!
//! What the storage can still do is withhold or replay files. Readers keep, per device,
//! the counter and hash of the last file they applied (`state`), so a replayed file is
//! recognised as old and a device whose files go back is reported (`round`).
//!
//! Layout of the plaintext (integers big-endian):
//!
//! | bytes | field |
//! |---|---|
//! | 8 | magic `NLSYNCF1` |
//! | 1 | kind: 1 change, 2 snapshot |
//! | 4 | key epoch (1 until key rotation exists) |
//! | 16 | sync group: the sync keyring's id |
//! | 16 | device id |
//! | 32 | device's Ed25519 public key |
//! | 8 | counter, from 1 |
//! | 32 | SHA-256 of the device's previous file (zeros before the first) |
//! | 4 | payload length *n* |
//! | *n* | payload (`payload`: JSON) |
//! | 64 | Ed25519 signature over [`SIGN_DOMAIN`] and every byte above |
//! | rest | zeros up to the bucket size |
//!
//! The hash that the next file names is SHA-256 over the plaintext up to and including
//! the signature.

// This module reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

use std::fmt;

use package::key::{PublicKey, SIGNATURE_LEN, SigningKey};
use sha2::{Digest, Sha256};
use vault::{KeyringId, Random, UnlockedKeyring, Zeroizing};

use crate::id::DeviceId;

/// The plaintext's first bytes.
pub const MAGIC: [u8; 8] = *b"NLSYNCF1";
/// The domain of the device's signature: a signature over anything else cannot be
/// passed off as one over a sync file. Frozen, like [`SEAL_CONTEXT`]: it spells the
/// browser's earlier working name, and files signed with it must stay readable
/// (ADR 0072).
pub const SIGN_DOMAIN: &[u8] = b"northlight sync file v1\0";
/// The context the vault binds a sealed file to. Frozen (see [`SIGN_DOMAIN`]).
pub const SEAL_CONTEXT: &[u8] = b"northlight sync file v1";
/// The only key epoch so far.
pub const EPOCH: u32 = 1;
/// Length of the fixed fields before the payload.
pub const HEADER_LEN: usize = 8 + 1 + 4 + 16 + 16 + 32 + 8 + 32 + 4;
/// What sealing adds to the plaintext: the vault's header (26 bytes), nonce (24) and
/// tag (16).
pub const SEAL_OVERHEAD: usize = 26 + 24 + 16;
/// The sizes a sealed file may have: 1 KiB, 2 KiB, 4 KiB, ... 16 MiB.
#[expect(
    clippy::indexing_slicing,
    reason = "constant evaluation: an index out of bounds fails the build, never a run"
)]
pub const BUCKETS: [usize; 15] = {
    let mut out = [0usize; 15];
    let mut i = 0;
    while i < 15 {
        out[i] = 1024 << i;
        i += 1;
    }
    out
};
/// The largest sealed file.
#[expect(
    clippy::indexing_slicing,
    reason = "constant evaluation: an index out of bounds fails the build, never a run"
)]
pub const MAX_FILE_BYTES: usize = BUCKETS[BUCKETS.len() - 1];
/// The largest payload that fits in [`MAX_FILE_BYTES`].
pub const MAX_PAYLOAD_BYTES: usize = MAX_FILE_BYTES - SEAL_OVERHEAD - HEADER_LEN - SIGNATURE_LEN;

/// What a file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileKind {
    /// Changes since the device's previous file.
    Change,
    /// All of the device's own records, replacing its earlier files.
    Snapshot,
}

impl FileKind {
    fn to_byte(self) -> u8 {
        match self {
            FileKind::Change => 1,
            FileKind::Snapshot => 2,
        }
    }

    fn from_byte(byte: u8) -> Option<FileKind> {
        match byte {
            1 => Some(FileKind::Change),
            2 => Some(FileKind::Snapshot),
            _ => None,
        }
    }
}

/// The fixed fields of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub kind: FileKind,
    pub epoch: u32,
    pub group: KeyringId,
    pub device: DeviceId,
    pub public: [u8; 32],
    pub counter: u64,
    pub prev: [u8; 32],
}

/// A file that opened and verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub header: Header,
    pub payload: Vec<u8>,
    /// What the device's next file names as its previous one.
    pub hash: [u8; 32],
}

/// Why a file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileError {
    /// Larger than [`MAX_FILE_BYTES`], or a payload that does not fit.
    TooLarge(usize),
    /// Not one of the sizes in [`BUCKETS`].
    Size(usize),
    /// Sealed under another keyring: it belongs to other synced data.
    Foreign,
    /// Does not open under the sync key: damaged or altered.
    Damaged,
    /// Opened, but its contents are not a file of this format.
    Malformed(String),
    /// Names another sync group or key epoch than the keyring it was sealed under.
    WrongGroup,
    /// The device's signature does not verify.
    Signature,
    /// Encrypting failed.
    Seal(String),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileError::TooLarge(len) => {
                write!(f, "the file is {len} bytes, more than {MAX_FILE_BYTES}")
            }
            FileError::Size(len) => write!(f, "the file has an unexpected size ({len} bytes)"),
            FileError::Foreign => f.write_str("the file belongs to other synced data"),
            FileError::Damaged => f.write_str("the file is damaged or was altered"),
            FileError::Malformed(why) => write!(f, "the file is not readable: {why}"),
            FileError::WrongGroup => f.write_str("the file names other synced data"),
            FileError::Signature => f.write_str("the file's signature does not verify"),
            FileError::Seal(why) => write!(f, "cannot seal the file: {why}"),
        }
    }
}

impl std::error::Error for FileError {}

/// The smallest bucket that holds `sealed_len` bytes.
pub fn bucket(sealed_len: usize) -> Option<usize> {
    BUCKETS.into_iter().find(|&b| b >= sealed_len)
}

/// Builds the signed, padded plaintext of a file.
///
/// # Errors
/// [`FileError::TooLarge`] when the payload does not fit the largest bucket, or
/// [`FileError::Malformed`] when `header.public` is not `key`'s public key.
pub fn encode(
    header: &Header,
    payload: &[u8],
    key: &SigningKey,
) -> Result<Zeroizing<Vec<u8>>, FileError> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(FileError::TooLarge(payload.len()));
    }
    if key.public_key().as_bytes() != &header.public {
        return Err(FileError::Malformed(
            "the header names another public key than the signing key's".into(),
        ));
    }
    let signed_len = HEADER_LEN + payload.len();
    let total = bucket(signed_len + SIGNATURE_LEN + SEAL_OVERHEAD)
        .ok_or(FileError::TooLarge(payload.len()))?;
    let mut out = Zeroizing::new(Vec::with_capacity(total - SEAL_OVERHEAD));
    out.extend_from_slice(&MAGIC);
    out.push(header.kind.to_byte());
    out.extend_from_slice(&header.epoch.to_be_bytes());
    out.extend_from_slice(header.group.as_bytes());
    out.extend_from_slice(header.device.as_bytes());
    out.extend_from_slice(&header.public);
    out.extend_from_slice(&header.counter.to_be_bytes());
    out.extend_from_slice(&header.prev);
    let len = u32::try_from(payload.len()).map_err(|_| FileError::TooLarge(payload.len()))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
    let signature = key.sign(SIGN_DOMAIN, &[&out]);
    out.extend_from_slice(&signature);
    out.resize(total - SEAL_OVERHEAD, 0);
    Ok(out)
}

fn malformed(why: &str) -> FileError {
    FileError::Malformed(why.to_string())
}

fn take<const N: usize>(bytes: &[u8], at: &mut usize) -> Result<[u8; N], FileError> {
    let end = at.checked_add(N).ok_or_else(|| malformed("truncated"))?;
    let slice = bytes.get(*at..end).ok_or_else(|| malformed("truncated"))?;
    *at = end;
    let mut out = [0u8; N];
    out.copy_from_slice(slice);
    Ok(out)
}

/// Reads and verifies a file's plaintext.
///
/// # Errors
/// [`FileError::Malformed`] for a wrong magic, kind, length, public key or padding,
/// [`FileError::Signature`] when the signature does not verify.
pub fn decode(plain: &[u8]) -> Result<Opened, FileError> {
    let mut at = 0;
    if take::<8>(plain, &mut at)? != MAGIC {
        return Err(malformed("not a sync file (bad magic)"));
    }
    let [kind] = take::<1>(plain, &mut at)?;
    let kind = FileKind::from_byte(kind).ok_or_else(|| malformed("unknown file kind"))?;
    let epoch = u32::from_be_bytes(take(plain, &mut at)?);
    let group = take::<16>(plain, &mut at)?;
    let group = KeyringId::from_hex(&crate::id::hex(&group))
        .ok_or_else(|| malformed("unreadable group"))?;
    let device = DeviceId::from_bytes(take(plain, &mut at)?);
    let public = take::<32>(plain, &mut at)?;
    let counter = u64::from_be_bytes(take(plain, &mut at)?);
    let prev = take::<32>(plain, &mut at)?;
    let len = u32::from_be_bytes(take(plain, &mut at)?) as usize;
    if counter == 0 {
        return Err(malformed("counters start at 1"));
    }
    let does_not_fit = || malformed("the payload length does not fit the file");
    if len > MAX_PAYLOAD_BYTES || plain.len() - at < len + SIGNATURE_LEN {
        return Err(does_not_fit());
    }
    let payload = plain.get(at..at + len).ok_or_else(does_not_fit)?;
    let signed = plain.get(..at + len).ok_or_else(does_not_fit)?;
    let signature: [u8; SIGNATURE_LEN] = take(plain, &mut { at + len })?;
    let end = at + len + SIGNATURE_LEN;
    let (signed_and_signature, padding) = plain.split_at_checked(end).ok_or_else(does_not_fit)?;
    if padding.iter().any(|&b| b != 0) {
        return Err(malformed("the padding is not zeros"));
    }
    let key = PublicKey::from_bytes(&public)
        .map_err(|e| FileError::Malformed(format!("the device key is unusable: {e}")))?;
    key.verify(SIGN_DOMAIN, &[signed], &signature)
        .map_err(|_| FileError::Signature)?;
    let hash: [u8; 32] = Sha256::digest(signed_and_signature).into();
    Ok(Opened {
        header: Header {
            kind,
            epoch,
            group,
            device,
            public,
            counter,
            prev,
        },
        payload: payload.to_vec(),
        hash,
    })
}

/// Seals a plaintext from [`encode`] under the sync keyring.
///
/// # Errors
/// [`FileError::Seal`] when the vault or the random generator fails.
pub fn seal(
    keyring: &UnlockedKeyring,
    random: &mut dyn Random,
    plain: &[u8],
) -> Result<Vec<u8>, FileError> {
    let sealed = keyring
        .seal(random, SEAL_CONTEXT, plain)
        .map_err(|e| FileError::Seal(e.to_string()))?;
    if BUCKETS.binary_search(&sealed.len()).is_err() {
        // The vault's overhead changed: files would leak their exact size.
        return Err(FileError::Seal(format!(
            "a sealed file has {} bytes, which is not a bucket size",
            sealed.len()
        )));
    }
    Ok(sealed)
}

/// Opens a file read from the storage and verifies it. Sizes are checked before any
/// work, and the header must name the keyring's group and the current epoch.
///
/// # Errors
/// Every [`FileError`] but [`FileError::Seal`].
pub fn open(keyring: &UnlockedKeyring, sealed: &[u8]) -> Result<Opened, FileError> {
    if sealed.len() > MAX_FILE_BYTES {
        return Err(FileError::TooLarge(sealed.len()));
    }
    if BUCKETS.binary_search(&sealed.len()).is_err() {
        return Err(FileError::Size(sealed.len()));
    }
    let plain = keyring.open(SEAL_CONTEXT, sealed).map_err(|e| match e {
        vault::Error::WrongKeyring { .. } => FileError::Foreign,
        vault::Error::Malformed(_) | vault::Error::UnsupportedVersion { .. } => {
            FileError::Malformed("not sealed sync data".into())
        }
        _ => FileError::Damaged,
    })?;
    let opened = decode(&plain)?;
    if opened.header.group != keyring.id() || opened.header.epoch != EPOCH {
        return Err(FileError::WrongGroup);
    }
    Ok(opened)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{keyring, other_keyring};
    use vault::OsRandom;

    fn header(group: KeyringId, key: &SigningKey) -> Header {
        Header {
            kind: FileKind::Change,
            epoch: EPOCH,
            group,
            device: DeviceId::from_bytes([3; 16]),
            public: *key.public_key().as_bytes(),
            counter: 1,
            prev: [0; 32],
        }
    }

    fn key() -> SigningKey {
        SigningKey::from_seed(&[7; 32])
    }

    #[test]
    fn a_sealed_file_opens_and_verifies() {
        let ring = keyring();
        let plain = encode(&header(ring.id(), &key()), b"{\"ops\":[]}", &key()).unwrap();
        let sealed = seal(&ring, &mut OsRandom, &plain).unwrap();
        assert_eq!(sealed.len(), 1024);
        let opened = open(&ring, &sealed).unwrap();
        assert_eq!(opened.payload, b"{\"ops\":[]}");
        assert_eq!(opened.header, header(ring.id(), &key()));
        let expected: [u8; 32] = Sha256::digest(&plain[..HEADER_LEN + 10 + SIGNATURE_LEN]).into();
        assert_eq!(opened.hash, expected);
    }

    #[test]
    fn files_take_the_smallest_bucket_that_fits() {
        let ring = keyring();
        for (len, expected) in [
            (0, 1024),
            (700, 1024),
            (1024 - 66 - 121 - 64, 1024),
            (1024 - 66 - 121 - 63, 2048),
            (5000, 8192),
        ] {
            let payload = vec![b'x'; len];
            let plain = encode(&header(ring.id(), &key()), &payload, &key()).unwrap();
            let sealed = seal(&ring, &mut OsRandom, &plain).unwrap();
            assert_eq!(sealed.len(), expected, "payload of {len} bytes");
        }
    }

    #[test]
    fn a_payload_past_the_largest_bucket_is_refused() {
        let payload = vec![0u8; MAX_PAYLOAD_BYTES + 1];
        assert!(matches!(
            encode(&header(keyring().id(), &key()), &payload, &key()),
            Err(FileError::TooLarge(_))
        ));
    }

    #[test]
    fn a_header_naming_another_key_is_not_signed() {
        let mut h = header(keyring().id(), &key());
        h.public = [9; 32];
        assert!(encode(&h, b"", &key()).is_err());
    }

    #[test]
    fn every_changed_byte_is_detected() {
        let ring = keyring();
        let plain = encode(&header(ring.id(), &key()), b"payload", &key()).unwrap();
        let sealed = seal(&ring, &mut OsRandom, &plain).unwrap();
        for i in (0..sealed.len()).step_by(7) {
            let mut changed = sealed.clone();
            changed[i] ^= 0x01;
            assert!(open(&ring, &changed).is_err(), "byte {i}");
        }
    }

    #[test]
    fn truncated_and_extended_files_are_refused_before_opening() {
        let ring = keyring();
        let plain = encode(&header(ring.id(), &key()), b"payload", &key()).unwrap();
        let sealed = seal(&ring, &mut OsRandom, &plain).unwrap();
        for len in [0, 1, 26, 512, 1023] {
            assert_eq!(open(&ring, &sealed[..len]), Err(FileError::Size(len)));
        }
        let mut longer = sealed.clone();
        longer.push(0);
        assert_eq!(open(&ring, &longer), Err(FileError::Size(1025)));
        let huge = vec![0u8; MAX_FILE_BYTES + 1];
        assert_eq!(
            open(&ring, &huge),
            Err(FileError::TooLarge(MAX_FILE_BYTES + 1))
        );
    }

    #[test]
    fn a_file_of_other_synced_data_is_foreign() {
        let ring = keyring();
        let other = other_keyring();
        let plain = encode(&header(other.id(), &key()), b"x", &key()).unwrap();
        let sealed = seal(&other, &mut OsRandom, &plain).unwrap();
        assert_eq!(open(&ring, &sealed), Err(FileError::Foreign));
    }

    #[test]
    fn a_header_naming_another_group_or_epoch_is_refused() {
        let ring = keyring();
        let mut h = header(other_keyring().id(), &key());
        let sealed = seal(&ring, &mut OsRandom, &encode(&h, b"x", &key()).unwrap()).unwrap();
        assert_eq!(open(&ring, &sealed), Err(FileError::WrongGroup));
        h.group = ring.id();
        h.epoch = 2;
        let sealed = seal(&ring, &mut OsRandom, &encode(&h, b"x", &key()).unwrap()).unwrap();
        assert_eq!(open(&ring, &sealed), Err(FileError::WrongGroup));
    }

    #[test]
    fn a_signature_by_another_key_is_refused() {
        let ring = keyring();
        let mut plain = encode(&header(ring.id(), &key()), b"x", &key()).unwrap();
        // Put another key's public key in place of the signer's.
        let other = SigningKey::from_seed(&[8; 32]);
        plain[45..77].copy_from_slice(other.public_key().as_bytes());
        assert_eq!(decode(&plain), Err(FileError::Signature));
    }

    #[test]
    fn hostile_plaintexts_are_refused() {
        let ring = keyring();
        let good = encode(&header(ring.id(), &key()), b"payload", &key()).unwrap();
        // Truncated anywhere.
        for len in 0..HEADER_LEN + 7 + SIGNATURE_LEN {
            assert!(decode(&good[..len]).is_err(), "len {len}");
        }
        // Bad magic, kind, zero counter, a length past the end, padding not zeros.
        let mut bad = good.to_vec();
        bad[0] = b'X';
        assert!(matches!(decode(&bad), Err(FileError::Malformed(_))));
        let mut bad = good.to_vec();
        bad[8] = 3;
        assert!(matches!(decode(&bad), Err(FileError::Malformed(_))));
        let mut bad = good.to_vec();
        bad[77..85].copy_from_slice(&0u64.to_be_bytes());
        assert!(matches!(decode(&bad), Err(FileError::Malformed(_))));
        let mut bad = good.to_vec();
        bad[117..121].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(decode(&bad), Err(FileError::Malformed(_))));
        let mut bad = good.to_vec();
        let last = bad.len() - 1;
        bad[last] = 1;
        assert!(matches!(decode(&bad), Err(FileError::Malformed(_))));
        // A small-order public key never verifies anything.
        let mut bad = good.to_vec();
        bad[45..77].copy_from_slice(&[0; 32]);
        bad[45] = 1;
        assert!(matches!(decode(&bad), Err(FileError::Malformed(_))));
    }
}
