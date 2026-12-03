//! Noticing a saved password typed or sent on a site it was not saved for.
//!
//! What the user types into a page passes through the browser process as key events
//! (`on_pre_key_event`) before the page gets it. The browser keeps the last characters
//! typed in each tab ([`Typed`]) and the keys worker compares their endings with the
//! saved passwords ([`matching_sites`]); a submitted login is compared whole. Only the
//! sites whose password matched come back, and [`sites_to_warn`] decides whether that
//! is worth a warning. No typed text leaves the browser process, and nothing is stored.
//!
//! While the saved passwords are locked, the text typed into a password field is
//! compared once, when the field is left ([`Typed::leave_field`]), with short tags of
//! the saved passwords (`passwords::logins::tags`); a match then only means the text
//! "may be" a password saved for another site, which one is not known
//! ([`maybe_warning_text`]).
//!
//! The page sees every key itself: the warning can stop the user, not the page.

use vault::Zeroizing;

/// Shortest saved password compared. Shorter ones match too much ordinary text.
pub const MIN_PASSWORD: usize = 8;

/// Most characters kept per tab; longer passwords are not compared while typed (a
/// submitted login still is).
pub const MAX_TYPED: usize = 128;

/// The last characters typed into editable fields of one tab's page, zeroed when
/// dropped. It stands for the end of what the focused field holds, so keys that move
/// the caret or leave the field clear it.
#[derive(Default)]
pub struct Typed {
    text: Zeroizing<String>,
    chars: usize,
    /// The focused field is a password field the login script reported, and the text
    /// was typed since it got the focus.
    password_field: bool,
    /// The text was handed out by `leave_field` and has not changed since.
    taken: bool,
}

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Typed({} characters)", self.chars)
    }
}

impl Typed {
    /// Adds a typed character; control characters clear the buffer instead (they are
    /// not text in a field).
    pub fn push(&mut self, c: char) {
        if c.is_control() {
            self.clear();
            return;
        }
        if self.chars == MAX_TYPED {
            let first = self.text.chars().next().map_or(0, char::len_utf8);
            self.text.drain(..first);
            self.chars -= 1;
        }
        self.text.push(c);
        self.chars += 1;
        self.taken = false;
    }

    /// Backspace: the field lost its last character.
    pub fn backspace(&mut self) {
        if self.text.pop().is_some() {
            self.chars -= 1;
            self.taken = false;
        }
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.chars = 0;
        self.taken = false;
    }

    /// A login field got the focus: what is typed next is that field's text from its
    /// start. `password`: it is a password field.
    pub fn focus_field(&mut self, password: bool) {
        self.clear();
        self.password_field = password;
    }

    /// The focus left the field (Tab, Enter, or a click elsewhere): no longer a password
    /// field until the login script reports one again.
    pub fn leave(&mut self) {
        self.clear();
        self.password_field = false;
    }

    /// The text typed into the focused password field since it got the focus, to be
    /// compared once while the saved passwords are locked: `None` outside a password
    /// field, under [`MIN_PASSWORD`] characters, or when this text was handed out
    /// before. Changes nothing else.
    pub fn leave_field(&mut self) -> Option<Zeroizing<String>> {
        if !self.password_field || self.taken || self.chars < MIN_PASSWORD {
            return None;
        }
        self.taken = true;
        Some(self.text.clone())
    }

    /// The text to compare, once it is long enough to end in a saved password.
    pub fn checkable(&self) -> Option<&str> {
        (self.chars >= MIN_PASSWORD).then_some(self.text.as_str())
    }
}

/// Whether a key (a Windows virtual key code, as CEF reports it) leaves the end of the
/// field the buffer stands for: Tab, Enter, Escape, the arrows, Home, End, Page Up and
/// Down, Delete.
pub fn key_clears(windows_key_code: i32) -> bool {
    matches!(windows_key_code, 0x09 | 0x0D | 0x1B | 0x21..=0x28 | 0x2E)
}

/// Whether a key (a Windows virtual key code) takes the focus out of the field or sends
/// its form: Tab and Enter.
pub fn key_leaves(windows_key_code: i32) -> bool {
    matches!(windows_key_code, 0x09 | 0x0D)
}

/// Windows virtual key code of Backspace.
pub const BACKSPACE: i32 = 0x08;

/// The sites (registrable domains) of saved logins whose password `typed` ends with
/// (`whole`: equals), among `saved` pairs of site and password. Passwords shorter than
/// [`MIN_PASSWORD`] characters are skipped. Sorted, each site once.
pub fn matching_sites<'a>(
    typed: &str,
    whole: bool,
    saved: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<String> {
    let mut sites: Vec<String> = saved
        .into_iter()
        .filter(|(_, password)| password.chars().count() >= MIN_PASSWORD)
        .filter(|(_, password)| {
            if whole {
                typed == *password
            } else {
                typed.ends_with(*password)
            }
        })
        .map(|(site, _)| site.to_string())
        .collect();
    sites.sort();
    sites.dedup();
    sites
}

/// Which of `matched` (sites holding the typed password) to warn about on a page of
/// `page_site`: none when the page's own site holds it too (the user reuses it there on
/// purpose, or saved it for this site), the others otherwise, less those the user
/// already dismissed for this page's site (`dismissed`: pairs of page site and saved
/// site).
pub fn sites_to_warn(
    page_site: &str,
    matched: &[String],
    dismissed: &[(String, String)],
) -> Vec<String> {
    if matched.iter().any(|s| s == page_site) {
        return Vec::new();
    }
    matched
        .iter()
        .filter(|saved| !dismissed.iter().any(|(p, s)| p == page_site && s == *saved))
        .cloned()
        .collect()
}

/// The warning for a password typed (`sent` false) or submitted on `page_site` that is
/// saved for `saved_sites` (at least one).
pub fn warning_text(saved_sites: &[String], page_site: &str, sent: bool) -> String {
    let saved = match saved_sites {
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        [] => String::new(),
    };
    if sent {
        format!(
            "You sent the password you saved for {saved} to {page_site}. If this is not {saved}, change that password there now."
        )
    } else {
        format!(
            "You typed the password you saved for {saved}. This page is {page_site}, not {saved}."
        )
    }
}

/// The warning while the saved passwords are locked, for a password typed (`sent`
/// false) or submitted on `page_site` whose tag matched a login of another site. A
/// different password has the same tag once in 65 536 times, and the tags do not say
/// which site a login is for: the warning says "may be", never "is", and names only the
/// page.
pub fn maybe_warning_text(page_site: &str, sent: bool) -> String {
    if sent {
        format!(
            "What you sent to {page_site} may be a password you saved for another site. If so, change it on that site now."
        )
    } else {
        format!(
            "What you typed may be a password you saved for another site. This page is {page_site}."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Typed {
        let mut t = Typed::default();
        for c in text.chars() {
            t.push(c);
        }
        t
    }

    #[test]
    fn the_buffer_is_checked_from_eight_characters() {
        assert_eq!(typed("1234567").checkable(), None);
        assert_eq!(typed("12345678").checkable(), Some("12345678"));
    }

    #[test]
    fn backspace_removes_the_last_character_and_controls_clear() {
        let mut t = typed("Secret-pass1");
        t.backspace();
        assert_eq!(t.checkable(), Some("Secret-pass"));
        t.push('\u{7f}');
        assert_eq!(t.checkable(), None);
        let mut empty = Typed::default();
        empty.backspace();
        assert_eq!(empty.checkable(), None);
    }

    #[test]
    fn the_buffer_keeps_the_last_characters_of_long_input() {
        let long: String = "é".repeat(MAX_TYPED * 3) + "Bank-pass-1";
        let t = typed(&long);
        let kept = t.checkable().unwrap();
        assert_eq!(kept.chars().count(), MAX_TYPED);
        assert!(kept.ends_with("Bank-pass-1"));
    }

    #[test]
    fn the_buffer_never_prints_what_was_typed() {
        assert_eq!(
            format!("{:?}", typed("Bank-pass-1")),
            "Typed(11 characters)"
        );
    }

    #[test]
    fn keys_that_move_the_caret_or_leave_the_field_clear_it() {
        for code in [0x09, 0x0D, 0x1B, 0x21, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2E] {
            assert!(key_clears(code), "{code:#x}");
        }
        for code in [0x41, 0x30, BACKSPACE, 0x10, 0x11] {
            assert!(!key_clears(code), "{code:#x}");
        }
    }

    const SAVED: [(&str, &str); 4] = [
        ("bbva.es", "Bank-pass-1"),
        ("mail.example", "Mail-pass-22"),
        ("short.example", "1234567"),
        ("other.example", "Bank-pass-1"),
    ];

    #[test]
    fn typed_text_matches_the_passwords_it_ends_with() {
        assert_eq!(
            matching_sites("my name is Bank-pass-1", false, SAVED),
            ["bbva.es", "other.example"]
        );
        assert!(matching_sites("Bank-pass-12", false, SAVED).is_empty());
        // Typing past the password (the caret did not move) no longer matches.
        assert!(matching_sites("Bank-pass-1x", false, SAVED).is_empty());
    }

    #[test]
    fn a_submitted_password_must_match_whole() {
        assert!(matching_sites("x Bank-pass-1", true, SAVED).is_empty());
        assert_eq!(
            matching_sites("Mail-pass-22", true, SAVED),
            ["mail.example"]
        );
    }

    #[test]
    fn short_passwords_are_never_compared() {
        assert!(matching_sites("abc1234567", false, SAVED).is_empty());
        assert!(matching_sites("1234567", true, SAVED).is_empty());
    }

    #[test]
    fn comparison_is_exact_including_case_and_unicode_forms() {
        assert!(matching_sites("BANK-PASS-1", false, SAVED).is_empty());
        let saved = [("cafe.example", "caf\u{e9}-password")];
        assert!(matching_sites("cafe\u{301}-password", false, saved).is_empty());
        assert_eq!(
            matching_sites("caf\u{e9}-password", false, saved),
            ["cafe.example"]
        );
    }

    #[test]
    fn a_password_saved_for_this_site_too_never_warns() {
        let matched = vec!["bbva.es".to_string(), "other.example".to_string()];
        assert!(sites_to_warn("bbva.es", &matched, &[]).is_empty());
        assert_eq!(sites_to_warn("bbva-seguro.com", &matched, &[]), matched);
    }

    #[test]
    fn a_dismissed_pair_does_not_warn_again_on_that_site() {
        let matched = vec!["bbva.es".to_string()];
        let dismissed = vec![("bbva.com".to_string(), "bbva.es".to_string())];
        assert!(sites_to_warn("bbva.com", &matched, &dismissed).is_empty());
        assert_eq!(
            sites_to_warn("bbva-seguro.com", &matched, &dismissed),
            matched
        );
    }

    #[test]
    fn a_password_field_is_compared_once_when_left_and_only_from_eight_characters() {
        let mut t = Typed::default();
        // Not a password field: never handed out.
        for c in "Bank-pass-1".chars() {
            t.push(c);
        }
        assert!(t.leave_field().is_none());
        // The user name typed before the password field got the focus is not part of it.
        t.focus_field(true);
        for c in "Bank-pa".chars() {
            t.push(c);
        }
        assert!(t.leave_field().is_none(), "7 characters are not compared");
        for c in "ss-1".chars() {
            t.push(c);
        }
        assert_eq!(
            t.leave_field().as_deref().map(String::as_str),
            Some("Bank-pass-1")
        );
        // Left again without a change (a blur after a scroll, then Tab): not again.
        assert!(t.leave_field().is_none());
        // Changed: compared again.
        t.backspace();
        t.push('2');
        assert_eq!(
            t.leave_field().as_deref().map(String::as_str),
            Some("Bank-pass-2")
        );
        // Tab or Enter left the field.
        t.leave();
        for c in "Search-terms".chars() {
            t.push(c);
        }
        assert!(t.leave_field().is_none());
        t.focus_field(false);
        for c in "alice@mail.test".chars() {
            t.push(c);
        }
        assert!(t.leave_field().is_none(), "a user name field");
    }

    #[test]
    fn only_tab_and_enter_leave_the_field() {
        assert!(key_leaves(0x09));
        assert!(key_leaves(0x0D));
        for code in [0x1B, 0x25, 0x27, 0x2E, BACKSPACE, 0x41] {
            assert!(!key_leaves(code), "{code:#x}");
        }
    }

    #[test]
    fn a_tag_match_while_locked_says_may_be_never_is() {
        let typed = maybe_warning_text("bbva-seguro.com", false);
        assert_eq!(
            typed,
            "What you typed may be a password you saved for another site. This page is bbva-seguro.com."
        );
        let sent = maybe_warning_text("bbva-seguro.com", true);
        assert_eq!(
            sent,
            "What you sent to bbva-seguro.com may be a password you saved for another site. If so, change it on that site now."
        );
        for text in [typed, sent] {
            assert!(text.contains(" may be "));
            assert!(!text.contains("You typed the password"));
            assert!(!text.contains("You sent the password"));
        }
    }

    #[test]
    fn the_warning_names_both_sites() {
        let text = warning_text(&["bbva.es".to_string()], "bbva-seguro.com", false);
        assert_eq!(
            text,
            "You typed the password you saved for bbva.es. This page is bbva-seguro.com, not bbva.es."
        );
        let sent = warning_text(
            &["a.example".into(), "b.example".into()],
            "evil.example",
            true,
        );
        assert!(sent.starts_with(
            "You sent the password you saved for a.example and b.example to evil.example."
        ));
    }
}
