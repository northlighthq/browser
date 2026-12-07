//! The sources card beside Search's results (ADR 0070): which sources it asks, the one
//! request each gets for a search, and how each answer becomes the few items the card
//! shows, with the attribution each source's terms ask for.
//!
//! The card is the browser's own panel, never part of DuckDuckGo's page. Each source
//! is asked once for each search the user makes from the address bar, and never
//! before: nothing here runs for suggestions, for the next page or in the background.
//! Answers are hostile input and are read like the other sources' (`adapters`): only
//! http(s) addresses and plain, bounded text leave this module.

use crate::html;
use crate::link;
use crate::source::{Failure, Request, wiki_language};
use crate::text;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Most items the card shows from one source.
pub const MAX_ITEMS: usize = 3;

/// A source the card asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CardSource {
    Wikipedia,
    Wikidata,
    StackOverflow,
    GitHub,
    HackerNews,
}

impl CardSource {
    /// Every source, in the order the card shows them.
    pub const ALL: [CardSource; 5] = [
        CardSource::Wikipedia,
        CardSource::Wikidata,
        CardSource::StackOverflow,
        CardSource::GitHub,
        CardSource::HackerNews,
    ];

    /// The source's name as the card shows it.
    pub fn name(self) -> &'static str {
        match self {
            CardSource::Wikipedia => "Wikipedia",
            CardSource::Wikidata => "Wikidata",
            CardSource::StackOverflow => "Stack Overflow",
            CardSource::GitHub => "GitHub",
            CardSource::HackerNews => "Hacker News",
        }
    }

    /// The line under the source's items naming where they come from and their
    /// licence, as each source's terms ask (docs/spikes/metasearch-sources.md).
    pub fn credit(self) -> &'static str {
        match self {
            CardSource::Wikipedia => "From Wikipedia, CC BY-SA 4.0",
            CardSource::Wikidata => "From Wikidata, CC0",
            // The API terms ask that the Stack Exchange Network be shown as the source;
            // each item names its author and licence too (CC BY-SA).
            CardSource::StackOverflow => "From Stack Overflow, part of the Stack Exchange Network",
            CardSource::GitHub => "From GitHub",
            CardSource::HackerNews => "From Hacker News, through Algolia's search",
        }
    }
}

/// One item of the card: a link with a title, a line of text and short facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub title: String,
    /// An http(s) address.
    pub url: String,
    /// A line describing the item; may be empty.
    pub detail: String,
    /// Short facts (stars, points, the author and licence), each shown as it is.
    pub facts: Vec<String>,
    /// A second link, such as a story's discussion, with its label.
    pub also: Option<Also>,
}

/// A second link of an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Also {
    pub label: String,
    pub url: String,
}

const JSON: &str = "application/json";

/// The one request `source` gets for `query`, with `language` the user's locale (for
/// the Wikipedia edition and Wikidata's labels).
pub fn request(source: CardSource, query: &str, language: &str) -> Request {
    let q = link::encode(query);
    let lang = wiki_language(language);
    let n = MAX_ITEMS;
    let (url, accept) = match source {
        CardSource::Wikipedia => (
            format!(
                "https://{lang}.wikipedia.org/w/api.php?action=query&list=search&srsearch={q}&srlimit={n}&srprop=snippet&format=json&formatversion=2&utf8=1"
            ),
            JSON,
        ),
        CardSource::Wikidata => (
            format!(
                "https://www.wikidata.org/w/api.php?action=wbsearchentities&search={q}&language={lang}&uselang={lang}&type=item&limit={n}&format=json"
            ),
            JSON,
        ),
        CardSource::StackOverflow => (
            format!(
                "https://api.stackexchange.com/2.3/search/advanced?q={q}&site=stackoverflow&pagesize={n}&order=desc&sort=relevance"
            ),
            JSON,
        ),
        // GitHub documents this media type for its REST API.
        CardSource::GitHub => (
            format!("https://api.github.com/search/repositories?q={q}&per_page={n}"),
            "application/vnd.github+json",
        ),
        CardSource::HackerNews => (
            format!("https://hn.algolia.com/api/v1/search?query={q}&tags=story&hitsPerPage={n}"),
            JSON,
        ),
    };
    Request {
        url,
        accept,
        headers: Vec::new(),
    }
}

/// Why a source answered with HTTP status `status`, in words for the card.
pub fn status_text(source: CardSource, status: i32) -> String {
    match (source, status) {
        // GitHub answers 403 when its limit for searches without an account is used
        // up (10 a minute for an address), and 429 too.
        (CardSource::GitHub, 403) | (_, 429) => {
            "too many searches from this address for now; try again in a minute".to_string()
        }
        (_, 401 | 403) => "it refused the request".to_string(),
        (_, 500..=599) => format!("it is having trouble (HTTP {status})"),
        _ => format!("it answered with HTTP status {status}"),
    }
}

/// The items `source` answered to the request for `asked` (the address it was sent
/// to), from the answer's `body`.
pub fn answer(source: CardSource, asked: &str, body: &[u8]) -> Result<Vec<Item>, Failure> {
    let text =
        std::str::from_utf8(body).map_err(|_| Failure::Unreadable("not UTF-8".to_string()))?;
    let items = match source {
        CardSource::Wikipedia => wikipedia(text, asked)?,
        CardSource::Wikidata => wikidata(text)?,
        CardSource::StackOverflow => stack_overflow(text)?,
        CardSource::GitHub => github(text)?,
        CardSource::HackerNews => hacker_news(text)?,
    };
    Ok(items.into_iter().flatten().take(MAX_ITEMS).collect())
}

fn read<T: DeserializeOwned>(body: &str) -> Result<T, Failure> {
    serde_json::from_str(body)
        .map_err(|e| Failure::Unreadable(format!("not the JSON expected: {e}")))
}

/// An item, or `None` when its address is not an acceptable http(s) address.
fn item(
    url: &str,
    title: &str,
    detail: &str,
    facts: Vec<String>,
    also: Option<Also>,
) -> Option<Item> {
    let url = link::clean(url, &|_| None)?;
    let title = text::clean(title, text::MAX_TITLE);
    Some(Item {
        title: if title.is_empty() {
            link::host(&url)
        } else {
            title
        },
        url,
        detail: text::clean(detail, text::MAX_SNIPPET),
        facts: facts
            .iter()
            .map(|f| text::clean(f, 80))
            .filter(|f| !f.is_empty())
            .collect(),
        also,
    })
}

/// A count as the card shows it: `987`, `1.2k`, `34k`, `1.5M`.
pub fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => trimmed(n as f64 / 1_000.0, "k"),
        10_000..1_000_000 => format!("{}k", n / 1_000),
        _ => trimmed(n as f64 / 1_000_000.0, "M"),
    }
}

/// `value` with one decimal, without a trailing `.0`, and `unit`.
fn trimmed(value: f64, unit: &str) -> String {
    let tenths = (value * 10.0).floor() / 10.0;
    let shown = format!("{tenths:.1}");
    format!("{}{unit}", shown.strip_suffix(".0").unwrap_or(&shown))
}

/// Wikimedia's search (`list=search`): article addresses of the edition asked.
fn wikipedia(body: &str, asked: &str) -> Result<Vec<Option<Item>>, Failure> {
    let hits = crate::adapters::parse(
        crate::source::Source::Wikipedia,
        false,
        asked,
        body,
        &|_| None,
    )?;
    Ok(hits
        .into_iter()
        .map(|h| {
            let url = h.url?;
            Some(Item {
                title: h.title,
                url,
                detail: h.snippet,
                facts: Vec::new(),
                also: None,
            })
        })
        .collect())
}

/// Wikidata's `wbsearchentities`: items by label, with their description and id.
fn wikidata(body: &str) -> Result<Vec<Option<Item>>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        search: Vec<Entity>,
    }
    #[derive(Deserialize)]
    struct Entity {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        description: String,
    }
    let answer: Answer = read(body)?;
    Ok(answer
        .search
        .iter()
        .map(|e| {
            // An id is a Q followed by digits; anything else is not linked.
            let id = e.id.strip_prefix('Q')?;
            if id.is_empty() || id.len() > 12 || !id.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let label = if e.label.is_empty() { &e.id } else { &e.label };
            item(
                &format!("https://www.wikidata.org/wiki/{}", e.id),
                label,
                &e.description,
                vec![e.id.clone()],
                None,
            )
        })
        .collect())
}

/// The CC BY-SA version of Stack Exchange content created at `created` (seconds since
/// 1970): 2.5 before 2011-04-08, 3.0 before 2018-05-02, 4.0 since (Stack Overflow's
/// licensing page).
pub fn stack_licence(created: i64) -> &'static str {
    // 2011-04-08T00:00:00Z and 2018-05-02T00:00:00Z.
    if created < 1_302_220_800 {
        "CC BY-SA 2.5"
    } else if created < 1_525_219_200 {
        "CC BY-SA 3.0"
    } else {
        "CC BY-SA 4.0"
    }
}

/// Stack Exchange's `search/advanced` on Stack Overflow: questions with their score,
/// answers, author and licence. Titles and names come with HTML character references.
fn stack_overflow(body: &str) -> Result<Vec<Option<Item>>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        items: Vec<Question>,
    }
    #[derive(Deserialize)]
    struct Question {
        title: String,
        link: String,
        #[serde(default)]
        score: i64,
        #[serde(default)]
        answer_count: u64,
        #[serde(default)]
        is_answered: bool,
        creation_date: i64,
        owner: Option<Owner>,
    }
    #[derive(Deserialize)]
    struct Owner {
        display_name: Option<String>,
    }
    let answer: Answer = read(body)?;
    Ok(answer
        .items
        .iter()
        .map(|q| {
            let author = q
                .owner
                .as_ref()
                .and_then(|o| o.display_name.as_deref())
                .map(html::decode)
                .unwrap_or_else(|| "an unknown author".to_string());
            let answers = match q.answer_count {
                1 => "1 answer".to_string(),
                n => format!("{} answers", count(n)),
            };
            let mut facts = vec![format!("{} votes", q.score), answers];
            if q.is_answered {
                facts.push("answered".to_string());
            }
            facts.push(format!("by {author}, {}", stack_licence(q.creation_date)));
            item(&q.link, &html::decode(&q.title), "", facts, None)
        })
        .collect())
}

/// GitHub's repository search: repositories with their description, stars and
/// language.
fn github(body: &str) -> Result<Vec<Option<Item>>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        items: Vec<Repository>,
    }
    #[derive(Deserialize)]
    struct Repository {
        full_name: String,
        html_url: String,
        description: Option<String>,
        #[serde(default)]
        stargazers_count: u64,
        language: Option<String>,
    }
    let answer: Answer = read(body)?;
    Ok(answer
        .items
        .iter()
        .map(|r| {
            let mut facts = vec![format!("{} stars", count(r.stargazers_count))];
            facts.extend(r.language.clone());
            item(
                &r.html_url,
                &r.full_name,
                r.description.as_deref().unwrap_or(""),
                facts,
                None,
            )
        })
        .collect())
}

/// Hacker News stories from Algolia's search: the story's link (its discussion when it
/// has none), points and comments, and the discussion as a second link.
fn hacker_news(body: &str) -> Result<Vec<Option<Item>>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        hits: Vec<Story>,
    }
    #[derive(Deserialize)]
    struct Story {
        #[serde(rename = "objectID")]
        object_id: String,
        title: Option<String>,
        url: Option<String>,
        points: Option<u64>,
        num_comments: Option<u64>,
    }
    let answer: Answer = read(body)?;
    Ok(answer
        .hits
        .iter()
        .map(|s| {
            if s.object_id.is_empty()
                || s.object_id.len() > 12
                || !s.object_id.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let discussion = format!("https://news.ycombinator.com/item?id={}", s.object_id);
            let comments = s.num_comments.unwrap_or(0);
            let facts = vec![
                format!("{} points", count(s.points.unwrap_or(0))),
                match comments {
                    1 => "1 comment".to_string(),
                    n => format!("{} comments", count(n)),
                },
            ];
            // A story without its own link (Ask HN) is its discussion.
            let own = s
                .url
                .as_deref()
                .filter(|u| !u.is_empty())
                .and_then(|u| link::clean(u, &|_| None));
            let (url, also) = match own {
                Some(url) => (
                    url,
                    Some(Also {
                        label: "Discussion".to_string(),
                        url: discussion,
                    }),
                ),
                None => (discussion, None),
            };
            item(&url, s.title.as_deref().unwrap_or(""), "", facts, also)
        })
        .collect())
}

#[cfg(test)]
mod tests;
