//! Golden tests against hand-written answers in each API's documented shape
//! (`fixtures/card/`), with the expected values written by hand, and hostile answers.

use super::*;

fn read(source: CardSource, asked: &str, body: &str) -> Vec<Item> {
    answer(source, asked, body.as_bytes()).unwrap()
}

fn facts(item: &Item) -> Vec<&str> {
    item.facts.iter().map(String::as_str).collect()
}

const WIKI: &str = "https://en.wikipedia.org/w/api.php?action=query";

#[test]
fn each_source_gets_one_request_with_the_query_encoded() {
    let q = "c# & go";
    let urls: Vec<String> = CardSource::ALL
        .iter()
        .map(|s| request(*s, q, "es_ES.UTF-8").url)
        .collect();
    assert_eq!(
        urls,
        [
            "https://es.wikipedia.org/w/api.php?action=query&list=search&srsearch=c%23+%26+go&srlimit=3&srprop=snippet&format=json&formatversion=2&utf8=1",
            "https://www.wikidata.org/w/api.php?action=wbsearchentities&search=c%23+%26+go&language=es&uselang=es&type=item&limit=3&format=json",
            "https://api.stackexchange.com/2.3/search/advanced?q=c%23+%26+go&site=stackoverflow&pagesize=3&order=desc&sort=relevance",
            "https://api.github.com/search/repositories?q=c%23+%26+go&per_page=3",
            "https://hn.algolia.com/api/v1/search?query=c%23+%26+go&tags=story&hitsPerPage=3",
        ]
    );
    for source in CardSource::ALL {
        let r = request(source, q, "C");
        assert!(
            r.headers.is_empty(),
            "{source:?} sends no header of its own"
        );
        assert!(r.url.starts_with("https://"), "{source:?}");
    }
    // A locale without a language asks the English edition.
    assert!(
        request(CardSource::Wikipedia, "x", "C")
            .url
            .starts_with("https://en.wikipedia.org/")
    );
}

#[test]
fn wikipedia_items_are_articles_of_the_edition_asked() {
    let items = read(
        CardSource::Wikipedia,
        WIKI,
        include_str!("../../fixtures/card/wikipedia.json"),
    );
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].title, "Rust (programming language)");
    assert_eq!(
        items[0].url,
        "https://en.wikipedia.org/wiki/Rust_(programming_language)"
    );
    assert_eq!(
        items[0].detail,
        "Rust is a general-purpose programming language emphasizing performance, type safety and concurrency."
    );
    assert!(items[0].facts.is_empty() && items[0].also.is_none());
    assert_eq!(
        items[2].url,
        "https://en.wikipedia.org/wiki/Rust_(video_game)"
    );
    // An answer that did not come from Wikipedia is not read as Wikipedia's.
    assert!(
        answer(
            CardSource::Wikipedia,
            "https://evil.example/w/api.php",
            include_bytes!("../../fixtures/card/wikipedia.json")
        )
        .is_err()
    );
}

#[test]
fn wikidata_items_link_to_their_entity_pages() {
    let items = read(
        CardSource::Wikidata,
        "",
        include_str!("../../fixtures/card/wikidata.json"),
    );
    assert_eq!(
        items.iter().map(|i| i.url.as_str()).collect::<Vec<_>>(),
        [
            "https://www.wikidata.org/wiki/Q575650",
            "https://www.wikidata.org/wiki/Q11211",
            "https://www.wikidata.org/wiki/Q107375",
        ]
    );
    assert_eq!(items[0].title, "Rust");
    assert_eq!(items[0].detail, "general-purpose programming language");
    assert_eq!(facts(&items[0]), ["Q575650"]);
    // No description: an empty line, not a made-up one.
    assert_eq!(items[2].detail, "");
}

#[test]
fn stack_overflow_items_name_their_author_and_licence() {
    let items = read(
        CardSource::StackOverflow,
        "",
        include_str!("../../fixtures/card/stackoverflow.json"),
    );
    assert_eq!(
        items[0].title,
        "Why can't I borrow a value as mutable twice in Rust?"
    );
    assert_eq!(
        items[0].url,
        "https://stackoverflow.com/questions/20/why-can-i-not-borrow"
    );
    assert_eq!(
        facts(&items[0]),
        [
            "127 votes",
            "4 answers",
            "answered",
            "by Ana & Bo, CC BY-SA 4.0"
        ]
    );
    assert_eq!(items[1].title, "Rust lifetimes <'a> in structs");
    assert_eq!(
        facts(&items[1]),
        ["-2 votes", "1 answer", "by carl, CC BY-SA 3.0"]
    );
    assert_eq!(
        facts(&items[2]),
        [
            "3000 votes",
            "12 answers",
            "answered",
            "by user1, CC BY-SA 2.5"
        ]
    );
}

#[test]
fn stack_exchange_licences_change_on_their_dates() {
    assert_eq!(stack_licence(1_302_220_799), "CC BY-SA 2.5");
    assert_eq!(stack_licence(1_302_220_800), "CC BY-SA 3.0");
    assert_eq!(stack_licence(1_525_219_199), "CC BY-SA 3.0");
    assert_eq!(stack_licence(1_525_219_200), "CC BY-SA 4.0");
}

#[test]
fn github_items_show_stars_and_language() {
    let items = read(
        CardSource::GitHub,
        "",
        include_str!("../../fixtures/card/github.json"),
    );
    assert_eq!(items[0].title, "rust-lang/rust");
    assert_eq!(items[0].url, "https://github.com/rust-lang/rust");
    assert_eq!(
        items[0].detail,
        "Empowering everyone to build reliable and efficient software."
    );
    assert_eq!(facts(&items[0]), ["104k stars", "Rust"]);
    assert_eq!(
        (items[1].detail.as_str(), facts(&items[1])),
        ("", vec!["1.5k stars"])
    );
    assert_eq!(facts(&items[2]), ["999 stars", "Rust"]);
}

#[test]
fn hacker_news_stories_link_to_the_story_and_its_discussion() {
    let items = read(
        CardSource::HackerNews,
        "",
        include_str!("../../fixtures/card/hackernews.json"),
    );
    assert_eq!(
        items[0].url,
        "https://blog.rust-lang.org/2015/05/15/Rust-1.0.html"
    );
    assert_eq!(facts(&items[0]), ["1.5k points", "593 comments"]);
    assert_eq!(
        items[0].also,
        Some(Also {
            label: "Discussion".to_string(),
            url: "https://news.ycombinator.com/item?id=9551937".to_string()
        })
    );
    // Ask HN has no link of its own: the item is its discussion.
    assert_eq!(
        items[1].url,
        "https://news.ycombinator.com/item?id=22000000"
    );
    assert_eq!(
        (facts(&items[1]), items[1].also.is_none()),
        (vec!["12 points", "1 comment"], true)
    );
    assert_eq!(
        items[2].url,
        "https://news.ycombinator.com/item?id=25600000"
    );
    assert_eq!(facts(&items[2]), ["0 points", "0 comments"]);
}

#[test]
fn counts_are_short() {
    for (n, shown) in [
        (0, "0"),
        (999, "999"),
        (1_000, "1k"),
        (1_543, "1.5k"),
        (9_999, "9.9k"),
        (10_000, "10k"),
        (104_512, "104k"),
        (999_999, "999k"),
        (1_000_000, "1M"),
        (1_560_000, "1.5M"),
    ] {
        assert_eq!(count(n), shown, "{n}");
    }
}

#[test]
fn hostile_addresses_and_ids_are_dropped() {
    let so = r#"{"items": [
        {"title": "x", "link": "javascript:alert(1)", "creation_date": 1},
        {"title": "y", "link": "https://user:pw@stackoverflow.com/q/1", "creation_date": 1},
        {"title": "ok", "link": "https://stackoverflow.com/q/2", "creation_date": 1}]}"#;
    let items = read(CardSource::StackOverflow, "", so);
    assert_eq!(
        items.iter().map(|i| i.url.as_str()).collect::<Vec<_>>(),
        ["https://stackoverflow.com/q/2"]
    );
    let wd = r#"{"search": [{"id": "Q1/../../x"}, {"id": "P31"}, {"id": "Q"}, {"id": "Q42", "label": "Douglas Adams"}]}"#;
    let items = read(CardSource::Wikidata, "", wd);
    assert_eq!(
        items.iter().map(|i| i.url.as_str()).collect::<Vec<_>>(),
        ["https://www.wikidata.org/wiki/Q42"]
    );
    let hn = r#"{"hits": [
        {"objectID": "1 OR 1=1", "title": "a"},
        {"objectID": "7", "title": "b", "url": "javascript:alert(1)"},
        {"objectID": "8", "title": "c", "url": "data:text/html,x"}]}"#;
    let items = read(CardSource::HackerNews, "", hn);
    // A story whose own link is not http(s) keeps only its discussion.
    assert_eq!(
        items
            .iter()
            .map(|i| (i.url.as_str(), i.also.is_none()))
            .collect::<Vec<_>>(),
        [
            ("https://news.ycombinator.com/item?id=7", true),
            ("https://news.ycombinator.com/item?id=8", true)
        ]
    );
    let gh = r#"{"items": [{"full_name": "a/b", "html_url": "file:///etc/passwd"}]}"#;
    assert!(read(CardSource::GitHub, "", gh).is_empty());
}

#[test]
fn hostile_text_is_cleaned_and_bounded() {
    let gh = format!(
        r#"{{"items": [{{"full_name": "evil\u202egnp.exe", "html_url": "https://github.com/a/b", "description": "{}\u0007\u200b", "stargazers_count": 1}}]}}"#,
        "long ".repeat(200)
    );
    let items = read(CardSource::GitHub, "", &gh);
    assert_eq!(items[0].title, "evilgnp.exe");
    assert!(items[0].detail.chars().count() <= text::MAX_SNIPPET);
    assert!(!items[0].detail.contains('\u{7}') && !items[0].detail.contains('\u{200b}'));
    // An empty title shows the address's host.
    let so = r#"{"items": [{"title": "", "link": "https://stackoverflow.com/q/3", "creation_date": 1}]}"#;
    assert_eq!(
        read(CardSource::StackOverflow, "", so)[0].title,
        "stackoverflow.com"
    );
}

#[test]
fn the_card_keeps_at_most_three_items() {
    let many: Vec<String> = (1..=10)
        .map(|i| format!(r#"{{"full_name": "a/r{i}", "html_url": "https://github.com/a/r{i}"}}"#))
        .collect();
    let gh = format!(r#"{{"items": [{}]}}"#, many.join(","));
    let items = read(CardSource::GitHub, "", &gh);
    assert_eq!(items.len(), MAX_ITEMS);
    assert_eq!(items[2].title, "a/r3");
}

#[test]
fn answers_that_are_not_the_expected_json_are_unreadable() {
    for source in CardSource::ALL {
        for body in [
            &b"<html>rate limited</html>"[..],
            b"{}",
            b"{\"items\": 3, \"hits\": 3, \"search\": 3}",
            b"\xff\xfe",
            b"",
        ] {
            let asked = if source == CardSource::Wikipedia {
                WIKI
            } else {
                ""
            };
            assert!(
                matches!(answer(source, asked, body), Err(Failure::Unreadable(_))),
                "{source:?} {body:?}"
            );
        }
    }
}

#[test]
fn statuses_read_as_words() {
    assert_eq!(
        status_text(CardSource::GitHub, 403),
        "too many searches from this address for now; try again in a minute"
    );
    assert_eq!(
        status_text(CardSource::Wikidata, 429),
        status_text(CardSource::GitHub, 403)
    );
    assert_eq!(
        status_text(CardSource::Wikidata, 403),
        "it refused the request"
    );
    assert_eq!(
        status_text(CardSource::HackerNews, 503),
        "it is having trouble (HTTP 503)"
    );
    assert_eq!(
        status_text(CardSource::HackerNews, 404),
        "it answered with HTTP status 404"
    );
}
