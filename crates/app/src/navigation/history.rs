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
}

/// Records a visit to `url`, moving it to the front if already known. Only web pages are
/// kept; internal pages and blank tabs are not worth suggesting.
pub fn record(visits: &mut Vec<Visit>, url: &str, title: &str) {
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
        },
    );
    visits.truncate(MAX_ENTRIES);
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
    let matches = |url: &str, title: &str| {
        let haystack = format!("{} {}", strip_scheme(url), title).to_lowercase();
        words.iter().all(|w| haystack.contains(w))
    };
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

/// Up to `limit` recently visited sites, one page per host (its most recent visit),
/// most recent first. The new tab page shows them.
pub fn recent_sites(visits: &[Visit], limit: usize) -> Vec<&Visit> {
    let mut hosts: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for v in visits {
        if out.len() >= limit {
            break;
        }
        let host = host_of(&v.url);
        if !hosts.contains(&host) {
            hosts.push(host);
            out.push(v);
        }
    }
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
    fn recent_sites_keep_the_latest_page_of_each_host() {
        let v = visits(&[
            ("https://a.test/1", "A one"),
            ("https://b.test/", "B"),
            ("https://a.test/2", "A two"),
            ("https://www.c.test/", "C"),
        ]);
        // The first entry is the most recent visit.
        let titles: Vec<&str> = recent_sites(&v, 10)
            .iter()
            .map(|v| v.title.as_str())
            .collect();
        assert_eq!(titles, ["A one", "B", "C"]);
        assert_eq!(recent_sites(&v, 2).len(), 2);
    }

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
            record(&mut v, url, title);
        }
        v
    }

    #[test]
    fn records_web_pages_most_recent_first_without_duplicates() {
        let mut v = Vec::new();
        record(&mut v, "https://a.test/", "A");
        record(&mut v, "about:blank", "");
        record(&mut v, "data:text/html,x", "");
        record(&mut v, "https://b.test/", "B");
        record(&mut v, "https://a.test/", "");
        let urls: Vec<&str> = v.iter().map(|v| v.url.as_str()).collect();
        assert_eq!(urls, ["https://a.test/", "https://b.test/"]);
        // A revisit without a title keeps the known title.
        assert_eq!(v[0].title, "A");
    }

    #[test]
    fn forgets_the_oldest_visit_beyond_the_limit() {
        let mut v = Vec::new();
        for i in 0..=MAX_ENTRIES {
            record(&mut v, &format!("https://x.test/{i}"), "");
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
                title: "Bee".into()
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
    fn respects_the_limit() {
        let mut v = Vec::new();
        for i in 0..20 {
            record(&mut v, &format!("https://x.test/{i}"), "page");
        }
        assert_eq!(suggest(&v, &[], "page", 5).len(), 5);
    }
}
