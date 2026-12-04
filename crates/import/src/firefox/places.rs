//! Firefox's bookmarks: the `moz_bookmarks` tree of `places.sqlite`, with addresses from
//! `moz_places`. Only rows that are bookmarks or folders are read; the same database
//! holds the browsing history (`moz_historyvisits`), which is never queried.

use crate::{Bookmark, Error, Read, db, web_url};
use std::collections::HashMap;
use std::path::Path;

const TYPE_BOOKMARK: i64 = 1;
const TYPE_FOLDER: i64 = 2;
/// Deepest folder nesting followed.
const MAX_DEPTH: usize = 32;
/// Most rows of the bookmark tree read.
const MAX_ROWS: usize = 200_000;

/// The roots shown to users, in Firefox's order, with their names.
const ROOTS: &[(&str, &str)] = &[
    ("toolbar_____", "Bookmarks Toolbar"),
    ("menu________", "Bookmarks Menu"),
    ("unfiled_____", "Other Bookmarks"),
    ("mobile______", "Mobile Bookmarks"),
];

struct Row {
    kind: i64,
    title: String,
    url: Option<String>,
}

/// Reads the bookmarks of the profile directory `profile`.
pub fn read_profile(profile: &Path) -> Result<Read<Bookmark>, Error> {
    let path = profile.join("places.sqlite");
    if !path.exists() {
        return Ok(Read::default());
    }
    let database = db::open(&path, "the bookmarks database")?;
    read_db(database.conn())
}

pub fn read_db(conn: &rusqlite::Connection) -> Result<Read<Bookmark>, Error> {
    let failed = |e: rusqlite::Error| Error(format!("cannot read the bookmarks: {e}"));
    let mut stmt = conn
        .prepare(
            "SELECT b.id, b.parent, b.type, b.title, b.guid, p.url FROM moz_bookmarks b \
             LEFT JOIN moz_places p ON b.fk = p.id \
             WHERE b.type IN (1, 2) ORDER BY b.parent, b.position, b.id",
        )
        .map_err(failed)?;
    let mut rows = stmt.query([]).map_err(failed)?;
    let mut nodes: HashMap<i64, Row> = HashMap::new();
    let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut roots: HashMap<String, i64> = HashMap::new();
    while let Some(row) = rows.next().map_err(failed)? {
        if nodes.len() >= MAX_ROWS {
            return Err(Error(format!(
                "the bookmarks database has more than {MAX_ROWS} entries"
            )));
        }
        let id: i64 = row.get(0).map_err(failed)?;
        let parent: i64 = row.get(1).unwrap_or(0);
        let guid: String = row.get(4).unwrap_or_default();
        if ROOTS.iter().any(|(g, _)| *g == guid) {
            roots.insert(guid, id);
        }
        nodes.insert(
            id,
            Row {
                kind: row.get(2).unwrap_or(0),
                title: row
                    .get::<_, Option<String>>(3)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                url: row.get(5).ok(),
            },
        );
        children.entry(parent).or_default().push(id);
    }
    let mut read = Read::default();
    for (guid, name) in ROOTS {
        if let Some(&root) = roots.get(*guid) {
            let mut path = vec![(*name).to_string()];
            walk(root, &nodes, &children, &mut path, 0, &mut read);
        }
    }
    Ok(read)
}

fn walk(
    folder: i64,
    nodes: &HashMap<i64, Row>,
    children: &HashMap<i64, Vec<i64>>,
    path: &mut Vec<String>,
    depth: usize,
    read: &mut Read<Bookmark>,
) {
    for id in children.get(&folder).into_iter().flatten() {
        let Some(node) = nodes.get(id) else { continue };
        match node.kind {
            TYPE_BOOKMARK => match node.url.as_deref() {
                Some(url) if web_url(url) => read.items.push(Bookmark {
                    url: url.to_string(),
                    title: node.title.clone(),
                    folders: path.clone(),
                }),
                _ => read.skip("not a web address"),
            },
            TYPE_FOLDER if depth < MAX_DEPTH => {
                path.push(node.title.clone());
                walk(*id, nodes, children, path, depth + 1, read);
                path.pop();
            }
            TYPE_FOLDER => read.skip("folders nested too deeply"),
            _ => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::tests::{file_with, temp_dir};

    /// The parts of Firefox's schema that are read, with its roots, a folder, bookmarks,
    /// a tag (under the tags root, which is not read) and history.
    pub(crate) const SAMPLE: &str = "
        CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url LONGVARCHAR, title LONGVARCHAR);
        CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER DEFAULT NULL,
            parent INTEGER, position INTEGER, title LONGVARCHAR, guid TEXT);
        CREATE TABLE moz_historyvisits (id INTEGER PRIMARY KEY, place_id INTEGER);
        INSERT INTO moz_places VALUES (1, 'https://a.test/', 'A'), (2, 'https://b.test/x', 'B'),
            (3, 'place:sort=8', 'Recent'), (4, 'https://tagged.test/', 'T'), (5, 'https://history.test/', 'H');
        INSERT INTO moz_historyvisits VALUES (1, 5);
        INSERT INTO moz_bookmarks VALUES
            (1, 2, NULL, 0, 0, '', 'root________'),
            (2, 2, NULL, 1, 0, 'menu', 'menu________'),
            (3, 2, NULL, 1, 1, 'toolbar', 'toolbar_____'),
            (4, 2, NULL, 1, 2, 'tags', 'tags________'),
            (5, 2, NULL, 1, 3, 'unfiled', 'unfiled_____'),
            (6, 1, 2, 3, 1, 'B on toolbar', 'b1'),
            (7, 1, 1, 3, 0, 'A on toolbar', 'b2'),
            (8, 2, NULL, 2, 0, 'Folder', 'f1'),
            (9, 1, 1, 8, 0, 'A again', 'b3'),
            (10, 1, 3, 5, 0, 'Smart', 'b4'),
            (11, 3, NULL, 5, 1, '', 'sep'),
            (12, 2, NULL, 4, 0, 'mytag', 't1'),
            (13, 1, 4, 12, 0, NULL, 't2');";

    #[test]
    fn bookmarks_are_read_in_tree_order_without_tags_or_history() {
        let dir = temp_dir("places");
        file_with(&dir, "places.sqlite", SAMPLE);
        let read = read_profile(&dir).unwrap();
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
                ("https://a.test/", "A on toolbar", vec!["Bookmarks Toolbar"]),
                (
                    "https://b.test/x",
                    "B on toolbar",
                    vec!["Bookmarks Toolbar"]
                ),
                (
                    "https://a.test/",
                    "A again",
                    vec!["Bookmarks Menu", "Folder"]
                ),
            ]
        );
        assert_eq!(read.skipped.get("not a web address"), Some(&1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cycle_in_the_tree_ends() {
        let dir = temp_dir("places-cycle");
        file_with(
            &dir,
            "places.sqlite",
            &format!(
                "{SAMPLE} UPDATE moz_bookmarks SET parent = 8 WHERE id = 3; UPDATE moz_bookmarks SET parent = 3 WHERE id = 8;"
            ),
        );
        // The toolbar is now inside its own subfolder; the walk is bounded by MAX_DEPTH.
        let read = read_profile(&dir).unwrap();
        assert!(read.items.len() < 200);
        assert!(read_profile(&dir.join("missing")).unwrap().items.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
