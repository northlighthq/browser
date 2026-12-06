use super::*;

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// What CEF passes for `accept=".txt,image/*,application/pdf"`.
fn txt_images_pdf() -> Accept {
    Accept::new(
        &strings(&[".txt", "image/*", "application/pdf"]),
        &strings(&["", ".png;.jpg;.jpeg;.gif", ".pdf"]),
    )
}

#[test]
fn extensions_match_in_any_case() {
    let accept = txt_images_pdf();
    for name in [
        "notes.txt",
        "NOTES.TXT",
        "Notes.Txt",
        "photo.JPG",
        "scan.Pdf",
        "a.b.png",
    ] {
        assert!(accept.accepts(name, None), "{name}");
    }
    for name in [
        "notes.txt.exe",
        "txt",
        ".txt",
        "notes",
        "photo.jpg ",
        "archive.zip",
    ] {
        assert!(!accept.accepts(name, None), "{name}");
    }
}

#[test]
fn mime_types_match_with_wildcards_and_parameters() {
    let accept = txt_images_pdf();
    assert!(accept.accepts("blob", Some("image/webp")));
    assert!(accept.accepts("blob", Some("IMAGE/PNG; charset=binary")));
    assert!(accept.accepts("blob", Some("application/pdf")));
    assert!(!accept.accepts("blob", Some("application/pdf-x")));
    assert!(!accept.accepts("blob", Some("text/plain")));
    assert!(!accept.accepts("blob", Some("imagepng")));
    assert!(mime_matches("*/*", "video/mp4"));
    assert!(mime_matches("Text/*", "text/csv"));
    assert!(!mime_matches("text/*", "text"));
    assert!(!mime_matches("image/png", "image/pngx"));
}

#[test]
fn an_empty_or_made_up_accept_list_accepts_anything() {
    assert!(Accept::new(&[], &[]).accepts("anything.bin", None));
    let made_up = Accept::new(&strings(&["", "not a type", ".", "*.png", ".p{n}g"]), &[]);
    assert!(made_up.any());
    assert!(made_up.accepts("anything.bin", None));
}

#[test]
fn a_mime_type_names_its_first_expanded_extension() {
    let accept = txt_images_pdf();
    assert_eq!(accept.extension_for("image/gif"), Some(".png"));
    assert_eq!(accept.extension_for("application/pdf"), Some(".pdf"));
    assert_eq!(accept.extension_for("text/plain"), None);
}

#[test]
fn labels_list_what_the_page_asked_for_in_its_order() {
    assert_eq!(
        txt_images_pdf().labels(),
        [".txt", "image/*", "application/pdf"]
    );
}

#[test]
fn recent_downloads_are_the_newest_four_of_the_same_session_that_exist_and_are_accepted() {
    let default = Session::Default;
    let private = Session::Private { id: 1 };
    let other_private = Session::Private { id: 2 };
    let container = Session::Container { id: 7 };
    let path = |n: &str| PathBuf::from(format!("/downloads/{n}"));
    let paths: Vec<(u32, &str, Option<Session>)> = vec![
        (1, "a.txt", Some(default)),
        (2, "b.txt", Some(private)),
        (3, "c.zip", Some(default)),
        (4, "d.txt", Some(default)),
        (5, "gone.txt", Some(default)),
        (6, "e.TXT", Some(default)),
        (7, "f.txt", None),
        (8, "g.txt", Some(container)),
        (9, "h.txt", Some(default)),
        (10, "i.txt", Some(other_private)),
        (11, "j.txt", Some(default)),
    ];
    let owned: Vec<(u32, &str, PathBuf, Option<Session>)> = paths
        .iter()
        .map(|&(id, n, s)| (id, n, path(n), s))
        .collect();
    let finished: Vec<Finished> = owned
        .iter()
        .map(|(id, name, path, session)| Finished {
            id: *id,
            name,
            path,
            session: *session,
        })
        .collect();
    let exists = |p: &Path| !p.ends_with("gone.txt");
    let accept = Accept::new(&strings(&[".txt"]), &strings(&[""]));
    let ids = |session| {
        recent_downloads(&finished, session, &accept, exists)
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    // Newest first; the zip is not accepted, the deleted file and the unknown session's
    // download are left out.
    assert_eq!(ids(default), [11, 9, 6, 4]);
    // A private session sees only its own, and never the default session's.
    assert_eq!(ids(private), [2]);
    assert_eq!(ids(other_private), [10]);
    assert_eq!(ids(container), [8]);
    assert!(ids(Session::Private { id: 3 }).is_empty());
    // Without an accept list the zip is offered too.
    let all = recent_downloads(&finished, default, &Accept::default(), exists);
    assert_eq!(
        all.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [11, 9, 6, 4]
    );
    let older: Vec<Finished> = finished.into_iter().filter(|f| f.id <= 4).collect();
    let all = recent_downloads(&older, default, &Accept::default(), exists);
    assert_eq!(
        all,
        [(4, path("d.txt")), (3, path("c.zip")), (1, path("a.txt"))]
    );
}

#[test]
fn only_https_links_with_a_host_and_no_credentials_are_fetched() {
    assert_eq!(
        check_link("  https://example.org/file.txt "),
        Ok("https://example.org/file.txt".to_string())
    );
    // Scheme and host in any case; the path keeps its case.
    assert_eq!(
        check_link("HTTPS://Files.Example.ORG/Report.PDF"),
        Ok("https://files.example.org/Report.PDF".to_string())
    );
    assert_eq!(
        check_link("https://example.org:8443/a"),
        Ok("https://example.org:8443/a".to_string())
    );
    assert_eq!(check_link(""), Err(LinkProblem::Empty));
    assert_eq!(check_link("   "), Err(LinkProblem::Empty));
    for refused in [
        "http://example.org/a",
        "ftp://example.org/a",
        "file:///etc/passwd",
        "data:text/plain,hi",
    ] {
        assert!(
            matches!(
                check_link(refused),
                Err(LinkProblem::NotHttps | LinkProblem::Invalid)
            ),
            "{refused}"
        );
    }
    assert_eq!(
        check_link("http://example.org/a"),
        Err(LinkProblem::NotHttps)
    );
    assert_eq!(
        check_link("https://user:pw@example.org/a"),
        Err(LinkProblem::Credentials)
    );
    assert_eq!(
        check_link("https://user@example.org/a"),
        Err(LinkProblem::Credentials)
    );
    for invalid in [
        "example.org/a",
        "https://",
        "https:///a",
        "https://exa mple.org/",
        "https://example.org\\a",
        "https://ex\u{e4}mple.org/",
    ] {
        assert!(check_link(invalid).is_err(), "{invalid}");
    }
    assert_eq!(
        check_link(&format!("https://example.org/{}", "a".repeat(3000))),
        Err(LinkProblem::TooLong)
    );
}

#[test]
fn links_to_this_computer_or_the_local_network_are_refused() {
    for local in [
        "https://localhost/a",
        "https://LOCALHOST:8443/a",
        "https://app.localhost/a",
        "https://printer.local/a",
        "https://nas.home.arpa/a",
        "https://git.corp.internal/a",
        "https://router.lan/a",
        "https://intranet/a",
        "https://127.0.0.1/a",
        "https://127.1/a",
        "https://0x7f.0.0.1/a",
        "https://2130706433/a",
        "https://10.0.0.8/a",
        "https://192.168.1.1/a",
        "https://172.16.0.1/a",
        "https://169.254.169.254/latest/meta-data",
        "https://100.64.0.1/a",
        "https://0.0.0.0/a",
        "https://[::1]/a",
        "https://[fe80::1]/a",
        "https://[fd00::1]/a",
        "https://[::ffff:192.168.0.1]/a",
    ] {
        assert_eq!(check_link(local), Err(LinkProblem::LocalNetwork), "{local}");
    }
    for public in [
        "https://93.184.215.14/a",
        "https://[2606:4700::1111]/a",
        "https://files.example.org/a",
        "https://example.local.org/a",
    ] {
        assert!(check_link(public).is_ok(), "{public}");
    }
    // On every hop: a public link may not redirect into the local network.
    let base = "https://example.org/file";
    for local in [
        "https://127.0.0.1/x",
        "https://localhost/x",
        "//192.168.1.1/x",
    ] {
        assert_eq!(
            redirect(base, local, 0),
            Err(LinkProblem::LocalNetwork),
            "{local}"
        );
    }
}

#[test]
fn redirects_must_stay_https_and_are_limited() {
    let base = "https://example.org/dir/file?x=1";
    assert_eq!(
        redirect(base, "https://cdn.example.net/f.txt", 0),
        Ok("https://cdn.example.net/f.txt".to_string())
    );
    assert_eq!(
        redirect(base, "/other.txt", 0),
        Ok("https://example.org/other.txt".to_string())
    );
    assert_eq!(
        redirect(base, "next.txt", 0),
        Ok("https://example.org/dir/next.txt".to_string())
    );
    assert_eq!(
        redirect(base, "//cdn.example.net/f", 0),
        Ok("https://cdn.example.net/f".to_string())
    );
    assert_eq!(
        redirect(base, "?y=2", 0),
        Ok("https://example.org/dir/file?y=2".to_string())
    );
    assert_eq!(
        redirect(base, "http://example.org/f.txt", 0),
        Err(LinkProblem::NotHttps)
    );
    assert_eq!(
        redirect(base, "HTTP://example.org/f.txt", 0),
        Err(LinkProblem::NotHttps)
    );
    assert_eq!(
        redirect(base, "file:///etc/passwd", 0),
        Err(LinkProblem::NotHttps)
    );
    assert_eq!(
        redirect(base, "https://u:p@example.org/", 0),
        Err(LinkProblem::Credentials)
    );
    assert_eq!(
        redirect(base, "/a\r\nSet-Cookie: x", 0),
        Err(LinkProblem::Invalid)
    );
    assert_eq!(redirect(base, "", 0), Err(LinkProblem::Invalid));
    assert_eq!(
        redirect(base, "/f", MAX_LINK_REDIRECTS - 1),
        Ok("https://example.org/f".to_string())
    );
    assert_eq!(
        redirect(base, "/f", MAX_LINK_REDIRECTS),
        Err(LinkProblem::TooManyRedirects)
    );
}

#[test]
fn only_the_origin_of_a_link_is_logged() {
    assert_eq!(
        origin_of("https://example.org/secret/path?token=abc#x"),
        "https://example.org"
    );
    assert_eq!(
        origin_of("https://example.org:8443?token=abc"),
        "https://example.org:8443"
    );
    assert_eq!(origin_of("https://example.org"), "https://example.org");
    assert_eq!(origin_of("no scheme"), "");
}

#[test]
fn files_larger_than_the_limit_are_refused() {
    assert_eq!(check_size(None), Ok(()));
    assert_eq!(check_size(Some(MAX_LINK_BYTES)), Ok(()));
    assert_eq!(
        check_size(Some(MAX_LINK_BYTES + 1)),
        Err(LinkProblem::TooLarge)
    );
}

#[test]
fn a_fetched_file_is_named_by_the_server_or_the_link_and_made_safe() {
    let any = Accept::default();
    let name =
        |link, disposition, kind, accept: &Accept| file_name(link, disposition, kind, accept);
    assert_eq!(
        name(
            "https://e.org/dir/report%20final.txt?x=1#y",
            None,
            None,
            &any
        ),
        Ok("report final.txt".to_string())
    );
    assert_eq!(
        name(
            "https://e.org/get?id=3",
            Some("attachment; filename=\"data.csv\""),
            None,
            &any
        ),
        Ok("data.csv".to_string())
    );
    assert_eq!(
        name(
            "https://e.org/get",
            Some("attachment; filename=\"fallback.txt\"; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf"),
            None,
            &any
        ),
        Ok("résumé.pdf".to_string())
    );
    // Path separators and hidden names cannot come through.
    assert_eq!(
        name(
            "https://e.org/x",
            Some("attachment; filename=\"../../.bashrc\""),
            None,
            &any
        ),
        Ok("_.._.bashrc".to_string())
    );
    assert_eq!(
        name("https://e.org/a%2F..%2Fb.txt", None, None, &any),
        Ok("a_.._b.txt".to_string())
    );
    assert_eq!(
        name("https://e.org/", None, None, &any),
        Ok("download".to_string())
    );
    assert_eq!(
        name("https://e.org/%FF%FE", None, None, &any),
        Ok("download".to_string())
    );
}

#[test]
fn a_fetched_file_must_be_of_a_type_the_page_accepts() {
    let accept = txt_images_pdf();
    assert_eq!(
        file_name(
            "https://e.org/a.txt",
            None,
            Some("application/octet-stream"),
            &accept
        ),
        Ok("a.txt".to_string())
    );
    // The server's type is accepted: the name gets that type's extension.
    assert_eq!(
        file_name("https://e.org/avatar", None, Some("image/png"), &accept),
        Ok("avatar.png".to_string())
    );
    assert_eq!(
        file_name(
            "https://e.org/doc.bin",
            None,
            Some("application/pdf"),
            &accept
        ),
        Ok("doc.bin.pdf".to_string())
    );
    let refused = LinkProblem::NotAccepted(strings(&[".txt", "image/*", "application/pdf"]));
    assert_eq!(
        file_name("https://e.org/run.sh", None, Some("text/x-sh"), &accept),
        Err(refused.clone())
    );
    assert_eq!(
        file_name("https://e.org/run.sh", None, None, &accept),
        Err(refused)
    );
    assert_eq!(
        LinkProblem::NotAccepted(strings(&[".txt", "image/*"])).to_string(),
        "The page accepts only .txt, image/*"
    );
}

#[test]
fn a_choice_counts_only_once_the_menu_was_on_screen_long_enough() {
    use std::time::Duration;
    assert!(!armed(None));
    assert!(!armed(Some(Duration::ZERO)));
    assert!(!armed(Some(Duration::from_millis(ARMING_MS - 1))));
    assert!(armed(Some(Duration::from_millis(ARMING_MS))));
    assert!(armed(Some(Duration::from_secs(5))));
}

#[test]
fn the_menu_hangs_from_the_anchor_inside_the_tab_or_from_the_page_top() {
    let page = Area {
        x: 300,
        y: 50,
        width: 1000,
        height: 800,
    };
    let input = Area {
        x: 340,
        y: 120,
        width: 200,
        height: 30,
    };
    assert_eq!(anchor_in(page, Some(input)), input);
    // Partly outside: clipped to the page.
    let wide = Area {
        x: 200,
        y: 100,
        width: 300,
        height: 30,
    };
    assert_eq!(
        anchor_in(page, Some(wide)),
        Area {
            x: 300,
            y: 100,
            width: 200,
            height: 30
        }
    );
    // A line still anchors.
    let line = Area {
        x: 400,
        y: 200,
        width: 100,
        height: 0,
    };
    assert_eq!(anchor_in(page, Some(line)).y, 200);
    let top = Area {
        x: 300 + 500 - 160,
        y: 50,
        width: 0,
        height: 0,
    };
    assert_eq!(anchor_in(page, None), top);
    // Outside the tab (over the sidebar, below the window): the page's word is ignored.
    for outside in [
        Area {
            x: 0,
            y: 100,
            width: 100,
            height: 30,
        },
        Area {
            x: 400,
            y: 5000,
            width: 100,
            height: 30,
        },
    ] {
        assert_eq!(anchor_in(page, Some(outside)), top, "{outside:?}");
    }
    let narrow = Area { width: 200, ..page };
    assert_eq!(anchor_in(narrow, None).x, 300);
}

#[test]
fn the_anchor_is_the_focused_elements_rectangle_or_nothing() {
    let answer = |value: serde_json::Value| serde_json::json!({ "result": { "value": value } });
    assert_eq!(
        anchor_rect(&answer(serde_json::json!([20.0, 40.5, 160.0, 32.0, 2.0]))),
        Some(([20.0, 40.5, 160.0, 32.0], 2.0))
    );
    // A line (a border-only element) still anchors.
    assert!(anchor_rect(&answer(serde_json::json!([0, 0, 100, 0, 1]))).is_some());
    for nothing in [
        serde_json::json!(null),
        serde_json::json!([1, 2, 0, 0, 1]),
        serde_json::json!([1, 2, 3, 4]),
        serde_json::json!([1, 2, 3, 4, 1, 6]),
        serde_json::json!([1, "2", 3, 4, 1]),
        serde_json::json!({ "x": 1 }),
    ] {
        assert_eq!(anchor_rect(&answer(nothing.clone())), None, "{nothing}");
    }
    let thrown = serde_json::json!({
        "result": { "value": [1, 2, 3, 4, 1] },
        "exceptionDetails": { "text": "Uncaught" }
    });
    assert_eq!(anchor_rect(&thrown), None);
    let params: serde_json::Value = serde_json::from_str(&anchor_params(7)).unwrap();
    assert_eq!(params["contextId"], 7);
    assert_eq!(params["returnByValue"], true);
    let world: serde_json::Value = serde_json::from_str(&anchor_world_params("F1")).unwrap();
    assert_eq!(world["worldName"], ANCHOR_WORLD);
    assert_eq!(world["grantUniveralAccess"], false);
}

fn entry(name: &str, directory: bool, size: Option<u64>) -> Entry {
    Entry {
        name: name.into(),
        directory,
        size,
    }
}

#[test]
fn remote_folders_list_folders_then_accepted_files_by_name_without_hidden_ones() {
    let (rows, more) = remote_rows(
        vec![
            entry("zeta.txt", false, Some(1)),
            entry("Photos", true, None),
            entry("archive.zip", false, Some(1)),
            entry(".hidden.txt", false, Some(1)),
            entry(".config", true, None),
            entry("Alpha.TXT", false, Some(1)),
            entry("docs", true, None),
            entry("scan.pdf", false, None),
        ],
        &txt_images_pdf(),
    );
    let names: Vec<&str> = rows.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["docs", "Photos", "Alpha.TXT", "scan.pdf", "zeta.txt"]
    );
    assert_eq!(more, 0);
    // Without an accept list, every file is listed.
    let (rows, _) = remote_rows(
        vec![entry("archive.zip", false, Some(1))],
        &Accept::default(),
    );
    assert_eq!(rows.len(), 1);
}

#[test]
fn a_long_remote_folder_is_cut_and_counted() {
    let entries = (0..MAX_REMOTE_ROWS + 7)
        .map(|n| entry(&format!("f{n:05}.txt"), false, Some(1)))
        .collect();
    let (rows, more) = remote_rows(entries, &Accept::default());
    assert_eq!(rows.len(), MAX_REMOTE_ROWS);
    assert_eq!(more, 7);
    assert_eq!(rows[0].name, "f00000.txt");
}

#[test]
fn a_remote_file_is_handed_over_only_if_accepted_small_enough_and_a_file() {
    let accept = txt_images_pdf();
    assert_eq!(
        remote_choice(&entry("notes.txt", false, Some(10)), &accept).unwrap(),
        "notes.txt"
    );
    // An unknown size is fine: the copy stops at the limit.
    assert!(remote_choice(&entry("notes.txt", false, None), &accept).is_ok());
    assert_eq!(
        remote_choice(&entry("big.pdf", false, Some(MAX_LINK_BYTES + 1)), &accept),
        Err(LinkProblem::TooLarge)
    );
    assert!(matches!(
        remote_choice(&entry("setup.exe", false, Some(1)), &accept),
        Err(LinkProblem::NotAccepted(_))
    ));
    assert!(remote_choice(&entry("docs", true, None), &accept).is_err());
    // A name that is not one safe file name is made one before it is checked.
    let named = remote_choice(&entry("a\u{1}b.txt", false, Some(1)), &accept).unwrap();
    assert!(!named.contains('\u{1}'));
}
