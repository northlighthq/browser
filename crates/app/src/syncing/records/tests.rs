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
    assert_eq!(mine.bookmarks, theirs.bookmarks, "newest first");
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
    assert_eq!(mine.bookmarks, theirs.bookmarks);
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
