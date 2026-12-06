use super::*;

fn saved(entries: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
    entries
        .iter()
        .map(|(plugin, hosts)| {
            let hosts = hosts.iter().map(|h| h.to_string()).collect();
            (plugin.to_string(), hosts)
        })
        .collect()
}

#[test]
fn a_pause_covers_one_exact_host_however_it_is_written() {
    let mut paused = Paused::default();
    paused.pause("org.example.a", "Mail.Example.").unwrap();
    for same in ["mail.example", "MAIL.EXAMPLE", "mail.example."] {
        assert!(paused.is_paused("org.example.a", same), "{same}");
    }
    // Neither the parent, a sibling, a subdomain nor another plugin.
    for other in [
        "example",
        "www.example",
        "x.mail.example",
        "mail.example.org",
    ] {
        assert!(!paused.is_paused("org.example.a", other), "{other}");
    }
    assert!(!paused.is_paused("org.example.b", "mail.example"));
    assert_eq!(paused.sites_of("org.example.a"), ["mail.example"]);
    assert_eq!(
        paused.plugins_at("MAIL.example"),
        BTreeSet::from(["org.example.a".to_string()])
    );
}

#[test]
fn resuming_lets_the_plugin_act_again_and_forgets_an_empty_plugin() {
    let mut paused = Paused::default();
    paused.pause("org.example.a", "mail.example").unwrap();
    paused.pause("org.example.a", "news.example").unwrap();
    paused.resume("org.example.a", "Mail.Example");
    assert!(!paused.is_paused("org.example.a", "mail.example"));
    assert!(paused.is_paused("org.example.a", "news.example"));
    paused.resume("org.example.a", "news.example");
    assert!(paused.saved().is_empty());
    // Resuming where nothing is paused, or something that is no host, changes nothing.
    paused.resume("org.example.a", "news.example");
    paused.resume("org.example.b", "<script>");
    assert_eq!(paused, Paused::default());
}

#[test]
fn site_keys_are_host_names_or_bracketed_addresses() {
    for (host, key) in [
        ("example.org", "example.org"),
        ("EXAMPLE.org.", "example.org"),
        ("127.0.0.1", "127.0.0.1"),
        ("[::1]", "[::1]"),
        ("[2001:DB8::1]", "[2001:db8::1]"),
        ("xn--bcher-kva.example", "xn--bcher-kva.example"),
        ("_dmarc.example", "_dmarc.example"),
    ] {
        assert_eq!(site_key(host).as_deref(), Some(key), "{host}");
    }
    let long = format!("{}.example", "a".repeat(250));
    for bad in [
        "",
        ".",
        "..",
        ".example.org",
        "a..b",
        "example.org/path",
        "https://example.org",
        "exa mple.org",
        "example.org:443",
        "[]",
        "[::1",
        "[zz::1]",
        "bücher.example",
        "a\u{0}b",
        "\"quoted\"",
        long.as_str(),
    ] {
        assert_eq!(site_key(bad), None, "{bad:?}");
    }
}

#[test]
fn pausing_refuses_what_is_not_a_site_or_a_plugin_id() {
    let mut paused = Paused::default();
    assert!(
        paused
            .pause("org.example.a", "https://mail.example/")
            .is_err()
    );
    assert!(paused.pause("", "mail.example").is_err());
    assert!(paused.pause(&"p".repeat(129), "mail.example").is_err());
    assert_eq!(paused, Paused::default());
}

#[test]
fn paused_sites_are_read_back_as_saved_and_by_site() {
    let mut paused = Paused::default();
    paused.pause("org.example.a", "mail.example").unwrap();
    paused.pause("org.example.b", "mail.example").unwrap();
    paused.pause("org.example.b", "news.example").unwrap();
    let (restored, warnings) = Paused::restore(&paused.saved());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(restored, paused);
    let by_site = restored.by_site();
    assert_eq!(
        by_site["mail.example"],
        BTreeSet::from(["org.example.a".to_string(), "org.example.b".to_string()])
    );
    assert_eq!(
        by_site["news.example"],
        BTreeSet::from(["org.example.b".to_string()])
    );
    assert_eq!(by_site.len(), 2);
}

#[test]
fn hostile_settings_are_dropped_alone_and_quoted() {
    let long_id = "p".repeat(129);
    let (paused, warnings) = Paused::restore(&saved(&[
        (
            "org.example.a",
            &[
                "Mail.Example",
                "mail.example.",
                "not a host",
                "x\n\u{1b}[31m",
            ],
        ),
        ("", &["mail.example"]),
        (long_id.as_str(), &["mail.example"]),
        ("org.example.b", &["https://news.example/"]),
    ]));
    assert_eq!(
        paused.saved(),
        saved(&[("org.example.a", &["mail.example"])])
    );
    assert_eq!(
        warnings,
        [
            "ignoring paused sites of a plugin id of 0 bytes",
            r#"ignoring the paused site "not a host" of "org.example.a": it is not a host name"#,
            r#"ignoring the paused site "x\n\u{1b}[31m" of "org.example.a": it is not a host name"#,
            r#"ignoring the paused site "https://news.example/" of "org.example.b": it is not a host name"#,
            "ignoring paused sites of a plugin id of 129 bytes",
        ]
    );
}

#[test]
fn paused_sites_are_kept_for_a_bounded_number_of_plugins_and_sites() {
    let many: BTreeMap<String, Vec<String>> = (0..MAX_PLUGINS + 3)
        .map(|i| {
            (
                format!("org.example.p{i:04}"),
                vec!["mail.example".to_string()],
            )
        })
        .collect();
    let (paused, warnings) = Paused::restore(&many);
    assert_eq!(paused.saved().len(), MAX_PLUGINS);
    assert_eq!(
        warnings,
        [format!(
            "ignoring paused sites of more than {MAX_PLUGINS} plugins"
        )]
    );
    let mut full = paused.clone();
    assert!(full.pause("org.example.new", "mail.example").is_err());
    // A plugin already kept can still be paused elsewhere.
    full.pause("org.example.p0000", "news.example").unwrap();

    let sites: Vec<String> = (0..MAX_SITES + 2)
        .map(|i| format!("s{i}.example"))
        .collect();
    let (paused, warnings) =
        Paused::restore(&BTreeMap::from([("org.example.a".to_string(), sites)]));
    assert_eq!(paused.sites_of("org.example.a").len(), MAX_SITES);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let mut full = paused.clone();
    assert!(full.pause("org.example.a", "one-more.example").is_err());
    // Pausing again where it already is paused is no new site.
    let first = full.sites_of("org.example.a")[0].clone();
    full.pause("org.example.a", &first).unwrap();
}
