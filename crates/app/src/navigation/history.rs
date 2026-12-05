//! Pages visited in this session, and address-bar suggestions drawn from them.
//!
//! History lives in memory only: readable browsing history on disk is what infostealers
//! collect, so nothing here is written out until an encrypted store exists.

/// Most pages remembered per session; the oldest visit is forgotten first.
pub const MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    pub url: String,
    pub title: String,
    /// When the page was last visited, in seconds since the Unix epoch.
    pub at: i64,
}

/// Records a visit to `url` at `at` (seconds since the Unix epoch), moving it to the
/// front if already known. Only web pages are kept; internal pages and blank tabs are
/// not worth suggesting.
pub fn record(visits: &mut Vec<Visit>, url: &str, title: &str, at: i64) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    let title = match visits.iter().position(|v| v.url == url) {
        Some(i) => {
            let old = visits.remove(i);
            if title.is_empty() {
                old.title
            } else {
                title.to_string()
            }
        }
        None => title.to_string(),
    };
    visits.insert(
        0,
        Visit {
            url: url.to_string(),
            title,
            at,
        },
    );
    visits.truncate(MAX_ENTRIES);
}

/// The visits matching `query`, most recent first: all of them for an empty query,
/// otherwise those whose address (without the scheme) or title contains every word of
/// it, ignoring case, as the address bar's suggestions match.
pub fn search<'a>(visits: &'a [Visit], query: &str) -> Vec<&'a Visit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    visits
        .iter()
        .filter(|v| matches_words(&words, &v.url, &v.title))
        .collect()
}

/// Forgets the visit to `url`; whether there was one.
pub fn forget(visits: &mut Vec<Visit>, url: &str) -> bool {
    let before = visits.len();
    visits.retain(|v| v.url != url);
    visits.len() != before
}

fn matches_words(words: &[String], url: &str, title: &str) -> bool {
    let haystack = format!("{} {}", strip_scheme(url), title).to_lowercase();
    words.iter().all(|w| haystack.contains(w.as_str()))
}

/// Updates the title of a recorded page without changing the order.
pub fn retitle(visits: &mut [Visit], url: &str, title: &str) {
    if let Some(v) = visits.iter_mut().find(|v| v.url == url) {
        v.title = title.to_string();
    }
}

/// A suggestion for the address bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    /// Open in tab `tab`: choosing it switches there instead of loading the page again.
    pub tab: Option<u32>,
}

/// Up to `limit` suggestions for `input`: open tabs first, then history, most recent
/// first. A page matches when every word of the input appears in its address (without
/// the scheme) or title, ignoring case.
pub fn suggest(
    visits: &[Visit],
    open_tabs: &[(u32, &str, &str)],
    input: &str,
    limit: usize,
) -> Vec<Suggestion> {
    let words: Vec<String> = input.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let matches = |url: &str, title: &str| matches_words(&words, url, title);
    let mut out: Vec<Suggestion> = Vec::new();
    for &(id, url, title) in open_tabs {
        if (url.starts_with("http://") || url.starts_with("https://")) && matches(url, title) {
            out.push(Suggestion {
                url: url.to_string(),
                title: title.to_string(),
                tab: Some(id),
            });
        }
    }
    for v in visits {
        if out.len() >= limit {
            break;
        }
        if matches(&v.url, &v.title) && !out.iter().any(|s| s.url == v.url) {
            out.push(Suggestion {
                url: v.url.clone(),
                title: v.title.clone(),
                tab: None,
            });
        }
    }
    out.truncate(limit);
    out
}

/// The host of a web address, without port, user information or a leading `www.`.
pub fn host_of(url: &str) -> &str {
    let rest = strip_scheme(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split(':').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host)
}

fn strip_scheme(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_ignores_scheme_port_credentials_and_www() {
        assert_eq!(
            host_of("https://www.example.org:8443/path?q=1"),
            "example.org"
        );
        assert_eq!(host_of("http://user:pw@example.org/"), "example.org");
        assert_eq!(host_of("https://example.org#x"), "example.org");
        assert_eq!(host_of("https://sub.example.org"), "sub.example.org");
    }

    fn visits(urls: &[(&str, &str)]) -> Vec<Visit> {
        let mut v = Vec::new();
        for (url, title) in urls.iter().rev() {
            record(&mut v, url, title, 0);
        }
        v
    }

    #[test]
    fn records_web_pages_most_recent_first_without_duplicates() {
        let mut v = Vec::new();
        record(&mut v, "https://a.test/", "A", 1);
        record(&mut v, "about:blank", "", 2);
        record(&mut v, "data:text/html,x", "", 3);
        record(&mut v, "https://b.test/", "B", 4);
        record(&mut v, "https://a.test/", "", 5);
        let urls: Vec<&str> = v.iter().map(|v| v.url.as_str()).collect();
        assert_eq!(urls, ["https://a.test/", "https://b.test/"]);
        // A revisit without a title keeps the known title and takes the new time.
        assert_eq!(v[0].title, "A");
        assert_eq!(v[0].at, 5);
    }

    #[test]
    fn forgets_the_oldest_visit_beyond_the_limit() {
        let mut v = Vec::new();
        for i in 0..=MAX_ENTRIES {
            record(&mut v, &format!("https://x.test/{i}"), "", 0);
        }
        assert_eq!(v.len(), MAX_ENTRIES);
        assert_eq!(v.last().unwrap().url, "https://x.test/1");
    }

    #[test]
    fn retitling_keeps_the_order() {
        let mut v = visits(&[("https://a.test/", "A"), ("https://b.test/", "B")]);
        retitle(&mut v, "https://b.test/", "Bee");
        assert_eq!(
            v[1],
            Visit {
                url: "https://b.test/".into(),
                title: "Bee".into(),
                at: 0,
            }
        );
    }

    #[test]
    fn every_word_must_match_url_or_title() {
        let v = visits(&[
            ("https://docs.rs/tokio", "tokio - Rust"),
            ("https://kernel.org/doc/cgroup-v2", "Control Group v2"),
        ]);
        let urls = |input| -> Vec<String> {
            suggest(&v, &[], input, 8)
                .into_iter()
                .map(|s| s.url)
                .collect()
        };
        assert_eq!(urls("TOKIO"), ["https://docs.rs/tokio"]);
        assert_eq!(urls("control v2"), ["https://kernel.org/doc/cgroup-v2"]);
        assert!(urls("tokio cgroup").is_empty());
        // The scheme is not matched, so "https" does not match everything.
        assert!(urls("https").is_empty());
        assert!(urls("   ").is_empty());
    }

    #[test]
    fn open_tabs_come_first_and_are_not_repeated_from_history() {
        let v = visits(&[
            ("https://docs.rs/tokio", "tokio - Rust"),
            ("https://docs.rs/serde", "serde"),
        ]);
        let tabs = [(7, "https://docs.rs/serde", "serde")];
        let s = suggest(&v, &tabs, "docs", 8);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].tab, Some(7));
        assert_eq!(s[0].url, "https://docs.rs/serde");
        assert_eq!(s[1].url, "https://docs.rs/tokio");
        assert_eq!(s[1].tab, None);
    }

    #[test]
    fn search_lists_everything_for_no_words_and_matches_every_word_otherwise() {
        let v = visits(&[
            ("https://docs.rs/tokio", "tokio - Rust"),
            ("https://kernel.org/doc/cgroup-v2", "Control Group v2"),
        ]);
        let urls = |query| -> Vec<&str> {
            search(&v, query)
                .into_iter()
                .map(|v| v.url.as_str())
                .collect()
        };
        assert_eq!(
            urls("  "),
            ["https://docs.rs/tokio", "https://kernel.org/doc/cgroup-v2"]
        );
        assert_eq!(urls("GROUP kernel"), ["https://kernel.org/doc/cgroup-v2"]);
        assert!(urls("tokio kernel").is_empty());
        assert!(urls("https").is_empty());
    }

    #[test]
    fn forgetting_removes_only_that_page() {
        let mut v = visits(&[("https://a.test/", "A"), ("https://b.test/", "B")]);
        assert!(forget(&mut v, "https://a.test/"));
        assert!(!forget(&mut v, "https://a.test/"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].url, "https://b.test/");
    }

    #[test]
    fn respects_the_limit() {
        let mut v = Vec::new();
        for i in 0..20 {
            record(&mut v, &format!("https://x.test/{i}"), "page", 0);
        }
        assert_eq!(suggest(&v, &[], "page", 5).len(), 5);
    }
}
