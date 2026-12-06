//! Recovery codes: a generated secret, shown once, that unlocks a keyring when every
//! other method is lost.
//!
//! A recovery code is stored as an ordinary password slot, so it needs no format of its
//! own. What makes it different is where the secret comes from: it is drawn from the
//! system's CSPRNG (140 bits, far beyond guessing even without Argon2's cost), so it
//! protects against an offline copy of the profile however weak the user's passphrase
//! is. Design constraint: people copy codes by hand, so the encoding is Crockford's
//! base32 (no I, L, O or U; case does not matter) and the code is canonicalized before
//! hashing, so a code typed in lowercase, with or without separators, or with the
//! letters it is easily confused with, opens the slot.

use std::fmt;

use zeroize::Zeroizing;

use crate::crypto::random::{Random, RandomError};
use crate::methods::MethodError;
use crate::methods::password::Password;

/// Crockford's base32 alphabet, value order.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Characters in a recovery code: 28 × 5 bits = 140 bits of entropy.
pub const RECOVERY_CODE_CHARS: usize = 28;

// A recovery code must carry at least 128 bits of entropy.
const _: () = assert!(RECOVERY_CODE_CHARS * 5 >= 128);

/// Characters per group when the code is displayed.
const GROUP: usize = 4;

/// A recovery code in canonical form: 28 uppercase Crockford base32 characters. Zeroed
/// on drop, not `Clone`, and redacted in `Debug`.
pub struct RecoveryCode(Zeroizing<String>);

impl RecoveryCode {
    /// Draws a new code from `random`. Each character takes the low five bits of one
    /// random byte; 256 is a multiple of 32, so every character is uniform. Most callers
    /// want [`crate::Vault::add_recovery_code`]; this is for a keyring whose first slot
    /// is a recovery code ([`RecoveryCode::to_password`] enrolls it).
    ///
    /// # Errors
    /// Fails if the random generator fails.
    pub fn generate(random: &mut dyn Random) -> Result<Self, RandomError> {
        let mut bytes = Zeroizing::new([0u8; RECOVERY_CODE_CHARS]);
        random.fill(bytes.as_mut())?;
        let mut code = Zeroizing::new(String::with_capacity(RECOVERY_CODE_CHARS));
        for byte in bytes.iter() {
            code.push(char::from(ALPHABET[usize::from(byte & 0x1f)]));
        }
        Ok(Self(code))
    }

    /// Reads a code typed by the user. Case is ignored, hyphens and ASCII whitespace
    /// are ignored, and the letters Crockford's base32 reads as digits are mapped
    /// (I and L to 1, O to 0).
    ///
    /// # Errors
    /// [`MethodError::InvalidCredential`] if a character is not part of the alphabet or
    /// the code does not have [`RECOVERY_CODE_CHARS`] characters. The message gives the
    /// position, never the typed characters.
    pub fn parse(input: &str) -> Result<Self, MethodError> {
        let mut code = Zeroizing::new(String::with_capacity(RECOVERY_CODE_CHARS));
        let mut count = 0usize;
        for (position, c) in input.chars().enumerate() {
            if c == '-' || c.is_ascii_whitespace() {
                continue;
            }
            let canonical = match c.to_ascii_uppercase() {
                'I' | 'L' => '1',
                'O' => '0',
                upper if upper.is_ascii() && ALPHABET.contains(&(upper as u8)) => upper,
                _ => {
                    return Err(MethodError::InvalidCredential(format!(
                        "character {} of the recovery code is not a recovery code character \
                         (digits and letters except U)",
                        position + 1
                    )));
                }
            };
            count += 1;
            // Never grow the zeroing buffer past its reservation (a reallocation would
            // leave an unzeroed copy); a code this long is refused below anyway.
            if count <= RECOVERY_CODE_CHARS {
                code.push(canonical);
            }
        }
        if count != RECOVERY_CODE_CHARS {
            return Err(MethodError::InvalidCredential(format!(
                "a recovery code has {RECOVERY_CODE_CHARS} letters and digits, this one has {count}"
            )));
        }
        Ok(Self(code))
    }

    /// The code as shown to the user once: groups of four characters joined by hyphens,
    /// for example `0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV`.
    pub fn to_display(&self) -> Zeroizing<String> {
        let groups = RECOVERY_CODE_CHARS.div_ceil(GROUP);
        let mut out = Zeroizing::new(String::with_capacity(RECOVERY_CODE_CHARS + groups));
        for (i, c) in self.0.chars().enumerate() {
            if i > 0 && i % GROUP == 0 {
                out.push('-');
            }
            out.push(c);
        }
        out
    }

    /// The password method for this code's slot: the canonical code as the passphrase.
    pub fn to_password(&self) -> Password {
        Password::new(Zeroizing::new(self.0.as_str().to_owned()))
    }

    #[cfg(test)]
    pub(crate) fn canonical(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RecoveryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryCode([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fills buffers with 0, 1, 2, ... so the generated code is known in advance.
    struct Counting(u8);

    impl Random for Counting {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError> {
            for byte in buf {
                *byte = self.0;
                self.0 = self.0.wrapping_add(1);
            }
            Ok(())
        }
    }

    struct Constant(u8);

    impl Random for Constant {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError> {
            buf.fill(self.0);
            Ok(())
        }
    }

    /// Bytes 0..28 select the first 28 symbols of Crockford's alphabet, written out by
    /// hand from the specification (https://www.crockford.com/base32.html).
    const COUNTING_CODE: &str = "0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV";

    #[test]
    fn generates_crockford_base32_from_the_low_five_bits() {
        let code = RecoveryCode::generate(&mut Counting(0)).unwrap();
        assert_eq!(code.to_display().as_str(), COUNTING_CODE);
        // Only the low five bits count: 0x20 + n gives the same symbol as n.
        let code = RecoveryCode::generate(&mut Counting(0x20)).unwrap();
        assert_eq!(code.to_display().as_str(), COUNTING_CODE);
        let last = RecoveryCode::generate(&mut Constant(0xff)).unwrap();
        assert_eq!(last.canonical(), "Z".repeat(RECOVERY_CODE_CHARS));
    }

    #[test]
    fn the_alphabet_has_32_distinct_symbols() {
        let mut sorted = ALPHABET.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 32, "alphabet symbols must be distinct");
    }

    #[test]
    fn typed_variants_of_a_code_canonicalize_to_the_same_code() {
        let canonical = "0123456789ABCDEFGHJKMNPQRSTV";
        for typed in [
            COUNTING_CODE,
            canonical,
            "0123 4567 89ab cdef ghjk mnpq rstv",
            "0123-4567-89ab-CDEF-ghjk-MNPQ-rstv",
            "  0123\t4567\n89AB CDEF GHJK MNPQ RSTV  ",
            // Letters Crockford reads as digits.
            "O123-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            "o123-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            "0I23-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            "0i23-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            "0L23-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            "0l23-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
        ] {
            let code = RecoveryCode::parse(typed).unwrap();
            assert_eq!(code.canonical(), canonical, "{typed:?}");
        }
    }

    #[test]
    fn refuses_other_characters_without_echoing_them() {
        for hostile in [
            "U123-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            "0123_4567_89AB_CDEF_GHJK_MNPQ_RSTV",
            "\u{ff10}123-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            "0123-4567-89AB-CDEF-GHJK-MNPQ-RST\u{0}",
            "0123-4567-89AB-CDEF-GHJK-MNPQ-RSTé",
        ] {
            match RecoveryCode::parse(hostile) {
                Err(MethodError::InvalidCredential(detail)) => {
                    assert!(!detail.contains("4567"), "{detail}");
                    assert!(detail.contains("character"), "{detail}");
                }
                other => panic!("{hostile:?}: expected InvalidCredential, got {other:?}"),
            }
        }
    }

    #[test]
    fn refuses_codes_of_the_wrong_length() {
        let canonical = "0123456789ABCDEFGHJKMNPQRSTV";
        for typed in [
            String::new(),
            "----".into(),
            canonical[..RECOVERY_CODE_CHARS - 1].to_owned(),
            format!("{canonical}0"),
            canonical.repeat(100),
        ] {
            assert!(
                matches!(
                    RecoveryCode::parse(&typed),
                    Err(MethodError::InvalidCredential(_))
                ),
                "{typed:?}"
            );
        }
    }

    #[test]
    fn debug_output_hides_the_code() {
        let code = RecoveryCode::generate(&mut Counting(0)).unwrap();
        let printed = format!("{code:?}");
        assert!(!printed.contains("0123"), "{printed}");
        assert!(printed.contains("[redacted]"));
    }
}
