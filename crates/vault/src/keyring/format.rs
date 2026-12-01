//! Version 1 of the keyring file and sealed-data formats.
//!
//! The layout is specified in `docs/adr/0008-vault.md`. Parsing is strict so that every
//! accepted file has exactly one byte representation: exact lengths, no trailing bytes,
//! bounded counts and length prefixes, unique slot ids, known version. That matters
//! because the file's authentication tag is checked over the re-serialized header, and
//! because a lenient parser is where hostile files find room.

use crate::crypto::secret::MASTER_LEN;
use crate::crypto::{NONCE_LEN, TAG_LEN};
use crate::error::Error;
use crate::id::{KeyringId, SlotId};
use crate::methods::MethodKind;

/// Magic bytes at the start of every keyring file.
pub(crate) const MAGIC: [u8; 8] = *b"VAULTKR\0";

/// Magic bytes at the start of every sealed blob.
pub(crate) const SEAL_MAGIC: [u8; 8] = *b"VAULTSL\0";

/// The only format version this build reads and writes.
pub(crate) const VERSION: u16 = 1;

/// Maximum number of key slots per keyring. Bounds the file size and the work a hostile
/// file can cause; sixteen is far more than a user needs (a few methods and a recovery
/// code).
pub const MAX_SLOTS: usize = 16;

/// Maximum length of a slot's method parameters. Large enough for a FIDO2 credential id
/// and relying-party name, small enough to keep files tiny.
pub const MAX_PARAMS_LEN: usize = 1024;

/// Length of a wrapped master secret: ciphertext plus tag.
pub(crate) const WRAPPED_LEN: usize = MASTER_LEN + TAG_LEN;

/// magic, version, keyring id, generation, slot count.
const FILE_HEADER_LEN: usize = 8 + 2 + KeyringId::LEN + 8 + 2;

/// slot id, method, params length, (params), nonce, wrapped secret.
const SLOT_FIXED_LEN: usize = SlotId::LEN + 2 + 2 + NONCE_LEN + WRAPPED_LEN;

/// Header nonce and tag at the end of the file.
const TRAILER_LEN: usize = NONCE_LEN + TAG_LEN;

/// Largest valid keyring file. Stores refuse to read anything bigger.
pub const MAX_FILE_LEN: usize =
    FILE_HEADER_LEN + MAX_SLOTS * (SLOT_FIXED_LEN + MAX_PARAMS_LEN) + TRAILER_LEN;

/// magic, version, keyring id: the authenticated header of a sealed blob.
pub(crate) const SEAL_HEADER_LEN: usize = 8 + 2 + KeyringId::LEN;

/// One key slot as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    pub(crate) id: SlotId,
    pub(crate) method: MethodKind,
    pub(crate) params: Vec<u8>,
    pub(crate) nonce: [u8; NONCE_LEN],
    pub(crate) wrapped: [u8; WRAPPED_LEN],
}

/// A parsed keyring file. Holds no secrets: the master secret inside is wrapped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyringFile {
    pub(crate) id: KeyringId,
    pub(crate) generation: u64,
    pub(crate) slots: Vec<Slot>,
    pub(crate) header_nonce: [u8; NONCE_LEN],
    pub(crate) header_tag: [u8; TAG_LEN],
}

impl KeyringFile {
    /// Parses a keyring file without any key: structure only.
    ///
    /// # Errors
    /// [`Error::Malformed`] for any structural problem, [`Error::UnsupportedVersion`]
    /// for a version other than 1.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_FILE_LEN {
            return Err(Error::Malformed(format!(
                "keyring file is {} bytes, more than the maximum {MAX_FILE_LEN}",
                bytes.len()
            )));
        }
        let mut reader = Reader::new(bytes);
        if reader.array::<8>("magic")? != MAGIC {
            return Err(Error::Malformed("not a keyring file (bad magic)".into()));
        }
        let version = reader.u16("version")?;
        if version != VERSION {
            return Err(Error::UnsupportedVersion {
                what: "keyring file",
                version,
            });
        }
        let id = KeyringId::from_bytes(reader.array("keyring id")?);
        let generation = reader.u64("generation")?;
        let slot_count = usize::from(reader.u16("slot count")?);
        if slot_count == 0 || slot_count > MAX_SLOTS {
            return Err(Error::Malformed(format!(
                "slot count {slot_count} is outside 1..={MAX_SLOTS}"
            )));
        }
        let mut slots: Vec<Slot> = Vec::with_capacity(slot_count);
        for index in 0..slot_count {
            let slot_id = SlotId::from_bytes(reader.array("slot id")?);
            if slots.iter().any(|slot| slot.id == slot_id) {
                return Err(Error::Malformed(format!(
                    "slot {index} repeats slot id {slot_id}"
                )));
            }
            let method = MethodKind::from_raw(reader.u16("slot method")?)
                .ok_or_else(|| Error::Malformed(format!("slot {index} has method 0")))?;
            let params_len = usize::from(reader.u16("slot parameters length")?);
            if params_len == 0 || params_len > MAX_PARAMS_LEN {
                return Err(Error::Malformed(format!(
                    "slot {index} parameters length {params_len} is outside 1..={MAX_PARAMS_LEN}"
                )));
            }
            let params = reader.take(params_len, "slot parameters")?.to_vec();
            let nonce = reader.array("slot nonce")?;
            let wrapped = reader.array("wrapped key")?;
            slots.push(Slot {
                id: slot_id,
                method,
                params,
                nonce,
                wrapped,
            });
        }
        let header_nonce = reader.array("header nonce")?;
        let header_tag = reader.array("header tag")?;
        reader.finish()?;
        Ok(Self {
            id,
            generation,
            slots,
            header_nonce,
            header_tag,
        })
    }

    /// Every byte the header tag authenticates: the whole file up to the header nonce.
    pub(crate) fn authenticated_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAX_FILE_LEN);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(self.id.as_bytes());
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&slot_len_prefix(self.slots.len()));
        for slot in &self.slots {
            out.extend_from_slice(slot.id.as_bytes());
            out.extend_from_slice(&slot.method.raw().to_le_bytes());
            out.extend_from_slice(&slot_len_prefix(slot.params.len()));
            out.extend_from_slice(&slot.params);
            out.extend_from_slice(&slot.nonce);
            out.extend_from_slice(&slot.wrapped);
        }
        out
    }

    /// The complete file.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.authenticated_bytes();
        out.extend_from_slice(&self.header_nonce);
        out.extend_from_slice(&self.header_tag);
        out
    }
}

/// Encodes a count or length that the caller has already bounded (slots by
/// [`MAX_SLOTS`], parameters by [`MAX_PARAMS_LEN`]); both fit in a `u16`.
fn slot_len_prefix(len: usize) -> [u8; 2] {
    debug_assert!(len <= MAX_PARAMS_LEN.max(MAX_SLOTS));
    (len as u16).to_le_bytes()
}

/// The AAD a slot's wrapped secret is bound to: the file's magic, version and keyring
/// id, and the slot's id, method and parameters. Moving a slot to another keyring or
/// changing its parameters makes the unwrap fail.
pub(crate) fn slot_aad(
    keyring: &KeyringId,
    slot: &SlotId,
    method: MethodKind,
    params: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + 2 + 16 + 16 + 2 + 2 + params.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(keyring.as_bytes());
    out.extend_from_slice(slot.as_bytes());
    out.extend_from_slice(&method.raw().to_le_bytes());
    out.extend_from_slice(&slot_len_prefix(params.len()));
    out.extend_from_slice(params);
    out
}

/// The fixed header of a sealed blob for `keyring`.
pub(crate) fn seal_header(keyring: &KeyringId) -> [u8; SEAL_HEADER_LEN] {
    let mut out = [0u8; SEAL_HEADER_LEN];
    out[..8].copy_from_slice(&SEAL_MAGIC);
    out[8..10].copy_from_slice(&VERSION.to_le_bytes());
    out[10..].copy_from_slice(keyring.as_bytes());
    out
}

/// A parsed sealed blob, borrowing from the input.
pub(crate) struct SealedBlob<'a> {
    pub(crate) header: &'a [u8],
    pub(crate) keyring: KeyringId,
    pub(crate) nonce: [u8; NONCE_LEN],
    pub(crate) ciphertext: &'a [u8],
}

impl<'a> SealedBlob<'a> {
    /// Parses the structure of a sealed blob.
    ///
    /// # Errors
    /// [`Error::Malformed`] if it is too short or has the wrong magic,
    /// [`Error::UnsupportedVersion`] for a version other than 1.
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes);
        if reader.array::<8>("sealed data magic")? != SEAL_MAGIC {
            return Err(Error::Malformed("not sealed vault data (bad magic)".into()));
        }
        let version = reader.u16("sealed data version")?;
        if version != VERSION {
            return Err(Error::UnsupportedVersion {
                what: "sealed data",
                version,
            });
        }
        let keyring = KeyringId::from_bytes(reader.array("sealed data keyring id")?);
        let nonce = reader.array("sealed data nonce")?;
        let ciphertext = reader.rest();
        if ciphertext.len() < TAG_LEN {
            return Err(Error::Malformed(format!(
                "sealed data is truncated: {} bytes after the nonce, at least {TAG_LEN} needed",
                ciphertext.len()
            )));
        }
        Ok(Self {
            header: &bytes[..SEAL_HEADER_LEN],
            keyring,
            nonce,
            ciphertext,
        })
    }
}

/// Bounds-checked cursor over untrusted bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], Error> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| {
                Error::Malformed(format!("truncated at {field} (offset {})", self.pos))
            })?;
        let out = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn array<const N: usize>(&mut self, field: &str) -> Result<[u8; N], Error> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N, field)?);
        Ok(out)
    }

    fn u16(&mut self, field: &str) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(self.array(field)?))
    }

    fn u64(&mut self, field: &str) -> Result<u64, Error> {
        Ok(u64::from_le_bytes(self.array(field)?))
    }

    fn rest(&mut self) -> &'a [u8] {
        let out = &self.bytes[self.pos..];
        self.pos = self.bytes.len();
        out
    }

    fn finish(&self) -> Result<(), Error> {
        let extra = self.bytes.len() - self.pos;
        if extra != 0 {
            return Err(Error::Malformed(format!(
                "{extra} trailing bytes after the end of the keyring file"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A structurally valid file with two slots, built field by field from the format
    /// description rather than by the serializer.
    fn handmade_file() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"VAULTKR\0");
        out.extend_from_slice(&[1, 0]);
        out.extend_from_slice(&[0x11; 16]);
        out.extend_from_slice(&[7, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&[2, 0]);
        for (id, params) in [(0x21u8, &[1u8, 2, 3][..]), (0x22, &[9][..])] {
            out.extend_from_slice(&[id; 16]);
            out.extend_from_slice(&[1, 0]);
            out.extend_from_slice(&[params.len() as u8, 0]);
            out.extend_from_slice(params);
            out.extend_from_slice(&[0x33; 24]);
            out.extend_from_slice(&[0x44; 80]);
        }
        out.extend_from_slice(&[0x55; 24]);
        out.extend_from_slice(&[0x66; 16]);
        out
    }

    fn malformed(bytes: &[u8]) -> String {
        match KeyringFile::parse(bytes) {
            Err(Error::Malformed(detail)) => detail,
            other => panic!("expected Malformed, got {other:?}"),
        }
    }

    #[test]
    fn parses_a_handmade_file_field_by_field() {
        let bytes = handmade_file();
        let file = KeyringFile::parse(&bytes).unwrap();
        assert_eq!(file.id, KeyringId::from_bytes([0x11; 16]));
        assert_eq!(file.generation, 7);
        assert_eq!(file.slots.len(), 2);
        assert_eq!(file.slots[0].id, SlotId::from_bytes([0x21; 16]));
        assert_eq!(file.slots[0].method, MethodKind::PASSWORD);
        assert_eq!(file.slots[0].params, vec![1, 2, 3]);
        assert_eq!(file.slots[1].params, vec![9]);
        assert_eq!(file.slots[1].nonce, [0x33; 24]);
        assert_eq!(file.slots[1].wrapped, [0x44; 80]);
        assert_eq!(file.header_nonce, [0x55; 24]);
        assert_eq!(file.header_tag, [0x66; 16]);
        assert_eq!(file.to_bytes(), bytes);
    }

    #[test]
    fn refuses_every_truncation() {
        let bytes = handmade_file();
        for len in 0..bytes.len() {
            malformed(&bytes[..len]);
        }
    }

    #[test]
    fn refuses_trailing_bytes() {
        let mut bytes = handmade_file();
        bytes.push(0);
        assert!(malformed(&bytes).contains("trailing"));
    }

    #[test]
    fn refuses_a_wrong_magic() {
        let mut bytes = handmade_file();
        bytes[0] = b'v';
        assert!(malformed(&bytes).contains("magic"));
    }

    #[test]
    fn refuses_every_other_version() {
        for version in [0u16, 2, 0x0100, u16::MAX] {
            let mut bytes = handmade_file();
            bytes[8..10].copy_from_slice(&version.to_le_bytes());
            match KeyringFile::parse(&bytes) {
                Err(Error::UnsupportedVersion { version: found, .. }) => {
                    assert_eq!(found, version)
                }
                other => panic!("version {version}: expected UnsupportedVersion, got {other:?}"),
            }
        }
    }

    #[test]
    fn refuses_zero_slots_and_more_than_the_maximum() {
        for count in [0u16, MAX_SLOTS as u16 + 1, u16::MAX] {
            let mut bytes = handmade_file();
            bytes[34..36].copy_from_slice(&count.to_le_bytes());
            assert!(malformed(&bytes).contains("slot count"), "count {count}");
        }
    }

    #[test]
    fn refuses_a_repeated_slot_id() {
        let mut bytes = handmade_file();
        let second_slot = 36 + 16 + 2 + 2 + 3 + 24 + 80;
        bytes[second_slot..second_slot + 16].copy_from_slice(&[0x21; 16]);
        assert!(malformed(&bytes).contains("repeats"));
    }

    #[test]
    fn refuses_method_zero() {
        let mut bytes = handmade_file();
        bytes[52..54].copy_from_slice(&[0, 0]);
        assert!(malformed(&bytes).contains("method 0"));
    }

    #[test]
    fn refuses_empty_and_oversized_parameters() {
        for len in [0u16, MAX_PARAMS_LEN as u16 + 1, u16::MAX] {
            let mut bytes = handmade_file();
            bytes[54..56].copy_from_slice(&len.to_le_bytes());
            assert!(malformed(&bytes).contains("parameters"), "len {len}");
        }
    }

    #[test]
    fn a_parameters_length_beyond_the_data_is_truncation_not_a_panic() {
        let mut bytes = handmade_file();
        bytes[54..56].copy_from_slice(&(MAX_PARAMS_LEN as u16).to_le_bytes());
        assert!(malformed(&bytes).contains("truncated"));
    }

    #[test]
    fn refuses_files_above_the_maximum_size_before_parsing() {
        let bytes = vec![0u8; MAX_FILE_LEN + 1];
        assert!(malformed(&bytes).contains("maximum"));
    }

    #[test]
    fn the_largest_valid_file_is_accepted() {
        let mut out = Vec::new();
        out.extend_from_slice(b"VAULTKR\0");
        out.extend_from_slice(&[1, 0]);
        out.extend_from_slice(&[0; 16]);
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&(MAX_SLOTS as u16).to_le_bytes());
        for i in 0..MAX_SLOTS {
            out.extend_from_slice(&[i as u8; 16]);
            out.extend_from_slice(&[1, 0]);
            out.extend_from_slice(&(MAX_PARAMS_LEN as u16).to_le_bytes());
            out.extend_from_slice(&[0; MAX_PARAMS_LEN]);
            out.extend_from_slice(&[0; 24 + 80]);
        }
        out.extend_from_slice(&[0; 40]);
        assert_eq!(out.len(), MAX_FILE_LEN);
        assert_eq!(KeyringFile::parse(&out).unwrap().slots.len(), MAX_SLOTS);
    }

    #[test]
    fn sealed_blob_refuses_short_input_bad_magic_and_other_versions() {
        let mut blob = Vec::new();
        blob.extend_from_slice(b"VAULTSL\0");
        blob.extend_from_slice(&[1, 0]);
        blob.extend_from_slice(&[0x11; 16]);
        blob.extend_from_slice(&[0x22; 24]);
        blob.extend_from_slice(&[0x33; 16]);
        let parsed = SealedBlob::parse(&blob).unwrap();
        assert_eq!(parsed.keyring, KeyringId::from_bytes([0x11; 16]));
        assert_eq!(parsed.nonce, [0x22; 24]);
        assert_eq!(parsed.ciphertext, &[0x33; 16]);
        assert_eq!(parsed.header, &blob[..26]);

        for len in 0..blob.len() {
            assert!(
                matches!(SealedBlob::parse(&blob[..len]), Err(Error::Malformed(_))),
                "len {len}"
            );
        }
        let mut bad_magic = blob.clone();
        bad_magic[6] = b'R';
        assert!(matches!(
            SealedBlob::parse(&bad_magic),
            Err(Error::Malformed(_))
        ));
        let mut bad_version = blob.clone();
        bad_version[8] = 2;
        assert!(matches!(
            SealedBlob::parse(&bad_version),
            Err(Error::UnsupportedVersion { version: 2, .. })
        ));
    }
}
