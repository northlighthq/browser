//! Bookmarks: pages the user keeps, kept in `settings.json` (ADR 0028).
//!
//! Unlike the session history (`history`), bookmarks persist, so they are readable on
//! disk like the rest of the settings until an encrypted store holds them. They are
//! therefore kept small and checked whenever they are read from the profile: only web
//! addresses, bounded lengths, no duplicates, at most `MAX_BOOKMARKS`.

use serde::{Deserialize, Serialize};

/// Most bookmarks kept; adding one more is refused.
pub const MAX_BOOKMARKS: usize = 500;
/// Longest address kept, in bytes. Longer ones are refused rather than cut, so a
/// bookmark never opens a different page than the one saved.
pub const MAX_URL_BYTES: usize = 4096;
/// Longest title kept, in characters; longer titles are cut.
pub const MAX_TITLE_CHARS: usize = 300;

/// A saved page: its address and the title it had when saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

/// Why `url` cannot be bookmarked, if it cannot: only `http` and `https` addresses of a
/// bounded length, without control characters.
pub fn refusal(url: &str) -> Option<String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Some("only web addresses can be bookmarked".to_string());
    }
    if url.len() > MAX_URL_BYTES {
        return Some(format!("the address is longer than {MAX_URL_BYTES} bytes"));
    }
    if url.chars().any(char::is_control) {
        return Some("the address contains control characters".to_string());
    }
    None
}

/// Whether `url` is bookmarked.
pub fn contains(bookmarks: &[Bookmark], url: &str) -> bool {
    bookmarks.iter().any(|b| b.url == url)
}

/// Bookmarks `url` with `title`, newest first, or removes its bookmark if it has one.
/// Returns whether the page is bookmarked afterwards, or why it cannot be.
pub fn toggle(bookmarks: &mut Vec<Bookmark>, url: &str, title: &str) -> Result<bool, String> {
    if let Some(i) = bookmarks.iter().position(|b| b.url == url) {
        bookmarks.remove(i);
        return Ok(false);
    }
    if let Some(why) = refusal(url) {
        return Err(why);
    }
    if bookmarks.len() >= MAX_BOOKMARKS {
        return Err(format!(
            "there are already {MAX_BOOKMARKS} bookmarks; remove one first"
        ));
    }
    bookmarks.insert(
        0,
        Bookmark {
            url: url.to_string(),
            title: clean_title(title),
        },
    );
    Ok(true)
}

/// `title` without control characters, cut to `MAX_TITLE_CHARS`.
pub fn clean_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect()
}

/// The bookmarks read from the profile that can be kept, in their order, with a warning
/// for each one dropped: refused addresses, repeats and those past `MAX_BOOKMARKS`.
/// Titles are cleaned as when a bookmark is added.
pub fn sanitized(read: Vec<Bookmark>) -> (Vec<Bookmark>, Vec<String>) {
    let mut kept: Vec<Bookmark> = Vec::new();
    let mut warnings = Vec::new();
    for (index, bookmark) in read.into_iter().enumerate() {
        let problem = if let Some(why) = refusal(&bookmark.url) {
            Some(why)
        } else if contains(&kept, &bookmark.url) {
            Some("it repeats an earlier bookmark".to_string())
        } else if kept.len() >= MAX_BOOKMARKS {
            Some(format!("there are more than {MAX_BOOKMARKS} bookmarks"))
        } else {
            None
        };
        match problem {
            // The address is not printed: it may be long, and it is browsing data.
            Some(why) => warnings.push(format!("ignoring bookmark {}: {why}", index + 1)),
            None => kept.push(Bookmark {
                title: clean_title(&bookmark.title),
                url: bookmark.url,
            }),
        }
    }
    (kept, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(url: &str, title: &str) -> Bookmark {
        Bookmark {
            url: url.to_string(),
            title: title.to_string(),
        }
    }

    #[test]
    fn toggling_adds_newest_first_then_removes() {
        let mut list = Vec::new();
        assert_eq!(toggle(&mut list, "https://a.test/", "A"), Ok(true));
        assert_eq!(toggle(&mut list, "https://b.test/", "B"), Ok(true));
        assert_eq!(
            list,
            [mark("https://b.test/", "B"), mark("https://a.test/", "A")]
        );
        assert_eq!(toggle(&mut list, "https://a.test/", "A"), Ok(false));
        assert_eq!(list, [mark("https://b.test/", "B")]);
        assert!(contains(&list, "https://b.test/"));
        assert!(!contains(&list, "https://a.test/"));
    }

    #[test]
    fn only_web_addresses_can_be_bookmarked() {
        for url in [
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "chrome://settings",
            "about:blank",
            "",
            "HTTPS://upper.test/",
        ] {
            assert!(toggle(&mut Vec::new(), url, "t").is_err(), "{url}");
        }
    }

    #[test]
    fn long_or_control_addresses_are_refused() {
        let long = format!("https://x.test/{}", "a".repeat(MAX_URL_BYTES));
        assert!(refusal(&long).is_some());
        assert!(refusal("https://x.test/\u{0}a").is_some());
        assert!(refusal("https://x.test/\na").is_some());
        assert_eq!(refusal("https://x.test/path?q=1"), None);
    }

    #[test]
    fn titles_lose_control_characters_and_are_cut() {
        let mut list = Vec::new();
        let long = "t".repeat(MAX_TITLE_CHARS + 50);
        toggle(&mut list, "https://a.test/", &format!("a\u{7}b\n{long}")).unwrap();
        assert!(list[0].title.starts_with("ab"));
        assert_eq!(list[0].title.chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn the_list_is_capped() {
        let mut list: Vec<Bookmark> = (0..MAX_BOOKMARKS)
            .map(|i| mark(&format!("https://{i}.test/"), ""))
            .collect();
        assert!(toggle(&mut list, "https://new.test/", "").is_err());
        // Removing still works at the cap.
        assert_eq!(toggle(&mut list, "https://0.test/", ""), Ok(false));
    }

    #[test]
    fn reading_drops_bad_repeated_and_excess_bookmarks_with_a_warning_each() {
        let mut read = vec![
            mark("https://a.test/", "A\u{1b}"),
            mark("javascript:alert(1)", "bad"),
            mark("https://a.test/", "again"),
        ];
        read.extend((0..MAX_BOOKMARKS).map(|i| mark(&format!("https://{i}.test/"), "")));
        let (kept, warnings) = sanitized(read);
        assert_eq!(kept.len(), MAX_BOOKMARKS);
        assert_eq!(kept[0], mark("https://a.test/", "A"));
        assert!(!kept.iter().any(|b| b.url.starts_with("javascript:")));
        // The bad one, the repeat, and the last that does not fit.
        assert_eq!(warnings.len(), 3);
        assert!(warnings.iter().all(|w| !w.contains("javascript")));
    }
}
