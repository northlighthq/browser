//! Letters of other scripts that are drawn like Latin letters, as scams use them to make
//! a command or a name read as something it is not (`docs/adr/0033-scam-prevention.md`).
//!
//! A short hand-made table, not Unicode's full confusables list: it covers the lower-case
//! Cyrillic, Greek and Armenian letters that render like a Latin letter in common fonts,
//! and a few Latin variants. Callers lower-case first, so upper-case letters reach the
//! table through their lower-case forms.

/// The Latin letter `c` is drawn like, if it is one of the letters this table knows.
pub fn latin(c: char) -> Option<char> {
    Some(match c {
        // Cyrillic.
        '\u{0430}' => 'a', // а
        '\u{0441}' => 'c', // с
        '\u{0501}' => 'd', // ԁ
        '\u{0435}' => 'e', // е
        '\u{04bb}' => 'h', // һ
        '\u{0456}' => 'i', // і
        '\u{0458}' => 'j', // ј
        '\u{04cf}' => 'l', // ӏ
        '\u{043e}' => 'o', // о
        '\u{0440}' => 'p', // р
        '\u{051b}' => 'q', // ԛ
        '\u{0455}' => 's', // ѕ
        '\u{051d}' => 'w', // ԝ
        '\u{0445}' => 'x', // х
        '\u{0443}' => 'y', // у
        '\u{04af}' => 'y', // ү
        // Greek.
        '\u{03b1}' => 'a', // α
        '\u{03f2}' => 'c', // ϲ
        '\u{03b9}' => 'i', // ι
        '\u{03f3}' => 'j', // ϳ
        '\u{03ba}' => 'k', // κ
        '\u{03bf}' => 'o', // ο
        '\u{03c1}' => 'p', // ρ
        '\u{03c5}' => 'u', // υ
        '\u{03bd}' => 'v', // ν
        '\u{03c7}' => 'x', // χ
        // Armenian.
        '\u{0561}' => 'w', // ա
        '\u{0581}' => 'g', // ց
        '\u{0570}' => 'h', // հ
        '\u{0578}' => 'n', // ո
        '\u{0585}' => 'o', // օ
        '\u{0566}' => 'q', // զ
        '\u{057d}' => 'u', // ս
        // Latin variants.
        '\u{0131}' => 'i', // ı, dotless i
        '\u{0269}' => 'i', // ɩ
        '\u{0261}' => 'g', // ɡ, script g
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyrillic_greek_and_armenian_lookalikes_read_as_latin() {
        let word: String = "\u{0440}\u{043e}w\u{0435}r\u{0455}h\u{0435}ll"
            .chars()
            .map(|c| latin(c).unwrap_or(c))
            .collect();
        assert_eq!(word, "powershell");
        assert_eq!(latin('\u{03bf}'), Some('o'));
        assert_eq!(latin('\u{0585}'), Some('o'));
    }

    #[test]
    fn latin_letters_digits_and_unrelated_letters_are_not_mapped() {
        for c in ['a', 'z', '0', '1', '-', '\u{0436}', '\u{03bb}', '\u{05d0}'] {
            assert_eq!(latin(c), None, "{c}");
        }
    }

    #[test]
    fn every_mapped_letter_is_lower_case_and_maps_to_a_lower_case_ascii_letter() {
        // Callers lower-case before looking up: an upper-case entry would never match.
        for code in 0..=0x10ffff {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            if let Some(l) = latin(c) {
                assert!(l.is_ascii_lowercase(), "{c:?} -> {l:?}");
                assert_eq!(c.to_lowercase().collect::<String>(), c.to_string(), "{c:?}");
            }
        }
    }
}
