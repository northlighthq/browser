use super::*;
use crate::security::shield::scriptlets::{modules, wrap};

/// uBlock Origin's lists as the browser has them after downloading them in this run:
/// their rules may use trusted scriptlets.
const GRANTED: &[FilterList] = &FilterList::SCRIPTLET_LISTS;

// Hand-written resources in uBlock Origin's module layout; no uBlock Origin code.
const MODULE: &str = r#"
import { registerScriptlet } from './base.js';
function markFn(key, value) {
    document.documentElement.setAttribute('data-' + key, value);
}
registerScriptlet(markFn, { name: 'mark.fn' });
function mark(key = '', value = '') {
    markFn(key, value);
}
registerScriptlet(mark, {
    name: 'mark.js',
    aliases: [ 'mk.js' ],
    dependencies: [ markFn ],
});
function trustedMark(key = '', value = '') {
    markFn(key, value + '!');
}
registerScriptlet(trustedMark, {
    name: 'trusted-mark.js',
    requiresTrust: true,
    dependencies: [ markFn ],
});
function otherFn() {}
registerScriptlet(otherFn, { name: 'other.fn' });
function unused() {
    otherFn();
}
registerScriptlet(unused, {
    name: 'unused.js',
    dependencies: [ otherFn ],
});
"#;

fn resources() -> Vec<Resource> {
    modules::read(&[("src/js/resources/test.js", MODULE)])
        .unwrap()
        .resources
}

/// The browser's path: an engine of the whole lists with every resource.
fn full_engine(lists: &[(FilterList, &str)]) -> Engine {
    let mut engine =
        lists::compile_catalog(lists.iter().map(|(l, t)| (*l, t.to_string())), GRANTED);
    let mut storage = InMemoryResourceStorage::default();
    for r in resources() {
        storage.add_resource(r).unwrap();
    }
    engine.use_resource_storage(storage);
    engine
}

/// A script as an order-free value: the engine walks a hash map, so two engines with
/// the same rules can put the same calls and functions in different orders.
fn parts(script: &str) -> (Vec<String>, Vec<String>, usize) {
    let lines: Vec<&str> = script.lines().collect();
    let mut calls = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if *line == "try {" {
            calls.push(lines[i + 1].to_string());
        }
    }
    let mut functions: Vec<String> = lines
        .iter()
        .filter(|l| l.starts_with("function "))
        .map(|l| l.to_string())
        .collect();
    calls.sort();
    functions.sort();
    (calls, functions, script.len())
}

#[test]
fn script_lines_keep_scriptlet_rules_and_their_exceptions_only() {
    let list = "! Title: test\n\
                site.test##.ad\n\
                ||ads.test^\n\
                site.test##+js(mark, a, 1)\r\n\
                site.test#@#+js(mark, a, 1)\n\
                off.test#@#+js()\n\
                @@||site.test^$generichide\n\
                site.test##div:has-text(+js)\n";
    assert_eq!(
        script_lines(list),
        "site.test##+js(mark, a, 1)\nsite.test#@#+js(mark, a, 1)\noff.test#@#+js()\n"
    );
}

#[test]
fn invoked_names_are_looked_up_like_the_engine_does() {
    let cases = [
        ("site.test##+js(mark, a, 1)", Some("mark.js")),
        ("site.test##+js(mark.js)", Some("mark.js")),
        ("site.test##+js( mk )", Some("mk.js")),
        ("site.test##+js('mark', a)", Some("mark.js")),
        ("site.test#@#+js(mark, a, 1)", Some("mark.js")),
        ("site.test#@#+js()", None),
        ("site.test##.ad", None),
    ];
    for (line, expected) in cases {
        assert_eq!(invoked_name(line).as_deref(), expected, "{line}");
    }
}

#[test]
fn only_plain_functions_pass_the_engines_name_pattern() {
    let cases = [
        ("function mark(a) {}", Some("mark")),
        ("function  mark  (a) {}", Some("mark")),
        ("function\n\tmark(a) {}", Some("mark")),
        ("function $m_1(a) {}", Some("$m_1")),
        ("functionmark(a) {}", None),
        ("function (a) {}", None),
        ("function m{(a) {}", None),
        ("async function mark(a) {}", None),
        (" function mark(a) {}", None),
        ("(function mark(a) {})", None),
        ("{{1}}", None),
        ("function", None),
        ("function mark", None),
    ];
    for (text, expected) in cases {
        assert_eq!(engine_function_name(text), expected, "{text:?}");
    }
}

/// Lists with every kind of rule that could change a frame's scriptlets.
fn lists() -> Vec<(FilterList, String)> {
    let hostile = [
        r#"site.test##+js(mark, 'a", alert(1), "', x)"#,
        r#"site.test##+js(mark, "a'); alert(1); ('", x)"#,
        r#"site.test##+js(mark, "`${alert(1)}`", x)"#,
        r#"site.test##+js(mark, '</script><script>alert(1)</script>', x)"#,
        "site.test##+js(mark, line\u{2028}separator, x)",
        r#"site.test##+js(mark, 'back\slash\\es', x)"#,
    ];
    let ublock = format!(
        "! Title: uBlock\n\
         site.test##+js(mark, a, 1)\n\
         video.*##+js(mark, b, 2)\n\
         ~keep.site.test,site.test##+js(mark, c, 3)\n\
         allowed.site.test#@#+js(mark, a, 1)\n\
         off.site.test#@#+js()\n\
         site.test##+js(trusted-mark, t, 4)\n\
         ##+js(mark, generic, 5)\n\
         ~site.test##+js(mark, negated, 6)\n\
         site.test##.ad\n\
         ||ads.test^\n\
         @@||generichide.test^$generichide\n\
         generichide.test##+js(mk, g, 7)\n\
         {}\n",
        hostile.join("\n")
    );
    let easylist = "! Title: EasyList\n\
                    site.test##+js(trusted-mark, untrusted, 8)\n\
                    other.test##+js(mark, e, 9)\n\
                    ##.generic-ad\n"
        .to_string();
    vec![
        (FilterList::UblockFilters, ublock),
        (FilterList::EasyList, easylist),
    ]
}

const URLS: [&str; 11] = [
    "https://site.test/watch?v=1",
    "https://www.site.test/",
    "https://keep.site.test/",
    "https://allowed.site.test/",
    "https://off.site.test/",
    "https://www.video.example/",
    "https://other.test/",
    "https://generichide.test/",
    "https://unlisted.test/",
    "http://site.test:8080/",
    "https://site.test.evil.example/",
];

#[test]
fn the_index_gives_a_renderer_what_the_browser_engine_gives() {
    let owned = lists();
    let lists: Vec<(FilterList, &str)> = owned.iter().map(|(l, t)| (*l, t.as_str())).collect();
    let full = full_engine(&lists);
    let index = build(&lists, GRANTED, &resources()).unwrap();
    let decoded = decode(&index.bytes).unwrap();
    let mut non_empty = 0;
    for url in URLS {
        let expected = wrap(&full.url_cosmetic_resources(url).injected_script);
        let got = script(&decoded, url);
        assert_eq!(
            parts(&got),
            parts(&expected),
            "{url}:\n{got}\n---\n{expected}"
        );
        non_empty += usize::from(!got.is_empty());
    }
    // Hand-computed: site.test (and its www. and :8080 forms), keep.site.test,
    // allowed.site.test (its other rules), www.video.example, other.test and
    // generichide.test have scriptlets; off.site.test, unlisted.test (the engine keeps
    // no rule without a host name, and a negated host only excepts) and the look-alike
    // host have none.
    assert_eq!(non_empty, 8);
    let site = script(&decoded, "https://site.test/");
    assert!(site.contains(r#"mark("a", "1")"#));
    assert!(site.contains(r#"trustedMark("t", "4")"#));
    // EasyList's trusted rule runs nothing, as in the browser.
    assert!(!site.contains("untrusted"));
    assert!(!script(&decoded, "https://keep.site.test/").contains(r#""c", "3""#));
    assert!(!script(&decoded, "https://allowed.site.test/").contains(r#""a", "1""#));
    assert!(script(&decoded, "https://generichide.test/").contains(r#"mark("g", "7")"#));
    // Not web pages: nothing, whatever the rules.
    for url in [
        "data:text/html,site.test",
        "about:blank",
        "file:///site.test/",
    ] {
        assert_eq!(script(&decoded, url), "", "{url}");
    }
}

#[test]
fn a_ublock_list_not_downloaded_in_this_run_gives_renderers_no_trusted_scriptlet() {
    let owned = lists();
    let lists: Vec<(FilterList, &str)> = owned.iter().map(|(l, t)| (*l, t.as_str())).collect();
    for granted in [&[][..], &[FilterList::UblockQuickFixes][..]] {
        let decoded = decode(&build(&lists, granted, &resources()).unwrap().bytes).unwrap();
        let site = script(&decoded, "https://site.test/");
        // The trusted rule is in uBlock filters, which neither grant includes.
        assert!(!site.contains("trustedMark"), "{granted:?}: {site}");
        assert!(site.contains(r#"mark("a", "1")"#), "{granted:?}");
    }
}

#[test]
fn hostile_arguments_reach_the_renderer_as_the_browser_would_pass_them() {
    let owned = lists();
    let lists: Vec<(FilterList, &str)> = owned.iter().map(|(l, t)| (*l, t.as_str())).collect();
    let decoded = decode(&build(&lists, GRANTED, &resources()).unwrap().bytes).unwrap();
    let site = script(&decoded, "https://site.test/");
    // Every call's arguments are JSON strings: parsed back, each call has two string
    // arguments, and the hostile ones arrive as the rules wrote them, outer quotes
    // removed, as data. (The script is evaluated in the page's world, never parsed as
    // HTML, so `</script>` ends nothing.)
    let mut hostile = Vec::new();
    for call in parts(&site).0 {
        let Some(args) = call.strip_prefix("mark(").and_then(|c| c.strip_suffix(')')) else {
            continue;
        };
        let args: Vec<String> = serde_json::from_str(&format!("[{args}]")).unwrap();
        assert_eq!(args.len(), 2, "{call}");
        if args[1] == "x" {
            hostile.push(args[0].clone());
        }
    }
    hostile.sort();
    let mut expected = vec![
        r#"a", alert(1), ""#,
        "a'); alert(1); ('",
        "`${alert(1)}`",
        "</script><script>alert(1)</script>",
        "line\u{2028}separator",
        r"back\slash\\es",
    ];
    expected.sort();
    assert_eq!(hostile, expected);
}

#[test]
fn the_index_carries_only_the_code_its_rules_use() {
    let rules = "! Title: t\nsite.test##+js(mk, a, 1)\n";
    let index = build(&[(FilterList::EasyList, rules)], GRANTED, &resources()).unwrap();
    // `mk` is an alias of mark.js, which needs mark.fn: two of the five resources.
    assert_eq!((index.rules, index.resources), (1, 2));
    let none = build(
        &[(FilterList::EasyList, "! Title: t\n||ads.test^\n")],
        GRANTED,
        &resources(),
    )
    .unwrap();
    assert_eq!((none.rules, none.resources), (0, 0));
    assert_eq!(
        script(&decode(&none.bytes).unwrap(), "https://site.test/"),
        ""
    );
    // Rules of every list and both kinds of exception are counted.
    let owned = lists();
    let lists: Vec<(FilterList, &str)> = owned.iter().map(|(l, t)| (*l, t.as_str())).collect();
    let all = build(&lists, GRANTED, &resources()).unwrap();
    // Nine scriptlet lines and six hostile ones in uBlock filters, two in EasyList; they
    // use mark.js, mark.fn and trusted-mark.js.
    assert_eq!(all.rules, 9 + 6 + 2);
    assert_eq!(all.resources, 3);
}

#[test]
fn a_scriptlet_the_engine_would_fill_in_as_a_template_is_refused() {
    let mut with_template = resources();
    with_template.push(Resource {
        name: "template.js".to_string(),
        aliases: Vec::new(),
        kind: ResourceType::Mime(MimeType::ApplicationJavascript),
        content: BASE64.encode("(function() { var x = '{{1}}'; })();"),
        dependencies: Vec::new(),
        permission: PermissionMask::default(),
    });
    let used = "! Title: t\nsite.test##+js(template, a)\n";
    let err = build(&[(FilterList::EasyList, used)], GRANTED, &with_template)
        .err()
        .unwrap();
    assert!(err.contains("template.js"), "{err}");
    // Not named by any rule: never carried, so not refused.
    let unused = "! Title: t\nsite.test##+js(mark, a)\n";
    assert!(build(&[(FilterList::EasyList, unused)], GRANTED, &with_template).is_ok());
}

#[test]
fn anything_but_an_index_is_refused() {
    let index = build(
        &[(
            FilterList::EasyList,
            "! Title: t\nsite.test##+js(mark, a)\n",
        )],
        GRANTED,
        &resources(),
    )
    .unwrap();
    let zlib = |raw: &[u8]| miniz_oxide::deflate::compress_to_vec_zlib(raw, 6);
    let mut truncated = index.bytes.to_vec();
    truncated.truncate(truncated.len() / 2);
    let mut flipped = index.bytes.to_vec();
    let middle = flipped.len() / 2;
    flipped[middle] ^= 0xff;
    let mut short_engine = MAGIC.to_vec();
    short_engine.extend_from_slice(&1000u32.to_le_bytes());
    short_engine.extend_from_slice(b"short");
    let mut bad_json = MAGIC.to_vec();
    bad_json.extend_from_slice(&0u32.to_le_bytes());
    bad_json.extend_from_slice(b"[{\"name\": 1}]");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("not compressed", b"NLS1 plain".to_vec()),
        ("truncated", truncated),
        ("corrupted", flipped),
        ("another format", zlib(b"XXXX\0\0\0\0[]")),
        ("short engine", zlib(&short_engine)),
        ("bad resources", zlib(&bad_json)),
        ("too large", vec![0; MAX_COMPRESSED + 1]),
        // Decompresses to more than the limit.
        ("bomb", zlib(&vec![0; MAX_DECOMPRESSED + 1])),
    ];
    for (what, bytes) in cases {
        assert!(decode(&bytes).is_err(), "{what}");
    }
    assert!(decode(&index.bytes).is_ok());
}

#[test]
fn many_rules_build_a_bounded_index_that_still_matches() {
    let mut rules = String::from("! Title: t\n");
    for i in 0..20_000 {
        rules.push_str(&format!("host{i}.test##+js(mark, k{i}, v)\n"));
    }
    let index = build(
        &[(FilterList::UblockFilters, &rules)],
        GRANTED,
        &resources(),
    )
    .unwrap();
    assert_eq!(index.rules, 20_000);
    assert!(index.bytes.len() < MAX_COMPRESSED);
    let decoded = decode(&index.bytes).unwrap();
    let s = script(&decoded, "https://host12345.test/");
    assert!(s.contains(r#"mark("k12345", "v")"#), "{s}");
    assert_eq!(parts(&s).0.len(), 1);
}
