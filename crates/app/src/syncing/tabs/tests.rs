use super::*;
use serde_json::json;

fn tab(workspace: WorkspaceId, session: Session, url: &str) -> TabFacts {
    TabFacts {
        workspace,
        session,
        protected: false,
        url: url.into(),
        title: format!("Title of {url}"),
        pinned: false,
        group: None,
        active: false,
        window: 0,
    }
}

fn workspace(id: WorkspaceId, name: &str) -> WorkspaceFacts {
    WorkspaceFacts {
        id,
        name: name.into(),
    }
}

fn group(id: GroupId, workspace: WorkspaceId, name: &str, private: bool) -> GroupFacts {
    GroupFacts {
        id,
        workspace,
        name: name.into(),
        color: Color::Green,
        collapsed: false,
        private,
    }
}

#[test]
fn only_web_pages_of_the_default_session_are_sent() {
    let workspaces = [workspace(1, "Home"), workspace(2, "Work")];
    let groups = [group(10, 2, "Docs", false), group(11, 2, "Secret", true)];
    let tabs = [
        tab(1, Session::Default, "https://a.example/"),
        tab(1, Session::Private { id: 1 }, "https://private.example/"),
        tab(
            1,
            Session::Container { id: 3 },
            "https://container.example/",
        ),
        tab(1, Session::Default, "about:blank"),
        tab(1, Session::Default, "file:///home/user/notes.txt"),
        tab(1, Session::Default, "chrome://settings/"),
        tab(1, Session::Default, "https://user:pass@a.example/"),
        TabFacts {
            group: Some(10),
            ..tab(2, Session::Default, "http://b.example/docs")
        },
        TabFacts {
            group: Some(11),
            ..tab(
                2,
                Session::Private { id: 4 },
                "https://in-a-private-group.example/",
            )
        },
        TabFacts {
            pinned: true,
            group: Some(10),
            ..tab(2, Session::Default, "https://pinned.example/")
        },
        // A workspace that is gone.
        tab(9, Session::Default, "https://nowhere.example/"),
    ];
    let sent = capture(&workspaces, &groups, &tabs);
    assert_eq!(
        sent,
        DeviceTabs {
            workspaces: vec!["Home".into(), "Work".into()],
            groups: vec![TabGroup {
                name: "Docs".into(),
                color: Color::Green,
                workspace: 1,
            }],
            tabs: vec![
                SyncedTab {
                    url: "https://a.example/".into(),
                    title: "Title of https://a.example/".into(),
                    workspace: 0,
                    group: None,
                    pinned: false,
                },
                SyncedTab {
                    url: "http://b.example/docs".into(),
                    title: "Title of http://b.example/docs".into(),
                    workspace: 1,
                    group: Some(0),
                    pinned: false,
                },
                // A pinned tab is in no group, as in the tab list.
                SyncedTab {
                    url: "https://pinned.example/".into(),
                    title: "Title of https://pinned.example/".into(),
                    workspace: 1,
                    group: None,
                    pinned: true,
                },
            ],
            more: 0,
        }
    );
}

#[test]
fn a_workspace_without_a_sent_tab_is_not_named() {
    let workspaces = [workspace(1, "Home"), workspace(2, "Private things")];
    let tabs = [
        tab(1, Session::Default, "https://a.example/"),
        tab(2, Session::Private { id: 1 }, "https://b.example/"),
    ];
    assert_eq!(capture(&workspaces, &[], &tabs).workspaces, vec!["Home"]);
}

#[test]
fn tabs_past_the_limits_are_counted_not_sent() {
    let workspaces = [workspace(1, "Home")];
    let mut tabs: Vec<TabFacts> = (0..MAX_TABS + 7)
        .map(|i| tab(1, Session::Default, &format!("https://a.example/{i}")))
        .collect();
    tabs.insert(
        3,
        tab(
            1,
            Session::Default,
            &format!("https://a.example/{}", "x".repeat(MAX_URL_LEN)),
        ),
    );
    let sent = capture(&workspaces, &[], &tabs);
    assert_eq!(sent.tabs.len(), MAX_TABS);
    assert_eq!(
        sent.more, 8,
        "seven past the count and one address too long"
    );
    assert_eq!(sent.tabs[3].url, "https://a.example/3");
}

#[test]
fn the_value_stays_under_its_byte_budget_however_long_the_titles() {
    let workspaces = [workspace(1, "Home")];
    let tabs: Vec<TabFacts> = (0..MAX_TABS)
        .map(|i| TabFacts {
            title: "\u{1}".repeat(MAX_TEXT_LEN),
            ..tab(
                1,
                Session::Default,
                &format!("https://a.example/{}/{i}", "p".repeat(1500)),
            )
        })
        .collect();
    let sent = capture(&workspaces, &[], &tabs);
    let bytes = serde_json::to_vec(&encode(&sent).unwrap()).unwrap().len();
    assert!(bytes <= MAX_BYTES, "{bytes} bytes");
    assert!(sent.more > 0);
    assert_eq!(sent.tabs.len() + sent.more as usize, MAX_TABS);
}

#[test]
fn long_titles_and_names_are_cut_on_a_character_boundary() {
    let workspaces = [workspace(1, &"é".repeat(MAX_TEXT_LEN))];
    let tabs = [TabFacts {
        title: "ü".repeat(MAX_TEXT_LEN),
        ..tab(1, Session::Default, "https://a.example/")
    }];
    let sent = capture(&workspaces, &[], &tabs);
    assert_eq!(sent.workspaces[0], "é".repeat(MAX_TEXT_LEN / 2));
    assert_eq!(sent.tabs[0].title, "ü".repeat(MAX_TEXT_LEN / 2));
    assert_eq!(parse(&encode(&sent).unwrap()).unwrap(), sent);
}

/// A value written by hand from the format's description, not by `encode`.
#[test]
fn a_hand_written_value_is_read() {
    let value = json!({
        "w": ["Home", "Work"],
        "g": [{"n": "Docs", "c": "purple", "w": 1}],
        "t": [
            {"u": "https://a.example/", "t": "A", "w": 0, "p": true},
            {"u": "http://b.example/x?y=1#z", "t": "", "w": 1, "g": 0}
        ],
        "more": 2,
        "later": "fields a later version adds are ignored"
    });
    assert_eq!(
        parse(&value).unwrap(),
        DeviceTabs {
            workspaces: vec!["Home".into(), "Work".into()],
            groups: vec![TabGroup {
                name: "Docs".into(),
                color: Color::Purple,
                workspace: 1,
            }],
            tabs: vec![
                SyncedTab {
                    url: "https://a.example/".into(),
                    title: "A".into(),
                    workspace: 0,
                    group: None,
                    pinned: true,
                },
                SyncedTab {
                    url: "http://b.example/x?y=1#z".into(),
                    title: String::new(),
                    workspace: 1,
                    group: Some(0),
                    pinned: false,
                },
            ],
            more: 2,
        }
    );
    // And `encode` writes the same shape.
    let mut written = encode(&parse(&value).unwrap()).unwrap();
    written
        .as_object_mut()
        .unwrap()
        .insert("later".into(), value["later"].clone());
    assert_eq!(written, value);
}

#[test]
fn hostile_values_are_refused_whole() {
    let tab = |u: &str| json!({"w": ["Home"], "t": [{"u": u, "t": "x", "w": 0}]});
    let refused = [
        json!(null),
        json!([]),
        json!({"t": []}),
        tab("javascript:alert(1)"),
        tab("JAVASCRIPT:alert(1)"),
        tab("data:text/html,<script>"),
        tab("file:///etc/passwd"),
        tab("chrome://settings"),
        tab("about:blank"),
        tab("https://"),
        tab("https:///path"),
        tab("https://user:pw@a.example/"),
        tab("https://a.example/\nx"),
        tab("https://a.example/ x"),
        tab("HTTPS://a.example/"),
        tab(&format!("https://a.example/{}", "x".repeat(MAX_URL_LEN))),
        json!({"w": ["Home"], "t": [{"u": "https://a.example/", "t": "x", "w": 1}]}),
        json!({"w": ["Home"], "t": [{"u": "https://a.example/", "t": "x", "w": 0, "g": 0}]}),
        json!({"w": ["A", "B"], "g": [{"n": "G", "c": "red", "w": 1}],
               "t": [{"u": "https://a.example/", "t": "x", "w": 0, "g": 0}]}),
        json!({"w": ["Home"], "g": [{"n": "G", "c": "red", "w": 3}], "t": []}),
        json!({"w": ["Home"], "g": [{"n": "G", "c": "ultraviolet", "w": 0}], "t": []}),
        json!({"w": ["Home"], "t": [{"u": "https://a.example/", "t": "x".repeat(MAX_TEXT_LEN + 1), "w": 0}]}),
        json!({"w": ["x".repeat(MAX_TEXT_LEN + 1)], "t": []}),
        json!({"w": ["Home"], "t": [{"u": "https://a.example/", "t": "x", "w": -1}]}),
        json!({"w": vec!["W"; MAX_WORKSPACES + 1], "t": []}),
        json!({"w": ["Home"], "t": vec![json!({"u": "https://a.example/", "t": "", "w": 0}); MAX_TABS + 1]}),
    ];
    for value in refused {
        assert!(parse(&value).is_err(), "accepted {value}");
    }
}

#[test]
fn openable_addresses_are_web_pages_with_a_host_and_no_credentials() {
    for url in [
        "https://a.example/",
        "http://a.example",
        "https://a.example:8443/p?q#f",
        "https://[::1]/",
    ] {
        assert!(is_openable(url), "{url}");
    }
    for url in [
        "https://:80/",
        "https://@a.example/",
        "ftp://a.example/",
        "https//a.example/",
        "",
    ] {
        assert!(!is_openable(url), "{url}");
    }
}
