//! The folder tree: what is in a folder and in which order, moves, and the repair that
//! makes any set of bookmarks and folders a tree again (ADR 0069).
//!
//! Bookmarks and folders arrive from places that do not check one another: the settings
//! file, another device's records merged field by field, an imported file. Two devices
//! can move two folders into each other, or one can delete a folder another just moved a
//! bookmark into. `repair` resolves every such case the same way on every device, so
//! devices that hold the same records show the same tree.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{Bookmark, Folder, MAX_DEPTH, MAX_FOLDERS, order};

/// A bookmark (by address) or a folder (by id).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "BookmarkNode"))]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Node {
    Bookmark(String),
    Folder(String),
}

impl Node {
    /// Its identity, which breaks ties between equal position keys.
    fn identity(&self) -> &str {
        match self {
            Node::Bookmark(id) | Node::Folder(id) => id,
        }
    }
}

fn folder<'a>(folders: &'a [Folder], id: &str) -> Option<&'a Folder> {
    folders.iter().find(|f| f.id == id)
}

/// The folder `node` is in; none: the top level (or no such node).
pub fn parent_of<'a>(
    bookmarks: &'a [Bookmark],
    folders: &'a [Folder],
    node: &Node,
) -> Option<&'a str> {
    match node {
        Node::Bookmark(url) => bookmarks.iter().find(|b| &b.url == url)?.folder.as_deref(),
        Node::Folder(id) => folder(folders, id)?.parent.as_deref(),
    }
}

fn key_of<'a>(bookmarks: &'a [Bookmark], folders: &'a [Folder], node: &Node) -> &'a str {
    match node {
        Node::Bookmark(url) => bookmarks
            .iter()
            .find(|b| &b.url == url)
            .map_or("", |b| &b.order),
        Node::Folder(id) => folder(folders, id).map_or("", |f| &f.order),
    }
}

/// What folder `parent` holds (none: the top level), in order: by position key, then by
/// identity. A smart folder holds nothing (`smart::members` lists what it shows).
pub fn children(bookmarks: &[Bookmark], folders: &[Folder], parent: Option<&str>) -> Vec<Node> {
    let mut nodes: Vec<(&str, Node)> = folders
        .iter()
        .filter(|f| f.parent.as_deref() == parent)
        .map(|f| (f.order.as_str(), Node::Folder(f.id.clone())))
        .chain(
            bookmarks
                .iter()
                .filter(|b| b.folder.as_deref() == parent)
                .map(|b| (b.order.as_str(), Node::Bookmark(b.url.clone()))),
        )
        .collect();
    nodes.sort_by(|a, b| {
        a.0.cmp(b.0)
            .then_with(|| a.1.identity().cmp(b.1.identity()))
    });
    nodes.into_iter().map(|(_, n)| n).collect()
}

/// How deep folder `id` is: 1 at the top level. A folder in a cycle or under a missing
/// parent counts the folders up to where the walk stops.
pub fn depth(folders: &[Folder], id: &str) -> usize {
    let mut seen = BTreeSet::new();
    let mut at = Some(id);
    while let Some(here) = at {
        if !seen.insert(here) {
            break;
        }
        at = folder(folders, here).and_then(|f| f.parent.as_deref());
    }
    seen.len()
}

/// How many levels of folders `id` and those inside it span: 1 for a folder with no
/// folder inside.
fn height(folders: &[Folder], id: &str) -> usize {
    fn walk(folders: &[Folder], id: &str, seen: &mut BTreeSet<String>) -> usize {
        if !seen.insert(id.to_string()) {
            return 0;
        }
        1 + folders
            .iter()
            .filter(|f| f.parent.as_deref() == Some(id))
            .map(|f| walk(folders, &f.id, seen))
            .max()
            .unwrap_or(0)
    }
    walk(folders, id, &mut BTreeSet::new())
}

/// Whether folder `inner` is `outer` or inside it.
pub fn is_within(folders: &[Folder], inner: &str, outer: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut at = Some(inner);
    while let Some(here) = at {
        if here == outer {
            return true;
        }
        if !seen.insert(here) {
            return false;
        }
        at = folder(folders, here).and_then(|f| f.parent.as_deref());
    }
    false
}

/// Why `node` cannot go into folder `target` (none: the top level), if it cannot: the
/// folder must exist and not be smart, a folder cannot go into itself or a folder inside
/// it, and the tree cannot get deeper than `MAX_DEPTH`.
pub fn move_refusal(
    bookmarks: &[Bookmark],
    folders: &[Folder],
    node: &Node,
    target: Option<&str>,
) -> Option<String> {
    match node {
        Node::Bookmark(url) if !bookmarks.iter().any(|b| &b.url == url) => {
            return Some("there is no such bookmark".to_string());
        }
        Node::Folder(id) if folder(folders, id).is_none() => {
            return Some("there is no such folder".to_string());
        }
        _ => {}
    }
    let target = target?;
    let Some(into) = folder(folders, target) else {
        return Some("the folder it was moved to does not exist".to_string());
    };
    if into.rule.is_some() {
        return Some("a smart folder lists bookmarks by tag or site and holds none".to_string());
    }
    if let Node::Folder(id) = node {
        if is_within(folders, target, id) {
            return Some("a folder cannot go into itself or a folder inside it".to_string());
        }
        if depth(folders, target) + height(folders, id) > MAX_DEPTH {
            return Some(format!("folders are nested at most {MAX_DEPTH} deep"));
        }
    }
    None
}

fn set_place(
    bookmarks: &mut [Bookmark],
    folders: &mut [Folder],
    node: &Node,
    parent: Option<&str>,
    key: String,
) {
    match node {
        Node::Bookmark(url) => {
            if let Some(b) = bookmarks.iter_mut().find(|b| &b.url == url) {
                b.folder = parent.map(str::to_string);
                b.order = key;
            }
        }
        Node::Folder(id) => {
            if let Some(f) = folders.iter_mut().find(|f| &f.id == id) {
                f.parent = parent.map(str::to_string);
                f.order = key;
            }
        }
    }
}

/// Moves `nodes`, in their order, into folder `target` (none: the top level) before
/// `before` (none: at the end). Nothing moves if any of them cannot (`move_refusal`).
/// The moved items get keys between their new neighbours; if there is no room, every
/// item of the folder gets a fresh key.
pub fn move_nodes(
    bookmarks: &mut [Bookmark],
    folders: &mut [Folder],
    nodes: &[Node],
    target: Option<&str>,
    before: Option<&Node>,
) -> Result<(), String> {
    for node in nodes {
        if let Some(why) = move_refusal(bookmarks, folders, node, target) {
            return Err(why);
        }
    }
    if let Some(before) = before
        && !nodes.contains(before)
        && parent_of(bookmarks, folders, before) != target
    {
        return Err("the place to move to is not in that folder".to_string());
    }
    let moving: BTreeSet<&Node> = nodes.iter().collect();
    let mut siblings: Vec<Node> = children(bookmarks, folders, target)
        .into_iter()
        .filter(|n| !moving.contains(n))
        .collect();
    let at = match before {
        // Before one of the moved items: where the first item after it that stays is.
        Some(b) if moving.contains(b) => {
            let all = children(bookmarks, folders, target);
            let from = all.iter().position(|n| n == b).unwrap_or(all.len());
            all[from..]
                .iter()
                .find(|n| !moving.contains(n))
                .and_then(|n| siblings.iter().position(|s| s == n))
                .unwrap_or(siblings.len())
        }
        Some(b) => siblings
            .iter()
            .position(|s| s == b)
            .unwrap_or(siblings.len()),
        None => siblings.len(),
    };
    let low = at
        .checked_sub(1)
        .map(|i| key_of(bookmarks, folders, &siblings[i]).to_string());
    let high = siblings
        .get(at)
        .map(|n| key_of(bookmarks, folders, n).to_string());
    let mut keys = Vec::with_capacity(nodes.len());
    let mut last = low.clone();
    for _ in nodes {
        match order::between(last.as_deref(), high.as_deref()) {
            Some(key) => {
                last = Some(key.clone());
                keys.push(key);
            }
            None => break,
        }
    }
    if keys.len() == nodes.len() {
        for (node, key) in nodes.iter().zip(keys) {
            set_place(bookmarks, folders, node, target, key);
        }
    } else {
        // No room: the folder's items, the moved ones in place, get fresh keys.
        let mut all: Vec<Node> = siblings.drain(..at).collect();
        all.extend(nodes.iter().cloned());
        all.append(&mut siblings);
        for (node, key) in all.iter().zip(order::spread(all.len())) {
            set_place(bookmarks, folders, node, target, key);
        }
    }
    Ok(())
}

/// The key for an item added at the start of folder `parent` (`at_end`: at its end).
pub fn key_for_new(
    bookmarks: &mut [Bookmark],
    folders: &mut [Folder],
    parent: Option<&str>,
    at_end: bool,
) -> String {
    let siblings = children(bookmarks, folders, parent);
    let edge = if at_end {
        siblings.last()
    } else {
        siblings.first()
    };
    let edge_key = edge.map(|n| key_of(bookmarks, folders, n).to_string());
    let key = if at_end {
        order::between(edge_key.as_deref(), None)
    } else {
        order::between(None, edge_key.as_deref())
    };
    if let Some(key) = key {
        return key;
    }
    // No room at the edge: spread the folder's keys, leaving the first or last for it.
    let keys = order::spread(siblings.len() + 1);
    let (mine, theirs) = if at_end {
        (keys[siblings.len()].clone(), &keys[..siblings.len()])
    } else {
        (keys[0].clone(), &keys[1..])
    };
    for (node, key) in siblings.iter().zip(theirs) {
        set_place(bookmarks, folders, node, parent, key.clone());
    }
    mine
}

/// Folder `id` and every folder inside it, and every bookmark in them.
pub fn subtree(bookmarks: &[Bookmark], folders: &[Folder], id: &str) -> (Vec<String>, Vec<String>) {
    let inside: Vec<String> = folders
        .iter()
        .filter(|f| is_within(folders, &f.id, id))
        .map(|f| f.id.clone())
        .collect();
    let marks = bookmarks
        .iter()
        .filter(|b| b.folder.as_ref().is_some_and(|f| inside.contains(f)))
        .map(|b| b.url.clone())
        .collect();
    (inside, marks)
}

/// Makes `bookmarks` and `folders` a tree within the limits, the same way on every
/// device: folders past `MAX_FOLDERS` are dropped (their contents go to the top level);
/// a folder or bookmark whose folder is missing or smart goes to the top level; a cycle
/// is broken by moving its folder with the smallest id to the top level; a folder deeper
/// than `MAX_DEPTH` goes to the top level with its contents; every folder whose items
/// have a missing or invalid key gets fresh keys, in the order the items had. Returns a
/// warning for each change, naming no address.
pub fn repair(bookmarks: &mut [Bookmark], folders: &mut Vec<Folder>) -> Vec<String> {
    let mut warnings = Vec::new();
    if folders.len() > MAX_FOLDERS {
        warnings.push(format!(
            "ignoring {} bookmark folders: there are more than {MAX_FOLDERS}",
            folders.len() - MAX_FOLDERS
        ));
        folders.truncate(MAX_FOLDERS);
    }
    let usable: BTreeSet<String> = folders
        .iter()
        .filter(|f| f.rule.is_none())
        .map(|f| f.id.clone())
        .collect();
    let mut lost = 0;
    for f in folders.iter_mut() {
        if f.parent
            .as_ref()
            .is_some_and(|p| !usable.contains(p) || *p == f.id)
        {
            f.parent = None;
            lost += 1;
        }
    }
    for b in bookmarks.iter_mut() {
        if b.folder.as_ref().is_some_and(|p| !usable.contains(p)) {
            b.folder = None;
            lost += 1;
        }
    }
    if lost > 0 {
        warnings.push(format!(
            "{lost} bookmarks or folders were in a missing or smart folder and moved to the top"
        ));
    }
    // Cycles: a walk up from a folder that comes back to a folder it saw.
    loop {
        let parents: BTreeMap<&str, &str> = folders
            .iter()
            .filter_map(|f| Some((f.id.as_str(), f.parent.as_deref()?)))
            .collect();
        let mut cycle: Option<String> = None;
        for start in parents.keys() {
            let mut path = vec![*start];
            let mut at = *start;
            while let Some(next) = parents.get(at) {
                if let Some(i) = path.iter().position(|p| p == next) {
                    cycle = path[i..].iter().min().map(|s| s.to_string());
                    break;
                }
                path.push(next);
                at = next;
            }
            if cycle.is_some() {
                break;
            }
        }
        let Some(smallest) = cycle else { break };
        if let Some(f) = folders.iter_mut().find(|f| f.id == smallest) {
            f.parent = None;
        }
        warnings
            .push("two bookmark folders were inside each other; one moved to the top".to_string());
    }
    // Depth: the shallowest folder past the limit moves up, then the next.
    loop {
        let deep = folders
            .iter()
            .map(|f| (depth(folders, &f.id), f.id.clone()))
            .filter(|(d, _)| *d > MAX_DEPTH)
            .min();
        let Some((_, id)) = deep else { break };
        if let Some(f) = folders.iter_mut().find(|f| f.id == id) {
            f.parent = None;
        }
        warnings.push(format!(
            "a bookmark folder was nested deeper than {MAX_DEPTH} and moved to the top"
        ));
    }
    // Keys: a folder with an item lacking a valid key gets fresh keys for all of them,
    // valid ones first in their order, then the others in the order they were read.
    let parents: BTreeSet<Option<String>> = std::iter::once(None)
        .chain(folders.iter().map(|f| Some(f.id.clone())))
        .collect();
    for parent in parents {
        let mut items: Vec<(Option<String>, usize, Node)> = Vec::new();
        for (i, f) in folders
            .iter()
            .enumerate()
            .filter(|(_, f)| f.parent == parent)
        {
            items.push((
                order::valid(&f.order).then(|| f.order.clone()),
                i,
                Node::Folder(f.id.clone()),
            ));
        }
        for (i, b) in bookmarks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.folder == parent)
        {
            items.push((
                order::valid(&b.order).then(|| b.order.clone()),
                folders.len() + i,
                Node::Bookmark(b.url.clone()),
            ));
        }
        if items.iter().all(|(key, _, _)| key.is_some()) {
            continue;
        }
        items.sort_by(|a, b| match (&a.0, &b.0) {
            (Some(x), Some(y)) => x.cmp(y).then_with(|| a.2.identity().cmp(b.2.identity())),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.1.cmp(&b.1),
        });
        for ((_, _, node), key) in items.iter().zip(order::spread(items.len())) {
            set_place(bookmarks, folders, node, parent.as_deref(), key);
        }
    }
    warnings
}

#[cfg(test)]
mod tests;
