//! Chromium's `Bookmarks` file: JSON with three roots (`bookmark_bar`, `other`,
//! `synced`) of nested folders (`"type": "folder"`, `children`) and bookmarks
//! (`"type": "url"`, `url`, `name`).

use crate::{Bookmark, Error, Read, web_url};
use serde_json::Value;

/// Deepest folder nesting followed; deeper entries are skipped.
const MAX_DEPTH: usize = 32;
/// Most bookmarks read.
pub const MAX_BOOKMARKS: usize = 100_000;

/// The bookmarks in `text`, in the order Chromium shows them: the bookmarks bar, then
/// other bookmarks, then mobile bookmarks.
pub fn parse(text: &str) -> Result<Read<Bookmark>, Error> {
    let file: Value = serde_json::from_str(text)
        .map_err(|e| Error(format!("the bookmarks file is not valid JSON: {e}")))?;
    let roots = file
        .get("roots")
        .and_then(Value::as_object)
        .ok_or_else(|| Error("the bookmarks file has no roots".into()))?;
    let mut read = Read::default();
    for (root, folder) in [
        ("bookmark_bar", "Bookmarks bar"),
        ("other", "Other bookmarks"),
        ("synced", "Mobile bookmarks"),
    ] {
        if let Some(node) = roots.get(root) {
            let mut path = vec![folder.to_string()];
            walk(node.get("children"), &mut path, 0, &mut read);
        }
    }
    Ok(read)
}

fn walk(children: Option<&Value>, path: &mut Vec<String>, depth: usize, read: &mut Read<Bookmark>) {
    let Some(children) = children.and_then(Value::as_array) else {
        return;
    };
    for node in children {
        let name = node
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match node.get("type").and_then(Value::as_str) {
            Some("url") => {
                if read.items.len() >= MAX_BOOKMARKS {
                    read.skip("there were too many bookmarks");
                    continue;
                }
                match node.get("url").and_then(Value::as_str) {
                    Some(url) if web_url(url) => read.items.push(Bookmark {
                        url: url.to_string(),
                        title: name,
                        folders: path.clone(),
                    }),
                    _ => read.skip("not a web address"),
                }
            }
            Some("folder") if depth < MAX_DEPTH => {
                path.push(name);
                walk(node.get("children"), path, depth + 1, read);
                path.pop();
            }
            Some("folder") => read.skip("folders nested too deeply"),
            _ => read.skip("an entry of an unknown kind"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_are_read_in_order_with_their_folders() {
        let text = r#"{"checksum":"x","version":1,"roots":{
            "bookmark_bar":{"type":"folder","name":"Bookmarks bar","children":[
                {"type":"url","name":"A","url":"https://a.test/"},
                {"type":"folder","name":"Work","children":[
                    {"type":"url","name":"B","url":"https://b.test/x?y=1"},
                    {"type":"url","name":"js","url":"javascript:alert(1)"}]}]},
            "other":{"type":"folder","children":[
                {"type":"url","name":"C","url":"http://c.test/"},
                {"type":"weird"}]},
            "synced":{"type":"folder","children":[]}}}"#;
        let read = parse(text).unwrap();
        let got: Vec<(&str, &str, Vec<&str>)> = read
            .items
            .iter()
            .map(|b| {
                (
                    b.url.as_str(),
                    b.title.as_str(),
                    b.folders.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("https://a.test/", "A", vec!["Bookmarks bar"]),
                ("https://b.test/x?y=1", "B", vec!["Bookmarks bar", "Work"]),
                ("http://c.test/", "C", vec!["Other bookmarks"]),
            ]
        );
        assert_eq!(read.skipped.get("not a web address"), Some(&1));
        assert_eq!(read.skipped.get("an entry of an unknown kind"), Some(&1));
    }

    #[test]
    fn hostile_files_fail_or_are_bounded() {
        assert!(parse("").is_err());
        assert!(parse("[]").is_err());
        assert!(parse(r#"{"roots":1}"#).is_err());
        assert!(parse(r#"{"roots":{}}"#).unwrap().items.is_empty());
        assert!(
            parse(r#"{"roots":{"other":{"children":"x"}}}"#)
                .unwrap()
                .items
                .is_empty()
        );
        // Nesting deeper than MAX_DEPTH (but within JSON's recursion limit) is cut.
        let mut node = r#"{"type":"url","name":"deep","url":"https://d.test/"}"#.to_string();
        for _ in 0..(MAX_DEPTH + 5) {
            node = format!(r#"{{"type":"folder","name":"f","children":[{node}]}}"#);
        }
        let read = parse(&format!(
            r#"{{"roots":{{"other":{{"children":[{node}]}}}}}}"#
        ))
        .unwrap();
        assert!(read.items.is_empty());
        assert_eq!(read.skipped.get("folders nested too deeply"), Some(&1));
        // Far deeper nesting is refused by the JSON parser, without a stack overflow.
        let deep = "[".repeat(100_000);
        assert!(parse(&deep).is_err());
    }
}
