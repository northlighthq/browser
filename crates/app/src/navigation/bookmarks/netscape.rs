//! The Netscape bookmark file, which every browser imports and exports (ADR 0069).
//!
//! An imported file is hostile input: anyone can hand the user one. It is never
//! rendered or parsed as a document; a tokenizer reads the few elements that carry
//! bookmarks (`<DL>`, `<H3>`, `<A>`, `<DD>`) in one pass over the text, with limits on
//! size, count and depth, and the rest of the file is ignored. Every value then goes
//! through the checks bookmarks from the settings file get.

use super::{
    Bookmark, Folder, MAX_BOOKMARKS, MAX_DEPTH, MAX_FOLDERS, clean_name, clean_note, clean_tags,
    clean_title, contains, refusal, tree, valid_favicon,
};

/// Largest file read, in bytes.
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
/// Most lists open at once that are followed; a file nesting more is read as if the
/// deeper ones were part of the deepest followed (folders are limited far below this).
const MAX_LISTS: usize = 64;
/// Latest `ADD_DATE` taken, in seconds since the epoch (the start of 2100); later or
/// unreadable dates count as unknown.
const MAX_ADD_DATE: u64 = 4_102_444_800;

/// A folder read from a file: its name and the index of the folder it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFolder {
    pub name: String,
    pub parent: Option<usize>,
}

/// A bookmark read from a file, already checked: a web address, a cleaned title,
/// tags and note, a favicon only if it can be kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadBookmark {
    pub folder: Option<usize>,
    pub url: String,
    pub title: String,
    /// Milliseconds since the epoch; 0 if the file did not say.
    pub added: u64,
    pub tags: Vec<String>,
    pub favicon: Option<String>,
    pub note: String,
}

/// What a file held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    pub folders: Vec<ReadFolder>,
    pub bookmarks: Vec<ReadBookmark>,
    /// Links that are not web addresses (`javascript:`, `place:`, `data:`, ...), or
    /// too long, or with control characters.
    pub refused: usize,
    /// Bookmarks and folders past the limits, not read.
    pub skipped: usize,
}

/// Why a file was not read at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    TooLarge(usize),
    NotABookmarkFile,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::TooLarge(n) => write!(
                f,
                "the file is {n} bytes; bookmark files of at most {MAX_FILE_BYTES} bytes are read"
            ),
            ReadError::NotABookmarkFile => {
                write!(
                    f,
                    "the file is not a bookmark file (it has no bookmark list)"
                )
            }
        }
    }
}

/// `text` with the character references bookmark files use decoded, once: the five
/// of XML, `&apos;`, `&nbsp;` and numeric references to characters other than NUL and
/// surrogates. Anything else is kept as written.
pub fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[..rest.len().min(12)].find(';');
        let decoded = end.and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => {
                    let number = name.strip_prefix('#')?;
                    let value = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse::<u32>().ok()?,
                    };
                    char::from_u32(value).filter(|c| *c != '\0')
                }
            }?;
            Some((c, end + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` escaped for an attribute or element text of a bookmark file.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A start or end tag: its name in lowercase and its attributes (names lowercase,
/// values decoded).
struct Tag {
    name: String,
    end: bool,
    attributes: Vec<(String, String)>,
}

impl Tag {
    fn get(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Reads the tag starting at `text[0]` (`<`); returns it and its length, or none for a
/// comment, declaration or stray `<` (with the length to skip).
fn tag(text: &str) -> (Option<Tag>, usize) {
    let bytes = text.as_bytes();
    if text.starts_with("<!--") {
        return (None, text.find("-->").map_or(text.len(), |e| e + 3));
    }
    let mut i = 1;
    let end = bytes.get(i) == Some(&b'/');
    if end {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
        i += 1;
    }
    if i == start {
        // A declaration (`<!DOCTYPE`) or a stray `<`: skip to its `>`, or just the `<`.
        if bytes.get(1) == Some(&b'!') {
            return (None, text.find('>').map_or(text.len(), |e| e + 1));
        }
        return (None, 1);
    }
    let name = text[start..i].to_ascii_lowercase();
    let mut attributes = Vec::new();
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        match bytes.get(i) {
            None => break,
            Some(b'>') => {
                i += 1;
                break;
            }
            Some(b'/') => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let name_start = i;
        while i < bytes.len()
            && !matches!(bytes[i], b'=' | b'>' | b'/')
            && !bytes[i].is_ascii_whitespace()
        {
            i += 1;
        }
        let attr = text[name_start..i].to_ascii_lowercase();
        let mut value = String::new();
        if bytes.get(i) == Some(&b'=') {
            i += 1;
            match bytes.get(i) {
                Some(&q @ (b'"' | b'\'')) => {
                    let close = text[i + 1..]
                        .find(q as char)
                        .map_or(text.len(), |e| i + 1 + e);
                    value = decode(&text[i + 1..close]);
                    i = (close + 1).min(text.len());
                }
                _ => {
                    let value_start = i;
                    while i < bytes.len() && bytes[i] != b'>' && !bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    value = decode(&text[value_start..i]);
                }
            }
        }
        if attr.is_empty() {
            // Not an attribute: step over the character so the loop always advances.
            i += 1;
        } else {
            attributes.push((attr, value));
        }
    }
    (
        Some(Tag {
            name,
            end,
            attributes,
        }),
        i,
    )
}

/// The text from `text`'s start up to the next `<`, decoded and with runs of white
/// space made one space.
fn text_until_tag(text: &str) -> (String, usize) {
    let end = text.find('<').unwrap_or(text.len());
    let decoded = decode(&text[..end]);
    (
        decoded.split_whitespace().collect::<Vec<_>>().join(" "),
        end,
    )
}

fn add_date(value: Option<&str>) -> u64 {
    value
        .filter(|v| !v.is_empty() && v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s <= MAX_ADD_DATE)
        .map_or(0, |s| s * 1000)
}

/// Reads a bookmark file. Folders deeper than `MAX_DEPTH - 1` (they go inside the
/// folder the import makes) are joined into the deepest one allowed; bookmarks and
/// folders past `MAX_BOOKMARKS` and `MAX_FOLDERS` are counted, not read.
pub fn read(text: &str) -> Result<Read, ReadError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(ReadError::TooLarge(text.len()));
    }
    let mut read = Read::default();
    // The folders open around the current place; `None` for a list that is not a
    // folder's (the outermost, or one the file opened without a heading), so that its
    // end closes it and nothing else.
    let mut open: Vec<Option<usize>> = Vec::new();
    // The heading read last, which the next list belongs to (`Some(None)`: a folder
    // past the limits, whose contents go to the current folder).
    let mut heading: Option<Option<usize>> = None;
    // Lists opened beyond `MAX_LISTS` levels: counted, so their ends match, not kept.
    let mut too_deep = 0usize;
    let mut lists = 0usize;
    let mut i = 0;
    while let Some(at) = text[i..].find('<') {
        i += at;
        let (found, len) = tag(&text[i..]);
        i += len.max(1);
        let Some(tag) = found else { continue };
        let current = open.iter().rev().flatten().next().copied();
        match (tag.name.as_str(), tag.end) {
            ("dl", false) => {
                lists += 1;
                let folder = heading.take().flatten();
                if open.len() >= MAX_LISTS {
                    too_deep += 1;
                } else {
                    open.push(folder);
                }
            }
            ("dl", true) => {
                if too_deep > 0 {
                    too_deep -= 1;
                } else {
                    open.pop();
                }
            }
            ("h3", false) => {
                let (name, len) = text_until_tag(&text[i..]);
                i += len;
                let depth = open.iter().flatten().count() + 1;
                heading = Some(if depth >= MAX_DEPTH {
                    None
                } else if read.folders.len() >= MAX_FOLDERS {
                    read.skipped += 1;
                    None
                } else {
                    read.folders.push(ReadFolder {
                        name: clean_name(&name).unwrap_or_else(|| "Folder".to_string()),
                        parent: current,
                    });
                    Some(read.folders.len() - 1)
                });
            }
            ("a", false) => {
                let (title, len) = text_until_tag(&text[i..]);
                i += len;
                let Some(url) = tag.get("href") else { continue };
                if refusal(url).is_some() {
                    read.refused += 1;
                } else if read.bookmarks.len() >= MAX_BOOKMARKS {
                    read.skipped += 1;
                } else {
                    let tags: Vec<String> = tag
                        .get("tags")
                        .map(|t| t.split(',').map(str::to_string).collect())
                        .unwrap_or_default();
                    read.bookmarks.push(ReadBookmark {
                        folder: current,
                        url: url.to_string(),
                        title: clean_title(&title),
                        added: add_date(tag.get("add_date")),
                        tags: clean_tags(&tags),
                        favicon: tag
                            .get("icon")
                            .filter(|f| valid_favicon(f))
                            .map(str::to_string),
                        note: String::new(),
                    });
                }
            }
            ("dd", false) => {
                let (note, len) = text_until_tag(&text[i..]);
                i += len;
                if let Some(last) = read.bookmarks.last_mut()
                    && last.note.is_empty()
                {
                    last.note = clean_note(&note);
                }
            }
            _ => {}
        }
    }
    if lists == 0 {
        return Err(ReadError::NotABookmarkFile);
    }
    Ok(read)
}

/// What placing a file's bookmarks did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Placed {
    pub added: usize,
    pub folders: usize,
    /// Already bookmarked here; left as they are.
    pub present: usize,
    /// Left out because the bookmarks or folders reached their limits.
    pub full: usize,
}

/// Places what `read` holds in a new folder `name` at the end of the top level: its
/// folders inside, in their order, then each bookmark at the end of its folder. Folder
/// ids come from `new_id`. Addresses already bookmarked are counted, not changed.
/// Empty folders are made too, as the file had them.
pub fn place(
    read: &Read,
    bookmarks: &mut Vec<Bookmark>,
    folders: &mut Vec<Folder>,
    name: &str,
    now: u64,
    mut new_id: impl FnMut() -> String,
) -> Result<Placed, String> {
    if folders.len() >= MAX_FOLDERS {
        return Err(format!("there are already {MAX_FOLDERS} bookmark folders"));
    }
    let mut placed = Placed::default();
    let root = new_id();
    let order = tree::key_for_new(bookmarks, folders, None, true);
    folders.push(Folder {
        id: root.clone(),
        name: clean_name(name).unwrap_or_else(|| "Imported".to_string()),
        order,
        ..Folder::default()
    });
    let mut ids: Vec<Option<String>> = Vec::with_capacity(read.folders.len());
    for folder in &read.folders {
        // A folder whose parent was left out goes where its parent would have.
        let parent = folder
            .parent
            .and_then(|p| ids.get(p).cloned().flatten())
            .unwrap_or_else(|| root.clone());
        if folders.len() >= MAX_FOLDERS {
            placed.full += 1;
            ids.push(Some(parent));
            continue;
        }
        let id = new_id();
        let order = tree::key_for_new(bookmarks, folders, Some(&parent), true);
        folders.push(Folder {
            id: id.clone(),
            name: folder.name.clone(),
            parent: Some(parent),
            order,
            ..Folder::default()
        });
        placed.folders += 1;
        ids.push(Some(id));
    }
    for b in &read.bookmarks {
        if contains(bookmarks, &b.url) {
            placed.present += 1;
            continue;
        }
        if bookmarks.len() >= MAX_BOOKMARKS {
            placed.full += 1;
            continue;
        }
        let folder = b
            .folder
            .and_then(|f| ids.get(f).cloned().flatten())
            .unwrap_or_else(|| root.clone());
        let order = tree::key_for_new(bookmarks, folders, Some(&folder), true);
        bookmarks.push(Bookmark {
            url: b.url.clone(),
            title: b.title.clone(),
            favicon: b.favicon.clone(),
            folder: Some(folder),
            order,
            tags: b.tags.clone(),
            note: b.note.clone(),
            added: if b.added == 0 { now } else { b.added },
            ..Bookmark::default()
        });
        placed.added += 1;
    }
    Ok(placed)
}

/// The bookmarks and folders as a bookmark file: folders as headings with their
/// lists, bookmarks with their address, the date they were added, their tags and
/// favicon. Smart folders, colours, icons, notes and workspaces are this browser's
/// alone and are not written.
pub fn write(bookmarks: &[Bookmark], folders: &[Folder]) -> String {
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
         <TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
    );
    fn list(
        bookmarks: &[Bookmark],
        folders: &[Folder],
        parent: Option<&str>,
        depth: usize,
        out: &mut String,
    ) {
        let pad = "    ".repeat(depth);
        for node in tree::children(bookmarks, folders, parent) {
            match node {
                tree::Node::Folder(id) => {
                    let Some(folder) = folders.iter().find(|f| f.id == id) else {
                        continue;
                    };
                    if folder.rule.is_some() || depth > MAX_DEPTH {
                        continue;
                    }
                    out.push_str(&format!(
                        "{pad}<DT><H3>{}</H3>\n{pad}<DL><p>\n",
                        escape(&folder.name)
                    ));
                    list(bookmarks, folders, Some(&id), depth + 1, out);
                    out.push_str(&format!("{pad}</DL><p>\n"));
                }
                tree::Node::Bookmark(url) => {
                    let Some(b) = bookmarks.iter().find(|b| b.url == url) else {
                        continue;
                    };
                    out.push_str(&format!("{pad}<DT><A HREF=\"{}\"", escape(&b.url)));
                    if b.added > 0 {
                        out.push_str(&format!(" ADD_DATE=\"{}\"", b.added / 1000));
                    }
                    if !b.tags.is_empty() {
                        out.push_str(&format!(" TAGS=\"{}\"", escape(&b.tags.join(","))));
                    }
                    if let Some(icon) = &b.favicon {
                        out.push_str(&format!(" ICON=\"{}\"", escape(icon)));
                    }
                    out.push_str(&format!(">{}</A>\n", escape(&b.title)));
                }
            }
        }
    }
    list(bookmarks, folders, None, 1, &mut out);
    out.push_str("</DL><p>\n");
    out
}

#[cfg(test)]
mod tests;
