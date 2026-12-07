//! Plain text from sources, made safe to show: no control characters, no characters
//! that reorder or hide text, whitespace collapsed, length bounded.

/// Longest title shown, in characters.
pub const MAX_TITLE: usize = 200;
/// Longest snippet shown, in characters.
pub const MAX_SNIPPET: usize = 400;

/// Characters that change the direction of the text around them (Unicode bidirectional
/// embeddings, overrides and isolates, and the marks) or are invisible (zero-width
/// spaces and joiners, the word joiner, the byte order mark). In a title they can
/// make one address or name read as another.
fn is_hidden(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061c}'
            | '\u{feff}'
    )
}

/// `raw` as one line of plain text: controls and hidden characters removed, any run
/// of whitespace made one space, at most `max` characters (an ellipsis marks a cut).
pub fn clean(raw: &str, max: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max * 4));
    let mut count = 0;
    let mut space = false;
    for c in raw.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if is_hidden(c) {
            continue;
        }
        if space {
            if count + 1 >= max {
                break;
            }
            out.push(' ');
            count += 1;
            space = false;
        }
        if count >= max {
            out.push('…');
            return out;
        }
        out.push(c);
        count += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_and_whitespace_collapse_to_single_spaces() {
        assert_eq!(clean("  a\n\tb \u{0}\u{7}c\u{85}d  ", 50), "a b c d");
    }

    #[test]
    fn direction_overrides_and_invisible_characters_are_removed() {
        assert_eq!(
            clean(
                "paypal\u{202e}moc.evil\u{202c} x\u{200b}y\u{feff}z\u{2066}w",
                50
            ),
            "paypalmoc.evil xyzw"
        );
    }

    #[test]
    fn long_text_is_cut_at_the_limit_with_an_ellipsis() {
        assert_eq!(clean("abcdef", 3), "abc…");
        assert_eq!(clean("abc", 3), "abc");
        assert_eq!(clean("ñññññ", 2), "ññ…");
    }
}
