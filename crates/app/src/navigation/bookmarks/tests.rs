use super::*;

fn mark(url: &str, title: &str) -> Bookmark {
    Bookmark {
        url: url.to_string(),
        title: title.to_string(),
        ..Bookmark::default()
    }
}

fn folder(id: &str, name: &str, parent: Option<&str>) -> Folder {
    Folder {
        id: id.to_string(),
        name: name.to_string(),
        parent: parent.map(str::to_string),
        ..Folder::default()
    }
}

const ICON: &str = "data:image/png;base64,iVBORw0KGgo=";
const A: &str = "f00000000000000aa";
const B: &str = "f00000000000000bb";

fn toggle_top(
    list: &mut Vec<Bookmark>,
    url: &str,
    title: &str,
    favicon: Option<&str>,
) -> Result<bool, String> {
    toggle(list, &mut [], url, title, favicon, 7)
}

fn urls(list: &[Bookmark], folders: &[Folder], parent: Option<&str>) -> Vec<String> {
    tree::children(list, folders, parent)
        .into_iter()
        .map(|n| match n {
            Node::Bookmark(u) | Node::Folder(u) => u,
        })
        .collect()
}

#[test]
fn a_bookmark_keeps_the_pages_favicon() {
    let mut list = Vec::new();
    toggle_top(&mut list, "https://a.test/", "A", Some(ICON)).unwrap();
    assert_eq!(list[0].favicon.as_deref(), Some(ICON));
}

#[test]
fn only_small_png_data_favicons_are_kept() {
    let too_long = format!("data:image/png;base64,{}", "A".repeat(MAX_FAVICON_BYTES));
    for bad in [
        "https://evil.test/icon.png",
        "data:image/svg+xml;base64,PHN2Zz4=",
        "data:image/png;base64,\"><script>",
        "data:image/png;base64,",
        "DATA:IMAGE/PNG;BASE64,iVBORw0KGgo=",
        too_long.as_str(),
    ] {
        assert!(!valid_favicon(bad), "{bad}");
        let mut list = Vec::new();
        toggle_top(&mut list, "https://a.test/", "A", Some(bad)).unwrap();
        assert_eq!(list[0].favicon, None, "{bad}");
        assert!(!set_favicon(&mut list, "https://a.test/", bad), "{bad}");
    }
    assert!(valid_favicon(ICON));
}

#[test]
fn a_visit_updates_the_favicon_of_its_bookmark_only() {
    let mut list = vec![mark("https://a.test/", "A"), mark("https://b.test/", "B")];
    assert!(set_favicon(&mut list, "https://a.test/", ICON));
    assert_eq!(list[0].favicon.as_deref(), Some(ICON));
    assert_eq!(list[1].favicon, None);
    // The same favicon again changes nothing, and nothing is to be saved.
    assert!(!set_favicon(&mut list, "https://a.test/", ICON));
    // A page that is not bookmarked gains nothing.
    assert!(!set_favicon(&mut list, "https://c.test/", ICON));
}

#[test]
fn reading_drops_a_bad_favicon_but_keeps_the_bookmark() {
    let mut bad = mark("https://a.test/", "A");
    bad.favicon = Some("https://evil.test/x.png".to_string());
    let mut good = mark("https://b.test/", "B");
    good.favicon = Some(ICON.to_string());
    let (kept, _, warnings) = sanitized(vec![bad, good], Vec::new());
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].favicon, None);
    assert_eq!(kept[1].favicon.as_deref(), Some(ICON));
    assert!(warnings.is_empty());
}

#[test]
fn toggling_adds_newest_first_then_removes() {
    let mut list = Vec::new();
    assert_eq!(
        toggle_top(&mut list, "https://a.test/", "A", None),
        Ok(true)
    );
    assert_eq!(
        toggle_top(&mut list, "https://b.test/", "B", None),
        Ok(true)
    );
    assert_eq!(
        urls(&list, &[], None),
        ["https://b.test/", "https://a.test/"]
    );
    assert_eq!(list[0].added, 7);
    assert_eq!(
        toggle_top(&mut list, "https://a.test/", "A", None),
        Ok(false)
    );
    assert_eq!(urls(&list, &[], None), ["https://b.test/"]);
    assert!(contains(&list, "https://b.test/"));
    assert!(!contains(&list, "https://a.test/"));
}

#[test]
fn only_web_addresses_can_be_bookmarked() {
    for url in [
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "chrome://settings",
        "about:blank",
        "",
        "HTTPS://upper.test/",
    ] {
        assert!(
            toggle_top(&mut Vec::new(), url, "t", None).is_err(),
            "{url}"
        );
    }
}

#[test]
fn long_or_control_addresses_are_refused() {
    let long = format!("https://x.test/{}", "a".repeat(MAX_URL_BYTES));
    assert!(refusal(&long).is_some());
    assert!(refusal("https://x.test/\u{0}a").is_some());
    assert!(refusal("https://x.test/\na").is_some());
    assert_eq!(refusal("https://x.test/path?q=1"), None);
}

#[test]
fn titles_lose_control_characters_and_are_cut() {
    let mut list = Vec::new();
    let long = "t".repeat(MAX_TITLE_CHARS + 50);
    toggle_top(
        &mut list,
        "https://a.test/",
        &format!("a\u{7}b\n{long}"),
        None,
    )
    .unwrap();
    assert!(list[0].title.starts_with("ab"));
    assert_eq!(list[0].title.chars().count(), MAX_TITLE_CHARS);
}

#[test]
fn the_list_is_capped() {
    let mut list: Vec<Bookmark> = (0..MAX_BOOKMARKS)
        .map(|i| mark(&format!("https://{i}.test/"), ""))
        .collect();
    assert!(toggle_top(&mut list, "https://new.test/", "", None).is_err());
    // Removing still works at the cap.
    assert_eq!(
        toggle_top(&mut list, "https://0.test/", "", None),
        Ok(false)
    );
}

#[test]
fn reading_drops_bad_repeated_and_excess_bookmarks_with_a_warning_each() {
    let mut read = vec![
        mark("https://a.test/", "A\u{1b}"),
        mark("javascript:alert(1)", "bad"),
        mark("https://a.test/", "again"),
    ];
    read.extend((0..MAX_BOOKMARKS).map(|i| mark(&format!("https://{i}.test/"), "")));
    let (kept, _, warnings) = sanitized(read, Vec::new());
    assert_eq!(kept.len(), MAX_BOOKMARKS);
    assert_eq!(
        (kept[0].url.as_str(), kept[0].title.as_str()),
        ("https://a.test/", "A")
    );
    assert!(!kept.iter().any(|b| b.url.starts_with("javascript:")));
    // The bad one, the repeat, and the last that does not fit.
    assert_eq!(warnings.len(), 3);
    assert!(warnings.iter().all(|w| !w.contains("javascript")));
}

#[test]
fn bookmarks_from_before_folders_keep_their_order_at_the_top_level() {
    // Newest first, as builds before folders wrote them: no folder, no key.
    let old: Vec<Bookmark> = ["https://c.test/", "https://b.test/", "https://a.test/"]
        .iter()
        .map(|u| mark(u, ""))
        .collect();
    let (kept, folders, warnings) = sanitized(old, Vec::new());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(folders.is_empty());
    assert!(
        kept.iter()
            .all(|b| order::valid(&b.order) && b.folder.is_none())
    );
    assert_eq!(
        urls(&kept, &folders, None),
        ["https://c.test/", "https://b.test/", "https://a.test/"]
    );
}

#[test]
fn the_settings_file_of_a_build_before_folders_still_reads() {
    let text = r#"[{"url":"https://a.test/","title":"A"},{"url":"https://b.test/","title":"B","favicon":"data:image/png;base64,iVBORw0KGgo="}]"#;
    let read: Vec<Bookmark> = serde_json::from_str(text).unwrap();
    let (kept, _, warnings) = sanitized(read, Vec::new());
    assert!(warnings.is_empty());
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].favicon.as_deref(), Some(ICON));
    assert_eq!(
        (kept[0].added, kept[0].favourite, kept[0].tags.len()),
        (0, false, 0)
    );
}

#[test]
fn fields_from_the_profile_or_another_device_are_cleaned() {
    let mut b = mark("https://a.test/", "A");
    b.colour = Some("chartreuse".to_string());
    b.icon = Some("../../evil.svg".to_string());
    b.tags = [
        "Rust",
        "rust",
        " web ",
        "a,b",
        "",
        &"x".repeat(MAX_TAG_CHARS + 1),
    ]
    .iter()
    .map(|t| t.to_string())
    .collect();
    b.note = format!("line\nnext\u{0}\u{1b}{}", "n".repeat(MAX_NOTE_CHARS));
    b.folder = Some("not-a-folder-id".to_string());
    b.workspace = Some("  \u{7}  ".to_string());
    let mut good = mark("https://b.test/", "B");
    good.colour = Some("purple".to_string());
    good.icon = Some("star".to_string());
    let (kept, _, _) = sanitized(vec![b, good], Vec::new());
    assert_eq!(kept[0].colour, None);
    assert_eq!(kept[0].icon, None);
    assert_eq!(kept[0].tags, ["rust", "web"]);
    assert!(kept[0].note.starts_with("line\nnext"));
    assert!(!kept[0].note.chars().any(|c| c == '\u{0}' || c == '\u{1b}'));
    assert_eq!(kept[0].note.chars().count(), MAX_NOTE_CHARS);
    assert_eq!(kept[0].folder, None);
    assert_eq!(kept[0].workspace, None);
    assert_eq!(kept[1].colour.as_deref(), Some("purple"));
    assert_eq!(kept[1].icon.as_deref(), Some("star"));
}

#[test]
fn every_listed_colour_and_icon_is_kept() {
    for colour in COLOURS {
        assert_eq!(clean_colour(Some(colour)).as_deref(), Some(*colour));
    }
    for icon in ICONS {
        assert_eq!(clean_icon(Some(icon)).as_deref(), Some(*icon));
    }
    // The colours are the swatches of groups and workspaces, by their names there.
    for colour in crate::workspace::spaces::COLORS {
        let name = serde_json::to_value(colour).unwrap();
        assert!(COLOURS.contains(&name.as_str().unwrap()), "{name}");
    }
    assert_eq!(COLOURS.len(), crate::workspace::spaces::COLORS.len());
}

#[test]
fn folders_with_bad_ids_no_name_or_repeated_ids_are_dropped() {
    let read = vec![
        folder(A, " Work ", None),
        folder("F00000000000000AA", "upper", None),
        folder("f0", "short", None),
        folder("../etc", "path", None),
        folder(A, "again", None),
        folder(B, " \u{7} ", None),
    ];
    let (_, kept, warnings) = sanitized(Vec::new(), read);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "Work");
    assert_eq!(warnings.len(), 5);
}

#[test]
fn smart_rules_are_cleaned_and_an_empty_one_makes_a_plain_folder() {
    let mut smart = folder(A, "Docs", None);
    smart.rule = Some(Rule {
        tag: Some(" Docs ".to_string()),
        site: Some("https://WWW.Example.org/path".to_string()),
    });
    let mut empty = folder(B, "Empty", None);
    empty.rule = Some(Rule {
        tag: Some(",".to_string()),
        site: Some("bad host!".to_string()),
    });
    let (_, kept, _) = sanitized(Vec::new(), vec![smart, empty]);
    assert_eq!(
        kept[0].rule,
        Some(Rule {
            tag: Some("docs".to_string()),
            site: Some("example.org".to_string())
        })
    );
    assert_eq!(kept[1].rule, None);
}

#[test]
fn adding_into_a_folder_puts_the_bookmark_first_there() {
    let mut list = Vec::new();
    let mut folders = vec![folder(A, "Work", None)];
    let (mut list2, mut folders2, _) =
        sanitized(std::mem::take(&mut list), std::mem::take(&mut folders));
    add(
        &mut list2,
        &mut folders2,
        "https://a.test/",
        "A",
        None,
        Some(A),
        1,
    )
    .unwrap();
    add(
        &mut list2,
        &mut folders2,
        "https://b.test/",
        "B",
        None,
        Some(A),
        2,
    )
    .unwrap();
    assert_eq!(
        urls(&list2, &folders2, Some(A)),
        ["https://b.test/", "https://a.test/"]
    );
    assert_eq!(urls(&list2, &folders2, None), [A]);
    assert!(
        add(
            &mut list2,
            &mut folders2,
            "https://a.test/",
            "A",
            None,
            None,
            3
        )
        .is_err()
    );
    assert!(
        add(
            &mut list2,
            &mut folders2,
            "https://c.test/",
            "C",
            None,
            Some(B),
            3
        )
        .is_err()
    );
}

#[test]
fn a_smart_folder_cannot_hold_a_bookmark() {
    let mut smart = folder(A, "Docs", None);
    smart.rule = Some(Rule {
        tag: Some("docs".to_string()),
        site: None,
    });
    let (mut list, mut folders, _) = sanitized(Vec::new(), vec![smart]);
    assert!(
        add(
            &mut list,
            &mut folders,
            "https://a.test/",
            "A",
            None,
            Some(A),
            1
        )
        .is_err()
    );
}

#[test]
fn folder_ids_are_made_and_checked_by_the_same_grammar() {
    let id = folder_id([0, 1, 2, 0xab, 0xcd, 0xef, 0x10, 0xff]);
    assert_eq!(id, "f000102abcdef10ff");
    assert!(valid_folder_id(&id));
}

#[test]
fn read_later_items_with_bad_ids_addresses_or_repeats_are_dropped() {
    let item = |id: &str, url: &str| ReadLater {
        id: id.to_string(),
        url: url.to_string(),
        title: "T\u{7}".to_string(),
        ..ReadLater::default()
    };
    let (kept, warnings) = sanitized_read_later(vec![
        item("0123456789abcdef", "https://a.test/"),
        item("../../etc/passwd", "https://b.test/"),
        item("0123456789ABCDEF", "https://b.test/"),
        item("1123456789abcdef", "javascript:alert(1)"),
        item("0123456789abcdef", "https://c.test/"),
        item("2123456789abcdef", "https://a.test/"),
        item("3123456789abcdef", "https://d.test/"),
    ]);
    assert_eq!(
        kept.iter().map(|k| k.url.as_str()).collect::<Vec<_>>(),
        ["https://a.test/", "https://d.test/"]
    );
    assert_eq!(kept[0].title, "T");
    assert_eq!(warnings.len(), 5);
}
