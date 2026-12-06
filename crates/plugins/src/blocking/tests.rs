use super::*;

fn refused(list: &str) -> String {
    check_list(list.as_bytes()).expect_err(&format!("accepted {list:?}"))
}

#[test]
fn blocking_and_hiding_rules_and_their_exceptions_are_accepted() {
    let list = "\u{feff}[Adblock Plus 2.0]\n\
                ! Title: Example\n\
                \n\
                ||ads.example^\n\
                ||track.example^$third-party,script,~image\n\
                @@||ads.example/allowed.js$script,domain=news.example|~shop.example\n\
                /banner[0-9]+\\.png/$image\n\
                /banner/\n\
                ||cdn.example^$important,match-case,1p,xhr,frame,websocket\n\
                ||cdn.example^$badfilter\n\
                @@||news.example^$generichide\n\
                ##.ad-banner\n\
                news.example,~shop.example##div[data-ad=\"yes\"] > span\n\
                news.example#@#.ad-banner\n\
                0.0.0.0 ads.example\n\
                127.0.0.1 track.example\n\
                example.org##[title=\"Реклама\"]\r\n";
    let text = check_list(list.as_bytes()).unwrap();
    assert!(!text.starts_with('\u{feff}'));
}

#[test]
fn every_allowed_option_is_accepted_plain_and_negated() {
    for option in OPTIONS {
        let rule = if VALUED_OPTIONS.contains(option) {
            format!("||a.example^${option}=b.example")
        } else {
            format!("||a.example^${option}")
        };
        assert!(check_list(rule.as_bytes()).is_ok(), "{rule}");
        if !VALUED_OPTIONS.contains(option) {
            let negated = format!("||a.example^$~{option}");
            assert!(check_list(negated.as_bytes()).is_ok(), "{negated}");
        }
    }
}

#[test]
fn options_that_rewrite_or_lift_protections_are_refused() {
    for option in [
        "csp=script-src 'none'",
        "csp",
        "redirect=noop.js",
        "redirect-rule=noop.js",
        "rewrite=abp-resource:blank-js",
        "removeparam=utm_source",
        "queryprune=utm",
        "header=via:1.1",
        "replace=/a/b/",
        "permissions=camera=()",
        "urltransform=/a/b/",
        "uritransform=/a/b/",
        "cookie",
        "inline-script",
        "popunder",
        "empty",
        "mp4",
        "strict1p",
        "denyallow=a.example",
        "to=a.example",
        "method=post",
        "Script",
    ] {
        let error = refused(&format!("||a.example^${option}"));
        assert!(error.starts_with("line 1: "), "{option}: {error}");
    }
    // An allowed option among them does not save the rule.
    assert!(refused("||a.example^$script,csp=default-src").contains("$csp"));
    // Values only where the option takes one, and only domains.
    refused("||a.example^$script=yes");
    refused("||a.example^$domain");
    refused("||a.example^$domain=");
    refused("||a.example^$domain=a.example|");
    refused("||a.example^$domain=a.example/path");
    refused("||a.example^$domain=a.example\"onload");
}

#[test]
fn scriptlets_procedural_style_and_html_rules_are_refused() {
    for line in [
        "example.org##+js(set-constant, adsAllowed, true)",
        "example.org##+js(trusted-set-cookie, consent, yes)",
        "example.org#@#+js(nobab)",
        "example.org##^script:has-text(ads)",
        "example.org##.ad:style(display: none !important)",
        "example.org##.ad:remove()",
        "example.org##.ad:remove-attr(onclick)",
        "example.org##.ad:remove-class(sticky)",
        "example.org##div:has-text(Sponsored)",
        "example.org##div:-abp-has(.ad)",
        "example.org##div:matches-css(position: fixed)",
        "example.org##div:upward(2)",
        "example.org##div:xpath(//div)",
        "example.org##div:HAS-TEXT(Ad)",
        "example.org##.ad { display: block }",
        "example.org#?#div:has(.ad)",
        "example.org#$#body { overflow: auto }",
        "example.org#%#window.ads = true",
        "example.org#@$#body { color: red }",
        "example.org#@?#div",
        "example.org#@%#alert(1)",
        "example.org$$script[data-ad]",
        "example.org$@$script",
        "example.org##",
        "example.org##   ",
    ] {
        let error = refused(line);
        assert!(error.starts_with("line 1: "), "{line}: {error}");
    }
}

#[test]
fn hosts_lines_block_hosts_and_nothing_else() {
    for line in [
        "0.0.0.0 ads.example extra",
        "10.0.0.1 ads.example",
        "0.0.0.0 ads.example/path",
        "0.0.0.0 ads.exämple",
        "||ads.example^ $script",
    ] {
        refused(line);
    }
    for line in ["::1 ads.example", ":: ads.example", "0.0.0.0\tads.example"] {
        assert!(check_list(line.as_bytes()).is_ok(), "{line}");
    }
}

#[test]
fn control_characters_invalid_text_and_oversized_lists_are_refused() {
    assert_eq!(
        refused("||a.example^\n||b\u{0}.example^"),
        "line 2: holds the control character U+0000"
    );
    refused("||a.example^\u{1b}");
    refused("##.ad\u{85}");
    assert_eq!(check_list(b"||a.example^\xff").unwrap_err(), "is not UTF-8");
    let long = format!("||{}.example^", "a".repeat(MAX_LINE));
    assert!(refused(&long).contains("longer than"));
    let many = "!\n".repeat(MAX_LIST_LINES + 1);
    assert!(refused(&many).contains("more than"));
    let at_limit = "!\n".repeat(MAX_LIST_LINES);
    assert!(check_list(at_limit.as_bytes()).is_ok());
    let big = vec![b'!'; MAX_LIST_BYTES + 1];
    assert!(check_list(&big).unwrap_err().contains("larger than"));
}

#[test]
fn the_failing_line_is_counted_from_one() {
    let error = refused("! comment\n||a.example^\n\n||b.example^$csp");
    assert!(error.starts_with("line 4: "), "{error}");
}

/// A plugin manifest with lists and rules, parsed with a vocabulary that accepts the
/// capabilities this module needs.
fn manifest(extra_capabilities: &[&str], scopes: serde_json::Value) -> Manifest {
    struct Vocabulary;
    impl package::manifest::Vocabulary for Vocabulary {
        fn is_capability(&self, name: &str) -> bool {
            crate::capabilities::Capability::from_name(name).is_some()
        }
        fn reveals_browsing_data(&self, _: &str) -> bool {
            false
        }
        fn is_event_kind(&self, _: &str) -> bool {
            false
        }
        fn is_menu_context(&self, _: &str) -> bool {
            false
        }
        fn check_when(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn check_hotkey(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn is_piece(&self, _: &str) -> bool {
            false
        }
    }
    let mut required = vec!["shield.lists", "page.rules"];
    required.extend_from_slice(extra_capabilities);
    let json = serde_json::json!({
        "manifest_version": 1,
        "id": "org.example.blocker",
        "name": "Blocker",
        "version": "1.0.0",
        "api": 1,
        "description": "Blocks.",
        "publisher": { "name": "Me" },
        "icon": "icon.png",
        "logic": { "module": "l.wasm" },
        "capabilities": { "required": required },
        "scopes": scopes,
        "contributes": {
            "filter_lists": [{ "id": "ads", "title": "Ads", "file": "ads.txt" }],
            "rule_resources": [
                { "id": "rules", "title": "Rules", "file": "rules.json", "enabled": true }
            ]
        }
    });
    package::manifest::parse(&serde_json::to_vec(&json).unwrap(), &Vocabulary).unwrap()
}

const REDIRECT_RULES: &str = r#"[{ "id": 1, "action": { "type": "redirect",
    "redirect": { "url": "https://links.example/watch" } },
    "condition": { "urlFilter": "||video.example/watch", "resourceTypes": ["main_frame"] } }]"#;

#[test]
fn a_manifests_lists_and_rules_are_read_with_its_scopes() {
    let manifest = manifest(
        &[],
        serde_json::json!({ "page.rules": { "sites": ["news.example", "*.shop.example"] } }),
    );
    let mut asked = Vec::new();
    let blocking = blocking_of(&manifest, |path, limit| {
        asked.push((path.to_string(), limit));
        Ok(match path {
            "ads.txt" => b"||ads.example^".to_vec(),
            _ => br#"[{ "id": 1, "action": { "type": "block" },
                       "condition": { "urlFilter": "||track.example^" } }]"#
                .to_vec(),
        })
    })
    .unwrap();
    assert_eq!(
        asked,
        [
            ("ads.txt".to_string(), MAX_LIST_BYTES),
            ("rules.json".to_string(), netrules::MAX_FILE)
        ]
    );
    assert_eq!(blocking.lists[0].id, "ads");
    assert_eq!(&*blocking.lists[0].text, "||ads.example^");
    assert!(blocking.rules[0].enabled);
    assert_eq!(blocking.rules[0].rules.rules.len(), 1);
    assert_eq!(
        blocking.rules_sites,
        Some(vec![
            ("news.example".to_string(), false),
            ("shop.example".to_string(), true)
        ])
    );
    assert!(blocking.redirect_sites.is_empty());
}

#[test]
fn a_refused_list_or_rule_file_is_named_with_its_reason() {
    let manifest = manifest(&[], serde_json::json!({ "page.rules": { "sites": ["*"] } }));
    let (path, error) = blocking_of(&manifest, |path, _| {
        Ok(match path {
            "ads.txt" => b"##+js(nobab)".to_vec(),
            _ => b"[]".to_vec(),
        })
    })
    .unwrap_err();
    assert_eq!(path, "ads.txt");
    assert!(error.starts_with("line 1: "), "{error}");
    let (path, error) = blocking_of(&manifest, |path, _| {
        Ok(match path {
            "ads.txt" => Vec::new(),
            _ => br#"[{ "id": 1, "action": { "type": "redirect" }, "condition": {} }]"#.to_vec(),
        })
    })
    .unwrap_err();
    assert_eq!(path, "rules.json");
    assert!(error.contains("redirect.url"), "{error}");
    let (path, _) = blocking_of(&manifest, |path, _| match path {
        "ads.txt" => Err("is missing".to_string()),
        _ => Ok(b"[]".to_vec()),
    })
    .unwrap_err();
    assert_eq!(path, "ads.txt");
}

#[test]
fn redirects_to_another_site_stay_within_the_site_without_page_redirect() {
    let manifest = manifest(&[], serde_json::json!({ "page.rules": { "sites": ["*"] } }));
    let blocking = blocking_of(&manifest, |path, _| {
        Ok(match path {
            "ads.txt" => Vec::new(),
            _ => REDIRECT_RULES.as_bytes().to_vec(),
        })
    })
    .unwrap();
    assert!(matches!(
        &blocking.rules[0].rules.rules[0].action,
        netrules::Action::Redirect {
            cross_site: false,
            ..
        }
    ));
}

#[test]
fn redirects_to_a_listed_host_are_allowed_with_page_redirect() {
    let manifest = manifest(
        &["page.redirect", "net:links.example"],
        serde_json::json!({
            "page.rules": { "sites": ["*"] },
            "page.redirect": { "sites": ["video.example"] }
        }),
    );
    let blocking = blocking_of(&manifest, |path, _| {
        Ok(match path {
            "ads.txt" => Vec::new(),
            _ => REDIRECT_RULES.as_bytes().to_vec(),
        })
    })
    .unwrap();
    assert_eq!(blocking.rules_sites, None);
    assert_eq!(
        blocking.redirect_sites,
        [("video.example".to_string(), false)]
    );
    assert!(matches!(
        &blocking.rules[0].rules.rules[0].action,
        netrules::Action::Redirect {
            cross_site: true,
            ..
        }
    ));
}

#[test]
fn style_sheets_are_read_per_entry_checked_and_matched_by_their_patterns() {
    use crate::consent::testing::{base, manifest, with_capabilities};
    let mut value = with_capabilities(base("org.example.a", "1.0.0"), &["page.styles"], &[]);
    value["contributes"]["content_scripts"] = serde_json::json!([
        { "matches": ["https://*.news.example/*"], "exclude_matches": ["https://news.example/live/*"],
          "css": ["dark.css", "fonts.css"] },
        { "matches": ["https://mail.example/*"], "css": ["dark.css"], "all_frames": true }
    ]);
    let manifest = manifest(&value);
    let mut asked = Vec::new();
    let blocking = blocking_of(&manifest, |path, limit| {
        asked.push((path.to_string(), limit));
        Ok(match path {
            "dark.css" => b"body { color: #eee }".to_vec(),
            _ => b"p { font-family: serif }\nh1 { font-size: 2em }".to_vec(),
        })
    })
    .unwrap();
    assert_eq!(asked.len(), 3);
    assert!(
        asked
            .iter()
            .all(|(_, limit)| *limit == styles::MAX_SHEET_BYTES)
    );
    let [news, mail] = &blocking.styles[..] else {
        panic!("{:?}", blocking.styles);
    };
    assert_eq!(
        &news.rules[..],
        [
            "body { color: #eee }",
            "p { font-family: serif }",
            "h1 { font-size: 2em }"
        ]
    );
    assert!(news.applies_to("https://www.news.example/a", true));
    assert!(!news.applies_to("https://www.news.example/a", false));
    assert!(!news.applies_to("https://news.example/live/1", true));
    assert!(!news.applies_to("https://mail.example/", true));
    assert!(mail.applies_to("https://mail.example/inbox", false));
    assert!(!blocking.is_empty());
    // A refused sheet refuses the plugin, naming the file and the line.
    let (path, error) = blocking_of(&manifest, |path, _| {
        Ok(match path {
            "fonts.css" => b"p { color: red }\np { background-image: url(x) }".to_vec(),
            _ => b"p { color: red }".to_vec(),
        })
    })
    .unwrap_err();
    assert_eq!(path, "fonts.css");
    assert!(error.starts_with("line 2: "), "{error}");
}

#[test]
fn scripts_are_read_per_entry_in_order_with_their_timing() {
    use crate::consent::testing::{base, manifest, with_capabilities};
    let mut value = with_capabilities(base("org.example.a", "1.0.0"), &["page.scripts"], &[]);
    value["contributes"]["content_scripts"] = serde_json::json!([
        { "matches": ["https://mail.example/*"], "js": ["a.js", "b.js"], "run_at": "document_start" },
        { "matches": ["https://*.news.example/*"], "js": ["a.js"], "all_frames": true }
    ]);
    let manifest = manifest(&value);
    let mut asked = Vec::new();
    let blocking = blocking_of(&manifest, |path, limit| {
        asked.push((path.to_string(), limit));
        Ok(format!("// {path}").into_bytes())
    })
    .unwrap();
    assert_eq!(asked.len(), 3);
    assert!(
        asked
            .iter()
            .all(|(_, limit)| *limit == scripts::MAX_SCRIPT_BYTES)
    );
    let [mail, news] = &blocking.scripts[..] else {
        panic!("{:?}", blocking.scripts);
    };
    let sources = |s: &ScriptSet| s.sources.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(sources(mail), ["// a.js", "// b.js"]);
    assert_eq!(mail.run_at, package::manifest::RunAt::DocumentStart);
    assert!(!mail.all_frames);
    assert_eq!(news.run_at, package::manifest::RunAt::DocumentIdle);
    assert!(news.all_frames);
    assert!(blocking.styles.is_empty());
    assert!(!blocking.is_empty());
    // A file that is not UTF-8 refuses the plugin, naming it.
    let (path, error) = blocking_of(&manifest, |path, _| {
        Ok(if path == "b.js" {
            vec![0xff]
        } else {
            Vec::new()
        })
    })
    .unwrap_err();
    assert_eq!(path, "b.js");
    assert!(error.contains("UTF-8"), "{error}");
}
