use super::*;
use crate::security::sitecard::StoragePart;
use crate::workspace::session::KeyringRef;

fn cookie(name: &str, domain: &str, last_access: Option<i64>) -> CookieRecord {
    CookieRecord {
        fields: CookieFields {
            name: name.to_string(),
            domain: domain.to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: false,
            expires: None,
            same_site: 0,
        },
        last_access,
    }
}

fn used(bytes: f64, kinds: &[StorageType]) -> StorageUse {
    StorageUse {
        bytes,
        quota: 1e9,
        parts: kinds
            .iter()
            .map(|&storage_type| StoragePart {
                storage_type,
                what: String::new(),
                bytes: bytes / kinds.len() as f64,
            })
            .collect(),
    }
}

#[test]
fn hosts_of_one_registrable_domain_are_one_site() {
    for host in [
        "example.com",
        "www.example.com",
        ".example.com",
        "a.b.example.com",
    ] {
        assert_eq!(site_of_host(host).as_deref(), Some("example.com"), "{host}");
    }
    assert_eq!(site_of_host("news.bbc.co.uk").as_deref(), Some("bbc.co.uk"));
    // A public suffix that sites register under is not one site with its neighbours.
    assert_eq!(
        site_of_host("alice.github.io").as_deref(),
        Some("alice.github.io")
    );
    assert_ne!(
        site_of_host("alice.github.io"),
        site_of_host("bob.github.io")
    );
}

#[test]
fn trailing_dots_and_casing_name_the_same_site() {
    assert_eq!(
        site_of_host("WWW.Example.COM.").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        site_of_host(".example.com..").as_deref(),
        Some("example.com")
    );
}

#[test]
fn ip_addresses_are_their_own_site() {
    assert_eq!(site_of_host("127.0.0.1").as_deref(), Some("127.0.0.1"));
    assert_eq!(
        site_of_host("192.168.1.20").as_deref(),
        Some("192.168.1.20")
    );
    assert_ne!(site_of_host("192.168.1.20"), site_of_host("192.168.1.21"));
    assert_eq!(site_of_host("[::1]").as_deref(), Some("[::1]"));
    // Cookie domains name IPv6 addresses without brackets; both forms are one site.
    assert_eq!(site_of_host("::1").as_deref(), Some("[::1]"));
    assert_eq!(
        site_of_host("[2001:DB8:0:0::1]").as_deref(),
        Some("[2001:db8::1]")
    );
}

#[test]
fn localhost_and_its_subdomains_are_separate_sites() {
    assert_eq!(site_of_host("localhost").as_deref(), Some("localhost"));
    assert_eq!(site_of_host("a.localhost").as_deref(), Some("a.localhost"));
    assert_ne!(site_of_host("a.localhost"), site_of_host("b.localhost"));
}

#[test]
fn unicode_hosts_are_named_in_punycode() {
    assert_eq!(
        site_of_host("www.bücher.de").as_deref(),
        Some("xn--bcher-kva.de")
    );
    assert_eq!(
        site_of_host("www.xn--bcher-kva.de").as_deref(),
        Some("xn--bcher-kva.de")
    );
}

#[test]
fn what_is_not_a_host_has_no_site() {
    for odd in [
        "",
        ".",
        "..",
        "a b.test",
        "a.test/path",
        "user@a.test",
        "a.test?x",
        "a.test#x",
        "a\\b.test",
        "a%2e.test",
        "a.test:8080",
        "[::1",
        "[not-an-ip]",
        "a\u{0}.test",
    ] {
        assert_eq!(site_of_host(odd), None, "{odd:?}");
    }
    assert_eq!(site_of_host(&"a".repeat(300)), None);
}

#[test]
fn only_web_origins_have_a_site() {
    assert_eq!(
        site_of_origin("https://login.example.com:8443").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        site_of_origin("http://127.0.0.1:9000").as_deref(),
        Some("127.0.0.1")
    );
    for odd in [
        "file:///home/user/a.html",
        "data:text/html,x",
        "chrome://settings",
        "about:blank",
        "null",
        "",
    ] {
        assert_eq!(site_of_origin(odd), None, "{odd:?}");
    }
}

#[test]
fn indexeddb_directories_name_their_origin() {
    assert_eq!(
        indexeddb_origin("https_example.org_0.indexeddb.leveldb").as_deref(),
        Some("https://example.org")
    );
    assert_eq!(
        indexeddb_origin("http_sd1.localhost_40479.indexeddb.leveldb").as_deref(),
        Some("http://sd1.localhost:40479")
    );
    // The default port is not part of the origin.
    assert_eq!(
        indexeddb_origin("https_a.test_443.indexeddb.leveldb").as_deref(),
        Some("https://a.test")
    );
}

#[test]
fn odd_indexeddb_directory_names_are_ignored() {
    for odd in [
        "https_example.org_0.indexeddb.blob",
        "file__0.indexeddb.leveldb",
        "chrome-extension_abc_0.indexeddb.leveldb",
        "https__0.indexeddb.leveldb",
        "https_a.test_.indexeddb.leveldb",
        "https_a.test_99999.indexeddb.leveldb",
        "https_a.test_123456.indexeddb.leveldb",
        "https_a/b_0.indexeddb.leveldb",
        "https_a@b_0.indexeddb.leveldb",
        "https_..%2f_0.indexeddb.leveldb",
        "https_example.org_0",
        "LOG",
    ] {
        assert_eq!(indexeddb_origin(odd), None, "{odd:?}");
    }
}

#[test]
fn storage_keys_name_their_origin_and_partition() {
    assert_eq!(
        parse_storage_key("http://sdprobe-a.localhost:40479/"),
        Some(("http://sdprobe-a.localhost:40479".to_string(), None))
    );
    assert_eq!(
        parse_storage_key("https://embed.test/^0https://top.example.com"),
        Some((
            "https://embed.test".to_string(),
            Some("example.com".to_string())
        ))
    );
    // The cross-site ancestor bit alone keeps the origin's own storage.
    assert_eq!(
        parse_storage_key("https://a.test/^31"),
        Some(("https://a.test".to_string(), None))
    );
}

#[test]
fn odd_storage_keys_are_ignored() {
    for odd in [
        "",
        "https://a.test",
        "https://a.test/path/",
        "file:///",
        "https://a.test/^1123^2456",
        "https://a.test/^0",
        "https://a.test/^0file:///x",
        "https://a.test/^9x",
        "https://a.test/^",
        "chrome-extension://abc/",
    ] {
        assert_eq!(parse_storage_key(odd), None, "{odd:?}");
    }
    let long = format!("https://{}.test/", "a".repeat(700));
    assert_eq!(parse_storage_key(&long), None);
}

#[test]
fn bucket_times_are_read_from_chromiums_epoch() {
    // 13441004963408429 µs since 1601 is 2026-12-06 04:29:23 UTC.
    assert_eq!(bucket_time(13_441_004_963_408_429), Some(1_796_531_363));
    assert_eq!(bucket_time(0), None);
    assert_eq!(bucket_time(-5), None);
    assert_eq!(bucket_time(i64::MIN), None);
}

#[test]
fn cookie_hosts_are_measured_under_both_schemes_and_each_origin_once() {
    let cookies = [
        cookie("a", ".example.com", None),
        cookie("b", "example.com", None),
    ];
    let (origins, left_out) =
        origins_to_measure(["https://example.com", "http://x.test:81/"], &cookies);
    assert_eq!(
        origins,
        [
            "https://example.com",
            "http://x.test:81",
            "http://example.com"
        ]
    );
    assert_eq!(left_out, 0);
}

#[test]
fn origins_beyond_the_limit_are_counted_not_measured() {
    let named: Vec<String> = (0..MAX_ORIGINS + 5)
        .map(|i| format!("https://s{i}.test"))
        .collect();
    let (origins, left_out) = origins_to_measure(named.iter().map(String::as_str), &[]);
    assert_eq!(origins.len(), MAX_ORIGINS);
    assert_eq!(left_out, 5);
}

#[test]
fn sites_merge_cookies_storage_and_permissions_of_all_their_hosts() {
    let g = Gathered {
        cookies: vec![
            cookie("sid", ".example.com", Some(100)),
            cookie("pref", "www.example.com", Some(300)),
            cookie("t", "tracker.test", Some(50)),
        ],
        storage: BTreeMap::from([
            (
                "https://app.example.com".to_string(),
                used(1000.0, &[StorageType::Indexeddb]),
            ),
            (
                "https://example.com".to_string(),
                used(500.0, &[StorageType::CacheStorage, StorageType::Indexeddb]),
            ),
        ]),
        remembered: vec![("https://meet.example.com".into(), Permission::Camera, true)],
        open: vec![
            "https://www.example.com".into(),
            "https://only-open.test".into(),
        ],
        buckets: vec![Bucket {
            key: "https://app.example.com/".into(),
            origin: "https://app.example.com".into(),
            top_level_site: None,
            last_used: Some(400),
        }],
    };
    let list = summarize(&g);
    assert_eq!(list.len(), 2, "{list:?}");
    let site = &list[0];
    assert_eq!(site.site, "example.com");
    assert_eq!(site.cookies, 2);
    assert_eq!(site.bytes, 1500.0);
    assert_eq!(
        site.kinds,
        [StorageType::Indexeddb, StorageType::CacheStorage]
    );
    assert_eq!(site.permissions, 1);
    // The bucket was used after the latest cookie.
    assert_eq!(site.last_used, Some(400));
    assert_eq!(site.open_tabs, 1);
    assert_eq!(list[1].site, "tracker.test");
    // A site that is only open keeps no data and is not listed.
    assert!(list.iter().all(|s| s.site != "only-open.test"));
}

#[test]
fn origins_that_store_nothing_do_not_make_a_site() {
    let g = Gathered {
        storage: BTreeMap::from([(
            "https://empty.test".to_string(),
            StorageUse {
                bytes: 0.0,
                quota: 1e9,
                parts: Vec::new(),
            },
        )]),
        ..Gathered::default()
    };
    assert!(summarize(&g).is_empty());
}

#[test]
fn the_detail_lists_each_origin_with_its_own_permissions() {
    let g = Gathered {
        cookies: vec![
            cookie("b", ".example.com", None),
            cookie("a", "www.example.com", None),
            cookie("other", "other.test", None),
        ],
        remembered: vec![
            ("https://meet.example.com".into(), Permission::Camera, true),
            (
                "https://www.example.com".into(),
                Permission::Notifications,
                false,
            ),
        ],
        ..Gathered::default()
    };
    let (detail, listed) = detail(&g, "example.com", &[]).unwrap();
    assert_eq!(
        detail
            .origins
            .iter()
            .map(|o| o.origin.as_str())
            .collect::<Vec<_>>(),
        [
            "https://example.com",
            "https://meet.example.com",
            "https://www.example.com"
        ]
    );
    let state = |origin: usize, p: Permission| {
        detail.origins[origin]
            .permissions
            .iter()
            .find(|r| r.permission == p)
            .unwrap()
            .state
    };
    assert_eq!(state(1, Permission::Camera), PermissionState::Allow);
    // The camera allowed on meet. is not allowed on www.
    assert_eq!(state(2, Permission::Camera), PermissionState::Ask);
    assert_eq!(state(2, Permission::Notifications), PermissionState::Block);
    // Cookies by name; entry i of the list is the cookie kept for deletion at i.
    assert_eq!(detail.cookies.total, 2);
    let names: Vec<&str> = detail
        .cookies
        .cookies
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(
        listed.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        names
    );
}

#[test]
fn a_site_without_data_has_no_detail() {
    let g = Gathered {
        open: vec!["https://open.test".into()],
        ..Gathered::default()
    };
    assert!(detail(&g, "open.test", &[]).is_none());
    assert!(detail(&g, "never.test", &[]).is_none());
}

#[test]
fn an_ip_site_gets_no_invented_https_origin() {
    let g = Gathered {
        cookies: vec![cookie("a", "127.0.0.1", None)],
        ..Gathered::default()
    };
    let (detail, _) = detail(&g, "127.0.0.1", &[]).unwrap();
    assert!(detail.origins.is_empty(), "{:?}", detail.origins);
}

#[test]
fn clearing_a_site_reaches_every_origin_and_partition_it_has() {
    let g = Gathered {
        cookies: vec![cookie("a", ".shop.example.com", None)],
        storage: BTreeMap::from([(
            "https://app.example.com:8443".to_string(),
            used(10.0, &[StorageType::Indexeddb]),
        )]),
        buckets: vec![
            Bucket {
                key: "https://example.com/^0https://news.test".into(),
                origin: "https://example.com".into(),
                top_level_site: Some("news.test".into()),
                last_used: None,
            },
            Bucket {
                key: "https://ads.test/^0https://example.com".into(),
                origin: "https://ads.test".into(),
                top_level_site: Some("example.com".into()),
                last_used: None,
            },
            Bucket {
                key: "https://ads.test/^0https://other.test".into(),
                origin: "https://ads.test".into(),
                top_level_site: Some("other.test".into()),
                last_used: None,
            },
        ],
        ..Gathered::default()
    };
    assert_eq!(
        origins_to_clear(&g, "example.com"),
        [
            "http://shop.example.com",
            "https://app.example.com:8443",
            "https://example.com",
            "https://shop.example.com"
        ]
    );
    assert_eq!(
        keys_to_clear(&g, "example.com"),
        [
            "https://example.com/^0https://news.test",
            "https://ads.test/^0https://example.com"
        ]
    );
    assert!(cookie_of_site(".shop.example.com", "example.com"));
    assert!(!cookie_of_site("example.com.evil.test", "example.com"));
}

#[test]
fn permissions_that_are_never_kept_are_fixed_in_every_row() {
    let rows = permission_rows(&[(Permission::Screen, true)], &[]);
    assert_eq!(rows.len(), Permission::ALL.len());
    for row in &rows {
        assert_eq!(
            row.fixed.is_some(),
            !row.permission.rememberable() || row.permission.unavailable().is_some(),
            "{row:?}"
        );
        if row.fixed.is_some() {
            // A remembered answer (from an older file) never shows as chosen.
            assert_eq!(row.state, PermissionState::Ask, "{row:?}");
        }
    }
}

#[test]
fn choosing_a_state_remembers_forgets_or_changes_nothing() {
    use PermissionState::*;
    let p = Permission::Camera;
    assert_eq!(change(p, None, Ask), Ok(Change::Nothing));
    assert_eq!(change(p, None, Allow), Ok(Change::Remember(true)));
    assert_eq!(change(p, None, Block), Ok(Change::Remember(false)));
    assert_eq!(change(p, Some(true), Allow), Ok(Change::Nothing));
    assert_eq!(change(p, Some(true), Block), Ok(Change::Remember(false)));
    assert_eq!(change(p, Some(true), Ask), Ok(Change::Forget));
    assert_eq!(change(p, Some(false), Ask), Ok(Change::Forget));
    assert_eq!(change(p, Some(false), Allow), Ok(Change::Remember(true)));
}

#[test]
fn no_state_can_be_chosen_for_a_permission_that_is_never_kept() {
    for p in Permission::ALL {
        let fixed = fixed_reason(p).is_some();
        for wanted in [
            PermissionState::Ask,
            PermissionState::Allow,
            PermissionState::Block,
        ] {
            assert_eq!(change(p, None, wanted).is_err(), fixed, "{p:?} {wanted:?}");
        }
    }
}

#[test]
fn a_default_block_denies_requests_without_asking_and_never_allows() {
    let blocked = [Permission::Camera];
    assert!(blocked_by_default(&blocked, &[Permission::Camera]));
    assert!(blocked_by_default(
        &blocked,
        &[Permission::Microphone, Permission::Camera]
    ));
    assert!(!blocked_by_default(&blocked, &[Permission::Microphone]));
    assert!(!blocked_by_default(&blocked, &[]));
    // Pop-ups and location are not among the defaults: their own rules apply.
    assert!(!blocked_by_default(
        &[Permission::Popups],
        &[Permission::Popups]
    ));
}

#[test]
fn defaults_are_kept_once_in_order_and_only_for_defaultable_permissions() {
    assert_eq!(
        sanitized_blocked(&[
            Permission::Clipboard,
            Permission::Popups,
            Permission::Camera,
            Permission::Clipboard,
            Permission::Location,
        ]),
        [Permission::Camera, Permission::Clipboard]
    );
    for p in DEFAULTABLE {
        assert!(
            p.unavailable().is_none() && p != Permission::Popups,
            "{p:?}"
        );
    }
    let rows = permission_rows(&[], &[Permission::Popups, Permission::Microphone]);
    let flagged: Vec<Permission> = rows
        .iter()
        .filter(|r| r.blocked_by_default)
        .map(|r| r.permission)
        .collect();
    assert_eq!(flagged, [Permission::Microphone]);
}

#[test]
fn the_profile_and_every_container_are_listed_but_never_a_private_session() {
    let plain = Container {
        id: 1,
        name: "Work".into(),
        color: Color::Blue,
        keyring: None,
        protection: None,
        download_dir: None,
    };
    let protected = Container {
        id: 2,
        name: "Bank".into(),
        color: Color::Green,
        keyring: Some(
            KeyringRef::try_from("0123456789abcdef0123456789abcdef".to_string()).unwrap(),
        ),
        protection: Some(Protection::Everything),
        download_dir: None,
    };
    let open = |s: Session| matches!(s, Session::Default);
    let listed = listed_contexts(&[plain.clone(), protected.clone()], open);
    let states: Vec<(SiteContext, ContextState)> =
        listed.iter().map(|c| (c.context, c.state)).collect();
    assert_eq!(
        states,
        [
            (SiteContext::Default, ContextState::Open),
            (SiteContext::Container { id: 1 }, ContextState::Closed),
            (SiteContext::Container { id: 2 }, ContextState::Sealed),
        ]
    );
    // An open protected container is listed like any other.
    let listed = listed_contexts(&[protected], |_| true);
    assert_eq!(listed[1].state, ContextState::Open);
    assert_eq!(listed[1].protection, Some(Protection::Everything));
    assert_eq!(SiteContext::of(Session::Private { id: 4 }), None);
    assert_eq!(
        SiteContext::of(Session::Container { id: 3 }).map(SiteContext::session),
        Some(Session::Container { id: 3 })
    );
}

#[test]
fn blocked_permissions_round_trip_through_their_names_and_odd_names_are_dropped() {
    let names = blocked_names(&[Permission::Clipboard, Permission::Camera]);
    assert_eq!(names, ["camera", "clipboard"]);
    let (blocked, warnings) = blocked_from_names(&names);
    assert_eq!(blocked, [Permission::Camera, Permission::Clipboard]);
    assert!(warnings.is_empty());
    let odd: Vec<String> = [
        "Camera", "popups", "location", "midi", "camera", "camera", "",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (blocked, warnings) = blocked_from_names(&odd);
    assert_eq!(blocked, [Permission::Camera]);
    // Odd casing, the two that cannot be blocked for every site, an unknown one and the
    // empty name; a repeat is dropped silently.
    assert_eq!(warnings.len(), 5, "{warnings:?}");
}
