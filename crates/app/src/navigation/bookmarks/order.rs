//! Position keys: the order of bookmarks and folders within a folder (ADR 0068).
//!
//! Each item carries a key, a string of base-36 digits compared as text. An item placed
//! between two others gets a key between theirs, so a move changes the moved item's key
//! alone: two devices reordering different items at the same time both keep their
//! moves after a sync, which a list of positions would not. A key never ends in `0`, so
//! there is always a key between it and any key that sorts before it.

/// The digits of a key, in their order.
const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
/// Longest key kept; a longer one is refused when read, and a key that would be longer
/// makes the folder's items get fresh keys (`spread`).
pub const MAX_KEY_LEN: usize = 32;

fn digit(key: &[u8], i: usize) -> u8 {
    key.get(i)
        .and_then(|d| DIGITS.iter().position(|x| x == d))
        .map_or(0, |d| d as u8)
}

/// Whether `key` is a key this module could have made: 1 to `MAX_KEY_LEN` digits,
/// not ending in `0`.
pub fn valid(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key.bytes().all(|b| DIGITS.contains(&b))
        && !key.ends_with('0')
}

/// A key after `low` and before `high`; none means the start or the end of the folder.
/// Returns none when `low` is not before `high` (the caller's keys are stale) or the key
/// would be longer than `MAX_KEY_LEN`; the caller then spreads the folder's keys.
pub fn between(low: Option<&str>, high: Option<&str>) -> Option<String> {
    let low = low.unwrap_or("").as_bytes();
    let mut high = high.map(str::as_bytes);
    if high.is_some_and(|h| low >= h) {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..MAX_KEY_LEN {
        let l = digit(low, i);
        // Past the end of `high` while equal so far would mean `high` <= `low`, which
        // was refused above; past the end of `low` its digits count as 0.
        let h = high.map_or(36, |h| if i < h.len() { digit(h, i) } else { 0 });
        if l == h {
            out.push(DIGITS[l as usize]);
            continue;
        }
        let mid = (l + h) / 2;
        if mid > l {
            out.push(DIGITS[mid as usize]);
            return String::from_utf8(out).ok();
        }
        // `h` is `l + 1`: keep `l`, and anything after it is below `high`.
        out.push(DIGITS[l as usize]);
        high = None;
    }
    None
}

/// `count` keys in increasing order, all of the same length and evenly apart: fresh
/// keys for a folder whose keys grew too long or were missing.
pub fn spread(count: usize) -> Vec<String> {
    let mut width = 1;
    while 36usize.pow(width as u32) <= count {
        width += 1;
    }
    (1..=count)
        .map(|n| {
            let mut digits = vec![b'0'; width];
            let mut rest = n;
            for d in digits.iter_mut().rev() {
                *d = DIGITS[rest % 36];
                rest /= 36;
            }
            // A trailing digit other than 0 keeps every key valid, with room around it.
            digits.push(b'i');
            String::from_utf8(digits).unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_between_two_sorts_between_them() {
        for (low, high) in [
            (None, None),
            (None, Some("i")),
            (Some("i"), None),
            (Some("a"), Some("b")),
            (Some("a"), Some("ai")),
            (Some("09"), Some("0i")),
            (Some("zz"), None),
            (None, Some("1")),
        ] {
            let key = between(low, high).unwrap();
            assert!(valid(&key), "{key}");
            assert!(low.is_none_or(|l| l < key.as_str()), "{low:?} < {key}");
            assert!(high.is_none_or(|h| key.as_str() < h), "{key} < {high:?}");
        }
    }

    #[test]
    fn keys_in_the_wrong_order_are_refused() {
        assert_eq!(between(Some("b"), Some("a")), None);
        assert_eq!(between(Some("a"), Some("a")), None);
    }

    #[test]
    fn inserting_at_the_same_place_again_and_again_stays_in_order_until_the_limit() {
        // Always before the first: each key is below the one before it.
        let mut first = between(None, None).unwrap();
        let mut made = 0;
        while let Some(key) = between(None, Some(&first)) {
            assert!(key < first && valid(&key));
            first = key;
            made += 1;
        }
        // Dozens of moves fit before the folder needs fresh keys.
        assert!(made > 100, "{made}");
        assert!(first.len() <= MAX_KEY_LEN);
    }

    #[test]
    fn spread_keys_are_valid_increasing_and_leave_room_between() {
        for count in [0, 1, 35, 36, 2000] {
            let keys = spread(count);
            assert_eq!(keys.len(), count);
            for pair in keys.windows(2) {
                assert!(pair[0] < pair[1]);
                assert!(between(Some(&pair[0]), Some(&pair[1])).is_some());
            }
            assert!(keys.iter().all(|k| valid(k)));
        }
    }

    #[test]
    fn only_digit_keys_that_do_not_end_in_zero_are_valid() {
        assert!(valid("a"));
        assert!(valid("0i"));
        assert!(!valid(""));
        assert!(!valid("a0"));
        assert!(!valid("A"));
        assert!(!valid("a-b"));
        assert!(!valid(&"a".repeat(MAX_KEY_LEN + 1)));
    }
}
