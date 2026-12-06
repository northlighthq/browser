use super::*;
use serde_json::{Value, json};

fn text(t: &str) -> Value {
    json!({ "kind": "text", "text": t, "tone": "neutral", "size": "body" })
}

fn file() -> Value {
    json!({
        "id": "counter",
        "title": "Counter",
        "placements": {
            "sidebar.top": { "sizes": ["s", "m"] },
            "footer": { "sizes": ["icon"] }
        },
        "default_placement": { "placement": "sidebar.top", "size": "s" },
        "layouts": { "s": text("small"), "m": text("medium"), "icon": text("1") },
        "multiple": true
    })
}

fn declared() -> Declared<'static> {
    Declared {
        id: "counter",
        has_logic: true,
        data_sources: &[],
    }
}

fn parsed(value: &Value) -> Result<WidgetFile, String> {
    parse(&serde_json::to_vec(value).unwrap(), &declared())
}

fn with(value: &Value, pointer: &str, new: Value) -> Value {
    let mut v = value.clone();
    match v.pointer_mut(pointer) {
        Some(at) => *at = new,
        // A top-level field the file does not have yet.
        None => {
            v.as_object_mut()
                .unwrap()
                .insert(pointer.trim_start_matches('/').to_string(), new);
        }
    }
    v
}

fn without(value: &Value, field: &str) -> Value {
    let mut v = value.clone();
    v.as_object_mut().unwrap().remove(field);
    v
}

#[test]
fn a_widget_file_is_read_with_its_placements_sizes_and_layouts() {
    let w = parsed(&file()).unwrap();
    assert_eq!(w.id, "counter");
    assert_eq!(w.sizes_in("sidebar.top"), [S::Small, S::Medium]);
    assert_eq!(w.sizes_in("footer"), [S::Icon]);
    assert!(w.sizes_in("status").is_empty());
    assert_eq!(
        w.default_placement,
        Some(("sidebar.top".to_string(), S::Small))
    );
    assert!(w.layout(S::Medium).is_some());
    assert!(!w.logic && w.multiple && !w.pause_when_hidden);
}

#[test]
fn unknown_fields_are_refused_anywhere() {
    for (pointer, field) in [
        ("", "style"),
        ("/placements/footer", "max"),
        ("/default_placement", "order"),
    ] {
        let mut v = file();
        v.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(field.to_string(), json!(1));
        assert!(parsed(&v).is_err(), "{pointer} {field}");
    }
    // A layout field the vocabulary does not have.
    let layout =
        json!({ "kind": "text", "text": "x", "tone": "neutral", "size": "body", "html": "<b>" });
    assert!(parsed(&with(&file(), "/layouts/s", layout)).is_err());
    let password = json!({ "kind": "text_input", "key": "p", "placeholder": "", "max": 10, "type": "password" });
    assert!(parsed(&with(&file(), "/layouts/s", password)).is_err());
}

#[test]
fn placements_must_be_in_the_catalog_with_sizes_of_their_contract() {
    let e = parsed(&with(
        &file(),
        "/placements",
        json!({ "sidebar.nowhere": { "sizes": ["s"] } }),
    ))
    .unwrap_err();
    assert!(e.contains("not in the catalog"), "{e}");
    assert!(!e.contains("nowhere"), "repeats the file's text: {e}");
    for (placement, size) in [
        ("footer", "s"),
        ("sidebar.top", "icon"),
        ("status", "m"),
        ("titlebar.trailing", "row"),
    ] {
        let v = with(
            &file(),
            "/placements",
            json!({ placement: { "sizes": [size] } }),
        );
        let v = without(&without(&v, "default_placement"), "layouts");
        let v = with(&v, "/logic", json!(true));
        let e = parsed(&v).unwrap_err();
        assert!(
            e.contains("a size it does not take"),
            "{placement} {size}: {e}"
        );
    }
    assert!(parsed(&with(&file(), "/placements", json!({}))).is_err());
    assert!(parsed(&with(&file(), "/placements/footer/sizes", json!([]))).is_err());
    assert!(
        parsed(&with(
            &file(),
            "/placements/footer/sizes",
            json!(["icon", "icon"])
        ))
        .is_err()
    );
    assert!(parsed(&with(&file(), "/placements/footer/sizes", json!(["ICON"]))).is_err());
}

#[test]
fn every_catalog_size_and_name_is_accepted_where_it_belongs() {
    for spec in PLACEMENTS {
        for size in spec.sizes {
            let v = json!({
                "id": "counter", "title": "Counter",
                "placements": { spec.name: { "sizes": [size_name(*size)] } },
                "layouts": { size_name(*size): text("x") }
            });
            assert!(parsed(&v).is_ok(), "{} {}", spec.name, size_name(*size));
        }
    }
}

#[test]
fn the_catalog_is_consistent() {
    let mut names = BTreeSet::new();
    for spec in PLACEMENTS {
        assert!(names.insert(spec.name), "{} twice", spec.name);
        assert!(!spec.sizes.is_empty(), "{}", spec.name);
        assert!((1..=spec.total).contains(&spec.per_plugin), "{}", spec.name);
        assert!(
            ipc::names::Placement::new(spec.name.to_string()).is_ok(),
            "{}",
            spec.name
        );
    }
}

#[test]
fn a_widget_without_logic_needs_a_layout_for_every_declared_size() {
    let mut v = file();
    v["layouts"].as_object_mut().unwrap().remove("m");
    let e = parsed(&v).unwrap_err();
    assert!(e.contains("no layout for size m"), "{e}");
    // With logic the layouts are optional: the logic renders the trees.
    let logic = with(&without(&file(), "layouts"), "/logic", json!(true));
    let w = parsed(&logic).unwrap();
    assert!(w.logic && w.layouts.is_empty());
    // ... but a logic widget needs the manifest's logic module.
    let e = parse(
        &serde_json::to_vec(&logic).unwrap(),
        &Declared {
            has_logic: false,
            ..declared()
        },
    )
    .unwrap_err();
    assert!(e.contains("no logic module"), "{e}");
}

#[test]
fn a_layout_for_an_undeclared_size_is_refused() {
    let mut v = file();
    v["layouts"]
        .as_object_mut()
        .unwrap()
        .insert("l".into(), text("x"));
    assert!(parsed(&v).is_err());
    v["layouts"].as_object_mut().unwrap().remove("l");
    v["layouts"]
        .as_object_mut()
        .unwrap()
        .insert("huge".into(), text("x"));
    assert!(parsed(&v).is_err());
}

#[test]
fn every_layout_is_validated() {
    for bad in [
        json!({ "kind": "icon", "name": "lock", "tone": "neutral" }),
        json!({ "kind": "text", "text": "a\u{202E}b", "tone": "neutral", "size": "body" }),
        json!({ "kind": "link", "url": "javascript:alert(1)", "label": "x" }),
        json!({ "kind": "button", "key": "BAD KEY", "label": "x", "tone": "neutral" }),
    ] {
        let e = parsed(&with(&file(), "/layouts/m", bad.clone())).unwrap_err();
        assert!(e.starts_with("layouts.m"), "{bad}: {e}");
    }
}

#[test]
fn the_title_is_plain_text_within_its_length() {
    for title in [
        "",
        " Counter",
        "Counter ",
        "a\nb",
        "a\u{202E}b",
        &"x".repeat(MAX_TITLE + 1),
    ] {
        assert!(
            parsed(&with(&file(), "/title", json!(title))).is_err(),
            "{title:?}"
        );
    }
    assert!(parsed(&with(&file(), "/title", json!("x".repeat(MAX_TITLE)))).is_ok());
}

#[test]
fn the_id_default_placement_data_and_config_must_match_the_declaration() {
    assert!(parsed(&with(&file(), "/id", json!("other"))).is_err());
    for default in [
        json!({ "placement": "status", "size": "row" }),
        json!({ "placement": "sidebar.top", "size": "l" }),
        json!({ "placement": "footer", "size": "nope" }),
    ] {
        assert!(
            parsed(&with(&file(), "/default_placement", default.clone())).is_err(),
            "{default}"
        );
    }
    let v = with(
        &file(),
        "/layouts",
        json!({ "s": text("x"), "m": text("x"), "icon": text("x") }),
    );
    let mut data = v.clone();
    data["data"] = json!("current");
    assert!(parsed(&data).is_err());
    let sources = ["current".to_string()];
    let ok = parse(
        &serde_json::to_vec(&data).unwrap(),
        &Declared {
            data_sources: &sources,
            ..declared()
        },
    );
    assert!(ok.is_ok(), "{ok:?}");
    let mut config = v;
    config["config"] = json!("../schema.json");
    assert!(parsed(&config).is_err());
    config["config"] = json!("widgets/counter.schema.json");
    assert!(parsed(&config).is_ok());
}

fn placed(plugin: &str, key: &str, placement: &str, size: SizeClass) -> Placed {
    Placed {
        plugin: plugin.to_string(),
        widget: "counter".to_string(),
        instance_key: key.to_string(),
        placement: placement.to_string(),
        size,
    }
}

/// A widget that goes everywhere the browser draws, at every size.
fn anywhere(multiple: bool) -> WidgetFile {
    WidgetFile {
        id: "counter".into(),
        title: "Counter".into(),
        placements: PLACEMENTS
            .iter()
            .map(|p| (p.name.to_string(), p.sizes.to_vec()))
            .collect(),
        default_placement: None,
        layouts: Vec::new(),
        data: None,
        config: None,
        logic: true,
        multiple,
        pause_when_hidden: false,
    }
}

#[test]
fn every_drawn_placement_keeps_its_limits_per_plugin_and_in_total() {
    let widget = anywhere(true);
    for spec in PLACEMENTS.iter().filter(|p| p.drawn) {
        let size = spec.sizes[0];
        let mut copies: Vec<Placed> = Vec::new();
        for i in 0..spec.per_plugin {
            let copy = placed("org.example.a", &format!("a{i}"), spec.name, size);
            check_place(&copies, &copy, &widget).unwrap();
            copies.push(copy);
        }
        let over = placed("org.example.a", "over", spec.name, size);
        let e = check_place(&copies, &over, &widget).unwrap_err();
        assert!(e.contains("of one plugin"), "{}: {e}", spec.name);
        // Other plugins fill it up to the total.
        let mut n = 0;
        while copies.len() < spec.total {
            let copy = placed(
                &format!("org.example.p{n}"),
                &format!("p{n}"),
                spec.name,
                size,
            );
            check_place(&copies, &copy, &widget).unwrap();
            copies.push(copy);
            n += 1;
        }
        let full = placed("org.example.last", "last", spec.name, size);
        let e = check_place(&copies, &full, &widget).unwrap_err();
        assert!(e.contains("is full"), "{}: {e}", spec.name);
        // Moving a copy within its own placement does not count it twice.
        let moved = Placed {
            size,
            ..copies[0].clone()
        };
        check_place(&copies, &moved, &widget).unwrap();
    }
}

#[test]
fn placements_the_browser_does_not_draw_and_undeclared_sizes_are_refused() {
    let widget = anywhere(true);
    for spec in PLACEMENTS.iter().filter(|p| !p.drawn) {
        let e = check_place(
            &[],
            &placed("org.example.a", "k", spec.name, spec.sizes[0]),
            &widget,
        )
        .unwrap_err();
        assert!(e.contains("does not show widgets yet"), "{e}");
    }
    let only_top = parsed(&file()).unwrap();
    assert!(
        check_place(
            &[],
            &placed("org.example.a", "k", "sidebar.top", S::Large),
            &only_top
        )
        .is_err()
    );
    assert!(
        check_place(
            &[],
            &placed("org.example.a", "k", "status", S::Row),
            &only_top
        )
        .is_err()
    );
    assert!(
        check_place(
            &[],
            &placed("org.example.a", "k", "nowhere", S::Row),
            &only_top
        )
        .is_err()
    );
    assert!(
        check_place(
            &[],
            &placed("org.example.a", "bad key!", "sidebar.top", S::Small),
            &only_top
        )
        .is_err()
    );
}

#[test]
fn a_widget_that_is_not_multiple_is_placed_once() {
    let once = anywhere(false);
    let first = placed("org.example.a", "k1", "sidebar.top", S::Small);
    let second = placed("org.example.a", "k2", "sidebar.bottom", S::Small);
    let e = check_place(std::slice::from_ref(&first), &second, &once).unwrap_err();
    assert!(e.contains("placed once"), "{e}");
    // Moving the one copy is fine.
    let moved = Placed {
        placement: "sidebar.bottom".into(),
        ..first.clone()
    };
    check_place(std::slice::from_ref(&first), &moved, &once).unwrap();
    // Another plugin's widget of the same id is another widget.
    let other = placed("org.example.b", "k3", "sidebar.top", S::Small);
    check_place(std::slice::from_ref(&first), &other, &once).unwrap();
}

#[test]
fn restoring_drops_what_a_loaded_plugin_no_longer_declares_and_keeps_the_rest() {
    let loaded: BTreeMap<String, Vec<WidgetFile>> =
        [("org.example.a".to_string(), vec![parsed(&file()).unwrap()])].into();
    let mut gone = placed("org.example.a", "k2", "sidebar.top", S::Small);
    gone.widget = "gone".into();
    let stored = vec![
        placed("org.example.a", "k1", "sidebar.top", S::Small),
        gone,
        placed("org.example.a", "k3", "sidebar.top", S::Large),
        placed("org.example.a", "k4", "status", S::Row),
        placed("org.example.a", "k1", "footer", S::Icon),
        placed("org.example.a", "bad key", "footer", S::Icon),
        placed("org.example.a", "k5", "footer", S::Icon),
        // Not loaded this session: kept as it is, even where nothing would accept it.
        placed("org.example.away", "k1", "sidebar.top", S::Large),
    ];
    let (kept, warnings) = restore(&stored, &loaded);
    let keys: Vec<(&str, &str)> = kept
        .iter()
        .map(|p| (p.plugin.as_str(), p.instance_key.as_str()))
        .collect();
    assert_eq!(
        keys,
        [
            ("org.example.a", "k1"),
            ("org.example.a", "k5"),
            ("org.example.away", "k1")
        ]
    );
    assert_eq!(warnings.len(), 5, "{warnings:?}");
}

#[test]
fn restoring_never_keeps_more_than_the_overall_limit() {
    let stored: Vec<Placed> = (0..MAX_PLACED + 3)
        .map(|i| placed(&format!("org.example.p{i}"), "k", "sidebar.top", S::Small))
        .collect();
    let (kept, warnings) = restore(&stored, &BTreeMap::new());
    assert_eq!(kept.len(), MAX_PLACED);
    assert_eq!(warnings.len(), 3);
}

#[test]
fn warnings_never_carry_control_characters_from_the_file() {
    let loaded: BTreeMap<String, Vec<WidgetFile>> =
        [("org.example.a".to_string(), vec![parsed(&file()).unwrap()])].into();
    let evil = placed(
        "org.example.a\n\u{202E}error: x",
        "bad key",
        "footer",
        S::Icon,
    );
    let (_, warnings) = restore(&[evil], &loaded);
    for w in warnings {
        assert!(
            !w.chars().any(|c| c.is_control() || c == '\u{202E}'),
            "{w:?}"
        );
    }
}

#[test]
fn new_tab_layouts_have_no_controls_in_any_branch() {
    let button = json!({ "kind": "button", "key": "go", "label": "Go", "tone": "neutral" });
    let hidden = json!({ "kind": "when", "test": { "bind": "/config/x", "op": "exists" },
        "then": text("a"), "else": { "kind": "stack", "direction": "row", "gap": "none", "children": [button] } });
    for (placement, size) in PLACEMENTS
        .iter()
        .flat_map(|p| p.sizes.iter().map(move |s| (p.name, *s)))
    {
        let v = json!({
            "id": "counter", "title": "Counter",
            "placements": { placement: { "sizes": [size_name(size)] } },
            "layouts": { size_name(size): hidden.clone() }
        });
        let result = parsed(&v);
        if is_new_tab_size(size) {
            let e = result.unwrap_err();
            assert!(e.contains("has a control"), "{placement} {e}");
        } else {
            assert!(result.is_ok(), "{placement}: {result:?}");
        }
    }
}
