use super::*;
use crate::input::keymap::{Gesture, Gestures};
use crate::settings::AddressBar;
use ::sync::{DeviceId, Stamp};

fn stamp(ms: u64) -> Stamp {
    Stamp {
        ms,
        counter: 0,
        device: DeviceId::from_bytes([1; 16]),
    }
}

/// The projection another device would produce from `local`, stamping in order.
fn projection(local: &Local) -> BTreeMap<Key, BTreeMap<String, Register>> {
    local
        .iter()
        .enumerate()
        .map(|(i, (key, fields))| {
            let fields = fields
                .iter()
                .map(|(name, value)| {
                    (
                        name.clone(),
                        Register {
                            stamp: stamp(i as u64 + 1),
                            value: value.clone(),
                        },
                    )
                })
                .collect();
            (key.clone(), fields)
        })
        .collect()
}

fn all() -> BTreeSet<Kind> {
    Choices::default().kinds()
}

fn bookmark(url: &str, title: &str) -> Bookmark {
    Bookmark {
        url: url.into(),
        title: title.into(),
        ..Bookmark::default()
    }
}

/// The bookmarks without when each was added, which each device keeps for itself.
fn without_added(list: &[Bookmark]) -> Vec<Bookmark> {
    list.iter()
        .map(|b| Bookmark {
            added: 0,
            ..b.clone()
        })
        .collect()
}

fn customised() -> Settings {
    let mut gestures = Gestures::default();
    gestures.set(Gesture::SidebarEmptyDoubleClick, None);
    let settings = Settings {
        compact: true,
        address_bar: AddressBar::Top,
        light: true,
        bookmarks: vec![
            bookmark("https://new.example/", "New"),
            bookmark("https://old.example/", "Old"),
        ],
        shortcuts: BTreeMap::from([
            ("reload".to_string(), vec!["Ctrl+Shift+Y".to_string()]),
            // Actions of the keyboard navigation: link hints and the window's regions.
            (
                "show_hints_new_tab".to_string(),
                vec!["Ctrl+Alt+Shift+H".to_string()],
            ),
            (
                "focus_next_region".to_string(),
                vec!["Ctrl+Alt+Shift+R".to_string()],
            ),
        ]),
        gestures: gestures.saved(),
        vim_mode: true,
        vim_keys: BTreeMap::from([("scroll_down".to_string(), vec!["z".to_string()])]),
        ..Settings::default()
    };
    let (settings, warnings) = settings.sanitized();
    assert!(warnings.is_empty(), "{warnings:?}");
    settings
}

#[test]
fn every_listed_field_exists_in_the_settings() {
    let fields = fields_of(&Settings::default());
    for name in SETTINGS.iter().chain(THEMES) {
        assert!(fields.contains_key(*name), "{name} is not a settings field");
    }
}

#[test]
fn fields_left_out_never_sync() {
    let local = local(&customised(), &all());
    let synced: BTreeSet<&str> = local
        .iter()
        .filter(|(k, _)| matches!(k.kind, Kind::Setting | Kind::Theme))
        .map(|(k, _)| k.id.as_str())
        .collect();
    for never in [
        "privacy",
        "scam",
        "blocked_permissions",
        "ad_blocking",
        "filter_lists",
        "scriptlets",
        "remote_suggestions",
        "sponsorblock",
        "update_check",
        "auto_lock_minutes",
        "chromium",
        "replacements",
        "replaced_pieces",
        "plugin_widgets",
        "plugin_lists",
        "plugin_paused",
        "plugin_hotkeys",
        "download_dir",
        "memory_budget_mb",
        "containers",
        "workspaces",
        "onboarded",
        "sync",
    ] {
        assert!(!synced.contains(never), "{never} must not sync");
    }
    // Everything the settings hold is either listed or left out on purpose here.
    assert_eq!(synced.len(), SETTINGS.len() + THEMES.len());
}

#[test]
fn open_tabs_sync_only_once_turned_on() {
    assert!(!Choices::default().kinds().contains(&Kind::Tabs));
    let on = Choices {
        tabs: true,
        ..Choices::default()
    };
    assert!(on.kinds().contains(&Kind::Tabs));
    // Choices written before open tabs could sync keep them off.
    let earlier: Choices = serde_json::from_str(
        r#"{"bookmarks":true,"settings":true,"themes":false,"shortcuts":true}"#,
    )
    .unwrap();
    assert!(!earlier.tabs);
    assert!(!earlier.themes);
}

#[test]
fn bookmarks_are_listed_oldest_first() {
    let local = local(&customised(), &BTreeSet::from([Kind::Bookmark]));
    let urls: Vec<&str> = local.iter().map(|(k, _)| k.id.as_str()).collect();
    assert_eq!(urls, vec!["https://old.example/", "https://new.example/"]);
}

#[test]
fn applying_another_devices_records_reproduces_its_settings() {
    let theirs = customised();
    let records = projection(&local(&theirs, &all()));
    let (mine, warnings) = apply(&Settings::default(), &records, &all());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(mine.compact);
    assert_eq!(mine.address_bar, AddressBar::Top);
    assert!(mine.light);
    assert_eq!(
        without_added(&mine.bookmarks),
        theirs.bookmarks,
        "newest first"
    );
    assert_eq!(mine.shortcuts, theirs.shortcuts);
    assert_eq!(mine.gestures, theirs.gestures);
    assert!(mine.vim_mode);
    assert_eq!(mine.vim_keys, theirs.vim_keys);
    assert!(mine.shortcuts.contains_key("show_hints_new_tab"));
    assert!(mine.vim_keys.contains_key("scroll_down"));
}

#[test]
fn kinds_not_chosen_are_left_alone() {
    let theirs = customised();
    let records = projection(&local(&theirs, &all()));
    let only = BTreeSet::from([Kind::Bookmark, Kind::Device]);
    let (mine, _) = apply(&Settings::default(), &records, &only);
    assert_eq!(without_added(&mine.bookmarks), theirs.bookmarks);
    assert!(!mine.compact);
    assert!(mine.shortcuts.is_empty());
}

#[test]
fn unusable_synced_values_are_dropped_alone_with_a_warning() {
    let mut records = projection(&local(&customised(), &all()));
    let set = |records: &mut BTreeMap<Key, BTreeMap<String, Register>>, kind, id: &str, value| {
        records.insert(
            Key::new(kind, id),
            BTreeMap::from([(
                "v".to_string(),
                Register {
                    stamp: stamp(99),
                    value,
                },
            )]),
        );
    };
    set(&mut records, Kind::Setting, "compact", json!("yes"));
    set(
        &mut records,
        Kind::Setting,
        "address_bar",
        json!("floating"),
    );
    set(
        &mut records,
        Kind::Shortcut,
        "keys:no_such_action",
        json!(["Ctrl+Q"]),
    );
    records.insert(
        Key::new(Kind::Bookmark, "javascript:alert(1)"),
        BTreeMap::from([(
            "u".to_string(),
            Register {
                stamp: stamp(100),
                value: json!("javascript:alert(1)"),
            },
        )]),
    );
    let (mine, warnings) = apply(&Settings::default(), &records, &all());
    assert!(!mine.compact, "a string is not a switch");
    assert_eq!(mine.address_bar, AddressBar::default());
    assert!(mine.light, "the other values still apply");
    assert!(!mine.shortcuts.contains_key("no_such_action"));
    assert!(mine.bookmarks.iter().all(|b| b.url.starts_with("https://")));
    assert!(warnings.len() >= 3, "{warnings:?}");
}

#[test]
fn a_record_no_device_holds_any_more_is_removed() {
    let theirs = customised();
    let mut records = projection(&local(&theirs, &all()));
    records.retain(|k, _| k.id != "https://old.example/" && !k.id.starts_with("keys:"));
    let (mine, _) = apply(&theirs, &records, &all());
    let kept: Vec<(&str, &str)> = mine
        .bookmarks
        .iter()
        .map(|b| (b.url.as_str(), b.title.as_str()))
        .collect();
    assert_eq!(kept, [("https://new.example/", "New")]);
    assert!(mine.shortcuts.is_empty());
}

// Bookmark folders and filed bookmarks (ADR 0069).

const F1: &str = "f00000000000000a1";
const F2: &str = "f00000000000000a2";

fn filed() -> Settings {
    let folder = |id: &str, name: &str, parent: Option<&str>, order: &str| Folder {
        id: id.to_string(),
        name: name.to_string(),
        parent: parent.map(str::to_string),
        order: order.to_string(),
        ..Folder::default()
    };
    let mut smart = folder(F2, "Rust", None, "r");
    smart.rule = Some(Rule {
        tag: Some("rust".to_string()),
        site: None,
    });
    let mut work = folder(F1, "Work", None, "i");
    work.colour = Some("green".to_string());
    work.icon = Some("briefcase".to_string());
    work.workspace = Some("Office".to_string());
    let mut a = bookmark("https://a.test/", "A");
    a.folder = Some(F1.to_string());
    a.order = "i".to_string();
    a.colour = Some("red".to_string());
    a.icon = Some("star".to_string());
    a.tags = vec!["rust".to_string(), "docs".to_string()];
    a.note = "Read first".to_string();
    a.favourite = true;
    a.workspace = Some("Office".to_string());
    let mut b = bookmark("https://b.test/", "B");
    b.order = "m".to_string();
    Settings {
        bookmarks: vec![a, b],
        bookmark_folders: vec![work, smart],
        ..Settings::default()
    }
}

#[test]
fn folders_and_filed_bookmarks_reach_another_device_whole() {
    let settings = filed();
    let local = local(&settings, &all());
    let (applied, warnings) = apply(&Settings::default(), &projection(&local), &all());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(applied.bookmark_folders, settings.bookmark_folders);
    // Everything but when each was added here, which the other device takes from the
    // record's stamp.
    let strip = |list: &[Bookmark]| {
        let mut list = list.to_vec();
        list.iter_mut().for_each(|b| b.added = 0);
        list.sort_by(|x, y| x.url.cmp(&y.url));
        list
    };
    assert_eq!(strip(&applied.bookmarks), strip(&settings.bookmarks));
    assert!(applied.bookmarks.iter().all(|b| b.added > 0));
}

#[test]
fn a_bookmark_nobody_filed_writes_only_what_builds_before_folders_wrote() {
    let settings = Settings {
        bookmarks: vec![bookmark("https://a.test/", "A")],
        ..Settings::default()
    };
    let local = local(&settings, &all());
    let (_, fields) = local
        .iter()
        .find(|(k, _)| k.kind == Kind::Bookmark)
        .unwrap();
    assert_eq!(
        fields.keys().map(String::as_str).collect::<Vec<_>>(),
        ["favicon", "title", "u"]
    );
}

#[test]
fn folder_records_are_never_taken_for_bookmarks_by_any_build() {
    // Builds before folders read a bookmark from a record with `u`, keyed by an address.
    let local = local(&filed(), &all());
    for (key, fields) in local.iter().filter(|(k, _)| k.kind == Kind::Bookmark) {
        if key.id.starts_with(FOLDER) {
            assert!(!fields.contains_key("u"), "{key:?}");
            assert!(!key.id.starts_with("http"));
        } else {
            assert!(fields.contains_key("u"));
        }
    }
    // Folders come first, so a folder exists before the bookmarks moved into it.
    let first = local
        .iter()
        .position(|(k, _)| k.kind == Kind::Bookmark)
        .unwrap();
    assert!(local[first].0.id.starts_with(FOLDER));
}

#[test]
fn collapsed_folders_and_when_bookmarks_were_added_stay_on_this_device() {
    let mut settings = filed();
    settings.bookmark_folders[0].collapsed = true;
    settings.bookmarks[0].added = 42;
    let local = local(&settings, &all());
    let mut here = filed();
    here.bookmark_folders[0].collapsed = false;
    here.bookmarks[0].added = 7;
    let (applied, _) = apply(&here, &projection(&local), &all());
    assert!(!applied.bookmark_folders[0].collapsed);
    let a = applied
        .bookmarks
        .iter()
        .find(|b| b.url == "https://a.test/")
        .unwrap();
    assert_eq!(a.added, 7);
}

#[test]
fn folders_two_devices_moved_into_each_other_become_one_tree() {
    let mut settings = filed();
    settings.bookmark_folders[1].rule = None;
    let mut local = local(&settings, &all());
    // The merge kept both moves: 1 inside 2 and 2 inside 1.
    for (key, fields) in local.iter_mut() {
        if key.id == format!("{FOLDER}{F1}") {
            fields.insert("parent".to_string(), json!(F2));
        } else if key.id == format!("{FOLDER}{F2}") {
            fields.insert("parent".to_string(), json!(F1));
        }
    }
    let (applied, warnings) = apply(&Settings::default(), &projection(&local), &all());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let parent = |id: &str| {
        applied
            .bookmark_folders
            .iter()
            .find(|f| f.id == id)
            .unwrap()
            .parent
            .clone()
    };
    assert_eq!(parent(F1), None);
    assert_eq!(parent(F2).as_deref(), Some(F1));
}

#[test]
fn a_bookmark_in_a_folder_another_device_deleted_lands_at_the_top() {
    let settings = filed();
    let local: Local = local(&settings, &all())
        .into_iter()
        .filter(|(k, _)| k.id != format!("{FOLDER}{F1}"))
        .collect();
    let (applied, _) = apply(&Settings::default(), &projection(&local), &all());
    let a = applied
        .bookmarks
        .iter()
        .find(|b| b.url == "https://a.test/")
        .unwrap();
    assert_eq!(a.folder, None);
}

#[test]
fn hostile_folder_and_bookmark_fields_from_another_device_are_cleaned() {
    let mut local = local(&filed(), &all());
    for (key, fields) in local.iter_mut() {
        if key.id == "https://a.test/" {
            fields.insert("icon".to_string(), json!("javascript:alert(1)"));
            fields.insert("colour".to_string(), json!("#ff0000"));
            fields.insert("tags".to_string(), json!(["ok", 5, "a,b", "x".repeat(99)]));
            fields.insert("fav".to_string(), json!("yes"));
        }
    }
    local.push((
        Key::new(Kind::Bookmark, format!("{FOLDER}../../x")),
        BTreeMap::from([
            ("f".to_string(), json!(true)),
            ("name".to_string(), json!("Bad")),
        ]),
    ));
    local.push((
        Key::new(Kind::Bookmark, format!("{FOLDER}f00000000000000a3")),
        BTreeMap::from([
            ("f".to_string(), json!(true)),
            ("name".to_string(), json!("Odd rule")),
            ("rule".to_string(), json!({"tag": 3, "evil": true})),
        ]),
    ));
    let (applied, _) = apply(&Settings::default(), &projection(&local), &all());
    let a = applied
        .bookmarks
        .iter()
        .find(|b| b.url == "https://a.test/")
        .unwrap();
    assert_eq!((a.icon.as_deref(), a.colour.as_deref()), (None, None));
    assert_eq!(a.tags, ["ok"]);
    assert!(!a.favourite);
    assert!(!applied.bookmark_folders.iter().any(|f| f.name == "Bad"));
    let odd = applied
        .bookmark_folders
        .iter()
        .find(|f| f.name == "Odd rule")
        .unwrap();
    assert_eq!(odd.rule, None);
}
