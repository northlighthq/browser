//! One reader per source's answer. Each takes the answer's text and returns at most
//! [`MAX_HITS`] cleaned results, or why it could not.
//!
//! When a source changes its markup or format, its reader here changes, with a new
//! fixture taken from a real answer and trimmed by hand, and the expected values
//! written by hand (`fixtures/`). A reader that finds nothing it recognises in a page
//! that is not a known block reports the page as unreadable, so a changed page shows
//! as a failure on the results page instead of as "no results".

use crate::link::{self, Strip};
use crate::source::{Failure, Hit, Source};
use crate::text;

mod brave;
mod duckduckgo;
mod json;

/// Most results kept from one answer.
pub const MAX_HITS: usize = 20;

pub fn parse(
    source: Source,
    keyed: bool,
    asked: &str,
    body: &str,
    strip: Strip,
) -> Result<Vec<Hit>, Failure> {
    match source {
        Source::Brave if keyed => json::brave_api(body, strip),
        Source::Brave => brave::parse(body, strip),
        Source::DuckDuckGo => duckduckgo::parse(body, strip),
        Source::Mwmbl => json::mwmbl(body, strip),
        Source::Wikipedia => json::wikipedia(body, asked),
        Source::Marginalia => json::marginalia(body, strip),
        Source::Wiby => json::wiby(body, strip),
        Source::Mojeek => json::mojeek(body, strip),
    }
}

/// A result with a known target, or `None` when the address is not acceptable.
fn hit(url: &str, title: &str, snippet: &str, strip: Strip) -> Option<Hit> {
    let url = link::clean(url, strip)?;
    let title = text::clean(title, text::MAX_TITLE);
    let host = link::host(&url);
    Some(Hit {
        title: if title.is_empty() {
            host.clone()
        } else {
            title
        },
        host,
        url: Some(url),
        via: None,
        shown_path: None,
        snippet: text::clean(snippet, text::MAX_SNIPPET),
    })
}

/// The text of a page for block detection: its start, where challenges say so.
fn head(body: &str) -> &str {
    let mut end = body.len().min(30_000);
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    &body[..end]
}
