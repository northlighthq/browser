use super::*;
use serde_json::json;

const KEY: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const DIGEST: &str = "0000000000000000000000000000000000000000000000000000000000000001";

fn record(id: &str) -> Value {
    json!({
        "id": id,
        "version": "1.2.0",
        "key": KEY,
        "package_sha256": DIGEST,
        "source": { "file": true },
        "installed": 1_000,
        "updated": 2_000,
        "enabled": true,
        "auto_update": false,
        "grants": ["tabs.read", "net:api.example.org"],
        "event_switches": { "tab.created": false },
        "previous": null
    })
}

fn file(records: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({ "format": 1, "plugins": records })).unwrap()
}

#[test]
fn a_valid_file_round_trips() {
    let read = parse(&file(vec![
        record("org.example.a"),
        record("org.example.b"),
    ]))
    .unwrap();
    assert!(read.refused.is_empty(), "{:?}", read.refused);
    assert_eq!(read.installed.len(), 2);
    let a = &read.installed[0];
    assert_eq!(a.grants, BTreeSet::from([Capability::TabsRead]));
    assert_eq!(a.net_hosts, BTreeSet::from(["api.example.org".to_string()]));
    assert_eq!(a.switches, BTreeMap::from([(EventKind::TabCreated, false)]));
    let records: Vec<&Record> = read.installed.iter().map(|i| &i.record).collect();
    let again = parse(&serialize(&records).unwrap()).unwrap();
    assert_eq!(
        again
            .installed
            .iter()
            .map(|i| &i.record)
            .collect::<Vec<_>>(),
        records
    );
}

#[test]
fn the_outer_shape_is_strict() {
    for bad in [
        &b"not json"[..],
        br#"{"format":2,"plugins":[]}"#,
        br#"{"format":1}"#,
        br#"{"format":1,"plugins":[],"extra":1}"#,
        br#"{"format":1,"plugins":{}}"#,
        br#"[1,[]]"#,
    ] {
        assert!(parse(bad).is_err(), "{}", String::from_utf8_lossy(bad));
    }
    let many: Vec<Value> = (0..=MAX_PLUGINS)
        .map(|i| record(&format!("org.example.p{i}")))
        .collect();
    assert!(parse(&file(many)).is_err());
    let as_array = serde_json::to_vec(&json!([record("org.example.a")])).unwrap();
    assert!(parse(&as_array).is_err());
    let record_as_array =
        serde_json::to_vec(&json!({ "format": 1, "plugins": [["org.example.a", "1.0.0"]] }))
            .unwrap();
    assert_eq!(parse(&record_as_array).unwrap().refused.len(), 1);
    let huge = vec![b' '; MAX_FILE + 1];
    assert!(parse(&huge).is_err());
}

#[test]
fn a_bad_record_is_refused_alone() {
    let cases: Vec<(&str, Value)> = vec![
        ("unknown field", json!("x")),
        ("id", json!("Org.Example.A")),
        ("version", json!("1.2")),
        ("key", json!(KEY.to_uppercase())),
        ("package_sha256", json!("00")),
        ("installed", json!(-1)),
        ("updated", json!(500)),
        ("source", json!({ "file": false })),
        ("source", json!({ "link": "https://example.org" })),
        ("grants", json!(["net:a\u{7}b"])),
        ("enabled", json!("yes")),
        (
            "previous",
            json!({ "version": "x", "package_sha256": DIGEST }),
        ),
        ("previous", json!(["1.0.0", DIGEST])),
        ("source", json!([true])),
        ("event_switches", json!([["tab.created", true]])),
    ];
    for (field, value) in cases {
        let mut bad = record("org.example.bad");
        if field == "unknown field" {
            bad["surprise"] = value;
        } else {
            bad[field] = value;
        }
        let read = parse(&file(vec![record("org.example.good"), bad])).unwrap();
        assert_eq!(read.installed.len(), 1, "{field}");
        assert_eq!(read.installed[0].record.id, "org.example.good");
        assert_eq!(read.refused.len(), 1, "{field}");
        let refused = &read.refused[0];
        let id = if field == "id" {
            None
        } else {
            Some("org.example.bad".to_string())
        };
        assert_eq!(refused.id, id, "{field}");
        assert!(refused.to_string().contains("invalid"), "{refused}");
    }
}

#[test]
fn a_plugin_listed_twice_keeps_its_first_record() {
    let mut second = record("org.example.a");
    second["version"] = json!("9.0.0");
    let read = parse(&file(vec![record("org.example.a"), second])).unwrap();
    assert_eq!(read.installed.len(), 1);
    assert_eq!(read.installed[0].record.version, "1.2.0");
    assert_eq!(read.refused.len(), 1);
}

#[test]
fn sensitive_grants_in_plain_records_are_ignored_and_reported() {
    for capability in Capability::ALL
        .into_iter()
        .filter(|c| c.grade() == Grade::Sensitive)
    {
        let mut r = record("org.example.a");
        r["grants"] = json!(["tabs.read", capability.name()]);
        let read = parse(&file(vec![r])).unwrap();
        let a = &read.installed[0];
        assert_eq!(
            a.grants,
            BTreeSet::from([Capability::TabsRead]),
            "{capability:?}"
        );
        assert_eq!(a.dropped.len(), 1);
        assert!(a.dropped[0].contains(capability.name()));
    }
}

#[test]
fn unknown_grants_and_event_kinds_are_dropped_with_a_note() {
    let mut r = record("org.example.a");
    r["grants"] = json!(["tabs.read", "teleport"]);
    r["event_switches"] = json!({ "tab.created": true, "tab.exploded": true });
    let read = parse(&file(vec![r])).unwrap();
    let a = &read.installed[0];
    assert_eq!(a.grants, BTreeSet::from([Capability::TabsRead]));
    assert_eq!(a.switches.len(), 1);
    assert_eq!(a.dropped.len(), 2);
}

#[test]
fn digests_are_lowercase_hex_of_32_bytes() {
    assert_eq!(digest(DIGEST).unwrap()[31], 1);
    for bad in [
        "",
        "00",
        &DIGEST.to_uppercase().replace('0', "A"),
        &format!("{DIGEST}0"),
        &DIGEST.replace('1', "g"),
    ] {
        assert!(digest(bad).is_err(), "{bad}");
    }
    assert_eq!(hex(&digest(DIGEST).unwrap()), DIGEST);
}

/// The canonical bytes of `record("org.example.a")` as the browser wrote them before
/// records could allow containers, written out by hand: the fields in their declared
/// order, sets and maps sorted.
const CANONICAL_BEFORE_CONTAINERS: &str = concat!(
    r#"{"id":"org.example.a","version":"1.2.0","#,
    r#""key":"d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a","#,
    r#""package_sha256":"0000000000000000000000000000000000000000000000000000000000000001","#,
    r#""source":{"file":true},"installed":1000,"updated":2000,"enabled":true,"#,
    r#""auto_update":false,"grants":["net:api.example.org","tabs.read"],"#,
    r#""event_switches":{"tab.created":false},"previous":null}"#
);

#[test]
fn a_record_that_allows_no_container_keeps_its_bytes_and_its_seal() {
    use crate::install::seal::{Seal, sha256};
    let read = parse(&file(vec![record("org.example.a")])).unwrap();
    let a = &read.installed[0].record;
    assert!(a.containers.is_empty());
    assert_eq!(
        String::from_utf8(canonical(a).unwrap()).unwrap(),
        CANONICAL_BEFORE_CONTAINERS
    );
    // A seal made before the field existed: the file is written again (another
    // layout), and the plugin's own digest still matches, so it is not disabled.
    let sealed = Seal {
        records: sha256(b"the file as it was sealed"),
        plugins: [(
            "org.example.a".to_string(),
            sha256(CANONICAL_BEFORE_CONTAINERS.as_bytes()),
        )]
        .into(),
    };
    let written = serialize(&[a]).unwrap();
    assert!(!String::from_utf8_lossy(&written).contains("containers"));
    assert_eq!(
        sealed.changed(&written, &[a], None).unwrap(),
        Vec::<String>::new()
    );
    // Allowing a container outside the browser changes the plugin's digest.
    let mut widened = a.clone();
    widened.containers.insert(3);
    let written = serialize(&[&widened]).unwrap();
    assert_eq!(
        sealed.changed(&written, &[&widened], None).unwrap(),
        ["org.example.a"]
    );
}

#[test]
fn allowed_containers_round_trip_and_open_only_with_the_grant() {
    let mut r = record("org.example.a");
    r["grants"] = json!(["tabs.read", "containers.protected"]);
    r["containers"] = json!([7, 3]);
    let read = parse(&file(vec![r.clone()])).unwrap();
    let a = &read.installed[0];
    assert!(a.dropped.is_empty(), "{:?}", a.dropped);
    assert_eq!(a.containers, BTreeSet::from([3, 7]));
    let again = parse(&serialize(&[&a.record]).unwrap()).unwrap();
    assert_eq!(again.installed[0].record, a.record);

    // Left behind by a grant revoked outside the browser: kept in the record (its seal
    // decides), allows nothing, and is reported.
    r["grants"] = json!(["tabs.read"]);
    let read = parse(&file(vec![r])).unwrap();
    let a = &read.installed[0];
    assert!(a.containers.is_empty());
    assert_eq!(a.record.containers, BTreeSet::from([3, 7]));
    assert_eq!(a.dropped.len(), 1, "{:?}", a.dropped);
}

#[test]
fn allowed_containers_that_are_not_ids_or_too_many_refuse_the_record() {
    let too_many: Vec<u32> = (0..=MAX_CONTAINERS as u32).collect();
    for bad in [
        json!([-1]),
        json!(["3"]),
        json!([3.5]),
        json!([4_294_967_296u64]),
        json!([[3]]),
        json!([{ "id": 3 }]),
        json!({ "3": true }),
        json!(3),
        json!(too_many),
    ] {
        let mut r = record("org.example.a");
        r["grants"] = json!(["containers.protected"]);
        r["containers"] = bad.clone();
        let read = parse(&file(vec![r])).unwrap();
        assert!(read.installed.is_empty(), "{bad}");
        assert_eq!(read.refused.len(), 1, "{bad}");
    }
}
