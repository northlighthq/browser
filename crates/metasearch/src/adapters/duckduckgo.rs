//! DuckDuckGo's HTML page (`html.duckduckgo.com/html/`): one `div.result` per
//! result, ads marked `result--ad`, links wrapped in `//duckduckgo.com/l/?uddg=`.

use super::{MAX_HITS, head, hit};
use crate::html;
use crate::link::Strip;
use crate::source::{Failure, Hit};

pub fn parse(body: &str, strip: Strip) -> Result<Vec<Hit>, Failure> {
    let top = head(body);
    // Its bot check ("anomaly") page.
    if top.contains("anomaly-modal") || top.contains("challenge-form") {
        return Err(Failure::Blocked("it asks for a captcha".to_string()));
    }
    let doc = html::parse(body).map_err(|e| Failure::Unreadable(e.to_string()))?;
    let mut hits = Vec::new();
    let mut recognised = false;
    for result in doc
        .elements()
        .filter(|&e| doc.name(e) == "div" && doc.has_class(e, "result"))
    {
        recognised = true;
        if doc.has_class(result, "result--ad") {
            continue;
        }
        let Some(a) = doc.find(result, |n| {
            doc.name(n) == "a" && doc.has_class(n, "result__a")
        }) else {
            continue;
        };
        let snippet = doc
            .find(result, |n| doc.has_class(n, "result__snippet"))
            .map(|s| doc.text(s))
            .unwrap_or_default();
        if let Some(h) = hit(
            doc.attr(a, "href").unwrap_or(""),
            &doc.text(a),
            &snippet,
            strip,
        ) {
            hits.push(h);
        }
        if hits.len() == MAX_HITS {
            break;
        }
    }
    // No results at all is a page saying so (`no-results`), or one this reader no
    // longer understands.
    if !recognised && !top.contains("no-results") {
        return Err(Failure::Unreadable(
            "no results found where DuckDuckGo puts them".to_string(),
        ));
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn reads_results_unwraps_links_and_drops_the_ad() {
        let hits = parse(include_str!("../../fixtures/duckduckgo.html"), &none).unwrap();
        let got: Vec<(&str, &str, &str)> = hits
            .iter()
            .map(|h| {
                (
                    h.url.as_deref().unwrap(),
                    h.title.as_str(),
                    h.snippet.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    "https://rust-lang.org/",
                    "Rust Programming Language",
                    "A language empowering everyone to build reliable software."
                ),
                (
                    "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                    "Rust (programming language) - Wikipedia",
                    "Rust is a general-purpose language."
                ),
            ]
        );
        assert_eq!(hits[0].host, "rust-lang.org");
    }

    #[test]
    fn hostile_links_in_results_are_dropped_not_shown() {
        let page = r#"<div class="result"><a class="result__a" href="javascript:alert(1)">x</a></div>
            <div class="result"><a class="result__a" href="//duckduckgo.com/l/?uddg=data%3Atext%2Fhtml%2C%3Cb%3E">y</a></div>
            <div class="result"><a class="result__a" href="https://ok.test/">ok&#x202e;txt</a></div>"#;
        let hits = parse(page, &none).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "oktxt");
    }

    #[test]
    fn its_bot_check_is_a_block_and_a_changed_page_is_unreadable() {
        assert!(matches!(
            parse("<div class=\"anomaly-modal\">", &none),
            Err(Failure::Blocked(_))
        ));
        assert!(matches!(
            parse("<html><body>new layout</body></html>", &none),
            Err(Failure::Unreadable(_))
        ));
        assert_eq!(
            parse("<div class=\"no-results\">No results.</div>", &none),
            Ok(vec![])
        );
    }
}
