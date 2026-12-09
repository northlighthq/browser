//! Merging the sources' answers into one list, as they arrive.
//!
//! Results with the same target ([`link::key`]) are one entry that names every
//! source that returned it. A result whose target a source hides (Brave's redirect)
//! joins an entry of the same host and title, and takes its direct address; until
//! one exists it keeps the redirect, marked.
//!
//! Ranking follows the usual metasearch rule: each source adds its weight divided by
//! the result's position, and the sum grows with the number of sources. The order is
//! only free until the list is [`settle`](Results::settle)d, when the page first
//! shows it; from then on entries keep their places and later ones go below, so
//! nothing the user is reading moves.

use crate::link;
use crate::source::{Hit, Source};
use serde::Serialize;

/// Most entries one search keeps, over all its pages.
pub const MAX_ENTRIES: usize = 300;

/// One result of the merged list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Where the result's link goes: the target, or a source's redirect when `via`.
    pub url: String,
    /// The link passes through a source's redirect (which source: the first of
    /// `sources`), so that source learns the result was opened.
    pub via: bool,
    pub host: String,
    /// The path shown under the title: of the address, or as the source wrote it.
    pub path: String,
    pub title: String,
    pub snippet: String,
    /// Every source that returned it, in the order they did.
    pub sources: Vec<Source>,
    #[serde(skip)]
    score: f64,
    #[serde(skip)]
    key: Option<String>,
    #[serde(skip)]
    match_title: String,
}

/// The merged results of one search.
#[derive(Debug, Default)]
pub struct Results {
    entries: Vec<Entry>,
    /// Entries before this index keep their places.
    fixed: usize,
    settled: bool,
}

/// The title as entries are matched by: letters and digits, lowercase.
fn match_title(title: &str) -> String {
    title
        .trim_end_matches('…')
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Results {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether the order is fixed (see [`Results::settle`]).
    pub fn settled(&self) -> bool {
        self.settled
    }

    /// Fixes the order of the entries there are: from now on they keep their places.
    pub fn settle(&mut self) {
        self.fixed = self.entries.len();
        self.settled = true;
    }

    /// Adds `source`'s answer for page `page` (from 1).
    pub fn add(&mut self, source: Source, page: u32, hits: &[Hit]) {
        let mut fresh = Vec::new();
        for (i, hit) in hits.iter().enumerate() {
            let position = (page.saturating_sub(1) as usize) * 10 + i + 1;
            let gain = source.weight() / position as f64;
            let title = match_title(&hit.title);
            let found = match &hit.url {
                Some(url) => {
                    let key = link::key(url);
                    self.entries
                        .iter()
                        .position(|e| e.key.as_deref() == Some(key.as_str()))
                        .or_else(|| {
                            // A hidden target of the same host and title is this one.
                            self.entries.iter().position(|e| {
                                e.via
                                    && e.host == hit.host
                                    && !title.is_empty()
                                    && e.match_title == title
                            })
                        })
                }
                None => self.entries.iter().position(|e| {
                    e.host == hit.host && !title.is_empty() && e.match_title == title
                }),
            };
            match found {
                Some(at) => {
                    let Some(entry) = self.entries.get_mut(at) else {
                        continue;
                    };
                    if !entry.sources.contains(&source) {
                        entry.sources.push(source);
                        entry.score += gain;
                    }
                    if entry.via
                        && let Some(url) = &hit.url
                    {
                        entry.url = url.clone();
                        entry.via = false;
                        entry.key = Some(link::key(url));
                        entry.path = path_of(url);
                    }
                    if entry.snippet.is_empty() {
                        entry.snippet = hit.snippet.clone();
                    }
                }
                None => {
                    if self.entries.len() + fresh.len() >= MAX_ENTRIES {
                        continue;
                    }
                    let (url, via, path) = match (&hit.url, &hit.via) {
                        (Some(url), _) => (url.clone(), false, path_of(url)),
                        (None, Some(via)) => (
                            via.clone(),
                            true,
                            hit.shown_path.clone().unwrap_or_default(),
                        ),
                        (None, None) => continue,
                    };
                    fresh.push(Entry {
                        key: (!via).then(|| link::key(&url)),
                        url,
                        via,
                        host: hit.host.clone(),
                        path,
                        title: hit.title.clone(),
                        snippet: hit.snippet.clone(),
                        sources: vec![source],
                        score: gain,
                        match_title: title,
                    });
                }
            }
        }
        self.entries.extend(fresh);
        if self.settled {
            // Later answers go below what is shown, ranked among themselves.
            let fixed = self.fixed.min(self.entries.len());
            let rank = |e: &Entry| e.score * e.sources.len() as f64;
            if let Some(later) = self.entries.get_mut(fixed..) {
                later.sort_by(|a, b| rank(b).total_cmp(&rank(a)));
            }
            self.fixed = self.entries.len();
            return;
        }
        let fixed = self.fixed.min(self.entries.len());
        let rank = |e: &Entry| e.score * e.sources.len() as f64;
        // Stable: equal scores keep the order they arrived in.
        if let Some(later) = self.entries.get_mut(fixed..) {
            later.sort_by(|a, b| rank(b).total_cmp(&rank(a)));
        }
    }
}

/// The path and query of an address, as shown under a title.
fn path_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let tail = rest.find('/').and_then(|i| rest.get(i..)).unwrap_or("");
    let tail = tail.split('#').next().unwrap_or("");
    if tail == "/" {
        String::new()
    } else {
        tail.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(url: &str, title: &str) -> Hit {
        Hit {
            url: Some(url.to_string()),
            via: None,
            host: link::host(url),
            shown_path: None,
            title: title.to_string(),
            snippet: String::new(),
        }
    }

    fn hidden(host: &str, title: &str) -> Hit {
        Hit {
            url: None,
            via: Some(format!("https://search.brave.com/go/v1/{host}")),
            host: host.to_string(),
            shown_path: Some("docs › page".to_string()),
            title: title.to_string(),
            snippet: String::new(),
        }
    }

    fn urls(r: &Results) -> Vec<&str> {
        r.entries().iter().map(|e| e.url.as_str()).collect()
    }

    #[test]
    fn the_same_target_is_one_entry_naming_every_source() {
        let mut r = Results::default();
        r.add(
            Source::Mwmbl,
            1,
            &[h("https://www.a.test/x/", "A"), h("https://b.test/", "B")],
        );
        r.add(Source::Wikipedia, 1, &[h("http://a.test/x#top", "A again")]);
        assert_eq!(r.entries().len(), 2);
        assert_eq!(r.entries()[0].sources, [Source::Mwmbl, Source::Wikipedia]);
        assert_eq!(r.entries()[0].title, "A");
    }

    #[test]
    fn before_settling_more_sources_and_better_positions_rank_higher() {
        // Hand-computed: c is second for Mwmbl (0.8/2) and first for Brave (1/1):
        // (0.4 + 1.0) * 2 = 2.8; a is first for Mwmbl only: 0.8; b second for Brave: 0.5.
        let mut r = Results::default();
        r.add(
            Source::Mwmbl,
            1,
            &[h("https://a.test/", "A"), h("https://c.test/", "C")],
        );
        r.add(
            Source::Brave,
            1,
            &[h("https://c.test/", "C"), h("https://b.test/", "B")],
        );
        assert_eq!(
            urls(&r),
            ["https://c.test/", "https://a.test/", "https://b.test/"]
        );
    }

    #[test]
    fn after_settling_nothing_shown_moves_and_new_results_go_below() {
        let mut r = Results::default();
        r.add(Source::Wiby, 1, &[h("https://a.test/", "A")]);
        r.settle();
        r.add(
            Source::Brave,
            1,
            &[
                h("https://b.test/", "B"),
                h("https://c.test/", "C"),
                h("https://a.test/", "A"),
            ],
        );
        assert_eq!(
            urls(&r),
            ["https://a.test/", "https://b.test/", "https://c.test/"]
        );
        assert_eq!(r.entries()[0].sources, [Source::Wiby, Source::Brave]);
        r.add(Source::Brave, 2, &[h("https://d.test/", "D")]);
        assert_eq!(r.entries().last().unwrap().url, "https://d.test/");
    }

    #[test]
    fn a_hidden_target_takes_the_direct_address_another_source_found() {
        let mut r = Results::default();
        r.add(Source::Brave, 1, &[hidden("docs.test", "The Page…")]);
        assert!(r.entries()[0].via);
        assert_eq!(r.entries()[0].path, "docs › page");
        r.add(
            Source::Mwmbl,
            1,
            &[h("https://docs.test/the/page", "The page")],
        );
        assert_eq!(r.entries().len(), 1);
        let e = &r.entries()[0];
        assert_eq!(
            (e.url.as_str(), e.via, e.path.as_str()),
            ("https://docs.test/the/page", false, "/the/page")
        );
        assert_eq!(e.sources, [Source::Brave, Source::Mwmbl]);
        // And the other way round.
        let mut r = Results::default();
        r.add(
            Source::Mwmbl,
            1,
            &[h("https://docs.test/the/page", "The page")],
        );
        r.add(
            Source::Brave,
            1,
            &[
                hidden("docs.test", "The page"),
                hidden("docs.test", "Another page"),
            ],
        );
        assert_eq!(r.entries().len(), 2);
        assert!(!r.entries()[0].via && r.entries()[1].via);
    }

    #[test]
    fn a_same_title_on_another_host_is_not_the_same_result() {
        let mut r = Results::default();
        r.add(Source::Brave, 1, &[hidden("evil.test", "Bank login")]);
        r.add(
            Source::Mwmbl,
            1,
            &[h("https://bank.test/login", "Bank login")],
        );
        assert_eq!(r.entries().len(), 2);
        assert!(r.entries().iter().any(|e| e.via && e.host == "evil.test"));
    }

    #[test]
    fn the_list_is_bounded() {
        let mut r = Results::default();
        for page in 1..=40 {
            let hits: Vec<Hit> = (0..10)
                .map(|i| h(&format!("https://p{page}-{i}.test/"), "x"))
                .collect();
            r.add(Source::Brave, page, &hits);
        }
        assert_eq!(r.entries().len(), MAX_ENTRIES);
    }
}
