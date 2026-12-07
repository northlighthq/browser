//! Bookmark commands from the UI page: filing tabs' pages, editing, moving and removing
//! bookmarks and folders, and opening a folder as a group (ADR 0068). The rules are
//! `navigation::bookmarks`'; this file carries them out on the shell's lists, saves the
//! settings and pushes the state.

use super::*;
use crate::navigation::bookmarks::{self, Folder, Node, Rule, tree};

/// Most tabs a folder opens as a group at once.
const MAX_OPENED: usize = 50;

/// Saves and shows a change to the bookmarks, or says why there was none.
fn changed(result: Result<(), String>) -> Result<(), String> {
    result?;
    save_settings();
    push_state();
    Ok(())
}

/// Bookmarks the page of tab `id` at the top of `folder`, or moves its bookmark there.
/// Pages of private tabs and protected containers are refused, as by the ribbon.
pub(super) fn bookmark_tab(id: TabId, folder: Option<String>) -> Result<(), String> {
    changed(with_shell(|s| {
        let entry = s.entries.get(&id).ok_or_else(|| format!("no tab {id}"))?;
        if !records_history(s, entry.session) {
            return Err(
                "pages of private tabs and protected containers are not bookmarked".to_string(),
            );
        }
        let (url, title, favicon) = (
            entry.url.clone(),
            entry.title.clone(),
            entry.favicon.clone(),
        );
        if bookmarks::contains(&s.bookmarks, &url) {
            let node = Node::Bookmark(url);
            tree::move_nodes(
                &mut s.bookmarks,
                &mut s.bookmark_folders,
                &[node],
                folder.as_deref(),
                None,
            )
        } else {
            bookmarks::add(
                &mut s.bookmarks,
                &mut s.bookmark_folders,
                &url,
                &title,
                favicon.as_deref(),
                folder.as_deref(),
                syncing::now_ms(),
            )
        }
    }))
    .map_err(|e| format!("cannot bookmark tab {id}: {e}"))
}

/// Bookmarks the page of tab `id` unless it is, then asks the UI page to open the
/// bookmark card for it: Ctrl+D files a page in one step and never removes a bookmark
/// by accident.
pub(super) fn bookmark_card(w: WindowId, id: TabId) -> Result<(), String> {
    let url = with_shell(|s| s.entries.get(&id).map(|e| e.url.clone()))
        .ok_or_else(|| format!("no tab {id}"))?;
    if !with_shell(|s| bookmarks::contains(&s.bookmarks, &url)) {
        bookmark_tab(id, None)?;
    }
    // The card takes the keyboard, so the name can be typed at once.
    if let Some(view) = with_shell(|s| s.win(w).ui_view.clone()) {
        View::from(&view).request_focus();
    }
    send_to_ui(
        w,
        &serde_json::json!({ "type": "bookmark-card", "url": url }),
    );
    Ok(())
}

/// What the user can change of a bookmark, checked as the settings file is.
pub(super) struct BookmarkEdit {
    pub url: String,
    pub title: String,
    pub colour: Option<String>,
    pub icon: Option<String>,
    pub tags: Vec<String>,
    pub note: String,
    pub favourite: bool,
    pub workspace: Option<String>,
}

pub(super) fn edit_bookmark(edit: BookmarkEdit) -> Result<(), String> {
    changed(with_shell(|s| {
        let b = s
            .bookmarks
            .iter_mut()
            .find(|b| b.url == edit.url)
            .ok_or("there is no such bookmark")?;
        b.title = bookmarks::clean_title(&edit.title);
        b.colour = bookmarks::clean_colour(edit.colour.as_deref());
        b.icon = bookmarks::clean_icon(edit.icon.as_deref());
        b.tags = bookmarks::clean_tags(&edit.tags);
        b.note = bookmarks::clean_note(&edit.note);
        b.favourite = edit.favourite;
        b.workspace = bookmarks::clean_workspace(edit.workspace.as_deref());
        Ok(())
    }))
    .map_err(|e| format!("cannot change the bookmark: {e}"))
}

pub(super) fn move_bookmarks(
    nodes: Vec<Node>,
    folder: Option<String>,
    before: Option<Node>,
) -> Result<(), String> {
    changed(with_shell(|s| {
        tree::move_nodes(
            &mut s.bookmarks,
            &mut s.bookmark_folders,
            &nodes,
            folder.as_deref(),
            before.as_ref(),
        )
    }))
    .map_err(|e| format!("cannot move bookmarks: {e}"))
}

/// Removes bookmarks, and folders with everything in them.
pub(super) fn remove_bookmarks(nodes: Vec<Node>) -> Result<(), String> {
    changed(with_shell(|s| {
        for node in &nodes {
            match node {
                Node::Bookmark(url) => s.bookmarks.retain(|b| &b.url != url),
                Node::Folder(id) => {
                    let (folders, marks) = tree::subtree(&s.bookmarks, &s.bookmark_folders, id);
                    s.bookmarks.retain(|b| !marks.contains(&b.url));
                    s.bookmark_folders.retain(|f| !folders.contains(&f.id));
                }
            }
        }
        Ok(())
    }))
}

/// Makes a folder `name` at the end of `parent`, or a smart folder with `rule`.
pub(super) fn new_bookmark_folder(
    name: String,
    parent: Option<String>,
    rule: Option<Rule>,
) -> Result<(), String> {
    changed(with_shell(|s| {
        if s.bookmark_folders.len() >= bookmarks::MAX_FOLDERS {
            return Err(format!(
                "there are already {} folders",
                bookmarks::MAX_FOLDERS
            ));
        }
        let name = bookmarks::clean_name(&name).ok_or("a folder needs a name")?;
        let rule = match rule {
            Some(rule) => {
                Some(bookmarks::clean_rule(&rule).ok_or("a smart folder needs a tag or a site")?)
            }
            None => None,
        };
        let id = bookmark_files::new_folder_id(&s.bookmark_folders)?;
        // Made at the top level, then moved, so the move's checks apply.
        let order = tree::key_for_new(&mut s.bookmarks, &mut s.bookmark_folders, None, true);
        s.bookmark_folders.push(Folder {
            id: id.clone(),
            name,
            order,
            rule,
            ..Folder::default()
        });
        if parent.is_some() {
            let moved = tree::move_nodes(
                &mut s.bookmarks,
                &mut s.bookmark_folders,
                &[Node::Folder(id.clone())],
                parent.as_deref(),
                None,
            );
            if let Err(e) = moved {
                s.bookmark_folders.retain(|f| f.id != id);
                return Err(e);
            }
        }
        Ok(())
    }))
    .map_err(|e| format!("cannot make the folder: {e}"))
}

/// What the user can change of a folder.
pub(super) struct FolderEdit {
    pub id: String,
    pub name: String,
    pub colour: Option<String>,
    pub icon: Option<String>,
    pub workspace: Option<String>,
    pub rule: Option<Rule>,
}

pub(super) fn edit_bookmark_folder(edit: FolderEdit) -> Result<(), String> {
    changed(with_shell(|s| {
        let name = bookmarks::clean_name(&edit.name).ok_or("a folder needs a name")?;
        let rule = edit.rule.as_ref().and_then(bookmarks::clean_rule);
        let f = s
            .bookmark_folders
            .iter()
            .find(|f| f.id == edit.id)
            .ok_or("there is no such folder")?;
        // A folder that holds something cannot become smart: what it holds would be lost.
        if rule.is_some()
            && f.rule.is_none()
            && !tree::children(&s.bookmarks, &s.bookmark_folders, Some(&f.id)).is_empty()
        {
            return Err("a folder that holds bookmarks cannot become a smart folder".to_string());
        }
        let f = s
            .bookmark_folders
            .iter_mut()
            .find(|f| f.id == edit.id)
            .ok_or("there is no such folder")?;
        f.name = name;
        f.colour = bookmarks::clean_colour(edit.colour.as_deref());
        f.icon = bookmarks::clean_icon(edit.icon.as_deref());
        f.workspace = bookmarks::clean_workspace(edit.workspace.as_deref());
        f.rule = rule;
        Ok(())
    }))
    .map_err(|e| format!("cannot change the folder: {e}"))
}

pub(super) fn set_bookmark_folder_collapsed(id: String, collapsed: bool) -> Result<(), String> {
    changed(with_shell(|s| {
        let f = s
            .bookmark_folders
            .iter_mut()
            .find(|f| f.id == id)
            .ok_or("there is no such folder")?;
        f.collapsed = collapsed;
        Ok(())
    }))
}

/// Opens the bookmarks of folder `id` (or those a smart folder lists), at most
/// `MAX_OPENED`, as a new group named after it in the window's shown workspace.
pub(super) fn open_bookmark_folder(w: WindowId, id: String) -> Result<(), String> {
    let (name, urls) = with_shell(|s| {
        let f = s
            .bookmark_folders
            .iter()
            .find(|f| f.id == id)
            .ok_or_else(|| "there is no such folder".to_string())?;
        let urls: Vec<String> = match &f.rule {
            Some(rule) => bookmarks::smart::members(rule, &s.bookmarks)
                .into_iter()
                .map(|b| b.url.clone())
                .collect(),
            None => tree::children(&s.bookmarks, &s.bookmark_folders, Some(&f.id))
                .into_iter()
                .filter_map(|n| match n {
                    Node::Bookmark(url) => Some(url),
                    Node::Folder(_) => None,
                })
                .collect(),
        };
        Ok::<_, String>((f.name.clone(), urls))
    })?;
    if urls.is_empty() {
        return Err("the folder holds no bookmarks".to_string());
    }
    let before: std::collections::BTreeSet<TabId> =
        with_shell(|s| s.entries.keys().copied().collect());
    for url in urls.iter().take(MAX_OPENED) {
        new_tab(w, url, Open::Normal, None)?;
    }
    let opened: Vec<TabId> = with_shell(|s| {
        s.entries
            .keys()
            .copied()
            .filter(|t| !before.contains(t))
            .collect()
    });
    group_tabs(w, &opened)?;
    let group = with_shell(|s| {
        opened
            .first()
            .and_then(|t| s.entries.get(t))
            .and_then(|e| e.group)
    });
    if let Some(group) = group {
        rename_group(group, name)?;
    }
    Ok(())
}
