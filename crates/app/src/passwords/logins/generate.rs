//! Strong passwords offered on sign-up and password-change forms.
//!
//! A generated password is 20 characters drawn uniformly from 65 (letters, digits and
//! eight symbols that sites commonly accept), about 120 bits, with at least one of each
//! class so that sites with composition rules take it. Characters that look alike in
//! many fonts (`l`, `I`, `O`, `0`, `1`) are left out, since users sometimes have to type
//! a password on another device. Draws come from the operating system's CSPRNG through
//! the vault's [`Random`], with rejection sampling so no character is more likely than
//! another; a password that lacks a class is drawn again as a whole, which keeps the
//! choice uniform over the passwords that meet the rules.

use vault::{Random, Zeroizing};

/// Length of a generated password.
pub const LENGTH: usize = 20;

const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
const DIGITS: &[u8] = b"23456789";
/// Symbols most sites accept; quotes, spaces, `<`, `>`, `&` and `\` are left out
/// because some sites mangle or refuse them.
const SYMBOLS: &[u8] = b"-_.!@#%+";

/// Every character a generated password can contain.
fn alphabet() -> Vec<u8> {
    [LOWER, UPPER, DIGITS, SYMBOLS].concat()
}

/// A new password.
///
/// # Errors
/// The random generator failed.
pub fn password(random: &mut dyn Random) -> Result<Zeroizing<String>, String> {
    let alphabet = alphabet();
    // The largest multiple of the alphabet's size that fits in a byte: bytes at or
    // above it are drawn again, so every character is equally likely.
    let limit = 256 - 256 % alphabet.len();
    loop {
        let mut out = Zeroizing::new(String::with_capacity(LENGTH));
        let mut byte = Zeroizing::new([0u8; 1]);
        while out.len() < LENGTH {
            random
                .fill(&mut byte[..])
                .map_err(|e| format!("cannot generate a password: {}", e.0))?;
            if usize::from(byte[0]) < limit {
                out.push(char::from(alphabet[usize::from(byte[0]) % alphabet.len()]));
            }
        }
        if meets_rules(&out) {
            return Ok(out);
        }
    }
}

/// Whether `password` has the length and one character of each class.
fn meets_rules(password: &str) -> bool {
    let has = |set: &[u8]| password.bytes().any(|b| set.contains(&b));
    password.len() == LENGTH && has(LOWER) && has(UPPER) && has(DIGITS) && has(SYMBOLS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault::{OsRandom, RandomError};

    /// Replays a fixed byte sequence.
    struct Script(Vec<u8>, usize);

    impl Random for Script {
        fn fill(&mut self, out: &mut [u8]) -> Result<(), RandomError> {
            for byte in out {
                *byte = self.0[self.1 % self.0.len()];
                self.1 += 1;
            }
            Ok(())
        }
    }

    #[test]
    fn the_alphabet_has_65_distinct_unambiguous_characters() {
        let alphabet = alphabet();
        assert_eq!(alphabet.len(), 65);
        let mut sorted = alphabet.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 65, "no character twice");
        for ambiguous in b"lIO01" {
            assert!(!alphabet.contains(ambiguous), "{}", *ambiguous as char);
        }
        for refused in b" '\"<>&\\`" {
            assert!(!alphabet.contains(refused));
        }
    }

    #[test]
    fn passwords_have_the_length_and_every_class() {
        for _ in 0..200 {
            let password = password(&mut OsRandom).unwrap();
            assert_eq!(password.len(), LENGTH);
            assert!(meets_rules(&password), "{}", password.as_str());
            assert!(password.bytes().all(|b| alphabet().contains(&b)));
        }
    }

    #[test]
    fn bytes_above_the_last_full_alphabet_are_drawn_again() {
        // 256 % 65 = 61: bytes 195..=255 would favour the first 61 characters.
        let alphabet = alphabet();
        let lower = alphabet.iter().position(|&c| c == b'a').unwrap() as u8;
        let upper = alphabet.iter().position(|&c| c == b'A').unwrap() as u8;
        let digit = alphabet.iter().position(|&c| c == b'2').unwrap() as u8;
        let symbol = alphabet.iter().position(|&c| c == b'-').unwrap() as u8;
        let mut script = vec![195, 255, lower, 240, upper, digit, symbol];
        script.extend([lower; 16]);
        let password = password(&mut Script(script, 0)).unwrap();
        assert_eq!(&password[..4], "aA2-", "rejected bytes left no trace");
    }

    #[test]
    fn a_draw_without_every_class_is_drawn_again_as_a_whole() {
        // The first 20 accepted bytes give only lowercase letters; the next 20 meet the
        // rules.
        let mut script = vec![0u8; LENGTH];
        script.extend([0, 25, 49, 57]);
        script.extend([1u8; LENGTH - 4]);
        let password = password(&mut Script(script, 0)).unwrap();
        assert!(meets_rules(&password));
        assert!(password.starts_with("aA2-"), "{}", password.as_str());
    }

    #[test]
    fn a_failing_random_generator_is_an_error() {
        struct Broken;
        impl Random for Broken {
            fn fill(&mut self, _: &mut [u8]) -> Result<(), RandomError> {
                Err(RandomError("no entropy".into()))
            }
        }
        assert!(password(&mut Broken).is_err());
    }

    #[test]
    fn characters_are_spread_evenly() {
        let mut counts = [0usize; 256];
        for _ in 0..2000 {
            for b in password(&mut OsRandom).unwrap().bytes() {
                counts[usize::from(b)] += 1;
            }
        }
        // 40,000 characters over 65: about 615 each; a character more than 30 % off
        // would mean a biased draw, far beyond chance (6 standard deviations).
        let alphabet = alphabet();
        let expected = (2000 * LENGTH) as f64 / alphabet.len() as f64;
        for &c in &alphabet {
            let n = counts[usize::from(c)] as f64;
            assert!(
                (n - expected).abs() < expected * 0.3,
                "{} seen {n} times",
                c as char
            );
        }
    }
}
