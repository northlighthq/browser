//! Brave Search's page (`search.brave.com/search`): one `div.snippet` with
//! `data-type="web"` per result. Every result links through Brave's own redirect
//! (`/go/v1/<token>`) and the page holds no other copy of the target, only the host
//! and the path as words (`rust-lang.org › learn › get started`), which cannot be
//! turned back into an address. So a result keeps the redirect as `via` and its host
//! and shown path, and the merge replaces the redirect when another source found the
//! same page; a result whose shown path is empty is the site's home page, whose
//! address is known. The browser never follows the redirect itself.

use super::{MAX_HITS, head, hit};
use crate::html::{self, Document, NodeId};
use crate::link::{self, Strip};
use crate::source::{Failure, Hit};
use crate::text;

const ORIGIN: &str = "https://search.brave.com";

pub fn parse(body: &str, strip: Strip) -> Result<Vec<Hit>, Failure> {
    let top = head(body).to_ascii_lowercase();
    if top.contains("<title>captcha") || top.contains("pow-captcha") || top.contains("id=\"captcha")
    {
        return Err(Failure::Blocked("it asks for a captcha".to_string()));
    }
    let doc = html::parse(body).map_err(|e| Failure::Unreadable(e.to_string()))?;
    let snippets: Vec<NodeId> = doc
        .elements()
        .filter(|&e| doc.has_class(e, "snippet") && doc.attr(e, "data-type") == Some("web"))
        .collect();
    let mut hits = Vec::new();
    for snippet in &snippets {
        if let Some(h) = result(&doc, *snippet, strip) {
            hits.push(h);
        }
        if hits.len() == MAX_HITS {
            break;
        }
    }
    if snippets.is_empty() && !top.contains("no results found") {
        return Err(Failure::Unreadable(
            "no results found where Brave puts them".to_string(),
        ));
    }
    Ok(hits)
}

fn result(doc: &Document, snippet: NodeId, strip: Strip) -> Option<Hit> {
    let a = doc.find(snippet, |n| {
        doc.name(n) == "a" && doc.attr(n, "href").is_some()
    })?;
    let href = doc.attr(a, "href")?;
    let title_node = doc.find(snippet, |n| doc.has_class(n, "title"));
    let title = title_node
        .and_then(|t| {
            doc.attr(t, "title")
                .map(str::to_string)
                .or_else(|| Some(doc.text(t)))
        })
        .unwrap_or_default();
    let snippet_text = doc
        .find(snippet, |n| {
            doc.has_class(n, "content") || doc.has_class(n, "snippet-description")
        })
        .map(|n| doc.text(n))
        .unwrap_or_default();
    if !href.starts_with('/') {
        // A direct link, as Brave gave for some results before its redirect.
        return hit(href, &title, &snippet_text, strip);
    }
    // Only Brave's redirect; any other path on its site is not a result.
    if !href.starts_with("/go/")
        || !href.get(1..).is_some_and(|path| {
            path.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_/.=".contains(&b))
        })
    {
        return None;
    }
    let cite = doc
        .find(snippet, |n| doc.name(n) == "cite")
        .map(|c| doc.text(c))?;
    let cite = text::clean(&cite, 300);
    let shown = cite
        .strip_prefix("https://")
        .or_else(|| cite.strip_prefix("http://"))
        .unwrap_or(&cite)
        .trim_start();
    let mut parts = shown.split('›').map(str::trim);
    let host_text = parts.next().filter(|h| !h.is_empty())?;
    let path: Vec<&str> = parts.filter(|p| !p.is_empty()).collect();
    // The host as an address, checked like any other.
    let home = link::clean(&format!("https://{host_text}/"), &|_| None)?;
    if path.is_empty() {
        return hit(&home, &title, &snippet_text, strip);
    }
    Some(Hit {
        url: None,
        via: Some(format!("{ORIGIN}{href}")),
        host: link::host(&home),
        shown_path: Some(path.join(" › ")),
        title: text::clean(&title, text::MAX_TITLE),
        snippet: text::clean(&snippet_text, text::MAX_SNIPPET),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn reads_home_pages_as_addresses_and_keeps_redirects_otherwise() {
        let hits = parse(include_str!("../../fixtures/brave.html"), &none).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].url.as_deref(), Some("https://rust-lang.org/"));
        assert_eq!(hits[0].via, None);
        assert_eq!(hits[0].title, "Rust Programming Language");
        assert_eq!(
            hits[0].snippet,
            "Rust is blazingly fast and memory-efficient."
        );
        assert_eq!(hits[1].url, None);
        assert_eq!(
            hits[1].via.as_deref(),
            Some("https://search.brave.com/go/v1/Ac9QNGBz8HiKaxXV")
        );
        assert_eq!(hits[1].host, "sqlitetutorial.net");
        assert_eq!(
            hits[1].shown_path.as_deref(),
            Some("home › sqlite tutorial › sqlite foreign key")
        );
        assert_eq!(
            hits[1].title,
            "SQLite Foreign Key: Enforce Relationships Between Tables"
        );
    }

    #[test]
    fn odd_redirects_and_hosts_are_dropped() {
        let page = |href: &str, cite: &str| {
            format!(
                r#"<div class="snippet" data-type="web"><a href="{href}"><cite>{cite}</cite><div class="title">t</div></a></div>"#
            )
        };
        for (href, cite) in [
            ("/settings", "https://a.test › x"),
            ("/go/v1/a%22onclick", "https://a.test › x"),
            ("/go/v1/abc", "https://user@a.test › x"),
            ("/go/v1/abc", ""),
            ("javascript:alert(1)", "https://a.test"),
        ] {
            assert_eq!(parse(&page(href, cite), &none), Ok(vec![]), "{href} {cite}");
        }
    }

    #[test]
    fn a_captcha_is_a_block_and_a_changed_page_unreadable() {
        assert!(matches!(
            parse("<title>Captcha</title>", &none),
            Err(Failure::Blocked(_))
        ));
        assert!(matches!(
            parse("<main>new</main>", &none),
            Err(Failure::Unreadable(_))
        ));
    }
}
