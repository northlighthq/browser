use super::*;

fn origin(text: &str) -> Origin {
    Origin::parse_canonical(text).unwrap()
}

/// An export as the codec writes it, by hand: one of each storage type.
fn export_json() -> Value {
    serde_json::json!({
        "localStorage": [["theme", "dark"], [["u16", "AND4AA=="], "lone"]],
        "indexedDB": [{
            "name": "mail",
            "version": 3,
            "stores": [{
                "name": "messages",
                "keyPath": null,
                "autoIncrement": true,
                "indexes": [{"name": "by-date", "keyPath": ["d", "t"], "unique": false, "multiEntry": true}],
                "records": [
                    [1, ["object", 0, [["subject", "hi"], ["self", ["ref", 0]], ["n", ["num", "NaN"]]]]],
                    [["date", 0, "1700000000000"], ["map", 0, [[["ab", 1, "AAE="], ["set", 2, [true, null]]]]]],
                    [2, ["view", 0, "Uint8Array", ["ab", 1, "AQID"], 0, 3]],
                    [3, ["array", 0, 2, [["0", ["bigint", "-12"]], ["x", ["undef"]]]]],
                    [4, ["error", 0, "RangeError", "m", ""]],
                    [5, ["lost", "CryptoKey (not extractable)"]]
                ],
                "nextKey": 6
            }]
        }],
        "caches": [{
            "name": "v1",
            "entries": [{
                "url": "https://bank.test/app.js",
                "method": "GET",
                "requestHeaders": [],
                "status": 200,
                "statusText": "OK",
                "headers": [["content-type", "text/javascript"]],
                "body": "Ly8="
            }]
        }],
        "opfs": [{"path": "/notes", "dir": true}, {"path": "/notes/a.txt", "body": ""}],
        "lost": ["CryptoKey (not extractable)", "opaque response"]
    })
}

/// The DevTools result of a codec export returning `export`.
fn result_of(export: &Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "result": {"type": "string", "value": export.to_string()}
    }))
    .unwrap()
}

fn parsed(export: &Value) -> Result<Export, String> {
    parse_export(&result_of(export))
}

fn kept(export: &Value) -> Zeroizing<Vec<u8>> {
    match parsed(export).unwrap() {
        Export::Data { json, .. } => json,
        Export::TooLarge => panic!("too large"),
    }
}

fn sample() -> SiteData {
    let mut data = SiteData::default();
    data.insert(origin("https://mail.test"), kept(&export_json()))
        .unwrap();
    data.insert(origin("http://app.localhost:8080"), kept(&export_json()))
        .unwrap();
    data
}

#[test]
fn an_export_is_kept_without_its_lost_list_and_the_lost_items_are_counted() {
    match parsed(&export_json()).unwrap() {
        Export::Data { json, lost } => {
            assert_eq!(lost, 2);
            let kept: Value = serde_json::from_slice(&json).unwrap();
            assert!(kept.get("lost").is_none());
            assert_eq!(kept["localStorage"], export_json()["localStorage"]);
            assert_eq!(kept["indexedDB"], export_json()["indexedDB"]);
        }
        Export::TooLarge => panic!("too large"),
    }
}

#[test]
fn an_origin_over_its_budget_says_so() {
    let export = serde_json::json!({"tooLarge": true});
    assert!(matches!(parsed(&export), Ok(Export::TooLarge)));
    // Anything else beside it is not that answer.
    let export = serde_json::json!({"tooLarge": true, "localStorage": []});
    assert!(parsed(&export).is_err());
    // A page that returns more than the limit anyway is too large, not parsed.
    let huge = serde_json::to_vec(&serde_json::json!({
        "result": {"type": "string", "value": "x".repeat(MAX_PLAINTEXT_LEN + 1)}
    }))
    .unwrap();
    assert!(matches!(parse_export(&huge), Ok(Export::TooLarge)));
}

#[test]
fn a_failed_or_odd_devtools_result_is_refused() {
    let threw = br#"{"result":{"type":"object"},"exceptionDetails":{"text":"x"}}"#;
    assert!(parse_export(threw).is_err());
    let object = br#"{"result":{"type":"object","value":{}}}"#;
    assert!(parse_export(object).is_err());
    assert!(parse_export(b"not json").is_err());
    let not_json = br#"{"result":{"type":"string","value":"{"}}"#;
    assert!(parse_export(not_json).is_err());
}

/// Applies `change` to the sample export and says whether the parser refuses it.
fn refused(change: impl FnOnce(&mut Value)) -> bool {
    let mut export = export_json();
    change(&mut export);
    parsed(&export).is_err()
}

#[test]
fn the_exports_structure_is_checked_field_by_field() {
    assert!(refused(|e| {
        e["extra"] = Value::Null;
    }));
    assert!(refused(|e| {
        e.as_object_mut().unwrap().remove("opfs");
    }));
    // The export carries no origin: a page cannot label its own data.
    assert!(refused(|e| {
        e["origin"] = Value::from("https://other.test");
    }));
    assert!(refused(|e| e["localStorage"] = serde_json::json!([["a"]])));
    assert!(refused(
        |e| e["localStorage"] = serde_json::json!([["a", 1]])
    ));
    assert!(refused(|e| e["indexedDB"][0]["version"] = Value::from(0)));
    assert!(refused(|e| e["indexedDB"][0]["version"] = Value::from(1.5)));
    assert!(refused(
        |e| e["indexedDB"][0]["stores"][0]["autoIncrement"] = Value::from(1)
    ));
    assert!(refused(
        |e| e["indexedDB"][0]["stores"][0]["nextKey"] = Value::from("6")
    ));
    assert!(refused(
        |e| e["indexedDB"][0]["stores"][0]["indexes"][0]["keyPath"] = Value::Null
    ));
    assert!(refused(
        |e| e["indexedDB"][0]["stores"][0]["records"][0] = serde_json::json!([1])
    ));
    assert!(refused(
        |e| e["caches"][0]["entries"][0]["status"] = Value::from(1000)
    ));
    assert!(refused(
        |e| e["caches"][0]["entries"][0]["headers"] = serde_json::json!([["a"]])
    ));
    assert!(refused(
        |e| e["caches"][0]["entries"][0]["body"] = Value::from("not base64!")
    ));
    assert!(refused(|e| e["opfs"][0]["dir"] = Value::from(false)));
    assert!(refused(
        |e| e["lost"][0] = Value::from("x".repeat(MAX_SHORT + 1))
    ));
}

#[test]
fn private_file_paths_cannot_climb_or_be_empty() {
    for bad in [
        "notes", "/", "//a", "/a//b", "/a/../b", "/./a", "/a/", "/a\0b",
    ] {
        assert!(
            refused(|e| e["opfs"][1]["path"] = Value::from(bad)),
            "{bad:?}"
        );
    }
    assert!(!refused(|e| e["opfs"][1]["path"] = Value::from("/a b/c.d")));
}

#[test]
fn strings_that_are_not_well_formed_travel_as_utf16() {
    assert!(!refused(
        |e| e["localStorage"][0][1] = serde_json::json!(["u16", "AND4AA=="])
    ));
    // An odd number of bytes is not UTF-16; another tag is not a string.
    assert!(refused(
        |e| e["localStorage"][0][1] = serde_json::json!(["u16", "AA=="])
    ));
    assert!(refused(
        |e| e["localStorage"][0][1] = serde_json::json!(["x16", "AAAA"])
    ));
    assert!(refused(
        |e| e["localStorage"][0][1] = serde_json::json!(["u16"])
    ));
}

/// Puts `value` as the first record's value and says whether the parser refuses it.
fn value_refused(value: Value) -> bool {
    refused(|e| e["indexedDB"][0]["stores"][0]["records"][0][1] = value)
}

#[test]
fn stored_values_follow_the_tag_grammar() {
    let ok = [
        serde_json::json!("text"),
        serde_json::json!(1.5),
        serde_json::json!(["num", "-0"]),
        serde_json::json!(["boxed", 0, "Number", ["num", "Infinity"]]),
        serde_json::json!(["boxed", 0, "Boolean", false]),
        serde_json::json!(["boxed", 0, "BigInt", ["bigint", "7"]]),
        serde_json::json!(["regexp", 0, "a+", "gi"]),
        serde_json::json!(["file", 0, "text/plain", "", "a.txt", 1]),
        serde_json::json!(["cryptokey", 0, {"name": "AES-GCM", "length": 256}, ["encrypt"], {"kty": "oct"}]),
    ];
    for value in ok {
        assert!(!value_refused(value.clone()), "{value}");
    }
    let bad = [
        serde_json::json!({"a": 1}),
        serde_json::json!([]),
        serde_json::json!(["eval", "1"]),
        serde_json::json!(["num", "1"]),
        serde_json::json!(["bigint", "1e3"]),
        serde_json::json!(["undef", 1]),
        // A view may only name a typed array or DataView, and must hold a buffer.
        serde_json::json!(["view", 0, "Function", ["ab", 1, ""], 0, 0]),
        serde_json::json!(["view", 0, "Uint8Array", "AAAA", 0, 0]),
        // Only the standard error constructors.
        serde_json::json!(["error", 0, "Function", "m", ""]),
        serde_json::json!(["regexp", 0, "a", "gx"]),
        serde_json::json!(["boxed", 0, "Symbol", "x"]),
        serde_json::json!(["boxed", 0, "Boolean", "true"]),
        serde_json::json!(["date", 0, "soon"]),
        serde_json::json!(["cryptokey", 0, "AES", ["encrypt"], {}]),
        serde_json::json!(["cryptokey", 0, {}, ["x".repeat(MAX_SHORT + 1)], {}]),
        serde_json::json!(["blob", 0, 7, ""]),
    ];
    for value in bad {
        assert!(value_refused(value.clone()), "{value}");
    }
}

#[test]
fn ids_come_in_order_and_references_point_back() {
    // The first object takes id 0, the next one 1.
    assert!(!value_refused(serde_json::json!([
        "set",
        0,
        [["ab", 1, ""], ["ref", 1], ["ref", 0]]
    ])));
    assert!(
        value_refused(serde_json::json!(["set", 1, []])),
        "id not the next one"
    );
    assert!(
        value_refused(serde_json::json!(["set", 0, [["ab", 2, ""]]])),
        "id skipped"
    );
    assert!(
        value_refused(serde_json::json!(["set", 0, [["ab", 0, ""]]])),
        "id repeated"
    );
    assert!(
        value_refused(serde_json::json!(["set", 0, [["ref", 1]]])),
        "forward reference"
    );
    assert!(
        value_refused(serde_json::json!(["ref", 0])),
        "reference to nothing"
    );
    // Keys and values are encoded apart: each starts at id 0.
    assert!(!refused(|e| {
        e["indexedDB"][0]["stores"][0]["records"][0] =
            serde_json::json!([["date", 0, "1"], ["date", 0, "2"]]);
    }));
}

#[test]
fn nesting_deeper_than_the_limit_is_refused_without_overflowing() {
    // Sets inside sets: each level takes two levels of JSON, below seven of structure.
    let nested = |levels: u64| {
        let mut value = serde_json::json!("leaf");
        for id in (0..levels).rev() {
            value = serde_json::json!(["set", id, [value]]);
        }
        value
    };
    assert!(!value_refused(nested(40)), "within MAX_DEPTH");
    assert!(value_refused(nested(50)), "deeper than MAX_DEPTH");
    // Hostile JSON far deeper than any parser stack: refused, not a crash.
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let result =
        serde_json::to_vec(&serde_json::json!({"result": {"type": "string", "value": deep}}))
            .unwrap();
    assert!(parse_export(&result).is_err());
}

#[test]
fn site_data_round_trips_padded_to_a_bucket() {
    let data = sample();
    let plain = data.encode().unwrap();
    assert!(plain.len().is_multiple_of(BUCKET));
    assert_eq!(SiteData::decode(&plain).unwrap(), data);
    let empty = SiteData::default().encode().unwrap();
    assert_eq!(empty.len(), BUCKET);
    assert_eq!(SiteData::decode(&empty).unwrap(), SiteData::default());
    // Sorted by origin whatever the order they came in.
    let origins: Vec<String> = data.origins().iter().map(|(o, _)| o.to_string()).collect();
    assert_eq!(origins, ["https://mail.test", "http://app.localhost:8080"]);
}

#[test]
fn the_encoding_matches_the_documented_layout() {
    // Written by hand from the module documentation.
    let mut data = SiteData::default();
    data.insert(origin("https://a.test"), Zeroizing::new(b"{}".to_vec()))
        .unwrap();
    let mut expected: Vec<u8> = b"NLSITEDT".to_vec();
    expected.extend([1, 0]); // version
    expected.extend([1, 0]); // one origin
    expected.extend([14, 0]);
    expected.extend(b"https://a.test");
    expected.extend([2, 0, 0, 0]);
    expected.extend(b"{}");
    let padding = BUCKET - expected.len() - 4;
    expected.extend((padding as u32).to_le_bytes());
    expected.resize(BUCKET, 0);
    assert_eq!(&*data.encode().unwrap(), &expected);
}

#[test]
fn every_truncation_and_trailing_byte_is_refused() {
    let plain = sample().encode().unwrap();
    for len in [0, 1, 8, 10, 12, 100, BUCKET - 1, plain.len() - BUCKET] {
        assert!(SiteData::decode(&plain[..len]).is_err(), "{len}");
    }
    let mut longer = plain.to_vec();
    longer.extend(vec![0; BUCKET]);
    assert!(
        SiteData::decode(&longer).is_err(),
        "a bucket after the padding"
    );
}

/// One origin's entry as the format writes it.
fn entry(origin: &str, json: &[u8]) -> Vec<u8> {
    let mut out = (origin.len() as u16).to_le_bytes().to_vec();
    out.extend(origin.as_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(json);
    out
}

/// A plaintext with `entries`, padded.
fn plaintext(version: u16, entries: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"NLSITEDT".to_vec();
    out.extend(version.to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    for e in entries {
        out.extend(e);
    }
    let unpadded = out.len() + 4;
    let padding = unpadded.div_ceil(BUCKET) * BUCKET - unpadded;
    out.extend((padding as u32).to_le_bytes());
    out.resize(out.len() + padding, 0);
    out
}

fn stored() -> Vec<u8> {
    kept(&export_json()).to_vec()
}

#[test]
fn hostile_headers_and_origins_are_refused() {
    let good = plaintext(1, &[entry("https://a.test", &stored())]);
    assert!(SiteData::decode(&good).is_ok());
    assert!(
        SiteData::decode(&plaintext(2, &[])).is_err(),
        "unknown version"
    );
    let mut bad_magic = good.clone();
    bad_magic[0] = b'X';
    assert!(SiteData::decode(&bad_magic).is_err(), "magic");
    let mut not_zero = good.clone();
    *not_zero.last_mut().unwrap() = 1;
    assert!(SiteData::decode(&not_zero).is_err(), "padding not zero");
    let mut too_many = plaintext(1, &[]);
    too_many[10..12].copy_from_slice(&((MAX_ORIGINS + 1) as u16).to_le_bytes());
    assert!(SiteData::decode(&too_many).is_err(), "too many origins");
    // The same origin twice, or out of order: refused, never merged.
    let twice = plaintext(
        1,
        &[
            entry("https://a.test", &stored()),
            entry("https://a.test", &stored()),
        ],
    );
    assert!(SiteData::decode(&twice).is_err(), "duplicate origin");
    let unsorted = plaintext(
        1,
        &[
            entry("https://b.test", &stored()),
            entry("https://a.test", &stored()),
        ],
    );
    assert!(SiteData::decode(&unsorted).is_err(), "unsorted origins");
    // Only origins in the one spelling the browser writes, and only secure ones.
    for odd in [
        "https://A.test",
        "https://a.test:443",
        "https://a.test/",
        "https://bücher.test",
        "http://a.test",
        "http://192.168.1.1",
        "file:///etc",
        "https://user@a.test",
        "",
    ] {
        let bytes = plaintext(1, &[entry(odd, &stored())]);
        assert!(SiteData::decode(&bytes).is_err(), "{odd:?}");
    }
    for fine in [
        "https://xn--bcher-kva.test",
        "https://a.test:8443",
        "http://localhost:3000",
        "http://127.0.0.1:8080",
        "http://[::1]:8080",
        "http://app.localhost",
    ] {
        let bytes = plaintext(1, &[entry(fine, &stored())]);
        assert!(SiteData::decode(&bytes).is_ok(), "{fine:?}");
    }
    // An origin's data is checked again like an export.
    let bad_data = plaintext(1, &[entry("https://a.test", br#"{"localStorage":1}"#)]);
    assert!(SiteData::decode(&bad_data).is_err());
    let with_lost = plaintext(
        1,
        &[entry(
            "https://a.test",
            export_json().to_string().as_bytes(),
        )],
    );
    assert!(
        SiteData::decode(&with_lost).is_err(),
        "a stored export keeps no lost list"
    );
}

#[test]
fn more_than_the_limit_is_neither_written_nor_read() {
    let big = Zeroizing::new(
        format!(
            r#"{{"localStorage":[["k","{}"]],"indexedDB":[],"caches":[],"opfs":[]}}"#,
            "x".repeat(MAX_PLAINTEXT_LEN)
        )
        .into_bytes(),
    );
    let mut data = SiteData::default();
    data.insert(origin("https://a.test"), big).unwrap();
    assert!(data.encode().is_err());
    assert!(SiteData::decode(&vec![0; MAX_PLAINTEXT_LEN + BUCKET]).is_err());
    let mut full = SiteData::default();
    for n in 0..MAX_ORIGINS {
        full.insert(
            origin(&format!("https://s{n}.test")),
            Zeroizing::new(b"{}".to_vec()),
        )
        .unwrap();
    }
    assert!(
        full.insert(
            origin("https://one-more.test"),
            Zeroizing::new(b"{}".to_vec())
        )
        .is_err()
    );
    // Replacing an origin that is there is not one more.
    assert!(
        full.insert(origin("https://s1.test"), Zeroizing::new(b"{}".to_vec()))
            .is_ok()
    );
}

#[test]
fn the_context_names_the_container_and_differs_from_its_state() {
    assert_eq!(context(7), b"container site data v1|container-7");
    assert_ne!(context(7), context(70));
    assert_ne!(context(7), container_state::context(7));
    let root = Path::new("/p");
    let keyring = KeyringId::from_hex("0123456789abcdef0123456789abcdef").unwrap();
    assert_eq!(
        path(root, keyring, 7),
        root.join("sealed/0123456789abcdef0123456789abcdef.container-7.sitedata")
    );
    assert_ne!(
        path(root, keyring, 7),
        container_state::path(root, keyring, 7)
    );
}

#[test]
fn nothing_is_printed() {
    let text = format!("{:?} {:?}", sample(), parsed(&export_json()).unwrap());
    assert!(!text.contains("mail") && !text.contains("dark"), "{text}");
    let mut log = OriginLog::default();
    log.record("https://secret.test/");
    assert!(!format!("{log:?}").contains("secret"));
}

#[test]
fn only_secure_web_origins_are_recorded_once_each() {
    let mut log = OriginLog::default();
    assert!(log.record("https://mail.test/inbox?id=4#top"));
    assert!(!log.record("https://mail.test/other"), "same origin");
    assert!(log.record("https://mail.test:8443/"), "another port");
    assert!(log.record("http://app.localhost:3000/"));
    assert!(log.record("http://127.0.0.1:8080/"));
    assert!(log.record("https://xn--bcher-kva.test/"));
    for refused in [
        "http://mail.test/",
        "http://192.168.0.1/",
        "file:///home/a.html",
        "data:text/html,hi",
        "about:blank",
        "blob:https://mail.test/1",
        "https://bücher.test/",
        "https://user:pw@mail.test/",
        "devtools://devtools/x",
    ] {
        assert!(!log.record(refused), "{refused}");
    }
    let origins: Vec<String> = log.origins().iter().map(Origin::to_string).collect();
    assert_eq!(
        origins,
        [
            "https://mail.test",
            "https://mail.test:8443",
            "http://app.localhost:3000",
            "http://127.0.0.1:8080",
            "https://xn--bcher-kva.test"
        ]
    );
}

#[test]
fn the_origin_log_keeps_at_most_its_limit_and_counts_the_rest() {
    let mut log = OriginLog::default();
    for n in 0..MAX_ORIGINS + 3 {
        log.record(&format!("https://s{n}.test/"));
    }
    assert_eq!(log.origins().len(), MAX_ORIGINS);
    assert_eq!(log.dropped(), 3);
    // An origin already recorded is not dropped again.
    log.record("https://s0.test/");
    assert_eq!(log.dropped(), 3);
}

#[test]
fn an_export_gives_up_before_the_deadline_or_the_size_limit() {
    // Time for the next origin: go on, or finish when none is left.
    assert_eq!(next_step(0, 5_000, 3, 0), Step::Next);
    assert_eq!(next_step(3_999, 5_000, 1, 10), Step::Next);
    assert_eq!(next_step(3_999, 5_000, 0, 10), Step::Finish);
    // Within the reserve of the deadline nothing more starts, not even the sealing:
    // a late seal would be lost when the keyring locks.
    assert_eq!(next_step(4_000, 5_000, 1, 10), Step::GiveUp(Why::Deadline));
    assert_eq!(next_step(4_500, 5_000, 0, 10), Step::GiveUp(Why::Deadline));
    assert_eq!(
        next_step(u64::MAX, 5_000, 0, 0),
        Step::GiveUp(Why::Deadline)
    );
    // Too much data gives up at once, whatever the time.
    assert_eq!(
        next_step(0, 5_000, 2, MAX_PLAINTEXT_LEN + 1),
        Step::GiveUp(Why::TooLarge)
    );
    assert_eq!(next_step(0, 5_000, 0, MAX_PLAINTEXT_LEN), Step::Finish);
}

#[test]
fn each_origin_gets_what_the_limit_leaves() {
    assert_eq!(budget_for_next(0), MAX_PLAINTEXT_LEN - BUCKET);
    assert_eq!(budget_for_next(MAX_PLAINTEXT_LEN - BUCKET - 10), 10);
    assert_eq!(budget_for_next(MAX_PLAINTEXT_LEN), 0);
    assert_eq!(budget_for_next(usize::MAX), 0);
}

#[test]
fn base64_matches_rfc_4648_and_is_checked_both_ways() {
    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (plain, encoded) in vectors {
        assert_eq!(base64(plain.as_bytes()), encoded);
        assert_eq!(
            check_base64(&Value::from(encoded), "x").unwrap(),
            plain.len()
        );
    }
    for bad in ["Zg=", "Zg===", "Z===", "Zm9v!", "Zm 9", "=Zm9"] {
        assert!(check_base64(&Value::from(bad), "x").is_err(), "{bad}");
    }
}

#[test]
fn the_internal_document_runs_and_loads_nothing() {
    let html = internal_document("0123abcd");
    assert!(html.contains("content=0123abcd"));
    assert!(!html.contains("<script"));
    assert!(INTERNAL_HEADERS.contains(&("content-security-policy", "default-src 'none'")));
    assert!(INTERNAL_HEADERS.contains(&("cache-control", "no-store")));
    assert_eq!(internal_path("export", "ff00"), "/__nl_export_ff00");
}

#[test]
fn the_codec_names_only_the_constructors_the_parser_allows() {
    assert!(CODEC.starts_with("// "));
    assert!(CODEC.contains("async function siteData(mode, origin, arg)"));
    for name in VIEWS.iter().chain(ERRORS) {
        assert!(CODEC.contains(name), "{name} missing from the codec");
    }
    // Nothing is looked up by a name that comes with the data.
    assert!(!CODEC.contains("globalThis["));
}
