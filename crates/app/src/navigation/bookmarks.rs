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
/// Longest favicon kept, in bytes of its `data:` URL. The browser re-encodes favicons
/// as small PNGs (`FAVICON_SIZE` in `shell`), far below this; a larger one is not kept.
pub const MAX_FAVICON_BYTES: usize = 16 * 1024;
/// The only kind of favicon kept: a PNG the browser re-encoded, base64 in a `data:` URL.
const FAVICON_PREFIX: &str = "data:image/png;base64,";

/// A saved page: its address, the title it had when saved and the site's favicon, so
/// the new tab page shows its logo without the site being open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
}

/// Whether `favicon` can be kept with a bookmark: a PNG `data:` URL of plain base64,
/// at most `MAX_FAVICON_BYTES` long. Anything else (another type, markup, a remote
/// address) is never written to the settings file nor put in a page.
pub fn valid_favicon(favicon: &str) -> bool {
    favicon.len() <= MAX_FAVICON_BYTES
        && favicon.strip_prefix(FAVICON_PREFIX).is_some_and(|data| {
            !data.is_empty()
                && data
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        })
}

/// Records `favicon` as the favicon of the bookmark of `url`, if there is one and the
/// favicon can be kept. Returns whether a bookmark changed.
pub fn set_favicon(bookmarks: &mut [Bookmark], url: &str, favicon: &str) -> bool {
    if !valid_favicon(favicon) {
        return false;
    }
    match bookmarks.iter_mut().find(|b| b.url == url) {
        Some(b) if b.favicon.as_deref() != Some(favicon) => {
            b.favicon = Some(favicon.to_string());
            true
        }
        _ => false,
    }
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

/// Bookmarks `url` with `title` and the page's `favicon` (kept if valid), newest first,
/// or removes its bookmark if it has one. Returns whether the page is bookmarked
/// afterwards, or why it cannot be.
pub fn toggle(
    bookmarks: &mut Vec<Bookmark>,
    url: &str,
    title: &str,
    favicon: Option<&str>,
) -> Result<bool, String> {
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
            favicon: favicon.filter(|f| valid_favicon(f)).map(str::to_string),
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
/// Titles are cleaned as when a bookmark is added; a favicon that cannot be kept is
/// dropped, and the bookmark kept without it.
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
                favicon: bookmark.favicon.filter(|f| valid_favicon(f)),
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
            favicon: None,
        }
    }

    const ICON: &str = "data:image/png;base64,iVBORw0KGgo=";

    #[test]
    fn a_bookmark_keeps_the_pages_favicon() {
        let mut list = Vec::new();
        toggle(&mut list, "https://a.test/", "A", Some(ICON)).unwrap();
        assert_eq!(list[0].favicon.as_deref(), Some(ICON));
    }

    #[test]
    fn only_small_png_data_favicons_are_kept() {
        let too_long = format!("data:image/png;base64,{}", "A".repeat(MAX_FAVICON_BYTES));
        for bad in [
            "https://evil.test/icon.png",
            "data:image/svg+xml;base64,PHN2Zz4=",
            "data:image/png;base64,\"><script>",
            "data:image/png;base64,",
            "DATA:IMAGE/PNG;BASE64,iVBORw0KGgo=",
            too_long.as_str(),
        ] {
            assert!(!valid_favicon(bad), "{bad}");
            let mut list = Vec::new();
            toggle(&mut list, "https://a.test/", "A", Some(bad)).unwrap();
            assert_eq!(list[0].favicon, None, "{bad}");
            assert!(!set_favicon(&mut list, "https://a.test/", bad), "{bad}");
        }
        assert!(valid_favicon(ICON));
    }

    #[test]
    fn a_visit_updates_the_favicon_of_its_bookmark_only() {
        let mut list = vec![mark("https://a.test/", "A"), mark("https://b.test/", "B")];
        assert!(set_favicon(&mut list, "https://a.test/", ICON));
        assert_eq!(list[0].favicon.as_deref(), Some(ICON));
        assert_eq!(list[1].favicon, None);
        // The same favicon again changes nothing, and nothing is to be saved.
        assert!(!set_favicon(&mut list, "https://a.test/", ICON));
        // A page that is not bookmarked gains nothing.
        assert!(!set_favicon(&mut list, "https://c.test/", ICON));
    }

    #[test]
    fn reading_drops_a_bad_favicon_but_keeps_the_bookmark() {
        let mut bad = mark("https://a.test/", "A");
        bad.favicon = Some("https://evil.test/x.png".to_string());
        let mut good = mark("https://b.test/", "B");
        good.favicon = Some(ICON.to_string());
        let (kept, warnings) = sanitized(vec![bad, good]);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].favicon, None);
        assert_eq!(kept[1].favicon.as_deref(), Some(ICON));
        assert!(warnings.is_empty());
    }

    #[test]
    fn toggling_adds_newest_first_then_removes() {
        let mut list = Vec::new();
        assert_eq!(toggle(&mut list, "https://a.test/", "A", None), Ok(true));
        assert_eq!(toggle(&mut list, "https://b.test/", "B", None), Ok(true));
        assert_eq!(
            list,
            [mark("https://b.test/", "B"), mark("https://a.test/", "A")]
        );
        assert_eq!(toggle(&mut list, "https://a.test/", "A", None), Ok(false));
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
            assert!(toggle(&mut Vec::new(), url, "t", None).is_err(), "{url}");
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
        toggle(
            &mut list,
            "https://a.test/",
            &format!("a\u{7}b\n{long}"),
            None,
        )
        .unwrap();
        assert!(list[0].title.starts_with("ab"));
        assert_eq!(list[0].title.chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn the_list_is_capped() {
        let mut list: Vec<Bookmark> = (0..MAX_BOOKMARKS)
            .map(|i| mark(&format!("https://{i}.test/"), ""))
            .collect();
        assert!(toggle(&mut list, "https://new.test/", "", None).is_err());
        // Removing still works at the cap.
        assert_eq!(toggle(&mut list, "https://0.test/", "", None), Ok(false));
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
