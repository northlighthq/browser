use super::*;

fn rules(text: &str) -> Vec<String> {
    check_sheet(text.as_bytes()).unwrap_or_else(|e| panic!("{text:?}: {e}"))
}

fn refused(text: &str) -> String {
    match check_sheet(text.as_bytes()) {
        Ok(rules) => panic!("{text:?} was accepted as {rules:?}"),
        Err(e) => e,
    }
}

#[test]
fn plain_rules_are_written_one_per_line_from_their_parts() {
    let sheet = "/* dark */\nbody,\n  main > p { color: #eee ; background-color: rgb(20 20 20)!important; }\n\
                 .ad , #promo{display:none}\n\
                 a[href^=\"https://ads.\"] { opacity: 0.5 }";
    assert_eq!(
        rules(sheet),
        [
            "body, main > p { color: #eee; background-color: rgb(20 20 20) !important }",
            ".ad , #promo { display: none }",
            "a[href^=\"https://ads.\"] { opacity: 0.5 }",
        ]
    );
    // Nothing of the author's layout (newlines, comments) reaches a rule, so each is
    // one line for the renderer, which splits the rules at newlines.
    for rule in rules("p\n{\ncolor:\nred\n/* x\ny */}") {
        assert!(!rule.contains('\n'), "{rule:?}");
    }
    assert!(rules("").is_empty());
    assert!(rules("/* only a comment */\n").is_empty());
}

#[test]
fn every_allowed_property_and_function_passes() {
    for property in PROPERTIES {
        rules(&format!("p {{ {property}: inherit }}"));
    }
    for family in PROPERTY_FAMILIES {
        rules(&format!("p {{ {family}-top: 1px }}"));
    }
    for function in FUNCTIONS {
        rules(&format!("p {{ filter: {function}(1) }}"));
    }
    rules("p { font-family: \"Noto Sans\", sans-serif; border-top-left-radius: 4px }");
}

#[test]
fn properties_outside_the_allowlist_are_refused() {
    for property in [
        "content",
        "background",
        "background-image",
        "border-image",
        "border-image-source",
        "mask",
        "mask-image",
        "list-style",
        "list-style-image",
        "cursor",
        "position",
        "z-index",
        "transform",
        "pointer-events",
        "behavior",
        "-moz-binding",
        "--x",
        "Color",
        "COLOR",
        "colour",
        "margin_top",
    ] {
        let error = refused(&format!("p {{ {property}: red }}"));
        assert!(error.starts_with("line 1: "), "{error}");
    }
}

#[test]
fn values_that_load_read_or_run_anything_are_refused() {
    for value in [
        "url(https://evil.example/x)",
        "URL(x)",
        "url (x)",
        "image-set(\"a.png\" 1x)",
        "-webkit-image-set(\"a.png\" 1x)",
        "image(\"a.png\")",
        "cross-fade(a, b)",
        "paint(worklet)",
        "element(#x)",
        "src(\"a\")",
        "attr(data-x)",
        "var(--x)",
        "env(safe-area-inset-top)",
        "expression(alert(1))",
        "linear-gradient(red, blue)",
        "rgb(1 2 3) url(x)",
        "calc(1px + url(x))",
        "(1px)",
        "red !imp",
        "red ! important ! important",
        "",
        "!important",
    ] {
        let error = refused(&format!("p {{ filter: {value} }}"));
        assert!(error.starts_with("line 1: "), "{value:?}: {error}");
    }
}

#[test]
fn escapes_at_rules_and_structure_tricks_are_refused() {
    for sheet in [
        // Escapes would let any name be spelled another way (`\75 rl(` is `url(`).
        "p { color: \\72 ed }",
        "p { filter: \\75 rl(x) }",
        "p\\:hover { color: red }",
        // At-rules.
        "@import url(x);",
        "@font-face { font-family: x }",
        "@media print { p { color: red } }",
        "p { color: red } @namespace x;",
        // Nested or unbalanced rules.
        "p { color: red; a { color: blue } }",
        "p { color: red",
        "p color: red }",
        "} p { color: red }",
        "p { }",
        "{ color: red }",
        // Strings that could end a rule, and unclosed ones.
        "a[href=\"}\"] { color: red }",
        "a[href=\"x;\"] { color: red }",
        "p { font-family: \"a\\\" }",
        "p { font-family: \"a }",
        "p { font-family: \"a\nb\" }",
        // Comments and markup.
        "p { color: red } /* open",
        "</style><script>alert(1)</script>",
        // Non-ASCII outside strings, controls, and a missing colon.
        "p { color: r\u{0435}d }",
        "p\u{0} { color: red }",
        "p { color red }",
        "p;q { color: red }",
    ] {
        check_sheet(sheet.as_bytes()).expect_err(sheet);
    }
}

#[test]
fn selectors_on_the_value_attribute_are_refused_in_every_spelling() {
    for selector in [
        "input[value]",
        "input[value^=\"a\"]",
        "input[VALUE=\"a\"]",
        "input[ value = \"a\" ]",
        "input[value|=\"a\"]",
        "input[value~=\"a\"]",
        "input[value$=\"a\" i]",
        "input[*|value]",
        "input[ns|value=\"a\"]",
        "input[ *| value ]",
        ":is(input[value^=\"a\"])",
        "form:has(input[value*=\"1\"])",
        "input:not([value=\"\"])",
        "input[value",
    ] {
        let error = refused(&format!("{selector} {{ color: red }}"));
        assert!(
            error.contains("value attribute") || error.contains("ends before"),
            "{selector}: {error}"
        );
    }
    // Other attributes that merely contain the word are fine.
    rules("input[data-value=\"a\"], option[valuex] { color: red }");
}

#[test]
fn procedural_selectors_are_refused() {
    for selector in [
        "div:has-text(Ad)",
        "div:-abp-contains(Ad)",
        "div:xpath(//div)",
        "div:style(color: red)",
        "div:upward(2)",
        "div:MATCHES-CSS(color: red)",
    ] {
        refused(&format!("{selector} {{ display: none }}"));
    }
}

#[test]
fn limits_are_enforced_with_the_line_named() {
    let many = "p { color: red }\n".repeat(MAX_RULES);
    assert_eq!(rules(&many).len(), MAX_RULES);
    let past = format!("{many}q {{ color: red }}");
    let error = refused(&past);
    assert!(
        error.starts_with(&format!("line {}: ", MAX_RULES + 1)),
        "{error}"
    );
    let big = vec![b' '; MAX_SHEET_BYTES + 1];
    assert!(check_sheet(&big).is_err());
    let long = format!("{} {{ color: red }}", "p".repeat(MAX_PART + 1));
    refused(&long);
    let error = refused("p { color: red }\n\nq { content: \"x\" }");
    assert!(error.starts_with("line 3: "), "{error}");
    assert!(check_sheet(b"\xff").is_err());
}
