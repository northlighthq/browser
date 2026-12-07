use super::*;
use crate::consent::testing::{base, manifest, with_capabilities};
use serde_json::json;

fn facts() -> KeyFacts {
    KeyFacts {
        fingerprint: "EH7D-DX5B-KSRG-CYTL-7BKA".to_string(),
        fingerprint_full: "EH7D".to_string(),
        also_signs: Vec::new(),
    }
}

fn lines(card: &InstallCard) -> Vec<&CardLine> {
    card.grades.iter().flat_map(|g| &g.lines).collect()
}

#[test]
fn every_capability_of_the_catalog_is_listed_in_its_grade_with_its_text() {
    for capability in Capability::ALL {
        for required in [true, false] {
            let (req, opt) = if required {
                (vec![capability.name()], vec![])
            } else {
                (vec![], vec![capability.name()])
            };
            let card = card(
                &manifest(&with_capabilities(
                    base("org.example.a", "1.0.0"),
                    &req,
                    &opt,
                )),
                &facts(),
            );
            // `page.redirect` is listed with `page.rules`, `page.scripts.main` with
            // `page.scripts`, and `omnibox.suggest` with `omnibox.keyword`, which they
            // need.
            let others = usize::from(matches!(
                capability,
                Capability::PageRedirect | Capability::PageScriptsMain | Capability::OmniboxSuggest
            ));
            assert_eq!(lines(&card).len(), 1 + others, "{capability:?}");
            let group = card
                .grades
                .iter()
                .find(|g| g.lines.iter().any(|l| l.capability == capability.name()))
                .unwrap();
            assert_eq!(group.grade, grade_name(capability.grade()));
            assert_eq!(
                group.emphasised,
                capability.grade() >= Grade::High,
                "{capability:?}"
            );
            let line = group
                .lines
                .iter()
                .find(|l| l.capability == capability.name())
                .unwrap();
            assert_eq!(line.required, required);
            assert!(!line.text.is_empty(), "{capability:?}");
            assert_eq!(line.text, text(capability));
            // Scripts in the pages' own world, private tabs, protected containers and
            // live address-bar input are always asked on a sheet of their own.
            let sensitive = capability.grade() == Grade::Sensitive
                || matches!(
                    capability,
                    Capability::PageScriptsMain
                        | Capability::TabsPrivate
                        | Capability::ContainersProtected
                        | Capability::OmniboxSuggest
                );
            assert_eq!(line.asks_separately, sensitive, "{capability:?}");
            // Only required sensitive capabilities are held right after Install; optional
            // ones are held when the plugin asks for them.
            let held = card.holds.contains(&HoldItem::Capability {
                capability: capability.name().to_string(),
            });
            assert_eq!(held, sensitive && required, "{capability:?}");
        }
    }
}

#[test]
fn grades_are_listed_lowest_first_and_each_once() {
    let all: Vec<&str> = Capability::ALL.iter().map(|c| c.name()).collect();
    let card = card(
        &manifest(&with_capabilities(
            base("org.example.a", "1.0.0"),
            &all,
            &[],
        )),
        &facts(),
    );
    let grades: Vec<&str> = card.grades.iter().map(|g| g.grade).collect();
    assert_eq!(grades, ["low", "medium", "high", "critical", "sensitive"]);
    assert_eq!(lines(&card).len(), Capability::ALL.len());
}

#[test]
fn each_host_and_site_is_listed_one_by_one() {
    let value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &["net:api.example.org", "automation"],
        &["net:cdn.example.org"],
    );
    let card = card(&manifest(&value), &facts());
    let all = lines(&card);
    let net: Vec<_> = all
        .iter()
        .filter(|l| l.capability.starts_with("net:"))
        .collect();
    assert_eq!(net.len(), 2);
    assert_eq!(net[0].details, ["api.example.org"]);
    assert!(net[0].required);
    assert_eq!(net[1].details, ["cdn.example.org"]);
    assert!(!net[1].required);
    let automation = all.iter().find(|l| l.capability == "automation").unwrap();
    assert_eq!(automation.details, ["shop.example", "*.shop.example"]);
}

#[test]
fn reading_and_sending_are_said_in_one_sentence() {
    // `page.scripts` has a sentence of its own (`page_scripts_always_say_they_can_send_anywhere`),
    // and `page.scripts.main` comes with it.
    for capability in Capability::ALL
        .into_iter()
        .filter(|c| !matches!(c, Capability::PageScripts | Capability::PageScriptsMain))
    {
        let reading = capability.grade() >= Grade::High && reads(capability).is_some();
        for network in ["net:api.example.org", "net:user"] {
            if capability == Capability::NetUser && network == "net:user" {
                continue;
            }
            let value = with_capabilities(
                base("org.example.a", "1.0.0"),
                &[capability.name()],
                &[network],
            );
            let card = card(&manifest(&value), &facts());
            if reading {
                assert_eq!(card.sentences.len(), 1, "{capability:?}");
                let sentence = &card.sentences[0];
                assert!(sentence.starts_with("Tab counter can read "), "{sentence}");
                assert!(sentence.contains(reads(capability).unwrap()), "{sentence}");
                let to = if network == "net:user" {
                    "hosts you enter in its settings"
                } else {
                    "api.example.org"
                };
                assert!(sentence.ends_with(&format!("to {to}.")), "{sentence}");
            } else if capability != Capability::NetUser {
                assert!(
                    card.sentences.is_empty(),
                    "{capability:?}: {:?}",
                    card.sentences
                );
            }
        }
        // Without a network capability there is nothing to send to.
        let value = with_capabilities(base("org.example.a", "1.0.0"), &[capability.name()], &[]);
        assert!(
            card(&manifest(&value), &facts()).sentences.is_empty(),
            "{capability:?}"
        );
    }
}

#[test]
fn every_capability_of_grade_high_or_above_that_reads_says_what() {
    // A reading capability without words for the sentence would vanish from it.
    for capability in Capability::ALL {
        let reads_data = matches!(
            capability,
            Capability::TabsOrigins
                | Capability::TabsUrls
                | Capability::HistoryRead
                | Capability::DownloadsRead
                | Capability::ShieldRead
                | Capability::PageRead
                | Capability::PageScripts
                | Capability::PageScriptsMain
                | Capability::ClipboardRead
                | Capability::TabsPrivate
                | Capability::ContainersProtected
                | Capability::OmniboxSuggest
                | Capability::Automation
        );
        assert_eq!(reads(capability).is_some(), reads_data, "{capability:?}");
    }
}

#[test]
fn page_scripts_always_say_they_can_send_anywhere() {
    for network in [&[][..], &["net:api.example.org"][..]] {
        for required in [true, false] {
            let names = ["page.scripts"];
            let (req, opt): (&[&str], &[&str]) = if required {
                (&names, network)
            } else {
                (network, &names)
            };
            let value = with_capabilities(base("org.example.a", "1.0.0"), req, opt);
            let card = card(&manifest(&value), &facts());
            assert_eq!(
                card.sentences,
                [
                    "Tab counter can read and change what you see on https://mail.example/* \
                  and can send it anywhere."
                ],
                "{network:?} {required}"
            );
            let line = card
                .grades
                .iter()
                .flat_map(|g| &g.lines)
                .find(|l| l.capability == "page.scripts")
                .unwrap();
            assert_eq!(line.details, ["https://mail.example/*"]);
            // A site list is accepted with Install; only every site is held.
            assert!(!line.asks_separately);
            assert!(card.holds.is_empty());
        }
    }
}

#[test]
fn page_scripts_on_every_site_need_a_hold() {
    for all in ["<all_urls>", "*://*/*", "https://*/*"] {
        let mut value = with_capabilities(base("org.example.a", "1.0.0"), &["page.scripts"], &[]);
        value["contributes"]["content_scripts"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({ "matches": [all], "js": ["more.js"] }));
        let card = card(&manifest(&value), &facts());
        assert_eq!(
            card.holds,
            [HoldItem::Capability {
                capability: "page.scripts".to_string()
            }],
            "{all}"
        );
        assert!(card.sentences[0].contains("on all sites and can send it anywhere"));
        let sheet = card.holds[0].sheet("Translator", None, &[]);
        assert_eq!(
            sheet.allows,
            "Translator will be able to read and change everything you see on every \
             site, including what you type"
        );
        assert_eq!(sheet.scope, ["all sites"]);
    }
    // A style sheet on every site does not make the scripts reach every site.
    let mut value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &["page.scripts", "page.styles"],
        &[],
    );
    value["contributes"]["content_scripts"][0]["matches"] = serde_json::json!(["<all_urls>"]);
    assert!(card(&manifest(&value), &facts()).holds.is_empty());
}

#[test]
fn several_readers_and_hosts_make_one_sentence() {
    let value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &["tabs.urls", "history.read", "net:a.example.org"],
        &["net:b.example.org"],
    );
    let card = card(&manifest(&value), &facts());
    assert_eq!(
        card.sentences,
        [
            "Tab counter can read the addresses of your tabs and the pages you visited and send them to a.example.org and b.example.org."
        ]
    );
}

#[test]
fn ordinary_pieces_are_listed_and_trust_pieces_each_get_a_sentence_and_a_hold() {
    for piece in Piece::ALL {
        let mut value = base("org.example.a", "1.0.0");
        value["replaces"] = json!([piece.name()]);
        let card = card(&manifest(&value), &facts());
        match piece.grade() {
            pieces::Grade::Ordinary => {
                assert_eq!(card.pieces, [piece_label(piece)]);
                assert!(card.trust_pieces.is_empty());
                assert!(card.holds.is_empty());
            }
            pieces::Grade::Trust => {
                assert!(card.pieces.is_empty());
                assert_eq!(card.trust_pieces.len(), 1);
                assert!(
                    card.trust_pieces[0]
                        .sentence
                        .starts_with("Tab counter draws ")
                );
                assert!(
                    card.trust_pieces[0].sentence.len()
                        > "Tab counter draws ".len() + piece_label(piece).len() + 2,
                    "{piece:?} needs its own sentence"
                );
                assert_eq!(
                    card.holds,
                    [HoldItem::Piece {
                        piece: piece.name().to_string()
                    }]
                );
            }
        }
    }
}

#[test]
fn declared_events_are_listed_with_what_they_need() {
    let mut value = with_capabilities(base("org.example.a", "1.0.0"), &["tabs.read"], &[]);
    value["events"] = json!([
        { "kind": "tab.created", "wake": false },
        { "kind": "download.started", "wake": true }
    ]);
    let card = card(&manifest(&value), &facts());
    assert_eq!(card.events.len(), 2);
    assert_eq!(card.events[0].kind, "tab.created");
    assert_eq!(card.events[0].needs.as_deref(), Some("tabs.read"));
    assert!(!card.events[0].off_by_default);
    assert_eq!(card.events[1].needs.as_deref(), Some("downloads.read"));
    assert!(card.events[1].off_by_default);
}

#[test]
fn every_event_kind_a_manifest_may_list_is_shown_as_the_bus_treats_it() {
    for kind in EventKind::ALL {
        let Requirement::Capability(needs) = kind.requirement() else {
            continue;
        };
        let mut value = base("org.example.a", "1.0.0");
        value["events"] = json!([{ "kind": kind.name(), "wake": false }]);
        let card = card(&manifest(&value), &facts());
        assert_eq!(card.events[0].needs.as_deref(), Some(needs.name()));
        assert_eq!(
            card.events[0].off_by_default,
            !kind.on_by_default(),
            "{kind:?}"
        );
    }
}

#[test]
fn the_memory_limit_is_shown_only_above_the_default() {
    for (mib, shown) in [(8, None), (16, None), (17, Some(17)), (64, Some(64))] {
        let mut value = base("org.example.a", "1.0.0");
        value["logic"]["memory_mib"] = json!(mib);
        assert_eq!(card(&manifest(&value), &facts()).memory_mib, shown, "{mib}");
    }
}

#[test]
fn a_package_of_themes_gets_the_theme_card() {
    let mut value = base("org.example.dusk", "1.0.0");
    value.as_object_mut().unwrap().remove("logic");
    value["contributes"] = json!({ "themes": [{ "id": "dusk", "file": "dusk.json" }] });
    let card = card(&manifest(&value), &facts());
    assert_eq!(card.kind, InstallCardKind::Theme);
    assert!(card.grades.is_empty());
    assert!(plain_text(&card).contains(THEME_SENTENCE));
    let adds: Vec<String> = card.adds.iter().map(CardAdd::text).collect();
    assert_eq!(adds, ["Themes: dusk"]);
}

#[test]
fn a_plugin_with_themes_and_logic_gets_the_plugin_card() {
    let mut value = base("org.example.dusk", "1.0.0");
    value["contributes"] = json!({ "themes": [{ "id": "dusk", "file": "dusk.json" }] });
    assert_eq!(
        card(&manifest(&value), &facts()).kind,
        InstallCardKind::Plugin
    );
}

#[test]
fn the_plain_text_names_every_capability_host_and_scope() {
    let all: Vec<&str> = Capability::ALL
        .iter()
        .map(|c| c.name())
        .chain(["net:api.example.org"])
        .collect();
    let mut value = with_capabilities(base("org.example.a", "1.0.0"), &all, &[]);
    value["replaces"] = json!(["omnibox", "tab_list"]);
    let text = plain_text(&card(&manifest(&value), &facts()));
    for name in &all {
        assert!(text.contains(&format!("  {name}: ")), "{name}\n{text}");
    }
    for expected in [
        "api.example.org",
        "*.shop.example",
        "the tab list",
        "address bar",
        "EH7D-DX5B",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
}

#[test]
fn sheets_have_fixed_text_and_the_scope_one_by_one() {
    let sites = Sites::Listed(vec![
        Site::Host("shop.example".to_string()),
        Site::Under("shop.example".to_string()),
    ]);
    let sheet = HoldItem::Capability {
        capability: "automation".to_string(),
    }
    .sheet("Agent", Some(&sites), &[]);
    assert_eq!(
        sheet.title,
        "Let Agent control your browser on these sites?"
    );
    assert_eq!(sheet.scope, ["shop.example", "*.shop.example"]);
    assert!(sheet.risk.contains("purchases"));
    assert_eq!(sheet.responsibility, RESPONSIBILITY);
    let fill = HoldItem::Capability {
        capability: "credentials.fill".to_string(),
    }
    .sheet("Agent", None, &[]);
    assert!(fill.allows.contains("never sees the passwords"));
    let piece = HoldItem::Piece {
        piece: "omnibox".to_string(),
    }
    .sheet("Agent", None, &[]);
    assert_eq!(piece.title, "Let Agent draw the address bar?");
}

#[test]
fn list_and_rule_lines_name_the_lists_and_the_sites() {
    let value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &["shield.lists", "page.redirect", "net:links.example"],
        &[],
    );
    let card = card(&manifest(&value), &facts());
    let details = |name: &str| {
        lines(&card)
            .into_iter()
            .find(|l| l.capability == name)
            .unwrap()
            .details
            .clone()
    };
    assert_eq!(details("shield.lists"), ["Ads and trackers"]);
    assert_eq!(details("page.rules"), ["all sites"]);
    assert_eq!(details("page.redirect"), ["video.example"]);
}

#[test]
fn style_lines_name_the_patterns_or_all_sites() {
    let value = with_capabilities(base("org.example.a", "1.0.0"), &["page.styles"], &[]);
    let details = |value: &serde_json::Value| {
        lines(&card(&manifest(value), &facts()))
            .into_iter()
            .find(|l| l.capability == "page.styles")
            .unwrap()
            .details
            .clone()
    };
    assert_eq!(
        details(&value),
        ["https://*.news.example/*", "https://mail.example/*"]
    );
    // One pattern that reaches every site makes the line "all sites", whatever else.
    let mut all = value.clone();
    all["contributes"]["content_scripts"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "matches": ["*://*/*", "https://mail.example/*"], "css": ["more.css"] }));
    assert_eq!(details(&all), ["all sites"]);
}

#[test]
fn each_menu_entry_says_what_page_data_it_gets() {
    let mut value = base("org.example.a", "1.0.0");
    value["contributes"] = json!({
        "commands": [{ "id": "save", "title": "Save" }, { "id": "look", "title": "Look" }],
        "menus": [
            { "context": "link", "command": "save", "title": "Save for later", "when": "link.web",
              "receives": ["link.url", "selection.text"] },
            { "context": "page", "command": "look", "title": "Look up", "when": "always" }
        ]
    });
    value["storage"] = json!({ "mode": "session" });
    let card = card(&manifest(&value), &facts());
    let menus = card.adds.iter().find(|a| a.what == "Menu entries").unwrap();
    assert_eq!(
        menus.text(),
        "Menu entries: Save for later (gets the link's address and the selected text when \
         you choose it), Look up"
    );
    // Each entry's page data is consented to on the card: never folded into a count.
    assert!(menus.listed_in_full);
}

#[test]
fn adds_keep_each_item_whole_and_fold_only_plain_names() {
    let mut value = base("org.example.adds", "1.0.0");
    value["contributes"] = json!({
        "commands": [
            { "id": "a", "title": "Copy, then paste" },
            { "id": "b", "title": "Second" },
            { "id": "c", "title": "Third" },
            { "id": "d", "title": "Fourth" }
        ],
        "settings": { "schema": "settings.schema.json", "version": 1 }
    });
    let card = card(&manifest(&value), &facts());
    let commands = &card.adds[0];
    assert_eq!(commands.what, "Commands");
    assert_eq!(
        commands.items,
        ["Copy, then paste", "Second", "Third", "Fourth"]
    );
    assert!(!commands.listed_in_full);
    let settings = &card.adds[1];
    assert_eq!(settings.text(), "Settings of its own");
    assert!(settings.items.is_empty());
    // The text form is unchanged: one line per kind, items joined.
    assert!(
        plain_text(&card)
            .contains("Commands: Copy, then paste, Second, Third, Fourth\nSettings of its own\n")
    );
}

#[test]
fn every_field_a_menu_entry_may_receive_is_described() {
    for field in package::manifest::MENU_FIELDS {
        assert_ne!(field_text(field), "data from the page", "{field}");
    }
}

#[test]
fn private_tabs_need_a_hold_that_says_what_is_learnt_there_can_outlast_them() {
    let value = with_capabilities(base("org.example.a", "1.0.0"), &["tabs.private"], &[]);
    let card = card(&manifest(&value), &facts());
    assert_eq!(
        card.holds,
        [HoldItem::Capability {
            capability: "tabs.private".to_string()
        }]
    );
    let sheet = card.holds[0].sheet("Notes", None, &[]);
    assert_eq!(sheet.title, "Let Notes see and change your private tabs?");
    assert!(sheet.risk.contains("can outlast them"), "{}", sheet.risk);
    // Optional, it is held when the plugin asks for it, not after Install.
    let value = with_capabilities(base("org.example.a", "1.0.0"), &[], &["tabs.private"]);
    assert!(super::card(&manifest(&value), &facts()).holds.is_empty());
}

#[test]
fn protected_containers_need_a_hold_that_says_no_container_is_open_until_turned_on() {
    let value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &["containers.protected"],
        &[],
    );
    let card = card(&manifest(&value), &facts());
    assert_eq!(
        card.holds,
        [HoldItem::Capability {
            capability: "containers.protected".to_string()
        }]
    );
    let sheet = card.holds[0].sheet("Notes", None, &[]);
    assert_eq!(
        sheet.title,
        "Let Notes ask to see your protected containers?"
    );
    assert!(
        sheet
            .allows
            .contains("sees no protected container until you turn it on"),
        "{}",
        sheet.allows
    );
    assert!(
        sheet.risk.contains("outlast the container's lock"),
        "{}",
        sheet.risk
    );
    // Optional, it is held when the plugin asks for it, not after Install.
    let value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &[],
        &["containers.protected"],
    );
    assert!(super::card(&manifest(&value), &facts()).holds.is_empty());
}

#[test]
fn page_scripts_in_the_pages_own_world_always_need_a_hold_and_list_their_sites() {
    let mut value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &["page.scripts", "page.scripts.main"],
        &[],
    );
    value["contributes"]["content_scripts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "matches": ["https://bank.example/*"],
            "js": ["main.js"],
            "world": "MAIN"
        }));
    let card = card(&manifest(&value), &facts());
    // Only the page's own world is held: the isolated scripts reach listed sites.
    assert_eq!(
        card.holds,
        [HoldItem::Capability {
            capability: "page.scripts.main".to_string()
        }]
    );
    let line = card
        .grades
        .iter()
        .flat_map(|g| &g.lines)
        .find(|l| l.capability == "page.scripts.main")
        .unwrap();
    assert!(line.asks_separately);
    // The fixture adds an entry of its own for the page's world on mail.example.
    assert_eq!(
        line.details,
        ["https://mail.example/*", "https://bank.example/*"]
    );
    // The one sentence about reading names the sites of both worlds, once.
    assert_eq!(
        card.sentences
            .iter()
            .filter(|s| s.contains("can send it anywhere"))
            .count(),
        1
    );
    let sheet = card.holds[0].sheet("Translator", None, &[]);
    assert_eq!(
        sheet.title,
        "Let Translator run scripts inside the pages' own code?"
    );
    assert!(
        sheet
            .risk
            .contains("can see these scripts and change what they do")
    );
}

#[test]
fn grants_ask_with_a_hold_for_sensitive_capabilities_main_world_and_scripts_everywhere() {
    for capability in Capability::ALL {
        let value = with_capabilities(base("org.example.a", "1.0.0"), &[], &[capability.name()]);
        let expected = capability.grade() == Grade::Sensitive
            || matches!(
                capability,
                Capability::PageScriptsMain
                    | Capability::TabsPrivate
                    | Capability::ContainersProtected
                    | Capability::OmniboxSuggest
            );
        assert_eq!(
            asks_with_hold(capability, &manifest(&value)),
            expected,
            "{capability:?}"
        );
    }
    // `page.scripts` once a script reaches every site; a style sheet there does not count.
    let mut value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &[],
        &["page.scripts", "page.styles"],
    );
    let entries = value["contributes"]["content_scripts"]
        .as_array_mut()
        .unwrap();
    entries[0]["matches"] = serde_json::json!(["<all_urls>"]);
    assert!(!asks_with_hold(Capability::PageScripts, &manifest(&value)));
    value["contributes"]["content_scripts"][1]["matches"] = serde_json::json!(["*://*/*"]);
    assert!(asks_with_hold(Capability::PageScripts, &manifest(&value)));
}

#[test]
fn live_address_bar_input_always_needs_a_hold_that_says_everything_typed_is_seen() {
    let value = with_capabilities(base("org.example.a", "1.0.0"), &["omnibox.suggest"], &[]);
    let card = card(&manifest(&value), &facts());
    assert_eq!(
        card.holds,
        [HoldItem::Capability {
            capability: "omnibox.suggest".to_string()
        }]
    );
    let line = lines(&card)
        .into_iter()
        .find(|l| l.capability == "omnibox.suggest")
        .unwrap();
    assert!(line.asks_separately);
    let sheet = card.holds[0].sheet("Calculator", None, &[]);
    assert_eq!(
        sheet.title,
        "Let Calculator see everything you type in the address bar?"
    );
    assert!(
        sheet.risk.contains("pasted there by mistake"),
        "{}",
        sheet.risk
    );
    assert!(
        sheet
            .allows
            .starts_with("Calculator sees everything you type in the address bar. "),
        "{}",
        sheet.allows
    );
    // Optional, it is held when the plugin asks for it, not after Install.
    let value = with_capabilities(base("org.example.a", "1.0.0"), &[], &["omnibox.suggest"]);
    assert!(super::card(&manifest(&value), &facts()).holds.is_empty());
}

#[test]
fn the_live_address_bar_sheet_names_every_host_the_plugin_may_send_to() {
    let value = with_capabilities(
        base("org.example.a", "1.0.0"),
        &["omnibox.suggest", "net:api.frankfurter.dev"],
        &["net:user", "net:rates.example.org"],
    );
    let parsed = manifest(&value);
    let hosts = sending_hosts(&parsed);
    assert_eq!(
        hosts,
        [
            "api.frankfurter.dev",
            "hosts you enter in its settings",
            "rates.example.org"
        ]
    );
    let shown = card(&parsed, &facts());
    let sheet = shown.holds[0].sheet("Calculator", None, &hosts);
    assert!(
        sheet.allows.starts_with(
            "Calculator sees everything you type in the address bar and can send it to \
             api.frankfurter.dev, hosts you enter in its settings and rates.example.org. "
        ),
        "{}",
        sheet.allows
    );
    // The card's read-plus-network sentence names the same hosts.
    assert_eq!(
        shown.sentences,
        [
            "Tab counter can read everything you type in the address bar and send it to \
          api.frankfurter.dev, hosts you enter in its settings and rates.example.org."
        ]
    );
}

#[test]
fn the_keyword_is_listed_on_its_line() {
    let value = with_capabilities(base("org.example.a", "1.0.0"), &[], &["omnibox.keyword"]);
    let card = card(&manifest(&value), &facts());
    let line = lines(&card)
        .into_iter()
        .find(|l| l.capability == "omnibox.keyword")
        .unwrap();
    assert_eq!(line.details, ["tr"]);
    // A prefix is listed beside the keyword, or alone (ADR 0075).
    for (omnibox, details) in [
        (json!({ "keyword": "tr", "prefix": "=" }), vec!["tr", "="]),
        (json!({ "prefix": "!" }), vec!["!"]),
    ] {
        let mut value = value.clone();
        value["contributes"]["omnibox"] = omnibox;
        let shown = super::card(&manifest(&value), &facts());
        let line = lines(&shown)
            .into_iter()
            .find(|l| l.capability == "omnibox.keyword")
            .unwrap();
        assert_eq!(line.details, details);
    }
}
