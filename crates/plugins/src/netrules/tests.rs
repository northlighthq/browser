use super::*;
use serde_json::json;

fn allowance() -> Allowance {
    Allowance {
        redirect: false,
        net_hosts: vec!["api.example.net".to_string()],
    }
}

fn rules(value: serde_json::Value) -> Result<RuleSet, RuleError> {
    parse(value.to_string().as_bytes(), &allowance())
}

fn rule(action: serde_json::Value, condition: serde_json::Value) -> serde_json::Value {
    json!([{ "id": 1, "action": action, "condition": condition }])
}

fn plugin(name: &str, sets: Vec<RuleSet>) -> PluginRules {
    PluginRules {
        plugin: name.to_string(),
        sites: None,
        redirect_sites: Vec::new(),
        sets,
    }
}

/// Two hosts are one site when their last two labels agree (enough for these tests).
fn same_site(a: &str, b: &str) -> bool {
    fn tail(h: &str) -> Vec<&str> {
        h.rsplitn(3, '.').take(2).collect()
    }
    tail(a) == tail(b)
}

fn request(url: &str, kind: ResourceType) -> Request<'_> {
    let host = url
        .split("://")
        .nth(1)
        .and_then(|r| r.split(['/', ':', '?']).next())
        .unwrap_or("");
    Request {
        url,
        host,
        initiator_host: "page.example",
        top_host: "page.example",
        resource_type: kind,
        method: "get",
        first_party: false,
    }
}

fn check(set: &RuleSet, url: &str, kind: ResourceType) -> Verdict {
    verdict(
        &[plugin("a", vec![set.clone()])],
        &request(url, kind),
        &same_site,
    )
}

#[test]
fn a_block_rule_blocks_what_its_filter_matches_and_nothing_else() {
    let set = rules(rule(
        json!({ "type": "block" }),
        json!({ "urlFilter": "||ads.example^" }),
    ))
    .unwrap();
    for url in [
        "https://ads.example/x.js",
        "https://cdn.ads.example/x.js",
        "http://ADS.example:8080/x",
        "https://ads.example",
    ] {
        assert!(check(&set, url, ResourceType::Script).block, "{url}");
    }
    for url in [
        "https://notads.example/x.js",
        "https://ads.example.evil/x.js",
        "https://example.org/?u=ads.example",
        "data:text/plain,ads.example",
        "file:///ads.example",
        "chrome://ads.example/",
    ] {
        assert!(!check(&set, url, ResourceType::Script).block, "{url}");
    }
}

#[test]
fn url_filters_anchor_and_wildcard_as_chrome_does() {
    let matches = |filter: &str, url: &str| {
        let f = UrlFilter::parse(filter).unwrap();
        let lower = url.to_ascii_lowercase().into_bytes();
        let (s, e) = host_range(&lower).unwrap();
        f.matches(&lower, s, e)
    };
    assert!(matches("|https://a.example/", "https://a.example/x"));
    assert!(!matches(
        "|https://a.example/",
        "http://x/?https://a.example/"
    ));
    assert!(matches("/track|", "https://a.example/track"));
    assert!(!matches("/track|", "https://a.example/track/more"));
    assert!(matches("a*b*c", "https://x.example/aXXbYYc"));
    assert!(!matches("a*b*c", "https://x.example/aXXbYY"));
    assert!(matches("tracker^", "https://x.example/tracker?id=1"));
    assert!(matches("tracker^", "https://x.example/tracker"));
    assert!(!matches("tracker^", "https://x.example/trackers"));
    assert!(matches(
        "||example.org/path",
        "https://sub.example.org/path"
    ));
    assert!(!matches(
        "||example.org/path",
        "https://badexample.org/path"
    ));
    // A pattern of many stars stays fast on a long address.
    let long = format!("https://x.example/{}", "a".repeat(5000));
    assert!(!matches(&"a*".repeat(100).replace("a*a", "a*b"), &long));
}

#[test]
fn hostile_url_filters_are_refused() {
    for filter in [
        "",
        "a b",
        "||*.example",
        "a|b",
        "ünï",
        "\u{7f}",
        &"a".repeat(MAX_URL_FILTER + 1),
    ] {
        assert!(UrlFilter::parse(filter).is_err(), "{filter:?}");
    }
}

#[test]
fn chrome_fields_that_could_copy_the_request_or_weaken_the_page_are_refused_with_the_reason() {
    let cases = [
        json!([{ "id": 1, "action": { "type": "block" }, "condition": { "regexFilter": "ads" } }]),
        json!([{ "id": 1, "action": { "type": "redirect", "redirect": { "regexSubstitution": "\\1" } }, "condition": {} }]),
        json!([{ "id": 1, "action": { "type": "redirect", "redirect": { "transform": { "scheme": "https" } } }, "condition": {} }]),
        json!([{ "id": 1, "action": { "type": "redirect", "redirect": { "extensionPath": "/a.js" } }, "condition": {} }]),
        json!([{ "id": 1, "action": { "type": "modifyHeaders", "responseHeaders": [{ "header": "x-a", "operation": "remove" }] }, "condition": {} }]),
        json!([{ "id": 1, "action": { "type": "block" }, "condition": { "tabIds": [1] } }]),
        json!([{ "id": 1, "action": { "type": "allowAllRequests" }, "condition": {} }]),
    ];
    for case in cases {
        let error = rules(case.clone()).unwrap_err();
        assert_eq!(error.at, "rule 0", "{case}");
        assert!(!error.problem.is_empty());
    }
}

#[test]
fn malformed_files_are_refused_whole() {
    let block = json!({ "type": "block" });
    for case in [
        json!({ "rules": [] }),
        json!([{ "id": 0, "action": block, "condition": {} }]),
        json!([{ "id": 1, "action": block, "condition": {} }, { "id": 1, "action": block, "condition": {} }]),
        json!([{ "id": 1, "priority": 0, "action": block, "condition": {} }]),
        json!([{ "id": 1, "action": block, "condition": {}, "extra": true }]),
        json!([{ "id": 1, "action": { "type": "Block" }, "condition": {} }]),
        json!([{ "id": 1, "action": block, "condition": { "resourceTypes": [] } }]),
        json!([{ "id": 1, "action": block, "condition": { "resourceTypes": ["frame"] } }]),
        json!([{ "id": 1, "action": block, "condition": { "requestMethods": ["GET"] } }]),
        json!([{ "id": 1, "action": block, "condition": { "requestDomains": ["Ads.Example"] } }]),
        json!([{ "id": 1, "action": block, "condition": { "requestDomains": ["bücher.example"] } }]),
        json!([{ "id": 1, "action": block, "condition": { "requestDomains": ["-a.example"] } }]),
        json!([{ "id": 1, "action": block, "condition": { "urlFilter": null } }]),
        json!([{ "id": 1, "action": { "type": "block", "redirect": { "url": "https://a.example/" } }, "condition": {} }]),
    ] {
        assert!(rules(case.clone()).is_err(), "{case}");
    }
    assert!(parse(b"not json", &allowance()).is_err());
    let big = vec![b' '; MAX_FILE + 1];
    assert!(parse(&big, &allowance()).is_err());
    let many: Vec<_> = (1..=MAX_RULES as u32 + 1)
        .map(|id| json!({ "id": id, "action": { "type": "block" }, "condition": {} }))
        .collect();
    assert!(rules(json!(many)).is_err());
    // An A-label is accepted.
    assert!(
        rules(rule(
            json!({ "type": "block" }),
            json!({ "requestDomains": ["xn--bcher-kva.example"] })
        ))
        .is_ok()
    );
}

#[test]
fn redirects_go_to_one_fixed_web_address() {
    for url in [
        "javascript:alert(1)",
        "data:text/html,x",
        "chrome://settings",
        "https://user@a.example/",
        "https://a.example:x/",
        "https://a.example/\\..",
        "https://A.example/",
        "https://bücher.example/",
        "https://a.example/ x",
        // Never off TLS, whatever the spelling.
        "http://a.example/",
        "HTTP://a.example/",
        "Https://a.example/",
        "ws://a.example/",
        "wss://a.example/",
        "https:/a.example/",
        "https://a.example@b.example/",
    ] {
        let case = rule(
            json!({ "type": "redirect", "redirect": { "url": url } }),
            json!({}),
        );
        assert!(rules(case).is_err(), "{url}");
    }
    // An @ after the host is part of the path, not user information.
    let set = rules(rule(
        json!({ "type": "redirect", "redirect": { "url": "https://a.example/p@x" } }),
        json!({ "urlFilter": "/dirty" }),
    ))
    .unwrap();
    let v = check(&set, "https://a.example/dirty", ResourceType::Script);
    assert_eq!(v.redirect.as_deref(), Some("https://a.example/p@x"));
}

#[test]
fn a_redirect_stays_within_the_requests_site_without_page_redirect() {
    let set = rules(rule(
        json!({ "type": "redirect", "redirect": { "url": "https://www.page.example/clean" } }),
        json!({ "urlFilter": "/dirty", "resourceTypes": ["main_frame", "script"] }),
    ))
    .unwrap();
    let same = check(&set, "https://page.example/dirty", ResourceType::MainFrame);
    assert_eq!(
        same.redirect.as_deref(),
        Some("https://www.page.example/clean")
    );
    let other = check(&set, "https://other.example/dirty", ResourceType::Script);
    assert_eq!(other.redirect, None);
}

#[test]
fn a_cross_site_redirect_needs_page_redirect_a_net_host_and_a_listed_site() {
    let case = rule(
        json!({ "type": "redirect", "redirect": { "url": "https://api.example.net/stub" } }),
        json!({ "urlFilter": "||tracker.example^" }),
    );
    // Without page.redirect: only within the target's site, which the request is not.
    let without = rules(case.clone()).unwrap();
    assert_eq!(
        check(
            &without,
            "https://tracker.example/t.js",
            ResourceType::Script
        )
        .redirect,
        None
    );
    // With it, but the target is not a net host: the same.
    let elsewhere = parse(
        case.to_string().as_bytes(),
        &Allowance {
            redirect: true,
            net_hosts: vec!["other.example".to_string()],
        },
    )
    .unwrap();
    assert_eq!(
        check(
            &elsewhere,
            "https://tracker.example/t.js",
            ResourceType::Script
        )
        .redirect,
        None
    );
    // With both, on a site the page.redirect scope lists.
    let with = parse(
        case.to_string().as_bytes(),
        &Allowance {
            redirect: true,
            net_hosts: vec!["api.example.net".to_string()],
        },
    )
    .unwrap();
    let mut p = plugin("a", vec![with]);
    let r = request("https://tracker.example/t.js", ResourceType::Script);
    assert_eq!(
        verdict(std::slice::from_ref(&p), &r, &same_site).redirect,
        None
    );
    p.redirect_sites = vec![("page.example".to_string(), false)];
    assert_eq!(
        verdict(&[p], &r, &same_site).redirect.as_deref(),
        Some("https://api.example.net/stub")
    );
}

#[test]
fn headers_are_limited_to_the_short_list() {
    let set_header = |name: &str| {
        rule(
            json!({ "type": "modifyHeaders", "requestHeaders": [{ "header": name, "operation": "set", "value": "1" }] }),
            json!({}),
        )
    };
    for name in [
        "accept-language",
        "DNT",
        "sec-gpc",
        "user-agent",
        "x-plugin-thing",
    ] {
        assert!(rules(set_header(name)).is_ok(), "{name}");
    }
    for name in [
        "cookie",
        "Cookie",
        "authorization",
        "origin",
        "referer",
        "host",
        "sec-fetch-site",
        "accept",
        "x bad",
        "x-a\nb",
        "",
    ] {
        assert!(rules(set_header(name)).is_err(), "{name:?}");
    }
    let remove = |name: &str| {
        rule(
            json!({ "type": "modifyHeaders", "requestHeaders": [{ "header": name, "operation": "remove" }] }),
            json!({}),
        )
    };
    for name in [
        "referer",
        "accept-language",
        "x-requested-with",
        "user-agent",
    ] {
        assert!(rules(remove(name)).is_ok(), "{name}");
    }
    for name in NEVER_CHANGED
        .iter()
        .filter(|h| **h != "referer")
        .chain(["sec-ch-ua", "COOKIE", "Proxy-Authorization"].iter())
    {
        assert!(rules(remove(name)).is_err(), "{name}");
    }
    let value = rule(
        json!({ "type": "modifyHeaders", "requestHeaders": [{ "header": "dnt", "operation": "set", "value": "1\r\nCookie: a=b" }] }),
        json!({}),
    );
    assert!(rules(value).is_err());
    let append = rule(
        json!({ "type": "modifyHeaders", "requestHeaders": [{ "header": "dnt", "operation": "append", "value": "1" }] }),
        json!({}),
    );
    assert!(rules(append).is_err());
}

#[test]
fn a_plugins_allow_lifts_only_its_own_rules() {
    let block = rules(rule(
        json!({ "type": "block" }),
        json!({ "urlFilter": "||ads.example^" }),
    ))
    .unwrap();
    let allow = rules(json!([{ "id": 1, "priority": 2, "action": { "type": "allow" }, "condition": { "urlFilter": "||ads.example^" } }])).unwrap();
    let r = request("https://ads.example/a.js", ResourceType::Script);
    // In one plugin, the allow of higher priority wins.
    let own = verdict(
        &[plugin("a", vec![block.clone(), allow.clone()])],
        &r,
        &same_site,
    );
    assert!(!own.block);
    // Another plugin's allow changes nothing.
    let other = verdict(
        &[plugin("a", vec![block]), plugin("b", vec![allow])],
        &r,
        &same_site,
    );
    assert!(other.block);
}

#[test]
fn equal_priority_prefers_allow_then_block_then_upgrade() {
    let set = rules(json!([
        { "id": 1, "action": { "type": "upgradeScheme" }, "condition": {} },
        { "id": 2, "action": { "type": "block" }, "condition": {} },
    ]))
    .unwrap();
    assert!(check(&set, "http://a.example/x", ResourceType::Image).block);
    let upgrade = rules(rule(json!({ "type": "upgradeScheme" }), json!({}))).unwrap();
    let v = check(&upgrade, "http://a.example/x?q=1", ResourceType::Image);
    assert_eq!(v.redirect.as_deref(), Some("https://a.example/x?q=1"));
    // An https request is not upgraded again.
    assert_eq!(
        check(&upgrade, "https://a.example/x", ResourceType::Image).redirect,
        None
    );
}

#[test]
fn main_frames_are_matched_only_when_named() {
    let set = rules(rule(
        json!({ "type": "block" }),
        json!({ "urlFilter": "||a.example^" }),
    ))
    .unwrap();
    assert!(!check(&set, "https://a.example/", ResourceType::MainFrame).block);
    for kind in ResourceType::ALL
        .into_iter()
        .filter(|k| *k != ResourceType::MainFrame)
    {
        assert!(check(&set, "https://a.example/", kind).block, "{kind:?}");
    }
    let named = rules(rule(
        json!({ "type": "block" }),
        json!({ "urlFilter": "||a.example^", "resourceTypes": ["main_frame"] }),
    ))
    .unwrap();
    assert!(check(&named, "https://a.example/", ResourceType::MainFrame).block);
}

#[test]
fn conditions_narrow_by_domain_initiator_method_and_party() {
    let set = rules(rule(
        json!({ "type": "block" }),
        json!({
            "requestDomains": ["cdn.example"],
            "excludedRequestDomains": ["ok.cdn.example"],
            "initiatorDomains": ["page.example"],
            "requestMethods": ["post"],
            "domainType": "thirdParty"
        }),
    ))
    .unwrap();
    let p = [plugin("a", vec![set])];
    let mut r = request("https://x.cdn.example/a", ResourceType::Xmlhttprequest);
    r.method = "post";
    assert!(verdict(&p, &r, &same_site).block);
    let mut get = r;
    get.method = "get";
    assert!(!verdict(&p, &get, &same_site).block);
    let mut excluded = r;
    excluded.url = "https://ok.cdn.example/a";
    excluded.host = "ok.cdn.example";
    assert!(!verdict(&p, &excluded, &same_site).block);
    let mut first = r;
    first.first_party = true;
    assert!(!verdict(&p, &first, &same_site).block);
    let mut elsewhere = r;
    elsewhere.initiator_host = "other.example";
    assert!(!verdict(&p, &elsewhere, &same_site).block);
}

#[test]
fn rules_apply_only_on_the_sites_the_scope_lists() {
    let set = rules(rule(json!({ "type": "block" }), json!({}))).unwrap();
    let mut p = plugin("a", vec![set]);
    p.sites = Some(vec![
        ("shop.example".to_string(), true),
        ("page.example".to_string(), false),
    ]);
    let mut r = request("https://x.example/a", ResourceType::Image);
    for (top, blocked) in [
        ("page.example", true),
        ("www.shop.example", true),
        ("shop.example", false),
        ("evilshop.example", false),
        ("page.example.evil", false),
        ("", false),
    ] {
        r.top_host = top;
        assert_eq!(
            verdict(std::slice::from_ref(&p), &r, &same_site).block,
            blocked,
            "{top}"
        );
    }
}

#[test]
fn a_block_drops_header_changes_and_redirects() {
    let set = rules(json!([
        { "id": 1, "action": { "type": "block" }, "condition": {} },
        { "id": 2, "action": { "type": "modifyHeaders", "requestHeaders": [{ "header": "dnt", "operation": "set", "value": "1" }] }, "condition": {} },
    ]))
    .unwrap();
    let v = check(&set, "https://a.example/", ResourceType::Image);
    assert!(v.block && v.headers.is_empty() && v.redirect.is_none());
}

#[test]
fn an_address_whose_scheme_length_falls_inside_a_character_is_not_upgraded() {
    // Byte 7, where "http://" would end, is inside "é": no scheme to upgrade.
    assert_eq!(upgraded("http:/é"), "http:/é");
    assert_eq!(upgraded("ws:/é"), "ws:/é");
}
