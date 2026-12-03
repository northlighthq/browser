use super::*;
use crate::layout::validate;
use serde_json::json;

fn node(value: Value) -> WidgetNode {
    let node: WidgetNode = serde_json::from_value(value).unwrap();
    validate(&node).unwrap();
    node
}

fn context<'a>(data: Option<&'a Value>, config: &'a Value) -> Context<'a> {
    Context {
        data,
        config,
        // 2026-12-02 10:30:00 UTC.
        now_ms: 1_796_207_400_000.0,
        utc_offset_minutes: 60,
    }
}

fn resolved(layout: Value, data: Value) -> Value {
    let config = json!({ "city": "Oslo" });
    let tree = resolve(&node(layout), &context(Some(&data), &config));
    serde_json::to_value(tree).unwrap()
}

fn text(t: Value) -> Value {
    json!({ "kind": "text", "text": t, "tone": "neutral", "size": "body" })
}

fn texts(tree: &Value) -> Vec<String> {
    let mut out = Vec::new();
    collect(tree, &mut out);
    out
}

fn collect(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(fields) => {
            if fields.get("kind") == Some(&json!("text")) {
                out.push(fields["text"].as_str().unwrap().to_string());
            }
            for value in fields.values() {
                collect(value, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|i| collect(i, out)),
        _ => {}
    }
}

#[test]
fn bindings_become_text_and_a_missing_value_an_em_dash() {
    let tree = resolved(
        json!({ "kind": "stack", "direction": "column", "gap": "small", "children": [
            text(json!({ "bind": "/data/temp" })),
            text(json!(["In ", { "bind": "/config/city" }, ": ", { "bind": "/data/sky" }])),
            text(json!({ "bind": "/data/nothing/deeper" })),
            text(json!({ "bind": "/data/list" })),
            text(json!({ "bind": "/data/flag" })),
            text(json!({ "bind": "/data/temp/0" }))
        ]}),
        json!({ "temp": 21.5, "sky": "clear", "list": [1], "flag": true }),
    );
    assert_eq!(
        texts(&tree),
        [
            "21.5",
            "In Oslo: clear",
            "\u{2014}",
            "\u{2014}",
            "true",
            "\u{2014}"
        ]
    );
}

#[test]
fn bound_text_has_unsafe_characters_replaced_and_is_cut_to_the_limit() {
    let tree = resolved(
        text(json!({ "bind": "/data/name" })),
        json!({ "name": "evil\u{202E}gnp.exe\n\u{1b}[2K\u{200B}" }),
    );
    assert_eq!(
        texts(&tree),
        ["evil\u{FFFD}gnp.exe\u{FFFD}\u{FFFD}[2K\u{FFFD}"]
    );
    let long = resolved(
        text(json!({ "bind": "/data/t" })),
        json!({ "t": "x".repeat(5000) }),
    );
    assert_eq!(texts(&long)[0].chars().count(), MAX_TEXT);
    // Markup is text: nothing parses it.
    let markup = resolved(
        text(json!({ "bind": "/data/t" })),
        json!({ "t": "<img src=x onerror=1>" }),
    );
    assert_eq!(texts(&markup), ["<img src=x onerror=1>"]);
}

#[test]
fn number_formats_are_written_in_english() {
    let cases = [
        ("integer", json!(1234567.6), "1,234,568"),
        ("integer", json!(-999.4), "-999"),
        ("integer", json!(-0.2), "0"),
        ("decimal:2", json!(1234.5), "1,234.50"),
        ("decimal:0", json!(0.5), "0"),
        ("percent", json!(0.256), "26%"),
        ("bytes", json!(512), "512 B"),
        ("bytes", json!(1536), "1.5 KiB"),
        ("bytes", json!(5_242_880), "5.0 MiB"),
        ("integer", json!("12"), "\u{2014}"),
        ("bytes", json!(null), "\u{2014}"),
    ];
    for (format, value, expected) in cases {
        let tree = resolved(
            text(json!({ "bind": "/data/v", "format": format })),
            json!({ "v": value }),
        );
        assert_eq!(texts(&tree), [expected], "{format} {value}");
    }
}

#[test]
fn time_formats_use_the_given_clock_and_time_zone() {
    // now is 2026-12-02 10:30:00 UTC; the zone is UTC+1.
    let now = 1_796_207_400_000.0_f64;
    let cases = [
        ("clock", json!(now), "11:30"),
        ("date", json!(now), "2026-12-02"),
        // 23:30 UTC on the 1st is 00:30 on the 2nd at UTC+1.
        ("date", json!(now - 11.0 * 3_600_000.0), "2026-12-02"),
        ("date", json!(now - 12.0 * 3_600_000.0), "2026-12-01"),
        ("date", json!(0), "1970-01-01"),
        ("date", json!(951_782_400_000.0_f64), "2000-02-29"),
        ("relative", json!(now - 10_000.0), "just now"),
        ("relative", json!(now - 5.0 * 60_000.0), "5 minutes ago"),
        ("relative", json!(now - 60_000.0), "1 minute ago"),
        ("relative", json!(now - 3.0 * 3_600_000.0), "3 hours ago"),
        ("relative", json!(now - 2.0 * 86_400_000.0), "2 days ago"),
        ("relative", json!(now + 2.0 * 3_600_000.0), "in 2 hours"),
        ("clock", json!(1e300), "\u{2014}"),
    ];
    for (format, value, expected) in cases {
        let tree = resolved(
            text(json!({ "bind": "/data/v", "format": format })),
            json!({ "v": value }),
        );
        assert_eq!(texts(&tree), [expected], "{format} {value}");
    }
    let time = resolved(
        json!({ "kind": "time", "value": { "bind": "/data/v" }, "format": "clock" }),
        json!({ "v": now }),
    );
    assert_eq!(time, text(json!("11:30")));
    let number = resolved(
        json!({ "kind": "number", "value": 1500, "format": "integer" }),
        json!({}),
    );
    assert_eq!(number, text(json!("1,500")));
}

#[test]
fn each_repeats_its_item_and_suffixes_list_keys_per_level() {
    let tree = resolved(
        json!({ "kind": "list", "items": [
            { "kind": "each", "each": "/data/days", "max": 2, "item":
                { "kind": "list_item", "key": "day", "children": [
                    text(json!(["Day ", { "bind": "/item/name" }])),
                    { "kind": "list", "items": [
                        { "kind": "each", "each": "/item/hours", "item":
                            { "kind": "list_item", "key": "h", "children": [text(json!({ "bind": "/item" }))] } }
                    ]}
                ]}
            }
        ]}),
        json!({ "days": [
            { "name": "Mon", "hours": [1, 2] },
            { "name": "Tue", "hours": [] },
            { "name": "Wed", "hours": [3] }
        ]}),
    );
    let items = tree["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "max");
    assert_eq!(items[0]["key"], "day.0");
    assert_eq!(items[1]["key"], "day.1");
    let inner = items[0]["children"][1]["items"].as_array().unwrap();
    assert_eq!(inner[0]["key"], "h.0.0");
    assert_eq!(inner[1]["key"], "h.0.1");
    assert_eq!(texts(&tree), ["Day Mon", "1", "2", "Day Tue"]);
    // Not a list: nothing is repeated.
    let none = resolved(
        json!({ "kind": "list", "items": [{ "kind": "each", "each": "/data/days", "item":
            { "kind": "list_item", "key": "d", "children": [] } }] }),
        json!({ "days": { "0": 1 } }),
    );
    assert_eq!(none["items"], json!([]));
}

#[test]
fn the_drawn_tree_stays_within_the_node_limit() {
    let item = json!({ "kind": "stack", "direction": "row", "gap": "none", "children": [
        text(json!({ "bind": "/item" })), text(json!("x")), text(json!("y"))
    ]});
    let layout = json!({ "kind": "stack", "direction": "column", "gap": "none", "children": [
        { "kind": "each", "each": "/data/a", "item": item.clone() },
        { "kind": "each", "each": "/data/b", "item": item }
    ]});
    let many: Vec<u32> = (0..100).collect();
    let tree = resolve(
        &node(layout),
        &context(Some(&json!({ "a": many, "b": many })), &json!({})),
    );
    let mut count = 0;
    fn walk(v: &Value, count: &mut usize) {
        if let Value::Object(f) = v {
            if f.contains_key("kind") {
                *count += 1;
            }
            f.values().for_each(|x| walk(x, count));
        } else if let Value::Array(items) = v {
            items.iter().for_each(|x| walk(x, count));
        }
    }
    walk(&serde_json::to_value(tree).unwrap(), &mut count);
    assert!(count <= MAX_NODES, "{count}");
    assert!(count > 400, "{count}");
}

#[test]
fn when_operators_decide_the_branch() {
    let when = |op: &str, value: Option<Value>| {
        let mut test = json!({ "bind": "/data/v", "op": op });
        if let Some(v) = value {
            test["value"] = v;
        }
        json!({ "kind": "when", "test": test, "then": text(json!("then")), "else": text(json!("else")) })
    };
    let cases: [(&str, Option<Value>, Value, &str); 14] = [
        ("exists", None, json!({ "v": "" }), "then"),
        ("exists", None, json!({ "v": false }), "then"),
        ("exists", None, json!({ "v": null }), "else"),
        ("exists", None, json!({}), "else"),
        ("eq", Some(json!("a")), json!({ "v": "a" }), "then"),
        ("eq", Some(json!(1)), json!({ "v": "1" }), "else"),
        ("eq", Some(json!(true)), json!({ "v": true }), "then"),
        ("ne", Some(json!("a")), json!({}), "then"),
        ("ne", Some(json!("a")), json!({ "v": "a" }), "else"),
        ("lt", Some(json!(10)), json!({ "v": 3 }), "then"),
        ("lt", Some(json!(10)), json!({ "v": "3" }), "else"),
        ("gt", Some(json!(10)), json!({ "v": 30 }), "then"),
        ("gt", Some(json!(10)), json!({ "v": 10 }), "else"),
        ("gt", Some(json!(10)), json!({}), "else"),
    ];
    for (op, value, data, expected) in cases {
        let tree = resolved(when(op, value.clone()), data.clone());
        assert_eq!(texts(&tree), [expected], "{op} {value:?} {data}");
    }
    // No else and a false test: an empty column at the root, nothing among children.
    let bare = json!({ "kind": "when", "test": { "bind": "/data/v", "op": "exists" }, "then": text(json!("x")) });
    assert_eq!(
        resolved(bare.clone(), json!({})),
        json!({ "kind": "stack", "direction": "column", "gap": "none", "children": [] })
    );
    let inside = resolved(
        json!({ "kind": "stack", "direction": "row", "gap": "small", "children": [bare, text(json!("y"))] }),
        json!({}),
    );
    assert_eq!(texts(&inside), ["y"]);
}

#[test]
fn bars_switches_and_selects_take_safe_values() {
    let tree = resolved(
        json!({ "kind": "stack", "direction": "column", "gap": "small", "children": [
            { "kind": "progress", "value": { "bind": "/data/done" }, "max": { "bind": "/data/total" }, "tone": "accent" },
            { "kind": "progress", "value": { "bind": "/data/nothing" }, "max": { "bind": "/data/zero" }, "tone": "accent" },
            { "kind": "toggle", "key": "t", "label": "T", "note": "",
              "on": { "bind": "/data/on" }, "enabled": { "bind": "/data/missing" } },
            { "kind": "select", "key": "s", "options": [{ "key": "a", "label": "A" }],
              "value": { "bind": "/data/choice" } },
            { "kind": "sparkline", "values": { "bind": "/data/points" }, "tone": "accent" }
        ]}),
        json!({ "done": 15, "total": 10, "zero": 0, "on": true, "choice": "zzz", "points": [1, "x", 2, null, 3] }),
    );
    let c = &tree["children"];
    assert_eq!(
        (c[0]["value"].clone(), c[0]["max"].clone()),
        (json!(10.0), json!(10.0))
    );
    assert_eq!(
        (c[1]["value"].clone(), c[1]["max"].clone()),
        (json!(0.0), json!(1.0))
    );
    assert_eq!(
        (c[2]["on"].clone(), c[2]["enabled"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(c[3]["value"], json!(""));
    assert_eq!(c[4]["values"], json!([1.0, 2.0, 3.0]));
}

#[test]
fn a_widget_without_data_or_items_sees_only_its_configuration() {
    let layout = node(text(
        json!(["City: ", { "bind": "/config/city" }, ", ", { "bind": "/data/x" }]),
    ));
    let config = json!({ "city": "Oslo" });
    let tree = resolve(&layout, &context(None, &config));
    assert_eq!(
        texts(&serde_json::to_value(tree).unwrap()),
        ["City: Oslo, \u{2014}"]
    );
}

#[test]
fn a_literal_tree_comes_back_as_it_was() {
    let layout = json!({ "kind": "stack", "direction": "row", "gap": "small", "children": [
        text(json!("a")),
        { "kind": "button", "key": "b", "label": "B", "tone": "accent" },
        { "kind": "list", "items": [{ "kind": "list_item", "key": "r", "children": [] }] }
    ]});
    assert_eq!(resolved(layout.clone(), json!({})), layout);
}
