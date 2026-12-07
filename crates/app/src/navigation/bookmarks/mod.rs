//! Bookmarks: pages the user keeps, kept in `settings.json` (ADR 0028), in folders
//! with colours, icons, tags and notes (ADR 0069).
//!
//! Unlike the session history (`history`), bookmarks persist, so they are readable on
//! disk like the rest of the settings until an encrypted store holds them. They are
//! therefore kept small and checked whenever they are read from the profile or from
//! another device: only web addresses, bounded lengths, no duplicates, at most
//! `MAX_BOOKMARKS`, icons and colours from fixed lists, and a tree (`tree::repair`).
//!
//! A bookmark is identified by its address: there is one per address, and sync keys it
//! by its address as builds before folders did.

pub mod netscape;
pub mod order;
pub mod smart;
pub mod tree;

use serde::{Deserialize, Serialize};

pub use tree::Node;

/// Most bookmarks kept; adding one more is refused.
pub const MAX_BOOKMARKS: usize = 2000;
/// Most folders, smart folders included.
pub const MAX_FOLDERS: usize = 500;
/// Deepest nesting of folders: a folder at the top level is at depth 1.
pub const MAX_DEPTH: usize = 8;
/// Longest address kept, in bytes. Longer ones are refused rather than cut, so a
/// bookmark never opens a different page than the one saved.
pub const MAX_URL_BYTES: usize = 4096;
/// Longest title kept, in characters; longer titles are cut.
pub const MAX_TITLE_CHARS: usize = 300;
/// Longest folder name, in characters.
pub const MAX_NAME_CHARS: usize = 100;
/// Most tags on one bookmark, and the longest tag in characters.
pub const MAX_TAGS: usize = 16;
pub const MAX_TAG_CHARS: usize = 32;
/// Longest note, in characters.
pub const MAX_NOTE_CHARS: usize = 2000;
/// Longest favicon kept, in bytes of its `data:` URL. The browser re-encodes favicons
/// as small PNGs (`FAVICON_SIZE` in `shell`), far below this; a larger one is not kept.
pub const MAX_FAVICON_BYTES: usize = 16 * 1024;
/// The only kind of favicon kept: a PNG the browser re-encoded, base64 in a `data:` URL.
const FAVICON_PREFIX: &str = "data:image/png;base64,";

/// The icons a bookmark or folder can show instead of its favicon or the folder
/// symbol: names of the UI's own icons (`ui/src/components/icons.tsx`), so a value
/// from the profile or another device is never anything the UI would load.
pub const ICONS: &[&str] = &[
    "star",
    "heart",
    "book",
    "briefcase",
    "code",
    "home",
    "globe",
    "folder",
    "file",
    "archive",
    "bell",
    "camera",
    "map_pin",
    "monitor",
    "sparkle",
    "key",
    "shield",
    "puzzle",
    "disc",
    "user",
    "gear",
    "layers",
    "box",
    "link",
];

/// The colours a bookmark or folder can have: the swatches of groups and workspaces
/// (`spaces::Color`), drawn by the UI through the same tokens.
pub const COLOURS: &[&str] = &[
    "blue", "green", "yellow", "orange", "red", "pink", "purple", "gray",
];

/// A saved page: its address, the title it had when saved and the site's favicon (so
/// the new tab page shows its logo without the site being open), and where and how
/// the user filed it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
    /// The folder it is in; none: the top level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Its position in its folder (`order`); empty in files from before folders.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub order: String,
    /// One of `COLOURS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<String>,
    /// One of `ICONS`; none: the site's favicon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Lowercase words without commas (`clean_tags`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Shown as a tile at the top of the sidebar's bookmarks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favourite: bool,
    /// The name of the workspace it belongs to; none: every workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// When it was added, in milliseconds since the epoch; 0 for bookmarks from before
    /// folders.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(test, ts(type = "number"))]
    pub added: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What a smart folder lists: bookmarks with the tag, on the site, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SmartRule"))]
#[serde(deny_unknown_fields)]
pub struct Rule {
    #[serde(default)]
    pub tag: Option<String>,
    /// A host; its subdomains match too.
    #[serde(default)]
    pub site: Option<String>,
}

/// A folder of bookmarks, or with a `rule` a smart folder, which holds nothing and
/// lists the bookmarks the rule matches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "BookmarkFolder"))]
#[serde(deny_unknown_fields)]
pub struct Folder {
    /// `f` and 16 lowercase hexadecimal digits (`valid_folder_id`).
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub order: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Closed in the sidebar; this device's alone, never synced.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
}

/// A page kept to read later, with an offline copy in the profile (ADR 0069).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct ReadLater {
    /// 16 lowercase hexadecimal digits; also the copy's file name.
    pub id: String,
    pub url: String,
    pub title: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub added: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read: bool,
    /// Size of its offline copy in bytes; none: no copy (not taken yet, refused, or
    /// lost).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(type = "number | null"))]
    pub copy: Option<u64>,
}

/// Most pages kept to read later.
pub const MAX_READ_LATER: usize = 200;

/// Whether `favicon` can be kept with a bookmark: a PNG `data:` URL of plain base64,
/// at most `MAX_FAVICON_BYTES` long. Anything else (another type, markup, a remote
/// address) is never written to the settings file nor put in a page.
pub fn valid_favicon(favicon: &str) -> bool {
    favicon.len() <= MAX_FAVICON_BYTES
        && favicon.strip_prefix(FAVICON_PREFIX).is_some_and(|data| {
            !data.is_empty()
                && data
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        })
}

/// Records `favicon` as the favicon of the bookmark of `url`, if there is one and the
/// favicon can be kept. Returns whether a bookmark changed.
pub fn set_favicon(bookmarks: &mut [Bookmark], url: &str, favicon: &str) -> bool {
    if !valid_favicon(favicon) {
        return false;
    }
    match bookmarks.iter_mut().find(|b| b.url == url) {
        Some(b) if b.favicon.as_deref() != Some(favicon) => {
            b.favicon = Some(favicon.to_string());
            true
        }
        _ => false,
    }
}

/// Why `url` cannot be bookmarked, if it cannot: only `http` and `https` addresses of a
/// bounded length, without control characters.
pub fn refusal(url: &str) -> Option<String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Some("only web addresses can be bookmarked".to_string());
    }
    if url.len() > MAX_URL_BYTES {
        return Some(format!("the address is longer than {MAX_URL_BYTES} bytes"));
    }
    if url.chars().any(char::is_control) {
        return Some("the address contains control characters".to_string());
    }
    None
}

/// Whether `url` is bookmarked.
pub fn contains(bookmarks: &[Bookmark], url: &str) -> bool {
    bookmarks.iter().any(|b| b.url == url)
}

/// Bookmarks `url` with `title` and the page's `favicon` (kept if valid) at the top of
/// folder `folder` (none: the top level), added at `now` (milliseconds since the
/// epoch). Returns why it cannot be: a bookmark of the address exists, the address is
/// refused, the folder cannot hold it, or the list is full.
pub fn add(
    bookmarks: &mut Vec<Bookmark>,
    folders: &mut [Folder],
    url: &str,
    title: &str,
    favicon: Option<&str>,
    folder: Option<&str>,
    now: u64,
) -> Result<(), String> {
    if contains(bookmarks, url) {
        return Err("the page is already bookmarked".to_string());
    }
    if let Some(why) = refusal(url) {
        return Err(why);
    }
    if bookmarks.len() >= MAX_BOOKMARKS {
        return Err(format!(
            "there are already {MAX_BOOKMARKS} bookmarks; remove one first"
        ));
    }
    if let Some(id) = folder {
        match folders.iter().find(|f| f.id == id) {
            None => return Err("the folder does not exist".to_string()),
            Some(f) if f.rule.is_some() => {
                return Err(
                    "a smart folder lists bookmarks by tag or site and holds none".to_string(),
                );
            }
            Some(_) => {}
        }
    }
    let order = tree::key_for_new(bookmarks, folders, folder, false);
    bookmarks.push(Bookmark {
        url: url.to_string(),
        title: clean_title(title),
        favicon: favicon.filter(|f| valid_favicon(f)).map(str::to_string),
        folder: folder.map(str::to_string),
        order,
        added: now,
        ..Bookmark::default()
    });
    Ok(())
}

/// Bookmarks `url` at the top of the top level (see `add`), or removes its bookmark if
/// it has one. Returns whether the page is bookmarked afterwards, or why it cannot be.
pub fn toggle(
    bookmarks: &mut Vec<Bookmark>,
    folders: &mut [Folder],
    url: &str,
    title: &str,
    favicon: Option<&str>,
    now: u64,
) -> Result<bool, String> {
    if let Some(i) = bookmarks.iter().position(|b| b.url == url) {
        bookmarks.remove(i);
        return Ok(false);
    }
    add(bookmarks, folders, url, title, favicon, None, now).map(|()| true)
}

/// `title` without control characters, cut to `MAX_TITLE_CHARS`.
pub fn clean_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect()
}

/// A folder's name: trimmed, without control characters, cut to `MAX_NAME_CHARS`;
/// none if nothing is left.
pub fn clean_name(name: &str) -> Option<String> {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// A tag as kept: trimmed and lowercased, without control characters, commas or `"`
/// (tags are written into bookmark files as one comma-separated attribute); none if it
/// is empty or longer than `MAX_TAG_CHARS`.
pub fn clean_tag(tag: &str) -> Option<String> {
    let tag = tag.trim().to_lowercase();
    let ok = !tag.is_empty()
        && tag.chars().count() <= MAX_TAG_CHARS
        && !tag.chars().any(|c| c.is_control() || c == ',' || c == '"');
    ok.then_some(tag)
}

/// `tags` as kept: each cleaned (`clean_tag`), repeats and unusable ones dropped, at
/// most `MAX_TAGS`.
pub fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for tag in tags.iter().filter_map(|t| clean_tag(t)) {
        if !kept.contains(&tag) && kept.len() < MAX_TAGS {
            kept.push(tag);
        }
    }
    kept
}

/// A note as kept: control characters other than line breaks and tabs removed, cut to
/// `MAX_NOTE_CHARS`.
pub fn clean_note(note: &str) -> String {
    note.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(MAX_NOTE_CHARS)
        .collect()
}

/// `colour` if it is one of `COLOURS`.
pub fn clean_colour(colour: Option<&str>) -> Option<String> {
    colour.filter(|c| COLOURS.contains(c)).map(str::to_string)
}

/// `icon` if it is one of `ICONS`.
pub fn clean_icon(icon: Option<&str>) -> Option<String> {
    icon.filter(|i| ICONS.contains(i)).map(str::to_string)
}

/// A workspace name as kept: cleaned like a folder name.
pub fn clean_workspace(name: Option<&str>) -> Option<String> {
    name.and_then(clean_name)
}

/// Whether `id` is a folder id: `f` and 16 lowercase hexadecimal digits.
pub fn valid_folder_id(id: &str) -> bool {
    id.len() == 17
        && id.starts_with('f')
        && id[1..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A folder id from 8 random bytes.
pub fn folder_id(random: [u8; 8]) -> String {
    let mut id = String::from("f");
    for b in random {
        id.push_str(&format!("{b:02x}"));
    }
    id
}

/// A smart folder's rule as kept: the tag cleaned, the site lowercased and without a
/// scheme, path or `www.`; none if neither is left.
pub fn clean_rule(rule: &Rule) -> Option<Rule> {
    let tag = rule.tag.as_deref().and_then(clean_tag);
    let site = rule.site.as_deref().and_then(|s| {
        let s = s.trim().to_ascii_lowercase();
        let s = s.split_once("://").map_or(s.as_str(), |(_, r)| r);
        let s = s.split(['/', '?', '#']).next().unwrap_or("");
        let s = s.strip_prefix("www.").unwrap_or(s);
        let ok = !s.is_empty()
            && s.len() <= 253
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
        ok.then(|| s.to_string())
    });
    (tag.is_some() || site.is_some()).then_some(Rule { tag, site })
}

/// The bookmarks and folders read from the profile or another device that can be kept,
/// with a warning for each one dropped or changed: refused addresses, repeats and
/// bookmarks past `MAX_BOOKMARKS`; folders with a bad id or no name, repeated ids;
/// then the tree repaired (`tree::repair`). Titles, names, tags and notes are cleaned
/// as when they are set; a favicon, icon or colour that cannot be kept is dropped.
/// Bookmarks from before folders get keys in their order, so they keep it.
pub fn sanitized(
    read: Vec<Bookmark>,
    read_folders: Vec<Folder>,
) -> (Vec<Bookmark>, Vec<Folder>, Vec<String>) {
    let mut kept: Vec<Bookmark> = Vec::new();
    let mut warnings = Vec::new();
    for (index, bookmark) in read.into_iter().enumerate() {
        let problem = if let Some(why) = refusal(&bookmark.url) {
            Some(why)
        } else if contains(&kept, &bookmark.url) {
            Some("it repeats an earlier bookmark".to_string())
        } else if kept.len() >= MAX_BOOKMARKS {
            Some(format!("there are more than {MAX_BOOKMARKS} bookmarks"))
        } else {
            None
        };
        match problem {
            // The address is not printed: it may be long, and it is browsing data.
            Some(why) => warnings.push(format!("ignoring bookmark {}: {why}", index + 1)),
            None => kept.push(Bookmark {
                title: clean_title(&bookmark.title),
                favicon: bookmark.favicon.filter(|f| valid_favicon(f)),
                folder: bookmark.folder.filter(|f| valid_folder_id(f)),
                colour: clean_colour(bookmark.colour.as_deref()),
                icon: clean_icon(bookmark.icon.as_deref()),
                tags: clean_tags(&bookmark.tags),
                note: clean_note(&bookmark.note),
                workspace: clean_workspace(bookmark.workspace.as_deref()),
                ..bookmark
            }),
        }
    }
    let mut folders: Vec<Folder> = Vec::new();
    for (index, folder) in read_folders.into_iter().enumerate() {
        let name = clean_name(&folder.name);
        let problem = if !valid_folder_id(&folder.id) {
            Some("its id is not one the browser makes")
        } else if folders.iter().any(|f| f.id == folder.id) {
            Some("it repeats an earlier folder")
        } else if name.is_none() {
            Some("it has no name")
        } else {
            None
        };
        match (problem, name) {
            (None, Some(name)) => folders.push(Folder {
                name,
                parent: folder.parent.filter(|p| valid_folder_id(p)),
                colour: clean_colour(folder.colour.as_deref()),
                icon: clean_icon(folder.icon.as_deref()),
                workspace: clean_workspace(folder.workspace.as_deref()),
                rule: folder.rule.as_ref().and_then(clean_rule),
                ..folder
            }),
            (problem, _) => warnings.push(format!(
                "ignoring bookmark folder {}: {}",
                index + 1,
                problem.unwrap_or("it has no name")
            )),
        }
    }
    warnings.extend(tree::repair(&mut kept, &mut folders));
    (kept, folders, warnings)
}

/// Whether `id` is a read-later id: 16 lowercase hexadecimal digits.
pub fn valid_read_later_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The read-later items read from the profile that can be kept, in their order, with a
/// warning for each one dropped: a bad id, a refused address, a repeated id or address,
/// or past `MAX_READ_LATER`.
pub fn sanitized_read_later(read: Vec<ReadLater>) -> (Vec<ReadLater>, Vec<String>) {
    let mut kept: Vec<ReadLater> = Vec::new();
    let mut warnings = Vec::new();
    for (index, item) in read.into_iter().enumerate() {
        let problem = if !valid_read_later_id(&item.id) {
            Some("its id is not one the browser makes".to_string())
        } else if let Some(why) = refusal(&item.url) {
            Some(why)
        } else if kept.iter().any(|k| k.id == item.id || k.url == item.url) {
            Some("it repeats an earlier item".to_string())
        } else if kept.len() >= MAX_READ_LATER {
            Some(format!("there are more than {MAX_READ_LATER} items"))
        } else {
            None
        };
        match problem {
            Some(why) => warnings.push(format!("ignoring read-later item {}: {why}", index + 1)),
            None => kept.push(ReadLater {
                title: clean_title(&item.title),
                ..item
            }),
        }
    }
    (kept, warnings)
}

#[cfg(test)]
mod tests;
