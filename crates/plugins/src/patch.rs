//! Keyed patches of a widget's tree (`widget_patch`, `docs/plugins/components.md`,
//! section 1.2): a subset of JSON Patch (RFC 6902) applied in order to a copy of the
//! last tree the browser holds for a placed copy of a widget.
//!
//! A patch comes from a plugin, so it is hostile input. Only `add`, `remove`, `replace`
//! and `move` are accepted (`test` and `copy` are not part of the format); paths are
//! JSON pointers (RFC 6901, `~0` and `~1` only) with array indices written without
//! leading zeros, and `-` only as the place `add` appends to. An operation that does not
//! apply refuses the whole patch: the caller keeps its last tree, never a partial one.
//! The result is only JSON here; whether it is a valid tree is decided by deserializing
//! it and running `layout::validate` on the whole of it.

use serde_json::Value;
use std::fmt;

/// Most operations in one patch. A patch longer than its tree is sent as the tree
/// instead (the SDK does), and a tree has at most 500 nodes of a handful of fields
/// each.
pub const MAX_OPERATIONS: usize = 4096;

/// Deepest path accepted, in tokens: a tree is at most 12 nodes deep and each node adds
/// at most a few tokens (`/children/3/then/items/0`).
pub const MAX_PATH_TOKENS: usize = 64;

/// Why a patch was refused: the operation (its index in the patch) and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchError {
    pub operation: usize,
    pub problem: String,
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "operation {}: {}", self.operation, self.problem)
    }
}

impl std::error::Error for PatchError {}

/// Applies `patch` (a JSON array of operations) to a copy of `tree` and returns the
/// result. `tree` is left as it was whatever happens.
pub fn apply(tree: &Value, patch: &Value) -> Result<Value, PatchError> {
    let whole = |problem: &str| PatchError {
        operation: 0,
        problem: problem.to_string(),
    };
    let operations = patch
        .as_array()
        .ok_or_else(|| whole("a patch is a list of operations"))?;
    if operations.is_empty() {
        return Err(whole("an empty patch changes nothing"));
    }
    if operations.len() > MAX_OPERATIONS {
        return Err(whole(&format!("more than {MAX_OPERATIONS} operations")));
    }
    let mut doc = tree.clone();
    for (index, operation) in operations.iter().enumerate() {
        step(&mut doc, operation).map_err(|problem| PatchError {
            operation: index,
            problem,
        })?;
    }
    Ok(doc)
}

/// One operation, as the format allows it: exactly its fields, nothing more.
enum Op<'a> {
    Add(Vec<String>, &'a Value),
    Remove(Vec<String>),
    Replace(Vec<String>, &'a Value),
    Move { from: Vec<String>, to: Vec<String> },
}

fn parse(operation: &Value) -> Result<Op<'_>, String> {
    let fields = operation.as_object().ok_or("an operation is an object")?;
    let name = fields
        .get("op")
        .and_then(Value::as_str)
        .ok_or("an operation names its op")?;
    let allowed: &[&str] = match name {
        "add" | "replace" => &["op", "path", "value"],
        "remove" => &["op", "path"],
        "move" => &["op", "from", "path"],
        other => {
            return Err(format!(
                "op {:?} is not one of add, remove, replace and move",
                printable(other)
            ));
        }
    };
    if let Some(extra) = fields.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!(
            "a {name} operation has no field {:?}",
            printable(extra)
        ));
    }
    let pointer = |field: &str| -> Result<Vec<String>, String> {
        let text = fields
            .get(field)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("a {name} operation needs {field} as a string"))?;
        tokens(text).map_err(|e| format!("{field}: {e}"))
    };
    let value = || {
        fields
            .get("value")
            .ok_or_else(|| format!("a {name} operation needs a value"))
    };
    Ok(match name {
        "add" => Op::Add(pointer("path")?, value()?),
        "replace" => Op::Replace(pointer("path")?, value()?),
        "remove" => Op::Remove(pointer("path")?),
        _ => Op::Move {
            from: pointer("from")?,
            to: pointer("path")?,
        },
    })
}

/// The reference tokens of a JSON pointer (RFC 6901); `""` is the whole document.
fn tokens(pointer: &str) -> Result<Vec<String>, String> {
    if pointer.is_empty() {
        return Ok(Vec::new());
    }
    let Some(rest) = pointer.strip_prefix('/') else {
        return Err("a pointer is empty or starts with /".to_string());
    };
    let mut out = Vec::new();
    for raw in rest.split('/') {
        if out.len() == MAX_PATH_TOKENS {
            return Err(format!("a pointer deeper than {MAX_PATH_TOKENS} tokens"));
        }
        let mut token = String::with_capacity(raw.len());
        let mut chars = raw.chars();
        while let Some(c) = chars.next() {
            if c == '~' {
                match chars.next() {
                    Some('0') => token.push('~'),
                    Some('1') => token.push('/'),
                    _ => return Err("a ~ that is not ~0 or ~1".to_string()),
                }
            } else {
                token.push(c);
            }
        }
        out.push(token);
    }
    Ok(out)
}

/// An array index token: digits without a leading zero (`0` itself is fine).
fn index(token: &str) -> Option<usize> {
    let digits = !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit());
    if !digits || (token.len() > 1 && token.starts_with('0')) {
        return None;
    }
    token.parse().ok()
}

fn step(doc: &mut Value, operation: &Value) -> Result<(), String> {
    match parse(operation)? {
        Op::Add(path, value) => add(doc, &path, value.clone()),
        Op::Remove(path) => remove(doc, &path).map(drop),
        Op::Replace(path, value) => {
            let target = locate(doc, &path)?;
            *target = value.clone();
            Ok(())
        }
        Op::Move { from, to } => {
            if to.len() > from.len() && to[..from.len()] == from[..] {
                return Err("a move into its own descendant".to_string());
            }
            if from == to {
                // Locate it all the same: moving what is not there is an error.
                locate(doc, &from)?;
                return Ok(());
            }
            let value = remove(doc, &from)?;
            add(doc, &to, value)
        }
    }
}

/// The value at `path`, which must exist.
fn locate<'a>(doc: &'a mut Value, path: &[String]) -> Result<&'a mut Value, String> {
    let mut at = doc;
    for (depth, token) in path.iter().enumerate() {
        at = match at {
            Value::Object(fields) => fields.get_mut(token),
            Value::Array(items) => index(token).and_then(|i| items.get_mut(i)),
            _ => None,
        }
        .ok_or_else(|| format!("nothing at {}", pointer_text(&path[..=depth])))?;
    }
    Ok(at)
}

fn add(doc: &mut Value, path: &[String], value: Value) -> Result<(), String> {
    let Some((last, parent)) = path.split_last() else {
        *doc = value;
        return Ok(());
    };
    match locate(doc, parent)? {
        Value::Object(fields) => {
            fields.insert(last.clone(), value);
            Ok(())
        }
        Value::Array(items) => {
            let at = if last == "-" {
                items.len()
            } else {
                index(last)
                    .filter(|i| *i <= items.len())
                    .ok_or_else(|| format!("no place {} to add at", pointer_text(path)))?
            };
            items.insert(at, value);
            Ok(())
        }
        _ => Err(format!(
            "{} is not inside an object or a list",
            pointer_text(path)
        )),
    }
}

fn remove(doc: &mut Value, path: &[String]) -> Result<Value, String> {
    let (last, parent) = path
        .split_last()
        .ok_or("the whole tree cannot be removed")?;
    let missing = || format!("nothing at {}", pointer_text(path));
    match locate(doc, parent)? {
        Value::Object(fields) => fields.remove(last).ok_or_else(missing),
        Value::Array(items) => {
            let i = index(last)
                .filter(|i| *i < items.len())
                .ok_or_else(missing)?;
            Ok(items.remove(i))
        }
        _ => Err(missing()),
    }
}

/// A path as a pointer again, for messages, cut short and without control characters:
/// it is the plugin's text.
fn pointer_text(path: &[String]) -> String {
    let mut text = String::new();
    for token in path {
        text.push('/');
        text.push_str(&token.replace('~', "~0").replace('/', "~1"));
    }
    printable(&text)
}

fn printable(text: &str) -> String {
    const MAX: usize = 80;
    let mut out: String = text
        .chars()
        .take(MAX)
        .map(|c| {
            if !crate::components::safe_text(c.encode_utf8(&mut [0; 4])) {
                '?'
            } else {
                c
            }
        })
        .collect();
    if text.chars().count() > MAX {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tree() -> Value {
        json!({
            "kind": "stack", "direction": "column", "gap": "small",
            "children": [
                { "kind": "text", "text": "a", "tone": "neutral", "size": "body" },
                { "kind": "list", "items": [
                    { "kind": "list_item", "key": "r1", "children": [] },
                    { "kind": "list_item", "key": "r2", "children": [] }
                ]}
            ]
        })
    }

    fn refused(patch: Value) -> PatchError {
        let before = tree();
        let error = apply(&before, &patch).expect_err("applied");
        assert_eq!(before, tree(), "the tree changed");
        error
    }

    #[test]
    fn the_four_operations_apply_in_order() {
        let patch = json!([
            { "op": "replace", "path": "/children/0/text", "value": "b" },
            { "op": "add", "path": "/children/1/items/-",
              "value": { "kind": "list_item", "key": "r3", "children": [] } },
            { "op": "move", "from": "/children/1/items/2", "path": "/children/1/items/0" },
            { "op": "remove", "path": "/children/1/items/2" }
        ]);
        let after = apply(&tree(), &patch).unwrap();
        assert_eq!(after["children"][0]["text"], "b");
        let keys: Vec<&str> = after["children"][1]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, ["r3", "r1"]);
    }

    #[test]
    fn replacing_the_root_replaces_the_whole_tree() {
        let other = json!({ "kind": "divider" });
        let after = apply(
            &tree(),
            &json!([{ "op": "replace", "path": "", "value": other }]),
        )
        .unwrap();
        assert_eq!(after, other);
        let added = apply(
            &tree(),
            &json!([{ "op": "add", "path": "", "value": other }]),
        )
        .unwrap();
        assert_eq!(added, other);
    }

    #[test]
    fn test_copy_and_unknown_operations_are_refused() {
        for op in ["test", "copy", "merge", "Replace", "ADD", ""] {
            let e = refused(
                json!([{ "op": op, "path": "/children/0", "value": 1, "from": "/children/1" }]),
            );
            assert!(e.problem.contains("is not one of"), "{op}: {e}");
        }
    }

    #[test]
    fn an_operation_with_fields_of_another_is_refused() {
        refused(json!([{ "op": "remove", "path": "/children/0", "value": 1 }]));
        refused(json!([{ "op": "add", "path": "/children/0", "value": 1, "from": "/x" }]));
        refused(
            json!([{ "op": "move", "from": "/children/0", "path": "/children/1", "value": 1 }]),
        );
        refused(json!([{ "op": "replace", "path": "/children/0" }]));
        refused(json!([{ "op": "move", "path": "/children/0" }]));
        refused(json!([{ "op": "add", "path": 3, "value": 1 }]));
        refused(json!([{ "path": "/children/0", "value": 1 }]));
    }

    #[test]
    fn missing_paths_are_refused() {
        refused(json!([{ "op": "replace", "path": "/children/5/text", "value": "x" }]));
        refused(json!([{ "op": "remove", "path": "/nothing" }]));
        refused(json!([{ "op": "move", "from": "/nothing", "path": "/children/0" }]));
        refused(json!([{ "op": "add", "path": "/children/9", "value": 1 }]));
        refused(json!([{ "op": "add", "path": "/nothing/x", "value": 1 }]));
    }

    #[test]
    fn indices_are_plain_numbers_and_dash_only_appends() {
        for path in [
            "/children/01",
            "/children/-1",
            "/children/+1",
            "/children/1.0",
            "/children/ 1",
            "/children/1e0",
            "/children/18446744073709551616",
        ] {
            refused(json!([{ "op": "replace", "path": path, "value": 1 }]));
        }
        refused(json!([{ "op": "replace", "path": "/children/-", "value": 1 }]));
        refused(json!([{ "op": "remove", "path": "/children/-" }]));
        refused(json!([{ "op": "move", "from": "/children/-", "path": "/children/0" }]));
        // Adding at the length appends, like `-`.
        let after = apply(
            &tree(),
            &json!([{ "op": "add", "path": "/children/2", "value": 1 }]),
        )
        .unwrap();
        assert_eq!(after["children"][2], 1);
    }

    #[test]
    fn a_path_through_a_scalar_is_refused() {
        refused(json!([{ "op": "add", "path": "/children/0/text/x", "value": 1 }]));
        refused(json!([{ "op": "replace", "path": "/gap/0", "value": 1 }]));
        refused(json!([{ "op": "remove", "path": "/direction/x" }]));
    }

    #[test]
    fn a_move_into_its_own_descendant_is_refused() {
        refused(json!([{ "op": "move", "from": "/children", "path": "/children/0/x" }]));
        refused(json!([{ "op": "move", "from": "", "path": "/children" }]));
        // Moving to where it is changes nothing but still needs it to be there.
        let same = json!([{ "op": "move", "from": "/children/0", "path": "/children/0" }]);
        assert_eq!(apply(&tree(), &same).unwrap(), tree());
        refused(json!([{ "op": "move", "from": "/children/7", "path": "/children/7" }]));
    }

    #[test]
    fn the_whole_tree_cannot_be_removed() {
        refused(json!([{ "op": "remove", "path": "" }]));
    }

    #[test]
    fn pointers_follow_rfc_6901() {
        refused(json!([{ "op": "replace", "path": "children", "value": 1 }]));
        refused(json!([{ "op": "replace", "path": "/a~2b", "value": 1 }]));
        refused(json!([{ "op": "replace", "path": "/a~", "value": 1 }]));
        let doc = json!({ "a/b": 1, "c~d": 2 });
        let after = apply(
            &doc,
            &json!([
                { "op": "replace", "path": "/a~1b", "value": 3 },
                { "op": "replace", "path": "/c~0d", "value": 4 }
            ]),
        )
        .unwrap();
        assert_eq!(after, json!({ "a/b": 3, "c~d": 4 }));
        let deep = format!("/{}", vec!["x"; MAX_PATH_TOKENS + 1].join("/"));
        let e = refused(json!([{ "op": "replace", "path": deep, "value": 1 }]));
        assert!(e.problem.contains("deeper"), "{e}");
    }

    #[test]
    fn a_failing_operation_refuses_the_whole_patch() {
        let e = refused(json!([
            { "op": "replace", "path": "/children/0/text", "value": "changed" },
            { "op": "remove", "path": "/children/9" }
        ]));
        assert_eq!(e.operation, 1);
    }

    #[test]
    fn a_patch_is_a_non_empty_bounded_list() {
        refused(json!({ "op": "remove", "path": "/children/0" }));
        refused(json!([]));
        let many: Vec<Value> = (0..=MAX_OPERATIONS)
            .map(|_| json!({ "op": "replace", "path": "/gap", "value": "small" }))
            .collect();
        refused(Value::Array(many));
    }

    #[test]
    fn messages_never_carry_control_or_bidi_characters_of_the_plugin() {
        let e = refused(json!([{ "op": "remove", "path": "/x\u{202E}\n\u{1b}[2K" }]));
        let text = e.to_string();
        assert!(
            !text.chars().any(|c| c.is_control() || c == '\u{202E}'),
            "{text:?}"
        );
        let e = refused(json!([{ "op": "t\u{202E}est\n" }]));
        assert!(!e.to_string().contains('\u{202E}'), "{e}");
    }
}
