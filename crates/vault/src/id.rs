//! Identifiers of keyrings and key slots.
//!
//! Both are 16 random bytes, written as 32 lowercase hex digits. They are not secret and
//! carry no meaning: names (such as which container a keyring belongs to) stay with the
//! caller, so the files on disk reveal nothing about them.

use std::fmt;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name([u8; 16]);

        impl $name {
            /// Length of the id in bytes.
            pub const LEN: usize = 16;

            pub(crate) fn from_bytes(bytes: [u8; 16]) -> Self {
                Self(bytes)
            }

            /// The id's bytes.
            pub fn as_bytes(&self) -> &[u8; 16] {
                &self.0
            }

            /// Parses 32 lowercase hex digits.
            ///
            /// Returns `None` for any other input (uppercase digits, other lengths,
            /// other characters), so there is exactly one spelling per id.
            pub fn from_hex(text: &str) -> Option<Self> {
                let text = text.as_bytes();
                if text.len() != 32 {
                    return None;
                }
                let mut out = [0u8; 16];
                for (i, byte) in out.iter_mut().enumerate() {
                    *byte = (hex_digit(text[2 * i])? << 4) | hex_digit(text[2 * i + 1])?;
                }
                Some(Self(out))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                for byte in self.0 {
                    write!(f, "{byte:02x}")?;
                }
                Ok(())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({self})", stringify!($name))
            }
        }
    };
}

id_type!(
    /// Identifies a keyring. Also names its file in [`crate::DirStore`].
    KeyringId
);

id_type!(
    /// Identifies a key slot within a keyring.
    SlotId
);

fn hex_digit(c: u8) -> Option<u8> {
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
    fn hex_round_trips() {
        let id = KeyringId::from_bytes([
            0x00, 0x01, 0x0a, 0x10, 0x7f, 0x80, 0xfe, 0xff, 1, 2, 3, 4, 5, 6, 7, 8,
        ]);
        let text = id.to_string();
        assert_eq!(text, "00010a107f80feff0102030405060708");
        assert_eq!(KeyringId::from_hex(&text), Some(id));
    }

    #[test]
    fn from_hex_refuses_anything_but_32_lowercase_hex_digits() {
        let valid = "00010a107f80feff0102030405060708";
        for hostile in [
            "",
            &valid[..31],
            &format!("{valid}0"),
            "00010A107F80FEFF0102030405060708",
            "00010a107f80feff010203040506070g",
            "../../../../etc/passwd/........",
            "+0010a107f80feff0102030405060708",
            " 0010a107f80feff0102030405060708",
            "00010a107f80feff01020304050607é",
        ] {
            assert_eq!(SlotId::from_hex(hostile), None, "{hostile:?}");
        }
    }
}
