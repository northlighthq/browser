use super::*;
use serde_json::json;

fn map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

fn schema(v: Value, version: u32) -> Result<Schema, Refusal> {
    Schema::parse(v.to_string().as_bytes(), version)
}

fn weather() -> Schema {
    schema(
        json!({
            "settings": [
                { "key": "city", "type": "string", "label": "City", "default": "Oslo", "max_length": 20 },
                { "key": "units", "type": "enum", "label": "Units", "persist": "plain",
                  "options": [{ "value": "metric", "label": "Metric" }, { "value": "imperial", "label": "Imperial" }] },
                { "key": "every", "type": "integer", "label": "Refresh", "min": 5, "max": 60, "step": 5,
                  "default": 15, "unit": "min", "persist": "plain" },
                { "key": "alerts", "type": "bool", "label": "Alerts", "default": true },
                { "key": "server", "type": "url", "label": "Server", "grants_host": true },
                { "key": "mirrors", "type": "list", "label": "Mirrors", "item": "url", "max_items": 3,
                  "grants_host": true },
                { "key": "tags", "type": "list", "label": "Tags", "item": "string", "default": ["a"] },
                { "key": "show", "type": "hotkey", "label": "Show", "default": "Ctrl+Shift+W" }
            ],
            "migrations": [
                { "from": 1, "steps": [
                    { "op": "rename", "from": "town", "to": "city" },
                    { "op": "remove", "key": "legacy" }
                ] },
                { "from": 2, "steps": [
                    { "op": "map_enum", "key": "units", "map": { "si": "metric", "us": "imperial" } },
                    { "op": "set_default", "key": "every", "from": 10, "to": 15 }
                ] }
            ]
        }),
        3,
    )
    .unwrap()
}

#[test]
fn defaults_come_from_the_schema_and_the_first_option() {
    assert_eq!(
        Value::Object(weather().defaults()),
        json!({
            "city": "Oslo", "units": "metric", "every": 15, "alerts": true,
            "server": "", "mirrors": [], "tags": ["a"], "show": "Ctrl+Shift+W"
        })
    );
}

#[test]
fn missing_values_take_their_default_and_unknown_ones_are_refused() {
    let s = weather();
    let checked = s.validate(&map(json!({ "city": "Bergen" }))).unwrap();
    assert_eq!(checked["city"], json!("Bergen"));
    assert_eq!(checked["every"], json!(15));
    assert!(s.validate(&map(json!({ "town": "Bergen" }))).is_err());
}

#[test]
fn every_kind_refuses_values_outside_its_constraints() {
    let s = weather();
    let values = s.defaults();
    let bad = [
        ("city", json!("x".repeat(21))),
        ("city", json!("a\u{7}b")),
        ("city", json!(3)),
        ("units", json!("kelvin")),
        ("units", json!(true)),
        ("every", json!(4)),
        ("every", json!(65)),
        ("every", json!(7)),
        ("every", json!(10.5)),
        ("every", json!("10")),
        ("alerts", json!("yes")),
        ("server", json!("http://example.org/")),
        ("server", json!("javascript:alert(1)")),
        ("server", json!("https://")),
        ("server", json!("https://llm.example.org:8443/v1")),
        ("server", json!("https://10.0.0.1/")),
        ("server", json!("https://LLM.example.org/")),
        (
            "mirrors",
            json!([
                "https://a.example/",
                "https://b.example/",
                "https://c.example/",
                "https://d.example/"
            ]),
        ),
        ("mirrors", json!(["ftp://a.example/"])),
        ("mirrors", json!([1])),
        ("tags", json!([""])),
        ("tags", json!("a")),
        ("show", json!("Ctrl Shift")),
        ("show", json!("K".repeat(65))),
        ("nope", json!(1)),
    ];
    for (key, value) in bad {
        assert!(
            s.change(&values, key, value.clone()).is_err(),
            "{key} = {value}"
        );
    }
    let good = [
        ("city", json!("")),
        ("units", json!("imperial")),
        ("every", json!(60)),
        ("server", json!("https://llm.example.org/v1")),
        ("server", json!("")),
        ("mirrors", json!(["https://a.example/"])),
        ("show", json!("")),
    ];
    for (key, value) in good {
        let changed = s.change(&values, key, value.clone()).unwrap();
        assert_eq!(changed[key], value);
    }
}

#[test]
fn hosts_come_only_from_settings_that_grant_them() {
    let s = weather();
    let values = s
        .validate(&map(json!({
            "server": "https://llm.example.org/v1",
            "mirrors": ["https://a.example/", "https://b.example/x"],
            "city": "https://c.example/"
        })))
        .unwrap();
    assert_eq!(
        s.hosts(&values),
        ["a.example", "b.example", "llm.example.org"]
            .map(String::from)
            .into()
    );
    assert!(s.grants_hosts());
}

/// Golden: values written under version 1 and the values version 3 must read, both by
/// hand from the migrations above.
#[test]
fn migrations_run_in_order_from_the_kept_version() {
    let s = weather();
    let v1 = map(json!({ "town": "Tromsø", "legacy": 1, "units": "us", "every": 10 }));
    let expected = json!({
        "city": "Tromsø", "units": "imperial", "every": 15, "alerts": true,
        "server": "", "mirrors": [], "tags": ["a"], "show": "Ctrl+Shift+W"
    });
    assert_eq!(Value::Object(s.migrate(1, &v1).unwrap()), expected);
    // From version 2 only the second migration runs: `legacy` is still there and is
    // not a setting, so the migration fails and says so.
    let refusal = s.migrate(2, &v1).unwrap_err();
    assert!(
        refusal.0.contains("town") || refusal.0.contains("legacy"),
        "{refusal}"
    );
    // A value the user changed from the old default keeps their choice.
    let v2 = map(json!({ "city": "Bergen", "units": "si", "every": 30 }));
    let migrated = s.migrate(2, &v2).unwrap();
    assert_eq!(migrated["every"], json!(30));
    assert_eq!(migrated["units"], json!("metric"));
    // Values of the current version are only validated.
    let v3 = map(json!({ "city": "Bergen" }));
    assert_eq!(s.migrate(3, &v3).unwrap()["city"], json!("Bergen"));
}

#[test]
fn a_failed_migration_changes_nothing_and_names_the_step() {
    let s = weather();
    // Both `town` and `city` are present: the rename cannot choose.
    let v1 = map(json!({ "town": "A", "city": "B" }));
    let refusal = s.migrate(1, &v1).unwrap_err();
    assert_eq!(
        refusal.0,
        "migration from version 1, step 1: \"city\" has a value already"
    );
    assert!(s.migrate(4, &v1).is_err(), "values newer than the schema");
}

#[test]
fn hostile_schemas_are_refused() {
    let setting = |extra: Value| {
        let mut s = map(json!({ "key": "a", "type": "string", "label": "A" }));
        s.extend(map(extra));
        json!({ "settings": [Value::Object(s)] })
    };
    let bad = [
        json!({}),
        json!({ "settings": [] }),
        json!({ "settings": [{ "key": "a", "type": "string" }] }),
        json!({ "settings": [{ "key": "a", "type": "regex", "label": "A" }] }),
        json!({ "settings": [{ "key": "A", "type": "bool", "label": "A" }] }),
        json!({ "settings": [{ "key": "a-b", "type": "bool", "label": "A" }] }),
        json!({ "settings": [{ "key": "", "type": "bool", "label": "A" }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "" }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "x\ny" }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "A" },
                             { "key": "a", "type": "bool", "label": "B" }] }),
        setting(json!({ "pattern": ".*" })),
        setting(json!({ "min": 1 })),
        setting(json!({ "max_length": 1001 })),
        setting(json!({ "max_length": 0 })),
        setting(json!({ "persist": "plain" })),
        setting(json!({ "persist": "sealed" })),
        setting(json!({ "default": 3 })),
        setting(json!({ "default": null })),
        setting(json!({ "grants_host": true })),
        json!({ "settings": [{ "key": "a", "type": "enum", "label": "A", "options": [] }] }),
        json!({ "settings": [{ "key": "a", "type": "enum", "label": "A",
            "options": [{ "value": "x", "label": "X" }, { "value": "x", "label": "Y" }] }] }),
        json!({ "settings": [{ "key": "a", "type": "enum", "label": "A",
            "options": [{ "value": "x", "label": "X" }], "default": "y" }] }),
        json!({ "settings": [{ "key": "a", "type": "integer", "label": "A", "min": 5 }] }),
        json!({ "settings": [{ "key": "a", "type": "integer", "label": "A", "min": 5, "max": 1 }] }),
        json!({ "settings": [{ "key": "a", "type": "integer", "label": "A", "min": 0, "max": 9, "step": 0 }] }),
        json!({ "settings": [{ "key": "a", "type": "integer", "label": "A", "min": 0, "max": 9007199254740992i64 }] }),
        json!({ "settings": [{ "key": "a", "type": "integer", "label": "A", "min": 0, "max": 9, "step": 2, "default": 3 }] }),
        json!({ "settings": [{ "key": "a", "type": "url", "label": "A", "default": "http://x.example/" }] }),
        json!({ "settings": [{ "key": "a", "type": "url", "label": "A", "grants_host": true,
            "default": "https://x.example/" }] }),
        json!({ "settings": [{ "key": "a", "type": "list", "label": "A" }] }),
        json!({ "settings": [{ "key": "a", "type": "list", "label": "A", "item": "string", "grants_host": true }] }),
        json!({ "settings": [{ "key": "a", "type": "list", "label": "A", "item": "url", "max_items": 101 }] }),
        json!({ "settings": [{ "key": "a", "type": "url", "label": "A", "persist": "plain" }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "A" }],
                "migrations": [{ "from": 2, "steps": [] }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "A" }],
                "migrations": [{ "from": 0, "steps": [] }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "A" }],
                "migrations": [{ "from": 1, "steps": [{ "op": "eval", "key": "a" }] }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "A" }],
                "migrations": [{ "from": 1, "steps": [{ "op": "remove", "key": "../a" }] }] }),
        json!({ "settings": [{ "key": "a", "type": "bool", "label": "A" }],
                "migrations": [{ "from": 1, "steps": [] }, { "from": 1, "steps": [] }] }),
    ];
    for (n, bad) in bad.iter().enumerate() {
        // Version 2, so that a migration from 1 is in range.
        assert!(schema(bad.clone(), 2).is_err(), "{n}: {bad}");
    }
    // Duplicate fields, as text.
    let dup = br#"{"settings":[{"key":"a","key":"b","type":"bool","label":"A"}]}"#;
    assert!(Schema::parse(dup, 1).is_err());
    assert!(Schema::parse(b"not json", 1).is_err());
    assert!(Schema::parse(&vec![b' '; MAX_SCHEMA_BYTES + 1], 1).is_err());
    assert!(
        schema(
            json!({ "settings": [{ "key": "a", "type": "bool", "label": "A" }] }),
            0
        )
        .is_err()
    );
}

#[test]
fn only_plain_values_are_kept_unless_the_store_may_keep_everything() {
    let s = weather();
    let values = s.defaults();
    let plain = Kept::of(&s, &values, false);
    assert_eq!(plain.version, 3);
    assert_eq!(plain.values.keys().collect::<Vec<_>>(), ["every", "units"]);
    assert_eq!(Kept::of(&s, &values, true).values.len(), values.len());
    let text = serde_json::to_vec(&plain).unwrap();
    assert_eq!(Kept::parse(&text).unwrap(), plain);
    assert!(Kept::parse(br#"{"version":1,"values":{},"extra":1}"#).is_err());
    assert!(Kept::parse(br#"{"version":-1,"values":{}}"#).is_err());
}
