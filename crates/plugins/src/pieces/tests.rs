use super::*;

fn saved(entries: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
    entries
        .iter()
        .map(|(plugin, names)| {
            let names = names.iter().map(|n| n.to_string()).collect();
            (plugin.to_string(), names)
        })
        .collect()
}

#[test]
fn every_piece_is_found_by_its_name_and_names_are_unique() {
    for piece in Piece::ALL {
        assert_eq!(Piece::from_name(piece.name()), Some(piece), "{piece:?}");
    }
    let mut names: Vec<&str> = Piece::ALL.iter().map(|p| p.name()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), Piece::ALL.len());
}

#[test]
fn the_trust_pieces_are_those_of_adr_0032() {
    // ADR 0032: the address bar, the lock and site cards, prompts, the password UI,
    // the hold-to-confirm sheet's look and the agent indicator's look.
    let trust: Vec<&str> = Piece::ALL
        .iter()
        .filter(|p| p.grade() == Grade::Trust)
        .map(|p| p.name())
        .collect();
    assert_eq!(
        trust,
        [
            "omnibox",
            "site_cards",
            "prompts",
            "passwords",
            "hold_to_confirm",
            "agent_indicator"
        ]
    );
}

#[test]
fn names_are_matched_exactly() {
    for name in [
        "Omnibox",
        "OMNIBOX",
        " omnibox",
        "omnibox ",
        "tab-list",
        "tablist",
        "",
        "omnibox\0",
    ] {
        assert_eq!(Piece::from_name(name), None, "{name:?}");
    }
}

#[test]
fn a_piece_is_replaced_only_once_accepted_for_that_plugin() {
    let declared = [Piece::TabList, Piece::Omnibox];
    let mut consent = Consent::default();
    assert_eq!(
        consent.replaced("org.example.tabs", &declared, false),
        Vec::<Piece>::new()
    );
    assert_eq!(
        consent.pending("org.example.tabs", &declared),
        [Piece::TabList, Piece::Omnibox]
    );
    consent.accept("org.example.tabs", Piece::TabList).unwrap();
    assert_eq!(
        consent.replaced("org.example.tabs", &declared, false),
        [Piece::TabList]
    );
    assert_eq!(
        consent.pending("org.example.tabs", &declared),
        [Piece::Omnibox]
    );
    // Another plugin declaring the same piece has not been accepted.
    assert_eq!(
        consent.replaced("org.example.other", &declared, false),
        Vec::<Piece>::new()
    );
}

#[test]
fn a_piece_an_update_adds_is_not_replaced_until_accepted() {
    let mut consent = Consent::default();
    consent.accept("org.example.tabs", Piece::TabList).unwrap();
    let updated = [Piece::TabList, Piece::Footer];
    consent.keep_declared("org.example.tabs", &updated);
    assert_eq!(
        consent.replaced("org.example.tabs", &updated, false),
        [Piece::TabList]
    );
    assert_eq!(
        consent.pending("org.example.tabs", &updated),
        [Piece::Footer]
    );
}

#[test]
fn a_piece_an_update_drops_is_not_replaced_and_is_asked_again_if_it_returns() {
    let mut consent = Consent::default();
    consent.accept("org.example.tabs", Piece::TabList).unwrap();
    consent.accept("org.example.tabs", Piece::Footer).unwrap();
    // Even before the update is recorded, only declared pieces are replaced.
    assert_eq!(
        consent.replaced("org.example.tabs", &[Piece::Footer], false),
        [Piece::Footer]
    );
    consent.keep_declared("org.example.tabs", &[Piece::Footer]);
    assert_eq!(consent.saved(), saved(&[("org.example.tabs", &["footer"])]));
    let back = [Piece::TabList, Piece::Footer];
    assert_eq!(
        consent.replaced("org.example.tabs", &back, false),
        [Piece::Footer]
    );
    assert_eq!(consent.pending("org.example.tabs", &back), [Piece::TabList]);
    // Dropping every piece forgets the plugin.
    consent.keep_declared("org.example.tabs", &[]);
    assert_eq!(consent.saved(), BTreeMap::new());
}

#[test]
fn safe_mode_and_turning_replacements_off_replace_nothing() {
    let mut consent = Consent::default();
    for piece in Piece::ALL {
        consent.accept("org.example.all", piece).unwrap();
    }
    assert_eq!(
        consent.replaced("org.example.all", &Piece::ALL, false),
        Piece::ALL
    );
    assert_eq!(
        consent.replaced("org.example.all", &Piece::ALL, true),
        Vec::<Piece>::new()
    );
    consent.set_enabled(false);
    assert!(!consent.enabled());
    assert_eq!(
        consent.replaced("org.example.all", &Piece::ALL, false),
        Vec::<Piece>::new()
    );
    // Turning them off keeps what was accepted, for when they are turned on again.
    consent.set_enabled(true);
    assert_eq!(
        consent.replaced("org.example.all", &Piece::ALL, false),
        Piece::ALL
    );
    assert_eq!(
        consent.replaced("org.example.all", &Piece::ALL, true),
        Vec::<Piece>::new()
    );
}

#[test]
fn a_revoked_piece_is_drawn_by_the_browser_again() {
    let mut consent = Consent::default();
    consent.accept("org.example.tabs", Piece::TabList).unwrap();
    consent.accept("org.example.tabs", Piece::Omnibox).unwrap();
    consent.revoke("org.example.tabs", Piece::Omnibox);
    let declared = [Piece::TabList, Piece::Omnibox];
    assert_eq!(
        consent.replaced("org.example.tabs", &declared, false),
        [Piece::TabList]
    );
    consent.revoke("org.example.tabs", Piece::TabList);
    assert_eq!(consent.saved(), BTreeMap::new());
    // Revoking what was never accepted changes nothing.
    consent.revoke("org.example.none", Piece::Footer);
    assert_eq!(consent, Consent::default());
}

#[test]
fn consent_is_read_back_as_saved() {
    let mut consent = Consent::default();
    consent.accept("org.example.b", Piece::Omnibox).unwrap();
    consent.accept("org.example.b", Piece::TabList).unwrap();
    consent.accept("org.example.a", Piece::Footer).unwrap();
    consent.set_enabled(false);
    let written = consent.saved();
    assert_eq!(
        written,
        saved(&[
            ("org.example.a", &["footer"]),
            ("org.example.b", &["tab_list", "omnibox"])
        ])
    );
    let (back, warnings) = Consent::restore(false, &written);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(back, consent);
}

#[test]
fn unknown_and_repeated_pieces_in_the_settings_are_dropped() {
    let (consent, warnings) = Consent::restore(
        true,
        &saved(&[
            (
                "org.example.a",
                &["tab_list", "Omnibox", "tab_list", "clipboard"],
            ),
            ("org.example.b", &["nothing"]),
        ]),
    );
    assert_eq!(consent.saved(), saved(&[("org.example.a", &["tab_list"])]));
    assert_eq!(
        warnings,
        [
            r#"ignoring the replaced piece "Omnibox" accepted for "org.example.a": it is not a piece of the interface"#,
            r#"ignoring the replaced piece "clipboard" accepted for "org.example.a": it is not a piece of the interface"#,
            r#"ignoring the replaced piece "nothing" accepted for "org.example.b": it is not a piece of the interface"#,
        ]
    );
    assert_eq!(
        consent.replaced("org.example.a", &[Piece::Omnibox, Piece::TabList], false),
        [Piece::TabList]
    );
}

#[test]
fn hostile_plugin_ids_and_names_are_dropped_and_quoted() {
    let long_id = "a".repeat(129);
    let long_name = "x".repeat(100);
    let mut entries = BTreeMap::new();
    entries.insert(String::new(), vec!["footer".to_string()]);
    entries.insert(long_id, vec!["footer".to_string()]);
    entries.insert("org.example.\"q\"\n".to_string(), vec![long_name]);
    entries.insert("a".repeat(128), vec!["footer".to_string()]);
    let (consent, warnings) = Consent::restore(true, &entries);
    assert_eq!(consent.saved(), saved(&[(&"a".repeat(128), &["footer"])]));
    assert_eq!(
        warnings,
        [
            "ignoring replacements accepted for a plugin id of 0 bytes".to_string(),
            "ignoring replacements accepted for a plugin id of 129 bytes".to_string(),
            format!(
                r#"ignoring the replaced piece "{}"… accepted for "org.example.\"q\"\n": it is not a piece of the interface"#,
                "x".repeat(64)
            ),
        ]
    );
}

#[test]
fn consent_is_kept_for_a_bounded_number_of_plugins() {
    let entries: BTreeMap<String, Vec<String>> = (0..MAX_PLUGINS + 2)
        .map(|i| (format!("org.example.p{i:04}"), vec!["footer".to_string()]))
        .collect();
    let (mut consent, warnings) = Consent::restore(true, &entries);
    assert_eq!(consent.saved().len(), MAX_PLUGINS);
    assert_eq!(
        warnings,
        [format!(
            "ignoring replacements accepted for more than {MAX_PLUGINS} plugins"
        )]
    );
    // The 257th plugin is refused; one already kept can still accept more.
    assert!(consent.accept("org.example.new", Piece::Footer).is_err());
    consent.accept("org.example.p0000", Piece::TabList).unwrap();
}

#[test]
fn accepting_a_piece_for_one_plugin_takes_it_from_every_other() {
    let declared = [Piece::NewTabPage, Piece::Footer];
    let mut consent = Consent::default();
    consent.accept("org.example.a", Piece::NewTabPage).unwrap();
    consent.accept("org.example.a", Piece::Footer).unwrap();
    consent.accept("org.example.b", Piece::NewTabPage).unwrap();
    assert_eq!(
        consent.replaced("org.example.b", &declared, false),
        [Piece::NewTabPage]
    );
    // The first keeps its other piece and loses only the one taken.
    assert_eq!(
        consent.replaced("org.example.a", &declared, false),
        [Piece::Footer]
    );
    consent.accept("org.example.c", Piece::Footer).unwrap();
    assert_eq!(
        consent.replaced("org.example.a", &declared, false),
        Vec::<Piece>::new()
    );
    // A plugin left with nothing accepted is no longer kept.
    assert!(!consent.saved().contains_key("org.example.a"));
    // Accepting again for the same plugin changes nothing.
    consent.accept("org.example.b", Piece::NewTabPage).unwrap();
    assert_eq!(
        consent.replaced("org.example.b", &declared, false),
        [Piece::NewTabPage]
    );
}
