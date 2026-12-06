//! Identifiers of devices, and the hex spelling every identifier here uses.

use std::fmt;

use vault::Random;

/// A device that writes to the synced data: 16 random bytes, drawn when the device
/// joins, written as 32 lowercase hex digits. Not secret; it carries no meaning.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId([u8; 16]);

impl DeviceId {
    /// Length of the id in bytes.
    pub const LEN: usize = 16;

    /// The id with these bytes.
    pub fn from_bytes(bytes: [u8; 16]) -> DeviceId {
        DeviceId(bytes)
    }

    /// A new random id.
    ///
    /// # Errors
    /// The random generator failed.
    pub fn generate(random: &mut dyn Random) -> Result<DeviceId, vault::RandomError> {
        let mut bytes = [0u8; 16];
        random.fill(&mut bytes)?;
        Ok(DeviceId(bytes))
    }

    /// The id's bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Parses 32 lowercase hex digits; anything else is `None`, so each id has one
    /// spelling.
    pub fn from_hex(text: &str) -> Option<DeviceId> {
        hex_array(text).map(DeviceId)
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({self})")
    }
}

/// `bytes` as lowercase hex digits.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// Parses exactly `2 * N` lowercase hex digits.
pub fn hex_array<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != 2 * N {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = (digit(text[2 * i])? << 4) | digit(text[2 * i + 1])?;
    }
    Some(out)
}

fn digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_ids_have_one_spelling() {
        let id = DeviceId::from_bytes([0xab; 16]);
        assert_eq!(id.to_string(), "ab".repeat(16));
        assert_eq!(DeviceId::from_hex(&id.to_string()), Some(id));
        assert_eq!(DeviceId::from_hex(&"AB".repeat(16)), None);
        assert_eq!(DeviceId::from_hex(&"ab".repeat(15)), None);
        assert_eq!(DeviceId::from_hex(&format!("{}g", "a".repeat(31))), None);
        assert_eq!(DeviceId::from_hex(""), None);
    }
}
