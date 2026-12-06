use super::*;
use serde_json::json;

fn tree(value: serde_json::Value) -> WidgetNode {
    serde_json::from_value(value).unwrap()
}

fn text(t: &str) -> serde_json::Value {
    json!({"kind": "text", "text": t, "tone": "neutral", "size": "body"})
}

#[test]
fn every_text_is_escaped_and_never_becomes_markup() {
    let hostile = "<script>alert(1)</script>\"' onload=x &amp;";
    let html = render(&tree(json!({"kind": "stack", "direction": "column", "gap": "small",
        "children": [
            text(hostile),
            {"kind": "badge", "text": hostile, "tone": "accent"},
            {"kind": "meter", "label": hostile, "value": 1, "max": 2, "tone": "warning", "tags": [hostile]},
            {"kind": "progress", "value": 1, "max": 2, "label": hostile, "tone": "danger"},
            {"kind": "link", "url": "https://example.org/a?b=1&c=2", "label": hostile},
        ]})))
    .unwrap();
    assert!(!html.contains("<script"), "{html}");
    assert!(!html.contains("\"' onload"), "{html}");
    assert_eq!(html.matches("&lt;script&gt;").count(), 6, "{html}");
    // The address is written escaped in its attribute.
    assert!(
        html.contains("href=\"https://example.org/a?b=1&amp;c=2\""),
        "{html}"
    );
}

#[test]
fn classes_come_only_from_the_nodes_enums() {
    // Text that looks like a class or a style never reaches an attribute.
    let html = render(&tree(
        json!({"kind": "stack", "direction": "row", "gap": "large",
        "children": [text("pw-tone-danger\" style=\"position:fixed")]}),
    ))
    .unwrap();
    assert_eq!(
        html,
        "<div class=\"pw-stack pw-row pw-gap-large\"><p class=\"pw-text pw-tone-neutral pw-size-body\">\
         pw-tone-danger&quot; style=&quot;position:fixed</p></div>"
    );
}

#[test]
fn links_are_written_only_for_plain_https_addresses_with_their_host() {
    let link = |url: &str| tree(json!({"kind": "link", "url": url, "label": "Go"}));
    let html = render(&link("https://news.example:8443/today")).unwrap();
    assert_eq!(
        html,
        "<a class=\"pw-link\" href=\"https://news.example:8443/today\">Go<span class=\"pw-host\">news.example</span></a>"
    );
    // A quote in the path cannot end the attribute.
    let quoted = render(&link("https://news.example/\"><script>")).unwrap();
    assert!(
        quoted.contains("href=\"https://news.example/&quot;&gt;&lt;script&gt;\""),
        "{quoted}"
    );
    for url in [
        "javascript:alert(1)",
        "JAVASCRIPT:alert(1)",
        "data:text/html,<script>x</script>",
        "http://news.example/",
        "https://user:pass@news.example/",
        "//news.example/",
        "file:///etc/passwd",
        " https://news.example/",
    ] {
        let refused = render(&link(url));
        assert!(refused.is_err(), "{url}: {refused:?}");
    }
}

#[test]
fn controls_refuse_the_whole_tree() {
    for control in [
        json!({"kind": "button", "key": "go", "label": "Go", "tone": "neutral"}),
        json!({"kind": "toggle", "key": "t", "label": "T", "note": "", "on": true, "enabled": true}),
        json!({"kind": "select", "key": "s", "options": [{"key": "a", "label": "A"}], "value": "a"}),
        json!({"kind": "text_input", "key": "q", "placeholder": "", "max": 10}),
    ] {
        let wrapped = tree(
            json!({"kind": "stack", "direction": "column", "gap": "none",
            "children": [text("before"), control.clone()]}),
        );
        let e = render(&wrapped).unwrap_err();
        assert!(e.contains("no controls"), "{control}: {e}");
    }
}

#[test]
fn bindings_left_in_a_tree_are_drawn_as_missing() {
    let html = render(&tree(
        json!({"kind": "text", "text": {"bind": "/data/x"}, "tone": "neutral", "size": "small"}),
    ))
    .unwrap();
    assert!(html.contains(MISSING), "{html}");
    assert!(!html.contains("/data/x"), "{html}");
}

#[test]
fn a_spark_line_is_built_only_from_finite_numbers() {
    let mut out = String::new();
    spark(
        &mut out,
        &[1.0, f64::NAN, -2.0, f64::INFINITY, 4.0],
        Tone::Positive,
    );
    assert_eq!(
        out,
        "<svg class=\"pw-spark pw-tone-positive\" viewBox=\"0 0 100 32\" preserveAspectRatio=\"none\" \
         aria-hidden=\"true\"><polyline points=\"0.00,23.00 50.00,44.00 100.00,2.00\"/></svg>"
    );
}

#[test]
fn bars_are_clamped_and_an_unreadable_one_is_empty() {
    let bar_of = |value: serde_json::Value, max: serde_json::Value| {
        render(&tree(
            json!({"kind": "progress", "value": value, "max": max, "tone": "neutral"}),
        ))
        .unwrap()
    };
    assert!(bar_of(json!(5), json!(2)).contains("value=\"2\" max=\"2\""));
    assert!(bar_of(json!(-1), json!(2)).contains("value=\"0\" max=\"2\""));
    assert!(bar_of(json!(1), json!(0)).contains("value=\"0\" max=\"1\""));
    assert!(bar_of(json!({"bind": "/data/v"}), json!(2)).contains("value=\"0\" max=\"1\""));
}

#[test]
fn a_tree_too_large_for_the_page_is_refused() {
    let long = "x".repeat(2000);
    let children: Vec<_> = (0..250).map(|_| text(&long)).collect();
    let e = render(&tree(
        json!({"kind": "stack", "direction": "column", "gap": "none", "children": children}),
    ))
    .unwrap_err();
    assert!(e.contains("KiB"), "{e}");
}

#[test]
fn unresolved_conditions_and_odd_grids_are_refused() {
    let when = tree(
        json!({"kind": "when", "test": {"bind": "/data/x", "op": "exists"}, "then": text("a")}),
    );
    assert!(render(&when).is_err());
    let grid = tree(json!({"kind": "grid", "columns": 9, "children": []}));
    assert!(render(&grid).is_err());
}

#[test]
fn the_plugins_page_is_shown_only_when_running_and_drawn() {
    let drawn = tree(text("Hello"));
    assert!(
        matches!(page(Some(&drawn), None, Duration::ZERO), Page::Drawn(h) if h.contains("Hello"))
    );
    // A stopped plugin's last tree is not shown.
    assert_eq!(
        page(Some(&drawn), Some("it crashed"), Duration::ZERO),
        Page::Instead("the plugin stopped (it crashed)".to_string())
    );
    // Without a tree the browser's page is shown at once, and after the deadline it
    // says the plugin was too slow.
    assert_eq!(
        page(None, None, DEADLINE - Duration::from_millis(1)),
        Page::Instead("it has not drawn it yet".to_string())
    );
    assert_eq!(
        page(None, None, DEADLINE),
        Page::Instead("it did not draw it within 5 seconds".to_string())
    );
    let control = tree(json!({"kind": "button", "key": "b", "label": "B", "tone": "neutral"}));
    assert!(
        matches!(page(Some(&control), None, Duration::ZERO), Page::Instead(why) if why.starts_with("it cannot be shown"))
    );
}
