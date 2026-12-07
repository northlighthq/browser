//! The sources a search can ask: what each receives, what its terms say, which
//! categories it serves, the request a search makes, and what its answer means.
//!
//! A source is asked once per search the user makes, and for the next page only when
//! the user asks for it: [`request`] builds that one request and nothing calls it
//! otherwise (ADR 0070). The answer is judged by [`answer`]: results, a block or
//! challenge, or a failure, which the results page shows and never hides.

use crate::adapters;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Whether DuckDuckGo is on by default in the web category. Its acceptable use policy
/// forbids displaying its results within another service (docs/spikes/metasearch-
/// terms.md), so it is off until the project decides otherwise.
pub const DUCKDUCKGO_ON_BY_DEFAULT: bool = false;

/// A source of results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Brave,
    Mwmbl,
    Wikipedia,
    #[serde(rename = "duckduckgo")]
    DuckDuckGo,
    Marginalia,
    Wiby,
    Mojeek,
}

/// What kind of results a search asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Web,
    Knowledge,
}

impl Category {
    /// Every category, web first: the order of the results page's tabs.
    pub const ALL: [Category; 2] = [Category::Web, Category::Knowledge];

    pub fn name(self) -> &'static str {
        match self {
            Category::Web => "Web",
            Category::Knowledge => "Knowledge",
        }
    }

    /// The category named `id` in an address (`web`, `knowledge`).
    pub fn from_id(id: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.id() == id)
    }

    pub fn id(self) -> &'static str {
        match self {
            Category::Web => "web",
            Category::Knowledge => "knowledge",
        }
    }
}

/// How a source uses an API key the user pastes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum KeyUse {
    /// The source takes no key.
    None,
    /// With a key the source uses its official API; without one, its web page.
    Optional,
    /// The source works only with the user's own key.
    Required,
}

/// What the browser and the user need to know about a source.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub source: Source,
    pub name: &'static str,
    /// Where the source is; shown with its name.
    pub home: &'static str,
    pub categories: &'static [Category],
    /// What the source receives with each search, in one line.
    pub receives: &'static str,
    /// What its terms say about this use, in one line.
    pub terms: &'static str,
    /// Its terms object to this use: the settings say so plainly.
    pub terms_object: bool,
    pub key: KeyUse,
    /// Answers more than one page.
    pub pages: bool,
}

/// What every source receives: the request comes from the user's address, with the
/// query, and never with cookies, a referrer or the source's own scripts.
pub const RECEIVES_ALWAYS: &str = "your IP address and the query, with the browser's usual User-Agent and language; no cookies, no referrer, none of its scripts run";

impl Source {
    /// Every source, in the order the settings list them.
    pub const ALL: [Source; 7] = [
        Source::Brave,
        Source::Mwmbl,
        Source::Wikipedia,
        Source::DuckDuckGo,
        Source::Marginalia,
        Source::Wiby,
        Source::Mojeek,
    ];

    pub fn info(self) -> Info {
        use Category::*;
        let (name, home, categories, receives, terms, terms_object, key, pages) = match self {
            Source::Brave => (
                "Brave Search",
                "search.brave.com",
                &[Web][..],
                "Its links lead through Brave's own redirect, so Brave also learns which result you open, unless another source found the same page or you add your Brave Search API key.",
                "Its robots.txt asks crawlers to stay out of searches; its site terms say nothing of other programs. The API, with your own key, is billed to you by Brave.",
                false,
                KeyUse::Optional,
                true,
            ),
            Source::Mwmbl => (
                "Mwmbl",
                "mwmbl.org",
                &[Web][..],
                "A small, independent, non-profit index built by volunteers.",
                "Its terms forbid scraping and excessive automated queries; the browser sends one request per search you make. Its data is CC BY-NC-SA.",
                false,
                KeyUse::None,
                false,
            ),
            Source::Wikipedia => (
                "Wikipedia",
                "wikipedia.org",
                &[Web, Knowledge][..],
                "Searches Wikipedia's articles in your language through Wikimedia's public API.",
                "Wikimedia's API is meant for programs; its text is CC BY-SA 4.0.",
                false,
                KeyUse::None,
                true,
            ),
            Source::DuckDuckGo => (
                "DuckDuckGo",
                "duckduckgo.com",
                &[Web][..],
                "Asks DuckDuckGo's HTML page, which shows Bing's and its own results; its ads are removed.",
                "Its acceptable use policy forbids displaying its results within another service, which this page does.",
                true,
                KeyUse::None,
                true,
            ),
            Source::Marginalia => (
                "Marginalia",
                "marginalia-search.com",
                &[Web][..],
                "An independent index of the small, non-commercial web, asked with its shared public key.",
                "The shared key is meant for experiments and is often busy; its data is CC BY-NC-SA.",
                false,
                KeyUse::None,
                false,
            ),
            Source::Wiby => (
                "Wiby",
                "wiby.me",
                &[Web][..],
                "A small index of hand-submitted, lightweight pages.",
                "Its terms were not found.",
                false,
                KeyUse::None,
                false,
            ),
            Source::Mojeek => (
                "Mojeek",
                "mojeek.com",
                &[Web][..],
                "Asked only through its official API with your own key, which Mojeek bills to you.",
                "Its terms forbid automated use of its site, so only the API is used.",
                false,
                KeyUse::Required,
                true,
            ),
        };
        Info {
            source: self,
            name,
            home,
            categories,
            receives,
            terms,
            terms_object,
            key,
            pages,
        }
    }

    /// The id used in settings and addresses (`brave`, `duckduckgo`).
    pub fn id(self) -> &'static str {
        match self {
            Source::Brave => "brave",
            Source::Mwmbl => "mwmbl",
            Source::Wikipedia => "wikipedia",
            Source::DuckDuckGo => "duckduckgo",
            Source::Marginalia => "marginalia",
            Source::Wiby => "wiby",
            Source::Mojeek => "mojeek",
        }
    }

    pub fn from_id(id: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|s| s.id() == id)
    }

    /// How much one of its results counts when results are ranked: the small indexes
    /// count less, so they add pages rather than reorder the large ones.
    pub fn weight(self) -> f64 {
        match self {
            Source::Brave | Source::DuckDuckGo | Source::Mojeek => 1.0,
            Source::Wikipedia | Source::Mwmbl => 0.8,
            Source::Marginalia | Source::Wiby => 0.5,
        }
    }
}

/// The sources on by default in `category`.
pub fn defaults(category: Category) -> Vec<Source> {
    match category {
        Category::Web => {
            let mut on = vec![Source::Brave, Source::Mwmbl, Source::Wikipedia];
            if DUCKDUCKGO_ON_BY_DEFAULT {
                on.push(Source::DuckDuckGo);
            }
            on
        }
        Category::Knowledge => vec![Source::Wikipedia],
    }
}

/// One request a search makes of a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    pub accept: &'static str,
    /// Headers besides the browser's own; only an API key, sent to its source's host.
    pub headers: Vec<(&'static str, String)>,
}

/// What a request needs besides the query.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// The Wikipedia edition: a language code such as `en` (see [`wiki_language`]).
    pub language: &'a str,
    /// The user's API key for this source, if any.
    pub key: Option<&'a str>,
}

const HTML: &str = "text/html,application/xhtml+xml";
const JSON: &str = "application/json";

/// The one request `source` gets for `query`, page `page` (from 1), or `None` when
/// the source has no such page or needs a key it does not have.
pub fn request(source: Source, query: &str, page: u32, context: Context) -> Option<Request> {
    let q = crate::link::encode(query);
    let info = source.info();
    if page == 0 || (page > 1 && !info.pages) {
        return None;
    }
    let skip = (page - 1) * 10;
    let plain = |url: String, accept| {
        Some(Request {
            url,
            accept,
            headers: Vec::new(),
        })
    };
    match (source, context.key) {
        (Source::Brave, Some(key)) => Some(Request {
            url: format!(
                "https://api.search.brave.com/res/v1/web/search?q={q}&count=10&offset={}",
                page - 1
            ),
            accept: JSON,
            headers: vec![("X-Subscription-Token", key.to_string())],
        }),
        (Source::Brave, None) if page == 1 => plain(
            format!("https://search.brave.com/search?q={q}&source=web"),
            HTML,
        ),
        (Source::Brave, None) => plain(
            format!("https://search.brave.com/search?q={q}&offset={}", page - 1),
            HTML,
        ),
        (Source::Mwmbl, _) => plain(format!("https://api.mwmbl.org/api/v1/search/?s={q}"), JSON),
        (Source::Wikipedia, _) => plain(
            format!(
                "https://{}.wikipedia.org/w/api.php?action=query&list=search&srsearch={q}&srlimit=10&sroffset={skip}&srprop=snippet&format=json&formatversion=2&utf8=1",
                wiki_language(context.language)
            ),
            JSON,
        ),
        (Source::DuckDuckGo, _) if page == 1 => {
            plain(format!("https://html.duckduckgo.com/html/?q={q}"), HTML)
        }
        (Source::DuckDuckGo, _) => plain(
            format!(
                "https://html.duckduckgo.com/html/?q={q}&s={skip}&dc={}",
                skip + 1
            ),
            HTML,
        ),
        (Source::Marginalia, _) => plain(
            format!(
                "https://api.marginalia.nu/public/search/{}?count=10",
                crate::link::encode_path(query)
            ),
            JSON,
        ),
        (Source::Wiby, _) => plain(format!("https://wiby.me/json/?q={q}"), JSON),
        // Mojeek's API takes the key as a parameter (`api_key`); `s` is the first
        // result's position, from 1.
        (Source::Mojeek, Some(key)) => plain(
            format!(
                "https://api.mojeek.com/search?q={q}&api_key={}&fmt=json&t=10&s={}",
                crate::link::encode(key),
                skip + 1
            ),
            JSON,
        ),
        (Source::Mojeek, None) => None,
    }
}

/// The source's own results page for `query`: the "see on" link.
pub fn see_on(source: Source, query: &str, language: &str) -> String {
    let q = crate::link::encode(query);
    match source {
        Source::Brave => format!("https://search.brave.com/search?q={q}"),
        Source::Mwmbl => format!("https://mwmbl.org/?q={q}"),
        Source::Wikipedia => format!(
            "https://{}.wikipedia.org/w/index.php?search={q}&fulltext=1",
            wiki_language(language)
        ),
        Source::DuckDuckGo => format!("https://duckduckgo.com/?q={q}"),
        Source::Marginalia => format!("https://marginalia-search.com/search?query={q}"),
        Source::Wiby => format!("https://wiby.me/?q={q}"),
        Source::Mojeek => format!("https://www.mojeek.com/search?q={q}"),
    }
}

/// The Wikipedia edition for a locale such as `es_ES.UTF-8` or `pt-BR`: its two or
/// three letter language code, or `en` when there is none.
pub fn wiki_language(locale: &str) -> &str {
    let code = locale.split(['_', '-', '.', '@', ':']).next().unwrap_or("");
    let valid = (2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase());
    if valid && code != "c" { code } else { "en" }
}

/// One result as a source gave it, already cleaned.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// The target, when the source gives it.
    pub url: Option<String>,
    /// A link through the source's own redirect (Brave's `/go/`), when the target is
    /// hidden; never followed by the browser.
    pub via: Option<String>,
    /// The target's host, without `www.`.
    pub host: String,
    /// The path the source shows, as text, when the target is hidden.
    pub shown_path: Option<String>,
    pub title: String,
    pub snippet: String,
}

/// Why a source gave no results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// A challenge, captcha or refusal meant for automated clients.
    Blocked(String),
    /// Any other HTTP status.
    Status(i32),
    /// An answer that is not what the source sends.
    Unreadable(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Blocked(why) => write!(f, "blocked: {why}"),
            Failure::Status(code) => write!(f, "answered with HTTP status {code}"),
            Failure::Unreadable(why) => write!(f, "unreadable answer: {why}"),
        }
    }
}

/// What `source` answered to the request for `asked`: the response's status, where a
/// redirect leads, and its body, read with `keyed` telling whether the request used
/// the API key. Removes tracking parameters from results with `strip`.
pub fn answer(
    source: Source,
    asked: &str,
    keyed: bool,
    status: i32,
    location: Option<&str>,
    body: &[u8],
    strip: crate::link::Strip,
) -> Result<Vec<Hit>, Failure> {
    match status {
        200 => {}
        301 | 302 | 303 | 307 | 308 => {
            let to = location.unwrap_or("");
            return Err(if to.contains("captcha") || to.contains("challenge") {
                Failure::Blocked("it asks for a captcha".to_string())
            } else {
                Failure::Blocked("it redirects the search elsewhere".to_string())
            });
        }
        401 | 403 => {
            return Err(Failure::Blocked(if keyed {
                "it refused the API key".to_string()
            } else {
                "it refuses automated requests from this address".to_string()
            }));
        }
        429 => {
            return Err(Failure::Blocked(
                "too many requests from this address".to_string(),
            ));
        }
        _ => return Err(Failure::Status(status)),
    }
    let text =
        std::str::from_utf8(body).map_err(|_| Failure::Unreadable("not UTF-8".to_string()))?;
    adapters::parse(source, keyed, asked, text, strip)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Context = Context {
        language: "en",
        key: None,
    };

    #[test]
    fn duckduckgo_is_off_by_default_and_the_defaults_name_web_sources_first() {
        assert_eq!(
            defaults(Category::Web),
            [Source::Brave, Source::Mwmbl, Source::Wikipedia]
        );
        assert_eq!(defaults(Category::Knowledge), [Source::Wikipedia]);
        for category in Category::ALL {
            for source in defaults(category) {
                assert!(source.info().categories.contains(&category), "{source:?}");
                assert_ne!(
                    source.info().key,
                    KeyUse::Required,
                    "{source:?} needs a key"
                );
                assert!(!source.info().terms_object, "{source:?} objects");
            }
        }
    }

    #[test]
    fn every_source_has_a_one_line_note_and_an_id_that_reads_back() {
        for source in Source::ALL {
            let info = source.info();
            assert_eq!(Source::from_id(source.id()), Some(source));
            for line in [info.receives, info.terms] {
                assert!(!line.is_empty() && !line.contains('\n'), "{source:?}");
            }
            assert!(
                see_on(source, "a b", "en").starts_with("https://"),
                "{source:?}"
            );
        }
    }

    #[test]
    fn requests_encode_the_query_and_go_only_to_the_source() {
        let r = request(Source::Mwmbl, "a b&c", 1, PLAIN).unwrap();
        assert_eq!(r.url, "https://api.mwmbl.org/api/v1/search/?s=a+b%26c");
        assert!(r.headers.is_empty());
        let r = request(Source::Marginalia, "a/b ?", 1, PLAIN).unwrap();
        assert_eq!(
            r.url,
            "https://api.marginalia.nu/public/search/a%2Fb%20%3F?count=10"
        );
        let r = request(
            Source::Wikipedia,
            "x",
            2,
            Context {
                language: "es_ES.UTF-8",
                key: None,
            },
        )
        .unwrap();
        assert!(
            r.url.starts_with("https://es.wikipedia.org/w/api.php?")
                && r.url.contains("&sroffset=10&")
        );
    }

    #[test]
    fn a_second_page_is_asked_only_of_sources_that_have_one() {
        for source in Source::ALL {
            let key = (source.info().key != KeyUse::None).then_some("k");
            let second = request(
                source,
                "x",
                2,
                Context {
                    language: "en",
                    key,
                },
            );
            assert_eq!(second.is_some(), source.info().pages, "{source:?}");
            assert_eq!(request(source, "x", 0, PLAIN), None);
        }
        let ddg = request(Source::DuckDuckGo, "x", 3, PLAIN).unwrap();
        assert_eq!(ddg.url, "https://html.duckduckgo.com/html/?q=x&s=20&dc=21");
    }

    #[test]
    fn keys_go_only_to_their_own_api_and_change_brave_to_its_api() {
        assert_eq!(request(Source::Mojeek, "x", 1, PLAIN), None);
        let keyed = Context {
            language: "en",
            key: Some("s3cr&t"),
        };
        let mojeek = request(Source::Mojeek, "x", 1, keyed).unwrap();
        assert!(
            mojeek.url.starts_with("https://api.mojeek.com/search?")
                && mojeek.url.contains("api_key=s3cr%26t")
        );
        let brave = request(Source::Brave, "x", 1, keyed).unwrap();
        assert!(
            brave
                .url
                .starts_with("https://api.search.brave.com/res/v1/web/search?")
        );
        assert_eq!(
            brave.headers,
            [("X-Subscription-Token", "s3cr&t".to_string())]
        );
        assert!(!brave.url.contains("s3cr"));
        for source in [
            Source::Mwmbl,
            Source::Wikipedia,
            Source::DuckDuckGo,
            Source::Marginalia,
            Source::Wiby,
        ] {
            let r = request(source, "x", 1, keyed).unwrap();
            assert!(
                r.headers.is_empty() && !r.url.contains("s3cr"),
                "{source:?}"
            );
        }
    }

    #[test]
    fn locales_become_wikipedia_editions() {
        assert_eq!(wiki_language("es_ES.UTF-8"), "es");
        assert_eq!(wiki_language("pt-BR"), "pt");
        assert_eq!(wiki_language("ast_ES"), "ast");
        for odd in ["", "C", "C.UTF-8", "POSIX", "e", "english", "../x", "EN"] {
            assert_eq!(wiki_language(odd), "en", "{odd}");
        }
    }

    #[test]
    fn statuses_that_mean_a_block_are_blocks_and_others_are_failures() {
        let none = |_: &str| None;
        let judge = |status, location, keyed| {
            answer(
                Source::Brave,
                "https://search.brave.com/",
                keyed,
                status,
                location,
                b"",
                &none,
            )
        };
        assert!(
            matches!(judge(302, Some("https://x.test/showcaptcha?d=1"), false), Err(Failure::Blocked(w)) if w.contains("captcha"))
        );
        assert!(matches!(judge(403, None, false), Err(Failure::Blocked(_))));
        assert!(matches!(judge(401, None, true), Err(Failure::Blocked(w)) if w.contains("key")));
        assert!(matches!(judge(429, None, false), Err(Failure::Blocked(_))));
        assert_eq!(judge(504, None, false), Err(Failure::Status(504)));
        assert!(matches!(
            answer(
                Source::Mwmbl,
                "https://api.mwmbl.org/",
                false,
                200,
                None,
                &[0xff, 0xfe],
                &none
            ),
            Err(Failure::Unreadable(_))
        ));
    }
}
