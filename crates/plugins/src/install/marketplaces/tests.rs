use super::*;
use package::key::SigningKey;
use serde_json::json;

fn key(n: u8) -> PublicKey {
    SigningKey::from_seed(&[n; 32]).public_key()
}

const URL: &str = "https://raw.githubusercontent.com/example/plugins/HEAD/";

fn file() -> Value {
    json!({
        "format": 1,
        "marketplaces": [{
            "url": URL,
            "key": key(1).to_hex(),
            "name": "Example plugins",
            "serial": 3,
            "index_sha256": "ab".repeat(32)
        }],
        "official": { "serial": 12, "index_sha256": "cd".repeat(32) }
    })
}

fn parse_value(value: &Value) -> Result<List, String> {
    parse(&serde_json::to_vec(value).unwrap())
}

fn example() -> Marketplace {
    Marketplace {
        url: URL.to_string(),
        key: key(1),
        name: "Example plugins".to_string(),
        last: Accepted {
            serial: 3,
            sha256: [0xab; 32],
        },
    }
}

#[test]
fn reads_a_hand_written_list() {
    let list = parse_value(&file()).unwrap();
    assert_eq!(list.added, vec![example()]);
    assert_eq!(
        list.official,
        Some(Accepted {
            serial: 12,
            sha256: [0xcd; 32]
        })
    );
    assert_eq!(list.pinned(URL), Some(key(1)));
    assert_eq!(list.last(URL), Some(example().last));
    assert_eq!(list.last(OFFICIAL_URL), list.official);
    assert_eq!(parse(&serialize(&list).unwrap()).unwrap(), list);
}

#[test]
fn an_empty_list_has_no_official_state() {
    let list = parse(br#"{"format":1,"marketplaces":[],"official":null}"#).unwrap();
    assert_eq!(list, List::default());
    assert_eq!(parse(&serialize(&list).unwrap()).unwrap(), list);
}

#[test]
fn refuses_a_file_that_is_not_what_the_browser_writes() {
    let mut cases = Vec::new();
    let mut unknown = file();
    unknown["mirrors"] = json!([]);
    cases.push(unknown);
    let mut unknown_inner = file();
    unknown_inner["marketplaces"][0]["trusted"] = json!(true);
    cases.push(unknown_inner);
    let mut other_format = file();
    other_format["format"] = json!(2);
    cases.push(other_format);
    for field in ["url", "key", "name", "serial", "index_sha256"] {
        let mut missing = file();
        missing["marketplaces"][0]
            .as_object_mut()
            .unwrap()
            .remove(field);
        cases.push(missing);
    }
    for (field, bad) in [
        ("url", json!("http://example.org/")),
        ("url", json!("https://github.com/example/plugins")),
        ("url", json!("https://example.org/plugins")),
        ("key", json!(key(1).to_hex().to_uppercase())),
        ("key", json!("00".repeat(32))),
        ("name", json!("")),
        ("name", json!("right\u{202e}left")),
        ("name", json!("x".repeat(49))),
        ("serial", json!(0)),
        ("serial", json!(MAX_SERIAL + 1)),
        ("index_sha256", json!("AB".repeat(32))),
    ] {
        let mut value = file();
        value["marketplaces"][0][field] = bad;
        cases.push(value);
    }
    let mut repeated = file();
    let first = repeated["marketplaces"][0].clone();
    repeated["marketplaces"] = json!([first.clone(), first]);
    cases.push(repeated);
    let mut official_listed = file();
    official_listed["marketplaces"][0]["url"] = json!(OFFICIAL_URL);
    cases.push(official_listed);
    let mut as_array = file();
    as_array["marketplaces"] = json!([[URL, key(1).to_hex(), "Example", 3, "ab".repeat(32)]]);
    cases.push(as_array);
    let mut official_array = file();
    official_array["official"] = json!([12, "cd".repeat(32)]);
    cases.push(official_array);
    for value in cases {
        assert!(parse_value(&value).is_err(), "accepted {value}");
    }
    assert!(parse(b"[]").is_err());
    assert!(parse(&vec![b' '; MAX_FILE + 1]).is_err());
}

#[test]
fn bounds_the_number_of_marketplaces() {
    let mut list = List::default();
    for i in 0..MAX_MARKETPLACES {
        let mut m = example();
        m.url = format!("https://m{i}.example.org/");
        list.add(m).unwrap();
    }
    let mut one_more = example();
    one_more.url = "https://more.example.org/".to_string();
    assert!(list.add(one_more).is_err());
    let mut value = file();
    value["marketplaces"] = json!(
        (0..=MAX_MARKETPLACES)
            .map(|i| {
                let mut m = file()["marketplaces"][0].clone();
                m["url"] = json!(format!("https://m{i}.example.org/"));
                m
            })
            .collect::<Vec<_>>()
    );
    assert!(parse_value(&value).is_err());
}

#[test]
fn adds_and_removes_marketplaces_by_url() {
    let mut list = List::default();
    list.add(example()).unwrap();
    assert!(list.add(example()).unwrap_err().contains("listed already"));
    let mut official = example();
    official.url = OFFICIAL_URL.to_string();
    assert!(list.add(official).unwrap_err().contains("always listed"));
    assert!(list.remove(URL));
    assert!(!list.remove(URL));
    assert_eq!(list.pinned(URL), None);
}

#[test]
fn records_what_was_accepted_only_for_listed_marketplaces() {
    let mut list = List::default();
    list.add(example()).unwrap();
    let newer = Accepted {
        serial: 4,
        sha256: [1; 32],
    };
    list.accepted(URL, "Renamed plugins", newer);
    assert_eq!(list.get(URL).unwrap().last, newer);
    assert_eq!(list.get(URL).unwrap().name, "Renamed plugins");
    list.accepted("https://gone.example.org/", "Gone", newer);
    assert_eq!(list.added.len(), 1);
    list.accepted(OFFICIAL_URL, "Official", newer);
    assert_eq!(list.official, Some(newer));
}

#[test]
fn the_official_key_is_a_valid_key_when_set() {
    // Without a published key the official marketplace has none to pin.
    assert_eq!(official_key().is_some(), OFFICIAL_KEY.is_some());
    assert_eq!(List::default().pinned(OFFICIAL_URL), official_key());
}

fn entry(size: u64, sha256: [u8; 32]) -> Entry {
    let mut index = package::index::parse(
        &serde_json::to_vec(&json!({
            "format": 1, "name": "Example plugins", "key": key(1).to_hex(), "serial": 1,
            "generated": "2026-12-03T10:00:00Z", "expires": "2027-03-03T10:00:00Z",
            "plugins": [{
                "id": "org.example.weather", "name": "Weather", "description": "Weather.",
                "publisher": "Example Org", "key": key(2).to_hex(), "version": "1.2.0",
                "sha256": hex(&sha256), "size": size
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    index.plugins.remove(0)
}

#[test]
fn a_download_must_be_exactly_the_listed_package() {
    let bytes = b"a package".to_vec();
    let listed = entry(bytes.len() as u64, super::super::seal::sha256(&bytes));
    assert_eq!(check_download(&listed, &bytes), Ok(()));
    let mut changed = bytes.clone();
    changed[0] ^= 1;
    assert!(
        check_download(&listed, &changed)
            .unwrap_err()
            .contains("SHA-256")
    );
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(
        check_download(&listed, &longer)
            .unwrap_err()
            .contains("bytes")
    );
    assert!(check_download(&listed, &bytes[1..]).is_err());
}

#[test]
fn a_verified_package_must_be_the_listed_plugin_version_and_publisher() {
    let listed = entry(1, [0; 32]);
    let version = Version::parse("1.2.0").unwrap();
    assert_eq!(
        check_package(&listed, "org.example.weather", &version, &key(2)),
        Ok(())
    );
    assert!(check_package(&listed, "org.example.other", &version, &key(2)).is_err());
    let older = Version::parse("1.1.0").unwrap();
    assert!(check_package(&listed, "org.example.weather", &older, &key(2)).is_err());
    let e = check_package(&listed, "org.example.weather", &version, &key(3)).unwrap_err();
    assert!(e.contains("signed by"), "{e}");
}

fn index_with(packages: Option<&str>, plugins: usize) -> Index {
    let mut value = json!({
        "format": 1, "name": "Example plugins", "key": key(1).to_hex(), "serial": 1,
        "generated": "2026-12-03T10:00:00Z", "expires": "2027-03-03T10:00:00Z",
        "plugins": (0..plugins).map(|n| json!({
            "id": format!("org.example.p{n}"), "name": "Weather", "description": "Weather.",
            "publisher": "Example Org", "key": key(2).to_hex(), "version": "1.2.0",
            "sha256": "ab".repeat(32), "size": 1
        })).collect::<Vec<_>>()
    });
    if let Some(packages) = packages {
        value["format"] = json!(2);
        value["packages"] = json!(packages);
    }
    package::index::parse(&serde_json::to_vec(&value).unwrap()).unwrap()
}

#[test]
fn packages_in_github_releases_need_a_github_repositorys_base() {
    let elsewhere = "https://plugins.example.org/market/";
    let releases = index_with(Some("github-releases"), 2);
    assert_eq!(check_locations(&releases, URL), Ok(()));
    let refused = check_locations(&releases, elsewhere).unwrap_err();
    assert!(refused.contains("not a GitHub repository"), "{refused}");
    // Packages in the tree live under any base, in both formats.
    assert_eq!(
        check_locations(&index_with(Some("tree"), 2), elsewhere),
        Ok(())
    );
    assert_eq!(check_locations(&index_with(None, 2), elsewhere), Ok(()));
    // An index that lists nothing has no address to check.
    assert_eq!(
        check_locations(&index_with(Some("github-releases"), 0), elsewhere),
        Ok(())
    );
    // The address is derived from the base the user added and the entry, never read.
    let entry = &releases.plugins[0];
    assert_eq!(
        releases.package_url(URL, entry).unwrap(),
        "https://github.com/example/plugins/releases/download/org.example.p0-1.2.0/org.example.p0-1.2.0.nlplugin"
    );
}

#[test]
fn package_redirects_go_only_to_https_addresses_at_most_five_times() {
    let from = "https://github.com/example/plugins/releases/download/t-1.0.0/t-1.0.0.nlplugin";
    let asset = "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sig=SECRET";
    assert_eq!(
        package_redirect(from, Some(asset), 0),
        Ok(asset.to_string())
    );
    // The fifth redirect is followed, a sixth is not.
    assert_eq!(
        package_redirect(asset, Some(asset), 4),
        Ok(asset.to_string())
    );
    let too_many = package_redirect(asset, Some(asset), 5).unwrap_err();
    assert!(too_many.contains("more than 5"), "{too_many}");
    for (location, why) in [
        (None, "without a Location"),
        (Some("/elsewhere/t.nlplugin"), "relative"),
        (Some("//release-assets.githubusercontent.com/x"), "relative"),
        (
            Some("http://release-assets.githubusercontent.com/x?sig=SECRET"),
            "not HTTPS",
        ),
        (
            Some("ftp://release-assets.githubusercontent.com/x"),
            "relative or non-HTTPS",
        ),
        (
            Some("https://user@release-assets.githubusercontent.com/x"),
            "user name",
        ),
        (Some("https:///x"), "without a host"),
        (
            Some("https://release-assets.githubusercontent.com/a b"),
            "printable ASCII",
        ),
    ] {
        let refused = package_redirect(from, location, 0).unwrap_err();
        assert!(refused.contains(why), "{location:?}: {refused}");
        // Only the scheme, host and port are named: never a path or a signed query.
        assert!(
            !refused.contains("SECRET") && !refused.contains("/releases/"),
            "{refused}"
        );
        assert!(refused.contains("https://github.com"), "{refused}");
    }
    // Never http, even from an http address.
    let local = "http://127.0.0.1:8080/packages/t.nlplugin";
    assert!(package_redirect(local, Some("http://127.0.0.1:8080/moved"), 0).is_err());
}
