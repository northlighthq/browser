use super::*;
use plugins::install::records::Source;
use std::collections::{BTreeMap, BTreeSet};

/// A fresh profile directory, removed on drop.
struct Profile(PathBuf);

impl Profile {
    fn new(name: &str) -> Profile {
        let path = std::env::temp_dir().join(format!("installed-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Profile(path)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn record(id: &str) -> Record {
    Record {
        id: id.to_string(),
        version: "1.0.0".to_string(),
        key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a".to_string(),
        package_sha256: "a".repeat(64),
        source: Source::FILE,
        installed: 1,
        updated: 1,
        enabled: true,
        auto_update: false,
        grants: BTreeSet::new(),
        event_switches: BTreeMap::new(),
        previous: None,
        containers: Default::default(),
    }
}

#[test]
fn nothing_installed_reads_as_no_records() {
    let profile = Profile::new("empty");
    let (bytes, read) = Store::of_profile(&profile.0).read_records().unwrap();
    assert!(bytes.is_empty());
    assert!(read.installed.is_empty() && read.refused.is_empty());
}

#[test]
fn records_and_packages_are_written_private_and_read_back() {
    use std::os::unix::fs::PermissionsExt;
    let profile = Profile::new("roundtrip");
    let store = Store::of_profile(&profile.0);
    let a = record("org.example.a");
    let written = store.write_records(&[&a]).unwrap();
    let (bytes, read) = store.read_records().unwrap();
    assert_eq!(bytes, written);
    assert_eq!(read.installed[0].record, a);
    store
        .write_package("org.example.a", "1.0.0", b"package")
        .unwrap();
    assert_eq!(
        store.read_package("org.example.a", "1.0.0").unwrap(),
        b"package"
    );
    for path in [
        store.root().join(RECORDS),
        store.package_file("org.example.a", "1.0.0").unwrap(),
    ] {
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", path.display());
    }
    let mode = fs::metadata(store.root().join("org.example.a"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn ids_and_versions_cannot_leave_the_plugins_directory() {
    let profile = Profile::new("names");
    let store = Store::of_profile(&profile.0);
    for id in [
        "..",
        "../x",
        "a/b",
        "org.example/../../x",
        "",
        "Org.Example",
    ] {
        assert!(store.package_file(id, "1.0.0").is_err(), "{id}");
        assert!(store.remove_plugin(id).is_err(), "{id}");
    }
    for version in ["", "../1.0.0", "1.0.0/x", ".hidden", "1.0.0\0"] {
        assert!(
            store.package_file("org.example.a", version).is_err(),
            "{version:?}"
        );
    }
}

#[test]
fn marketplaces_are_written_private_and_read_back_and_never_through_a_link() {
    use plugins::install::marketplaces::{List, Marketplace};
    use std::os::unix::fs::{PermissionsExt, symlink};
    let profile = Profile::new("marketplaces");
    let store = Store::of_profile(&profile.0);
    assert_eq!(store.read_marketplaces().unwrap(), List::default());
    let mut list = List::default();
    list.add(Marketplace {
        url: "https://plugins.example.org/".to_string(),
        key: signing(1).public_key(),
        name: "Example plugins".to_string(),
        last: package::index::Accepted {
            serial: 2,
            sha256: [7; 32],
        },
    })
    .unwrap();
    store.write_marketplaces(&list).unwrap();
    assert_eq!(store.read_marketplaces().unwrap(), list);
    let mode = fs::metadata(store.root().join(MARKETPLACES))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");
    // A file that does not validate is an error, not an empty list.
    fs::write(store.root().join(MARKETPLACES), b"{\"format\": 2}").unwrap();
    assert!(store.read_marketplaces().is_err());
    // A file that is a link is not followed.
    fs::remove_file(store.root().join(MARKETPLACES)).unwrap();
    let elsewhere = profile.0.join("elsewhere.json");
    fs::write(&elsewhere, serialize_list(&list)).unwrap();
    symlink(&elsewhere, store.root().join(MARKETPLACES)).unwrap();
    assert!(store.read_marketplaces().is_err());
}

fn serialize_list(list: &plugins::install::marketplaces::List) -> Vec<u8> {
    plugins::install::marketplaces::serialize(list).unwrap()
}

#[test]
fn symbolic_links_are_not_followed() {
    use std::os::unix::fs::symlink;
    let profile = Profile::new("links");
    let store = Store::of_profile(&profile.0);
    let elsewhere = profile.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("1.0.0.package"), b"planted").unwrap();
    fs::create_dir_all(store.root()).unwrap();
    // A plugin directory that is a link.
    symlink(&elsewhere, store.root().join("org.example.a")).unwrap();
    assert!(store.read_package("org.example.a", "1.0.0").is_err());
    assert!(store.write_package("org.example.a", "1.0.0", b"x").is_err());
    // Removing the plugin removes the link, not what it points to.
    store.remove_plugin("org.example.a").unwrap();
    assert!(elsewhere.join("1.0.0.package").exists());
    // A package file that is a link.
    fs::create_dir_all(store.root().join("org.example.b")).unwrap();
    symlink(
        elsewhere.join("1.0.0.package"),
        store.package_file("org.example.b", "1.0.0").unwrap(),
    )
    .unwrap();
    assert!(store.read_package("org.example.b", "1.0.0").is_err());
    // Install records that are a link.
    symlink(elsewhere.join("1.0.0.package"), store.root().join(RECORDS)).unwrap();
    assert!(store.read_records().is_err());
}

#[test]
fn a_plugins_directory_that_is_a_link_is_refused() {
    use std::os::unix::fs::symlink;
    let profile = Profile::new("rootlink");
    let elsewhere = profile.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    symlink(&elsewhere, profile.0.join(DIR)).unwrap();
    let store = Store::of_profile(&profile.0);
    assert!(store.read_records().is_err());
    assert!(store.write_records(&[]).is_err());
}

#[test]
fn tombstones_and_the_sealed_copy_are_never_reached_through_a_link() {
    use std::os::unix::fs::symlink;
    let profile = Profile::new("tomblink");
    let store = Store::of_profile(&profile.0);
    let elsewhere = profile.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join(REVOKED), b"planted").unwrap();
    fs::write(elsewhere.join(SEALED_RECORDS), b"planted").unwrap();
    fs::create_dir_all(store.root()).unwrap();
    // A plugin directory that is a link: nothing is read, written or removed there.
    symlink(&elsewhere, store.root().join("org.example.a")).unwrap();
    assert!(store.read_revoked("org.example.a").is_err());
    assert!(store.write_revoked("org.example.a", Some(b"x")).is_err());
    assert!(store.write_revoked("org.example.a", None).is_err());
    assert_eq!(fs::read(elsewhere.join(REVOKED)).unwrap(), b"planted");
    // A copy that is a link is not read.
    symlink(
        elsewhere.join(SEALED_RECORDS),
        store.root().join(SEALED_RECORDS),
    )
    .unwrap();
    assert!(store.read_sealed_records().is_err());
    // A plugins directory that is a link: nothing either.
    let other = Profile::new("tombrootlink");
    symlink(&elsewhere, other.0.join(DIR)).unwrap();
    let store = Store::of_profile(&other.0);
    assert!(store.write_revoked("org.example.a", None).is_err());
    assert!(store.read_sealed_records().is_err());
    assert!(store.write_sealed_records(b"x").is_err());
    assert_eq!(
        fs::read(elsewhere.join(SEALED_RECORDS)).unwrap(),
        b"planted"
    );
}

#[test]
fn oversized_files_are_refused() {
    let profile = Profile::new("sizes");
    let store = Store::of_profile(&profile.0);
    fs::create_dir_all(store.root().join("org.example.a")).unwrap();
    let big = store.package_file("org.example.a", "1.0.0").unwrap();
    File::create(&big)
        .unwrap()
        .set_len(MAX_PACKAGE as u64 + 1)
        .unwrap();
    assert!(store.read_package("org.example.a", "1.0.0").is_err());
    assert!(read_chosen(&big).is_err());
    File::create(&big)
        .unwrap()
        .set_len(MAX_PACKAGE as u64)
        .unwrap();
    assert_eq!(read_chosen(&big).unwrap().len(), MAX_PACKAGE);
    // A directory or a device is not a package.
    assert!(read_chosen(&profile.0).is_err());
    assert!(read_chosen(Path::new("/dev/zero")).is_err());
}

#[test]
fn uninstalling_deletes_the_plugins_directory() {
    let profile = Profile::new("remove");
    let store = Store::of_profile(&profile.0);
    store.write_package("org.example.a", "1.0.0", b"x").unwrap();
    fs::write(store.grants_file("org.example.a").unwrap(), b"sealed").unwrap();
    store.remove_plugin("org.example.a").unwrap();
    assert!(!store.root().join("org.example.a").exists());
    // Again: nothing left is no error.
    store.remove_plugin("org.example.a").unwrap();
}

// ---------------------------------------------------------------------------
// Loading and candidates
// ---------------------------------------------------------------------------

fn signing(n: u8) -> package::key::SigningKey {
    package::key::SigningKey::from_seed(&[n; 32])
}

fn manifest_json(id: &str, version: &str) -> serde_json::Value {
    serde_json::json!({
        "manifest_version": 1,
        "id": id,
        "name": "Tab counter",
        "version": version,
        "api": 1,
        "description": "Counts tabs.",
        "publisher": { "name": "Example Org" },
        "icon": "icon.png",
        "logic": { "module": "logic.wasm" },
        "capabilities": { "optional": ["tabs.read"] },
        "events": [{ "kind": "tab.created", "wake": true }]
    })
}

fn theme_json(id: &str, theme: &str) -> serde_json::Value {
    serde_json::json!({
        "manifest_version": 1,
        "id": id,
        "name": "Dusk",
        "version": "1.0.0",
        "api": 1,
        "description": "A dark theme.",
        "publisher": { "name": "Example Org" },
        "icon": "icon.png",
        "contributes": { "themes": [{ "id": "dusk", "file": "themes/dusk.json" }] },
        "_theme": theme
    })
}

fn signed(value: &serde_json::Value, key: &package::key::SigningKey) -> Vec<u8> {
    let mut value = value.clone();
    let theme = value
        .as_object_mut()
        .unwrap()
        .remove("_theme")
        .map(|t| t.as_str().unwrap().to_string());
    let manifest = serde_json::to_vec(&value).unwrap();
    let mut files: Vec<(&str, &[u8])> = vec![("plugin.json", &manifest), ("icon.png", b"PNG")];
    if value.get("logic").is_some() {
        files.push(("logic.wasm", b"\0asm\x01\0\0\0"));
    }
    if let Some(theme) = &theme {
        files.push(("themes/dusk.json", theme.as_bytes()));
    }
    let unsigned = package::container::write(&files).unwrap();
    package::container::sign(&unsigned, key).unwrap()
}

/// Installs `bytes` the way the browser does: package kept, record written.
fn install(store: &Store, bytes: &[u8], key: &package::key::SigningKey) -> Record {
    let found = candidate_of(bytes.to_vec(), Kind::Update, &|_| Vec::new(), &|_| None).unwrap();
    let version = found.manifest.version.to_string();
    store
        .write_package(&found.manifest.id, &version, bytes)
        .unwrap();
    let record = Record {
        id: found.manifest.id.clone(),
        version,
        key: key.public_key().to_hex(),
        package_sha256: found.sha256.clone(),
        ..record("org.example.a")
    };
    store.write_records(&[&record]).unwrap();
    record
}

use plugins::install::update::Kind;

#[test]
fn an_installed_package_loads_with_its_logic_and_a_changed_one_is_disabled_with_the_reason() {
    let profile = Profile::new("load");
    let store = Store::of_profile(&profile.0);
    let key = signing(1);
    let bytes = signed(&manifest_json("org.example.a", "1.0.0"), &key);
    install(&store, &bytes, &key);
    let loaded = load(&store);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let entry = &loaded.entries[0];
    assert_eq!(entry.state, State::On);
    let spec = entry.spec.as_ref().expect("it has logic");
    assert_eq!(&spec.module[..], b"\0asm\x01\0\0\0");
    assert_eq!(spec.id, "org.example.a");

    // One byte of the kept package changed: disabled, saying why, and nothing runs.
    let file = store.package_file("org.example.a", "1.0.0").unwrap();
    let mut changed = bytes.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    fs::write(&file, &changed).unwrap();
    let loaded = load(&store);
    let entry = &loaded.entries[0];
    assert!(entry.spec.is_none() && entry.manifest.is_none());
    match &entry.state {
        State::Disabled(why) => assert!(why.contains("changed outside the browser"), "{why}"),
        other => panic!("{other:?}"),
    }

    // The package removed: disabled as well.
    fs::remove_file(&file).unwrap();
    assert!(matches!(load(&store).entries[0].state, State::Disabled(_)));
}

#[test]
fn a_consistent_record_for_a_package_of_another_key_is_disabled() {
    let profile = Profile::new("otherkey");
    let store = Store::of_profile(&profile.0);
    let bytes = signed(&manifest_json("org.example.a", "1.0.0"), &signing(2));
    let mut record = install(&store, &bytes, &signing(2));
    // The record pins key 1, the package is signed by key 2, the digest matches.
    record.key = signing(1).public_key().to_hex();
    store.write_records(&[&record]).unwrap();
    assert!(matches!(load(&store).entries[0].state, State::Disabled(_)));
}

#[test]
fn a_turned_off_plugin_is_read_but_off() {
    let profile = Profile::new("off");
    let store = Store::of_profile(&profile.0);
    let bytes = signed(&manifest_json("org.example.a", "1.0.0"), &signing(1));
    let mut record = install(&store, &bytes, &signing(1));
    record.enabled = false;
    store.write_records(&[&record]).unwrap();
    assert_eq!(load(&store).entries[0].state, State::Off);
}

#[test]
fn unreadable_records_load_nothing_and_say_why() {
    let profile = Profile::new("badrecords");
    let store = Store::of_profile(&profile.0);
    store.prepare(None).unwrap();
    fs::write(store.root().join(RECORDS), b"[]").unwrap();
    let loaded = load(&store);
    assert!(loaded.entries.is_empty());
    assert!(loaded.problems[0].contains("no installed plugin is loaded"));
}

#[test]
fn a_theme_package_gets_the_theme_card_and_its_themes_must_be_its_own() {
    let theme = r#"{"schema": 1, "id": "org.example.dusk.night", "name": "Night", "dark": {}}"#;
    let bytes = signed(&theme_json("org.example.dusk", theme), &signing(1));
    let found = candidate_of(bytes, Kind::Update, &|_| Vec::new(), &|_| None).unwrap();
    assert_eq!(
        found.card.kind,
        plugins::consent::card::InstallCardKind::Theme
    );
    assert!(found.spec.is_none());
    assert_eq!(found.themes[0].id, "org.example.dusk.night");
    // A theme that claims another plugin's id, or a built-in one's, is refused.
    for id in ["org.example.other", "org.example.duskx", "builtin.ember"] {
        let theme = format!(r#"{{"schema": 1, "id": "{id}", "name": "Night", "dark": {{}}}}"#);
        let bytes = signed(&theme_json("org.example.dusk", &theme), &signing(1));
        assert!(
            candidate_of(bytes, Kind::Update, &|_| Vec::new(), &|_| None).is_err(),
            "{id}"
        );
    }
    // A theme file the theme crate refuses refuses the package.
    let bytes = signed(&theme_json("org.example.dusk", "{}"), &signing(1));
    assert!(candidate_of(bytes, Kind::Update, &|_| Vec::new(), &|_| None).is_err());
}

#[test]
fn theme_ids_belong_to_their_plugin() {
    assert!(check_theme_id("org.example.a", "org.example.a").is_ok());
    assert!(check_theme_id("org.example.a", "org.example.a.night").is_ok());
    for theme in [
        "org.example.ab",
        "org.example",
        "org.example.b.night",
        "builtin.ember",
    ] {
        assert!(check_theme_id("org.example.a", theme).is_err(), "{theme}");
    }
}

#[test]
fn an_update_from_a_file_must_come_from_the_pinned_key_and_be_newer() {
    let current = |pinned: &package::key::SigningKey| {
        let value = manifest_json("org.example.a", "1.0.0");
        let manifest = package::manifest::parse(
            &serde_json::to_vec(&value).unwrap(),
            &crate::ui::manifests::BrowserVocabulary,
        )
        .unwrap();
        Current {
            manifest,
            pinned: pinned.public_key(),
            grants: Default::default(),
        }
    };
    let newer = signed(&manifest_json("org.example.a", "1.1.0"), &signing(1));
    let found = candidate_of(newer.clone(), Kind::Update, &|_| Vec::new(), &|_| {
        Some(current(&signing(1)))
    })
    .unwrap();
    assert!(found.update.expect("an update").diff.is_empty());
    // Signed by another key: refused, whatever the manifest says.
    let foreign = signed(&manifest_json("org.example.a", "1.1.0"), &signing(2));
    assert!(
        candidate_of(foreign, Kind::Update, &|_| Vec::new(), &|_| Some(current(
            &signing(1)
        )))
        .is_err()
    );
    // The same version again is no update.
    let same = signed(&manifest_json("org.example.a", "1.0.0"), &signing(1));
    assert!(
        candidate_of(same, Kind::Update, &|_| Vec::new(), &|_| Some(current(
            &signing(1)
        )))
        .is_err()
    );
}

#[test]
fn rolling_back_reads_the_kept_package_only_when_it_is_unchanged() {
    let profile = Profile::new("rollback");
    let store = Store::of_profile(&profile.0);
    let key = signing(1);
    let old = signed(&manifest_json("org.example.a", "1.0.0"), &key);
    let mut record = install(&store, &old, &key);
    let new = signed(&manifest_json("org.example.a", "1.1.0"), &key);
    store.write_package("org.example.a", "1.1.0", &new).unwrap();
    record.previous = Some(plugins::install::records::Previous {
        version: "1.0.0".to_string(),
        package_sha256: record.package_sha256.clone(),
    });
    record.version = "1.1.0".to_string();
    record.package_sha256 = plugins::install::records::hex(&plugins::install::seal::sha256(&new));
    store.write_records(&[&record]).unwrap();
    let loaded = load(&store);
    let entry = &loaded.entries[0];
    let now = Current {
        manifest: entry.manifest.clone().unwrap(),
        pinned: key.public_key(),
        grants: Default::default(),
    };
    let back = rollback(&store, &entry.installed.record, now.clone()).unwrap();
    assert_eq!(back.manifest.version.to_string(), "1.0.0");
    // The kept package changed: no rollback.
    let mut changed = old.clone();
    changed[0] ^= 1;
    store
        .write_package("org.example.a", "1.0.0", &changed)
        .unwrap();
    assert!(rollback(&store, &entry.installed.record, now).is_err());
}

#[test]
fn packages_no_record_names_are_deleted() {
    let profile = Profile::new("prune");
    let store = Store::of_profile(&profile.0);
    for version in ["1.0.0", "1.1.0", "1.2.0"] {
        store.write_package("org.example.a", version, b"x").unwrap();
    }
    store
        .prune_packages("org.example.a", &["1.1.0", "1.2.0"])
        .unwrap();
    assert!(
        !store
            .package_file("org.example.a", "1.0.0")
            .unwrap()
            .exists()
    );
    assert!(
        store
            .package_file("org.example.a", "1.1.0")
            .unwrap()
            .exists()
    );
    assert!(
        store
            .package_file("org.example.a", "1.2.0")
            .unwrap()
            .exists()
    );
}
