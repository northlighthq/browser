//! Sources that answer JSON. Each answer is parsed into a structure of exactly the
//! fields used; anything else in it is ignored, and a missing field fails the answer.

use super::{MAX_HITS, hit};
use crate::html;
use crate::link::{self, Strip};
use crate::source::{Failure, Hit};
use serde::Deserialize;
use serde::de::DeserializeOwned;

fn read<T: DeserializeOwned>(body: &str) -> Result<T, Failure> {
    serde_json::from_str(body)
        .map_err(|e| Failure::Unreadable(format!("not the JSON expected: {e}")))
}

/// Text that a source marks up (`<span class="searchmatch">`), as plain text.
fn unmarked(text: &str) -> String {
    html::parse(text).map(|d| d.text(0)).unwrap_or_default()
}

fn collect<I: IntoIterator<Item = Option<Hit>>>(hits: I) -> Vec<Hit> {
    hits.into_iter().flatten().take(MAX_HITS).collect()
}

/// Brave Search API (`/res/v1/web/search`), with the user's key: direct links.
pub fn brave_api(body: &str, strip: Strip) -> Result<Vec<Hit>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        web: Option<Web>,
    }
    #[derive(Deserialize)]
    struct Web {
        results: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        url: String,
        title: String,
        #[serde(default)]
        description: String,
    }
    let answer: Answer = read(body)?;
    let items = answer.web.map(|w| w.results).unwrap_or_default();
    Ok(collect(items.iter().map(|i| {
        hit(
            &i.url,
            &unmarked(&i.title),
            &unmarked(&i.description),
            strip,
        )
    })))
}

/// Mwmbl (`/api/v1/search/`): a list of results whose title and extract are lists
/// of pieces (`{"value": "...", "is_bold": true}`).
pub fn mwmbl(body: &str, strip: Strip) -> Result<Vec<Hit>, Failure> {
    #[derive(Deserialize)]
    struct Piece {
        value: String,
    }
    #[derive(Deserialize)]
    struct Item {
        url: String,
        title: Vec<Piece>,
        #[serde(default)]
        extract: Vec<Piece>,
    }
    let items: Vec<Item> = read(body)?;
    let join = |p: &[Piece]| p.iter().map(|p| p.value.as_str()).collect::<String>();
    Ok(collect(items.iter().map(|i| {
        hit(&i.url, &join(&i.title), &join(&i.extract), strip)
    })))
}

/// Wikipedia's Action API search (`list=search`, `formatversion=2`), asked at
/// `asked`: results are articles of that edition.
pub fn wikipedia(body: &str, asked: &str) -> Result<Vec<Hit>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        query: Query,
    }
    #[derive(Deserialize)]
    struct Query {
        search: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        title: String,
        #[serde(default)]
        snippet: String,
    }
    let host = link::host(asked);
    if !host.ends_with(".wikipedia.org") {
        return Err(Failure::Unreadable("not asked of Wikipedia".to_string()));
    }
    let answer: Answer = read(body)?;
    let none = |_: &str| None;
    Ok(collect(answer.query.search.iter().map(|i| {
        let path = link::encode_path(&i.title.replace(' ', "_"))
            .replace("%28", "(")
            .replace("%29", ")")
            .replace("%2C", ",");
        hit(
            &format!("https://{host}/wiki/{path}"),
            &i.title,
            &unmarked(&i.snippet),
            &none,
        )
    })))
}

/// Marginalia (`/public/search/<query>`).
pub fn marginalia(body: &str, strip: Strip) -> Result<Vec<Hit>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        results: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        url: String,
        title: String,
        #[serde(default)]
        description: String,
    }
    let answer: Answer = read(body)?;
    Ok(collect(
        answer
            .results
            .iter()
            .map(|i| hit(&i.url, &i.title, &i.description, strip)),
    ))
}

/// Wiby (`/json/?q=`).
pub fn wiby(body: &str, strip: Strip) -> Result<Vec<Hit>, Failure> {
    #[derive(Deserialize)]
    struct Item {
        #[serde(rename = "URL")]
        url: String,
        #[serde(rename = "Title")]
        title: String,
        #[serde(rename = "Snippet", default)]
        snippet: String,
    }
    let items: Vec<Item> = read(body)?;
    Ok(collect(
        items
            .iter()
            .map(|i| hit(&i.url, &i.title, &i.snippet, strip)),
    ))
}

/// Mojeek's API (`api.mojeek.com/search`, `fmt=json`), with the user's key.
pub fn mojeek(body: &str, strip: Strip) -> Result<Vec<Hit>, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        response: Response,
    }
    #[derive(Deserialize)]
    struct Response {
        status: String,
        #[serde(default)]
        results: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        url: String,
        title: String,
        #[serde(default)]
        desc: String,
    }
    let answer: Answer = read(body)?;
    if answer.response.status != "OK" {
        return Err(Failure::Blocked(format!(
            "its API answered \"{}\"",
            crate::text::clean(&answer.response.status, 60)
        )));
    }
    Ok(collect(
        answer
            .response
            .results
            .iter()
            .map(|i| hit(&i.url, &i.title, &i.desc, strip)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    fn urls(hits: &[Hit]) -> Vec<&str> {
        hits.iter().map(|h| h.url.as_deref().unwrap()).collect()
    }

    #[test]
    fn mwmbl_joins_title_pieces_and_skips_bad_links() {
        let hits = mwmbl(include_str!("../../fixtures/mwmbl.json"), &none).unwrap();
        assert_eq!(
            urls(&hits),
            ["https://rust-lang.org/", "https://doc.rust-lang.org/book/"]
        );
        assert_eq!(hits[0].title, "Rust Programming Language");
        assert_eq!(hits[0].snippet, "A language empowering everyone.");
        assert_eq!(hits[1].title, "doc.rust-lang.org");
    }

    #[test]
    fn wikipedia_builds_article_addresses_of_the_edition_asked() {
        let asked = "https://es.wikipedia.org/w/api.php?action=query";
        let hits = wikipedia(include_str!("../../fixtures/wikipedia.json"), asked).unwrap();
        assert_eq!(
            urls(&hits),
            [
                "https://es.wikipedia.org/wiki/Tortilla_de_patatas",
                "https://es.wikipedia.org/wiki/Rust_(lenguaje_de_programaci%C3%B3n)"
            ]
        );
        assert_eq!(
            hits[0].snippet,
            "La tortilla de patatas es una tortilla con patatas."
        );
        assert!(
            wikipedia(
                include_str!("../../fixtures/wikipedia.json"),
                "https://evil.test/w/api.php"
            )
            .is_err()
        );
    }

    #[test]
    fn marginalia_wiby_and_the_apis_read_their_fields() {
        let m = marginalia(r#"{"license":"CC-BY-NC-SA 4.0","page":1,"results":[{"url":"https://a.test/x","title":"A","description":"d","quality":2.7}]}"#, &none).unwrap();
        assert_eq!(
            (urls(&m), m[0].snippet.as_str()),
            (vec!["https://a.test/x"], "d")
        );
        let w = wiby(
            r#"[{"URL":"http://b.test/","Title":"B","Snippet":"s"}]"#,
            &none,
        )
        .unwrap();
        assert_eq!(urls(&w), ["http://b.test/"]);
        let b = brave_api(r#"{"type":"search","web":{"results":[{"url":"https://c.test/p","title":"<strong>C</strong>","description":"x &amp; y"}]}}"#, &none).unwrap();
        assert_eq!(
            (urls(&b), b[0].title.as_str(), b[0].snippet.as_str()),
            (vec!["https://c.test/p"], "C", "x & y")
        );
        assert_eq!(brave_api(r#"{"type":"search"}"#, &none), Ok(vec![]));
        let j = mojeek(r#"{"response":{"status":"OK","results":[{"url":"https://d.test/","title":"D","desc":"e"}]}}"#, &none).unwrap();
        assert_eq!(urls(&j), ["https://d.test/"]);
        assert!(matches!(
            mojeek(r#"{"response":{"status":"ERROR: Invalid API key"}}"#, &none),
            Err(Failure::Blocked(_))
        ));
    }

    #[test]
    fn malformed_or_hostile_json_is_unreadable_or_filtered() {
        for bad in [
            "",
            "{",
            "[1,2",
            "null",
            r#"{"results":"x"}"#,
            r#"[{"url":1}]"#,
            &"[".repeat(10_000),
        ] {
            assert!(
                matches!(mwmbl(bad, &none), Err(Failure::Unreadable(_))),
                "{bad:.20}"
            );
            assert!(
                matches!(marginalia(bad, &none), Err(Failure::Unreadable(_))),
                "{bad:.20}"
            );
        }
        let hostile = r#"[{"url":"javascript:alert(1)","title":[{"value":"x"}]},{"url":"data:text/html,x","title":[]},
            {"url":"https://ok.test/","title":[{"value":"<img src=x onerror=alert(1)>\u202e"}]}]"#;
        let hits = mwmbl(hostile, &none).unwrap();
        assert_eq!(urls(&hits), ["https://ok.test/"]);
        // Text stays text: the page shows it with textContent, never as markup.
        assert_eq!(hits[0].title, "<img src=x onerror=alert(1)>");
        let many = format!(
            "[{}]",
            vec![r#"{"url":"https://a.test/","title":[]}"#; 500].join(",")
        );
        assert_eq!(mwmbl(&many, &none).unwrap().len(), MAX_HITS);
    }
}
