use super::*;

const ICON: &str = "data:image/png;base64,iVBORw0KGgo=";

fn folder(name: &str, parent: Option<usize>) -> ReadFolder {
    ReadFolder {
        name: name.to_string(),
        parent,
    }
}

fn mark(folder: Option<usize>, url: &str, title: &str, added: u64) -> ReadBookmark {
    ReadBookmark {
        folder,
        url: url.to_string(),
        title: title.to_string(),
        added,
        tags: Vec::new(),
        favicon: None,
        note: String::new(),
    }
}

/// Ids for placed folders: `f` and a counter.
fn ids() -> impl FnMut() -> String {
    let mut n = 0u64;
    move || {
        n += 1;
        format!("f{n:016x}")
    }
}

// Golden files written by hand after the files Chromium and Firefox export; the
// expected values are read off the files, not taken from the code's output.

#[test]
fn a_chromium_export_reads_with_its_folders_dates_and_favicons() {
    let read = read(include_str!("fixtures/chromium.html")).unwrap();
    assert_eq!(
        read.folders,
        [
            folder("Bookmarks bar", None),
            folder("Work & Play", Some(0)),
            folder("Other bookmarks", None)
        ]
    );
    let mut guide = mark(
        Some(0),
        "https://docs.example.test/guide",
        "Guide",
        1_700_000_001_000,
    );
    guide.favicon = Some(ICON.to_string());
    assert_eq!(
        read.bookmarks,
        [
            guide,
            mark(
                Some(1),
                "https://mail.example.test/",
                "Mail",
                1_700_000_003_000
            ),
            mark(
                Some(0),
                "https://news.example.test/",
                "News <daily>",
                1_700_000_004_000
            ),
            mark(None, "https://top.example.test/", "Top level", 0),
        ]
    );
    assert_eq!((read.refused, read.skipped), (0, 0));
}

#[test]
fn a_firefox_export_reads_tags_and_descriptions_and_refuses_non_web_links() {
    let read = read(include_str!("fixtures/firefox.html")).unwrap();
    assert_eq!(
        read.folders,
        [folder("Reading", None), folder("Other Bookmarks", None)]
    );
    let mut post = mark(
        Some(0),
        "https://blog.example.test/post?a=1&b=2",
        "A post",
        1_700_000_010_000,
    );
    post.tags = vec!["rust".to_string(), "web".to_string()];
    post.note = "Worth reading \u{2014} twice".to_string();
    assert_eq!(
        read.bookmarks,
        [
            post,
            // A date past 2100 is unknown; an entity outside the short list stays.
            mark(
                Some(0),
                "https://unicode.example.test/",
                "Caf&eacute; \u{e9}t\u{e9}",
                0
            ),
            mark(Some(1), "http://plain.example.test/", "Plain", 0),
        ]
    );
    // place:, javascript: and data: links.
    assert_eq!(read.refused, 3);
}

#[test]
fn placing_puts_everything_in_a_new_folder_and_keeps_existing_bookmarks() {
    let read = read(include_str!("fixtures/chromium.html")).unwrap();
    let mut bookmarks = vec![Bookmark {
        url: "https://mail.example.test/".to_string(),
        title: "My mail".to_string(),
        order: "i".to_string(),
        ..Bookmark::default()
    }];
    let mut folders = Vec::new();
    let placed = place(
        &read,
        &mut bookmarks,
        &mut folders,
        "Imported 2026-12-07",
        5,
        ids(),
    )
    .unwrap();
    assert_eq!(
        placed,
        Placed {
            added: 3,
            folders: 3,
            present: 1,
            full: 0
        }
    );
    let root = "f0000000000000001";
    assert_eq!(folders[0].name, "Imported 2026-12-07");
    assert_eq!(folders[0].parent, None);
    let names = |parent: Option<&str>| -> Vec<String> {
        tree::children(&bookmarks, &folders, parent)
            .into_iter()
            .map(|n| match n {
                tree::Node::Folder(id) => folders.iter().find(|f| f.id == id).unwrap().name.clone(),
                tree::Node::Bookmark(url) => bookmarks
                    .iter()
                    .find(|b| b.url == url)
                    .unwrap()
                    .title
                    .clone(),
            })
            .collect()
    };
    assert_eq!(names(None), ["My mail", "Imported 2026-12-07"]);
    assert_eq!(
        names(Some(root)),
        ["Bookmarks bar", "Other bookmarks", "Top level"]
    );
    assert_eq!(
        names(Some("f0000000000000002")),
        ["Work & Play", "Guide", "News <daily>"]
    );
    // The user's own bookmark is left as it was.
    assert_eq!(bookmarks[0].title, "My mail");
    assert_eq!(bookmarks[0].folder, None);
    // A bookmark without a date counts as added now.
    let top = bookmarks.iter().find(|b| b.title == "Top level").unwrap();
    assert_eq!(top.added, 5);
    // What was placed is a tree a repair leaves alone.
    assert!(tree::repair(&mut bookmarks, &mut folders).is_empty());
}

#[test]
fn an_exported_file_reads_back_the_same_tree() {
    let read1 = read(include_str!("fixtures/chromium.html")).unwrap();
    let (mut bookmarks, mut folders) = (Vec::new(), Vec::new());
    place(&read1, &mut bookmarks, &mut folders, "Imported", 5, ids()).unwrap();
    let text = write(&bookmarks, &folders);
    let again = read(&text).unwrap();
    assert_eq!(again.folders[0], folder("Imported", None));
    assert_eq!(again.folders.len(), 4);
    let urls = |r: &Read| {
        r.bookmarks
            .iter()
            .map(|b| (b.url.clone(), b.title.clone()))
            .collect::<Vec<_>>()
    };
    let mut before = urls(&read1);
    let mut after = urls(&again);
    before.sort();
    after.sort();
    assert_eq!(before, after);
    assert!(
        again
            .bookmarks
            .iter()
            .any(|b| b.favicon.as_deref() == Some(ICON))
    );
}

#[test]
fn export_escapes_text_and_leaves_out_smart_folders_notes_colours_and_workspaces() {
    let folders = vec![
        Folder {
            id: "f0000000000000001".to_string(),
            name: "<b>\"x\" & 'y'</b>".to_string(),
            order: "a".to_string(),
            colour: Some("red".to_string()),
            ..Folder::default()
        },
        Folder {
            id: "f0000000000000002".to_string(),
            name: "Smart".to_string(),
            order: "b".to_string(),
            rule: Some(super::super::Rule {
                tag: Some("t".to_string()),
                site: None,
            }),
            ..Folder::default()
        },
    ];
    let bookmarks = vec![Bookmark {
        url: "https://a.test/?q=\"><script>".to_string(),
        title: "</A><script>alert(1)</script>".to_string(),
        folder: Some("f0000000000000001".to_string()),
        order: "i".to_string(),
        note: "private note".to_string(),
        workspace: Some("Work".to_string()),
        tags: vec!["t".to_string()],
        added: 1_700_000_000_999,
        ..Bookmark::default()
    }];
    let text = write(&bookmarks, &folders);
    assert!(!text.contains("<script>"));
    assert!(text.contains("&lt;b&gt;&quot;x&quot; &amp; &#39;y&#39;&lt;/b&gt;"));
    assert!(
        !text.contains("Smart")
            && !text.contains("private note")
            && !text.contains("Work")
            && !text.contains("red")
    );
    assert!(text.contains("ADD_DATE=\"1700000000\"") && text.contains("TAGS=\"t\""));
    let again = read(&text).unwrap();
    assert_eq!(again.bookmarks[0].url, bookmarks[0].url);
    assert_eq!(again.bookmarks[0].title, bookmarks[0].title);
    assert_eq!(again.folders[0].name, folders[0].name);
}

// Hostile files.

#[test]
fn a_file_too_large_or_without_a_list_is_not_read() {
    let large = "x".repeat(MAX_FILE_BYTES + 1);
    assert_eq!(read(&large), Err(ReadError::TooLarge(MAX_FILE_BYTES + 1)));
    assert_eq!(
        read("<html><body><a href=\"https://a.test/\">a</a></body></html>"),
        Err(ReadError::NotABookmarkFile)
    );
    assert_eq!(read(""), Err(ReadError::NotABookmarkFile));
}

#[test]
fn references_are_decoded_once_and_nul_or_surrogates_are_kept_as_written() {
    assert_eq!(decode("&amp;amp; &amp;lt;"), "&amp; &lt;");
    assert_eq!(
        decode("&#0; &#xD800; &#x110000; &#9999999999;"),
        "&#0; &#xD800; &#x110000; &#9999999999;"
    );
    assert_eq!(
        decode("&#65;&#x42;&lt;&gt;&quot;&apos;&nbsp;"),
        "AB<>\"'\u{a0}"
    );
    assert_eq!(decode("&&&;&"), "&&&;&");
    assert_eq!(decode("tail &am"), "tail &am");
}

#[test]
fn control_characters_and_markup_in_titles_stay_text() {
    let file = "<DL><DT><A HREF=\"https://a.test/\">a&#7;b&#10;c &lt;img src=x onerror=alert(1)&gt;</A></DL>";
    let read = read(file).unwrap();
    assert_eq!(read.bookmarks[0].title, "ab c <img src=x onerror=alert(1)>");
}

#[test]
fn unterminated_quotes_tags_and_comments_end_the_file_without_harm() {
    for file in [
        "<DL><DT><A HREF=\"https://a.test/",
        "<DL><DT><A HREF='https://a.test/>x</A>",
        "<DL><!-- never closed <A HREF=\"https://a.test/\">a</A>",
        "<DL><DT><A",
        "<DL><DT><A HREF=",
        "<DL><<<<>>>></DL></DL></DL>",
        "<DL><DT><H3>",
    ] {
        let read = read(file).unwrap();
        assert!(read.bookmarks.len() <= 1, "{file}");
    }
}

#[test]
fn unsafe_favicons_are_dropped_and_the_bookmark_kept() {
    let file = r#"<DL>
        <DT><A HREF="https://a.test/" ICON="data:image/svg+xml;base64,PHN2Zz4=">a</A>
        <DT><A HREF="https://b.test/" ICON="https://tracker.test/pixel.png">b</A>
        <DT><A HREF="https://c.test/" ICON="data:image/png;base64,&quot;&gt;&lt;script&gt;">c</A>
    </DL>"#;
    let read = read(file).unwrap();
    assert_eq!(read.bookmarks.len(), 3);
    assert!(read.bookmarks.iter().all(|b| b.favicon.is_none()));
}

#[test]
fn every_non_web_scheme_is_refused() {
    let schemes = [
        "javascript:alert(1)",
        " javascript:alert(1)",
        "JAVASCRIPT:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "place:folder=1",
        "chrome://settings",
        "about:blank",
        "ftp://a.test/",
        "vbscript:x",
        "https://a.test/\u{7}",
        "",
    ];
    let file: String = schemes
        .iter()
        .map(|s| format!("<DT><A HREF=\"{s}\">x</A>\n"))
        .collect();
    let read = read(&format!("<DL>{file}</DL>")).unwrap();
    assert!(read.bookmarks.is_empty(), "{:?}", read.bookmarks);
    assert_eq!(read.refused, schemes.len());
}

#[test]
fn folders_nested_past_the_limit_are_joined_into_the_deepest_allowed() {
    let depth = 20;
    let mut file = String::from("<DL>");
    for i in 0..depth {
        file.push_str(&format!("<DT><H3>level {i}</H3><DL>"));
    }
    file.push_str("<DT><A HREF=\"https://deep.test/\">deep</A>");
    for _ in 0..depth {
        file.push_str("</DL>");
    }
    file.push_str("<DT><A HREF=\"https://top.test/\">top</A></DL>");
    let read = read(&file).unwrap();
    // Below the folder the import makes, at most MAX_DEPTH - 1 levels.
    assert_eq!(read.folders.len(), MAX_DEPTH - 1);
    assert_eq!(read.bookmarks[0].folder, Some(MAX_DEPTH - 2));
    assert_eq!(read.bookmarks[1].folder, None);
    let (mut bookmarks, mut folders) = (Vec::new(), Vec::new());
    place(&read, &mut bookmarks, &mut folders, "Imported", 1, ids()).unwrap();
    assert!(
        folders
            .iter()
            .all(|f| tree::depth(&folders, &f.id) <= MAX_DEPTH)
    );
}

#[test]
fn thousands_of_open_lists_do_not_grow_without_bound_and_still_close() {
    let n = 100_000;
    let file = format!(
        "{}<DT><A HREF=\"https://a.test/\">a</A>{}<DT><A HREF=\"https://b.test/\">b</A>",
        "<DL>".repeat(n),
        "</DL>".repeat(n)
    );
    let read = read(&file).unwrap();
    assert_eq!(read.bookmarks.len(), 2);
}

#[test]
fn bookmarks_and_folders_past_the_limits_are_counted_not_read() {
    let mut file = String::from("<DL>");
    for i in 0..MAX_FOLDERS + 3 {
        file.push_str(&format!("<DT><H3>f{i}</H3><DL></DL>"));
    }
    for i in 0..MAX_BOOKMARKS + 5 {
        file.push_str(&format!("<DT><A HREF=\"https://{i}.test/\">{i}</A>"));
    }
    file.push_str("</DL>");
    let read = read(&file).unwrap();
    assert_eq!(read.folders.len(), MAX_FOLDERS);
    assert_eq!(read.bookmarks.len(), MAX_BOOKMARKS);
    assert_eq!(read.skipped, 8);
    // Placing them where the user already has bookmarks stops at the limit.
    let mut bookmarks = vec![Bookmark {
        url: "https://mine.test/".to_string(),
        order: "i".to_string(),
        ..Bookmark::default()
    }];
    let mut folders = Vec::new();
    let placed = place(&read, &mut bookmarks, &mut folders, "Imported", 1, ids()).unwrap();
    assert_eq!(bookmarks.len(), MAX_BOOKMARKS);
    assert_eq!(folders.len(), MAX_FOLDERS);
    assert_eq!(placed.full, 1 + 1);
    assert_eq!(placed.added, MAX_BOOKMARKS - 1);
}

#[test]
fn a_file_of_only_ampersands_and_angle_brackets_is_read_in_one_pass() {
    // Quadratic work would take minutes on this; one pass takes well under a second.
    let file = format!("<DL>{}", "&<".repeat(MAX_FILE_BYTES / 4));
    let started = std::time::Instant::now();
    read(&file).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
}
