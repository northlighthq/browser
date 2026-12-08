//! Sentences that sum up what a batch of items became: how many were added, and what
//! was left out and why. Imports from other browsers and bookmark files use them, so
//! they live outside the importer, which exists only on Linux.

/// `n` and the noun, singular or plural: "1 bookmark", "3 bookmarks".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A sentence about what was left out, by reason, or `None` when nothing was.
pub fn left_out(reasons: &[(usize, &str)]) -> Option<String> {
    let parts: Vec<String> = reasons
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, why)| format!("{n} {why}"))
        .collect();
    (!parts.is_empty()).then(|| format!("Left out: {}.", parts.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_name_counts_and_reasons() {
        assert_eq!(count(1, "tab", "tabs"), "1 tab");
        assert_eq!(count(0, "tab", "tabs"), "0 tabs");
        assert_eq!(left_out(&[(0, "already saved")]), None);
        assert_eq!(
            left_out(&[(2, "already saved"), (0, "x"), (1, "not https")]).as_deref(),
            Some("Left out: 2 already saved; 1 not https.")
        );
    }
}
