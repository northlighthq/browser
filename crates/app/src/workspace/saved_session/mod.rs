//! The open tabs kept across restarts and crashes, sealed to the Passwords keyring
//! (`docs/adr/0048-sealed-session-restore.md`).
//!
//! Design constraints:
//! - Open addresses are browsing history, the first thing an infostealer copies from a
//!   profile. They reach the disk only inside one plaintext sealed with HPKE to the
//!   Passwords keyring's inbox public key (`vault::InboxKey`), so the browser writes
//!   while the keyring is locked and only an unlock reads. The plaintext is padded to
//!   [`BUCKET`] bytes, so the file's size tells only roughly how much it holds.
//! - The plaintext is read only after HPKE authenticated it, and still parsed strictly
//!   (bounded counts and lengths, indexes that point to what exists, zero padding, no
//!   trailing bytes): anyone who can write the profile can seal a session of their own
//!   choosing to the public key, so what opens is trusted no more than the profile.
//! - What is kept is decided here, not by the caller ([`capture`]): never a private tab
//!   or a tab of a private group, never a protected container's tab (its keyring seals
//!   its own, ADR 0025), never a blank tab.
//! - Pure: the shell converts its state to [`TabFacts`] and applies a [`Plan`]; the
//!   files are in `files`, the thread that seals and writes them in `writer`.
//!
//! ```text
//! plaintext, padded to a multiple of BUCKET
//!   magic           8   "NLSESSN\0"
//!   version         2   1
//!   saved_at        8   i64, seconds since the Unix epoch
//!   workspace count 2   0..=MAX_WORKSPACES
//!   workspace × count
//!     name          2 + n   UTF-8, 1..=MAX_WORKSPACE_NAME_LEN
//!   group count     2   0..=MAX_GROUPS
//!   group × count
//!     workspace     2   index into the workspaces
//!     name          2 + n   UTF-8, ..=MAX_TITLE_LEN
//!     color         1   index into `spaces::COLORS`
//!     collapsed     1   0 or 1
//!   tab count       2   0..=MAX_TABS
//!   tab × count
//!     workspace     2   index into the workspaces
//!     session       1 + 4   0 = default session (then 0), 1 = container (then its id)
//!     url           2 + n   UTF-8, 1..=MAX_URL_LEN
//!     title         2 + n   UTF-8, ..=MAX_TITLE_LEN
//!     pinned        1   0 or 1
//!     group         2   index into the groups (of the tab's workspace), 0xFFFF for none
//!   active          2   index into the tabs, 0xFFFF for none
//!   (version 2 only, from here to the padding)
//!   window count    2   0..=MAX_WINDOWS; 0: one window, its bounds not kept
//!   window × count
//!     bounds        1 + 16  0 = not kept (then 16 zero bytes), 1 = x, y, width,
//!                           height: i32, DIP; sides 1..=MAX_WINDOW_SIDE
//!     workspace     2   index into the workspaces (the one it showed), 0xFFFF for none
//!     active        2   index into the tabs (one of its own), 0xFFFF for none
//!   tab window      1 × tab count   index into the windows (0 without windows)
//!   padding         4 + n   zero bytes
//! ```
//!
//! All integers are little-endian. Version 1, written before the browser had more than
//! one window, is still read: its tabs are those of one window.

pub(crate) mod files;
pub(crate) mod writer;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use vault::Zeroizing;

use crate::workspace::container_state::cut;
use crate::workspace::session::{ContainerId, Session};
use crate::workspace::spaces::{COLORS, Color, GroupId, MAX_WORKSPACES, WorkspaceId};

const MAGIC: &[u8; 8] = b"NLSESSN\0";
const VERSION: u16 = 2;
/// The version without windows, still read.
const VERSION_ONE_WINDOW: u16 = 1;
const NONE: u16 = u16::MAX;

/// The plaintext is padded to a multiple of this many bytes.
pub const BUCKET: usize = 4096;
/// Most tabs kept; more are left out and counted.
pub const MAX_TABS: usize = 1000;
/// Most groups kept: the browser's own limit (`spaces::MAX_GROUPS`).
pub const MAX_GROUPS: usize = crate::workspace::spaces::MAX_GROUPS;
/// Longest tab address, in bytes; longer ones are not kept (a `data:` page, say).
pub const MAX_URL_LEN: usize = crate::workspace::container_state::MAX_URL_LEN;
/// Longest tab title or group name, in bytes; longer ones are cut.
pub const MAX_TITLE_LEN: usize = crate::workspace::container_state::MAX_TITLE_LEN;
/// Longest workspace name, in bytes: `tabs::MAX_WORKSPACE_NAME` characters of at most
/// four bytes each.
pub const MAX_WORKSPACE_NAME_LEN: usize = crate::workspace::tabs::MAX_WORKSPACE_NAME * 4;
/// Most windows kept; the tabs of more go to the last one kept.
pub const MAX_WINDOWS: usize = 64;
/// Longest side of a kept window, in DIP: larger bounds are not a real window's.
pub const MAX_WINDOW_SIDE: i32 = 100_000;
/// Farthest a kept window may be from the screen's origin, in DIP.
pub const MAX_WINDOW_OFFSET: i32 = 1_000_000;
/// Largest plaintext accepted, in bytes; the largest session the bounds allow fits.
pub const MAX_PLAINTEXT_LEN: usize = crate::passwords::logins::record::MAX_PLAINTEXT_LEN;
const _: () = assert!(
    MAX_TABS * (2 + 5 + 2 + MAX_URL_LEN + 2 + MAX_TITLE_LEN + 1 + 2)
        + MAX_GROUPS * (2 + 2 + MAX_TITLE_LEN + 2)
        + MAX_WORKSPACES * (2 + MAX_WORKSPACE_NAME_LEN)
        + MAX_WINDOWS * (1 + 16 + 2 + 2)
        + MAX_TABS
        + 64
        + BUCKET
        <= MAX_PLAINTEXT_LEN
);

/// The address of a blank tab, which is never kept: it holds nothing to restore.
pub const BLANK: &str = "about:blank";

/// A tab group as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedGroup {
    /// Index into [`SavedSession::workspaces`].
    pub workspace: usize,
    pub name: String,
    pub color: Color,
    pub collapsed: bool,
}

/// A tab as kept. Never printed: its address is browsing history.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedTab {
    /// Index into [`SavedSession::workspaces`].
    pub workspace: usize,
    /// The container it was open in; `None`: the default session.
    pub container: Option<ContainerId>,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    /// Index into [`SavedSession::groups`]; the group belongs to the tab's workspace.
    pub group: Option<usize>,
    /// Index into [`SavedSession::windows`]; 0 when there are none.
    pub window: usize,
}

/// A window as kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedWindow {
    /// Where it was on the screen: x, y, width, height in DIP; `None`: not kept.
    pub bounds: Option<(i32, i32, i32, i32)>,
    /// Index into [`SavedSession::workspaces`] of the workspace it showed.
    pub workspace: Option<usize>,
    /// Index into [`SavedSession::tabs`] of the tab it showed, one of its own.
    pub active: Option<usize>,
}

/// Whether `bounds` can be a window's on a screen.
fn bounds_fit((x, y, width, height): (i32, i32, i32, i32)) -> bool {
    (1..=MAX_WINDOW_SIDE).contains(&width)
        && (1..=MAX_WINDOW_SIDE).contains(&height)
        && (-MAX_WINDOW_OFFSET..=MAX_WINDOW_OFFSET).contains(&x)
        && (-MAX_WINDOW_OFFSET..=MAX_WINDOW_OFFSET).contains(&y)
}

impl std::fmt::Debug for SavedTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavedTab([redacted])")
    }
}

/// The tabs of one run of the browser. Printed as counts only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SavedSession {
    /// When it was taken, in seconds since the Unix epoch.
    pub saved_at: i64,
    /// The names of the workspaces its tabs were in, in the sidebar's order.
    pub workspaces: Vec<String>,
    pub groups: Vec<SavedGroup>,
    /// In the tab list's order.
    pub tabs: Vec<SavedTab>,
    /// Index into `tabs` of the tab that was shown in the window the user last
    /// activated.
    pub active: Option<usize>,
    /// The windows its tabs were in; none: one window whose bounds were not kept.
    pub windows: Vec<SavedWindow>,
}

impl std::fmt::Debug for SavedSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SavedSession({} workspaces, {} groups, {} tabs, {} windows)",
            self.workspaces.len(),
            self.groups.len(),
            self.tabs.len(),
            self.windows.len()
        )
    }
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    // Every text is checked against a bound below 65536 before it is stored.
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn color_index(color: Color) -> u8 {
    // `COLORS` lists every colour; a missing one would be a bug caught by the tests.
    COLORS.iter().position(|c| *c == color).unwrap_or(0) as u8
}

impl SavedSession {
    fn check(&self) -> Result<(), String> {
        if self.workspaces.len() > MAX_WORKSPACES {
            return Err(format!("more than {MAX_WORKSPACES} workspaces"));
        }
        if self.groups.len() > MAX_GROUPS || self.tabs.len() > MAX_TABS {
            return Err(format!("more than {MAX_GROUPS} groups or {MAX_TABS} tabs"));
        }
        for name in &self.workspaces {
            if name.is_empty() || name.len() > MAX_WORKSPACE_NAME_LEN {
                return Err("a workspace name is empty or too long".into());
            }
        }
        for group in &self.groups {
            if group.workspace >= self.workspaces.len() {
                return Err("a group names a workspace that is not kept".into());
            }
            if group.name.len() > MAX_TITLE_LEN {
                return Err("a group name is too long".into());
            }
        }
        for tab in &self.tabs {
            if tab.workspace >= self.workspaces.len() {
                return Err("a tab names a workspace that is not kept".into());
            }
            if tab.url.is_empty() || tab.url.len() > MAX_URL_LEN || tab.title.len() > MAX_TITLE_LEN
            {
                return Err("a tab's address is empty or too long, or its title too long".into());
            }
            if let Some(g) = tab.group {
                let group = self
                    .groups
                    .get(g)
                    .ok_or("a tab names a group that is not kept")?;
                if group.workspace != tab.workspace {
                    return Err("a tab's group belongs to another workspace".into());
                }
                if tab.pinned {
                    return Err("a pinned tab is in a group".into());
                }
            }
        }
        if self.active.is_some_and(|a| a >= self.tabs.len()) {
            return Err("the shown tab is not kept".into());
        }
        if self.windows.len() > MAX_WINDOWS {
            return Err(format!("more than {MAX_WINDOWS} windows"));
        }
        let windows = self.windows.len().max(1);
        if self.tabs.iter().any(|t| t.window >= windows) {
            return Err("a tab names a window that is not kept".into());
        }
        for (i, window) in self.windows.iter().enumerate() {
            if window.bounds.is_some_and(|b| !bounds_fit(b)) {
                return Err("a window's bounds are not a window's".into());
            }
            if window.workspace.is_some_and(|w| w >= self.workspaces.len()) {
                return Err("a window names a workspace that is not kept".into());
            }
            if let Some(a) = window.active
                && self.tabs.get(a).is_none_or(|t| t.window != i)
            {
                return Err("a window's shown tab is not one of its tabs".into());
            }
        }
        Ok(())
    }

    /// The plaintext to seal, padded to a multiple of [`BUCKET`].
    ///
    /// # Errors
    /// A field or count outside the format's bounds.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        self.check()?;
        let mut out = Zeroizing::new(Vec::with_capacity(BUCKET));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.saved_at.to_le_bytes());
        out.extend_from_slice(&(self.workspaces.len() as u16).to_le_bytes());
        for name in &self.workspaces {
            put_text(&mut out, name);
        }
        out.extend_from_slice(&(self.groups.len() as u16).to_le_bytes());
        for g in &self.groups {
            out.extend_from_slice(&(g.workspace as u16).to_le_bytes());
            put_text(&mut out, &g.name);
            out.push(color_index(g.color));
            out.push(u8::from(g.collapsed));
        }
        out.extend_from_slice(&(self.tabs.len() as u16).to_le_bytes());
        for t in &self.tabs {
            out.extend_from_slice(&(t.workspace as u16).to_le_bytes());
            match t.container {
                None => out.extend_from_slice(&[0, 0, 0, 0, 0]),
                Some(id) => {
                    out.push(1);
                    out.extend_from_slice(&id.to_le_bytes());
                }
            }
            put_text(&mut out, &t.url);
            put_text(&mut out, &t.title);
            out.push(u8::from(t.pinned));
            out.extend_from_slice(&t.group.map_or(NONE, |g| g as u16).to_le_bytes());
        }
        out.extend_from_slice(&self.active.map_or(NONE, |a| a as u16).to_le_bytes());
        out.extend_from_slice(&(self.windows.len() as u16).to_le_bytes());
        for window in &self.windows {
            match window.bounds {
                None => out.extend_from_slice(&[0; 17]),
                Some((x, y, width, height)) => {
                    out.push(1);
                    for v in [x, y, width, height] {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
            }
            out.extend_from_slice(&window.workspace.map_or(NONE, |w| w as u16).to_le_bytes());
            out.extend_from_slice(&window.active.map_or(NONE, |a| a as u16).to_le_bytes());
        }
        // Checked above: below MAX_WINDOWS, which fits a byte.
        out.extend(self.tabs.iter().map(|t| t.window as u8));
        let unpadded = out.len() + 4;
        let padding = unpadded.div_ceil(BUCKET) * BUCKET - unpadded;
        out.extend_from_slice(&(padding as u32).to_le_bytes());
        let padded = out.len() + padding;
        out.resize(padded, 0);
        if out.len() > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the session would take {} bytes, more than {MAX_PLAINTEXT_LEN}",
                out.len()
            ));
        }
        Ok(out)
    }

    /// Parses a plaintext strictly (see the module documentation).
    ///
    /// # Errors
    /// Anything that does not follow the format, named by field; never the contents.
    pub fn decode(bytes: &[u8]) -> Result<SavedSession, String> {
        if bytes.len() > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the session takes {} bytes, more than {MAX_PLAINTEXT_LEN}",
                bytes.len()
            ));
        }
        if !bytes.len().is_multiple_of(BUCKET) {
            return Err(format!("the session is not padded to {BUCKET} bytes"));
        }
        let mut r = Reader { rest: bytes };
        if r.take(8, "magic")? != MAGIC {
            return Err("the session does not start with its magic".into());
        }
        let version = r.u16("version")?;
        if version != VERSION && version != VERSION_ONE_WINDOW {
            return Err(format!(
                "the session has format version {version}, which this build does not read"
            ));
        }
        let mut session = SavedSession {
            saved_at: r.i64("time")?,
            ..SavedSession::default()
        };
        let count = r.u16("workspace count")? as usize;
        if count > MAX_WORKSPACES {
            return Err(format!("{count} workspaces, more than {MAX_WORKSPACES}"));
        }
        for _ in 0..count {
            session
                .workspaces
                .push(r.text(MAX_WORKSPACE_NAME_LEN, "workspace name")?);
        }
        let count = r.u16("group count")? as usize;
        if count > MAX_GROUPS {
            return Err(format!("{count} groups, more than {MAX_GROUPS}"));
        }
        for _ in 0..count {
            let workspace = r.u16("group workspace")? as usize;
            let name = r.text(MAX_TITLE_LEN, "group name")?;
            let b = r.take(2, "group colour")?;
            let color = *COLORS
                .get(b[0] as usize)
                .ok_or("a group's colour is not a known colour")?;
            let collapsed = flag(b[1], "a group's collapsed flag")?;
            session.groups.push(SavedGroup {
                workspace,
                name,
                color,
                collapsed,
            });
        }
        let count = r.u16("tab count")? as usize;
        if count > MAX_TABS {
            return Err(format!("{count} tabs, more than {MAX_TABS}"));
        }
        for _ in 0..count {
            let workspace = r.u16("tab workspace")? as usize;
            let kind = r.take(1, "tab session")?[0];
            let id = r.u32("tab container")?;
            let container = match (kind, id) {
                (0, 0) => None,
                (1, id) => Some(id),
                _ => {
                    return Err("a tab's session is neither the default one nor a container".into());
                }
            };
            let url = r.text(MAX_URL_LEN, "tab address")?;
            let title = r.text(MAX_TITLE_LEN, "tab title")?;
            let pinned = flag(r.take(1, "pinned")?[0], "a tab's pinned flag")?;
            let group = r.u16("tab group")?;
            session.tabs.push(SavedTab {
                workspace,
                container,
                url,
                title,
                pinned,
                group: (group != NONE).then_some(group as usize),
                window: 0,
            });
        }
        let active = r.u16("shown tab")?;
        session.active = (active != NONE).then_some(active as usize);
        if version == VERSION {
            let count = r.u16("window count")? as usize;
            if count > MAX_WINDOWS {
                return Err(format!("{count} windows, more than {MAX_WINDOWS}"));
            }
            for _ in 0..count {
                let kind = r.take(1, "window bounds")?[0];
                let mut v = [0i32; 4];
                for value in &mut v {
                    *value = r.i32("window bounds")?;
                }
                let bounds = match kind {
                    0 if v == [0; 4] => None,
                    1 => Some((v[0], v[1], v[2], v[3])),
                    _ => return Err("a window's bounds are neither kept nor left out".into()),
                };
                let workspace = r.u16("window workspace")?;
                let active = r.u16("window's shown tab")?;
                session.windows.push(SavedWindow {
                    bounds,
                    workspace: (workspace != NONE).then_some(workspace as usize),
                    active: (active != NONE).then_some(active as usize),
                });
            }
            let windows = r.take(session.tabs.len(), "tab windows")?;
            for (tab, &window) in session.tabs.iter_mut().zip(windows) {
                tab.window = window as usize;
            }
        }
        let padding = r.u32("padding length")? as usize;
        let zeros = r.take(padding, "padding")?;
        if zeros.iter().any(|&b| b != 0) {
            return Err("the padding is not zero".into());
        }
        if !r.rest.is_empty() {
            return Err(format!("{} bytes after the padding", r.rest.len()));
        }
        session.check()?;
        Ok(session)
    }
}

fn flag(byte: u8, what: &str) -> Result<bool, String> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(format!("{what} is neither 0 nor 1")),
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], String> {
        if self.rest.len() < len {
            return Err(format!("the session is truncated at {field}"));
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(head)
    }

    fn u16(&mut self, field: &str) -> Result<u16, String> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn i32(&mut self, field: &str) -> Result<i32, String> {
        let b = self.take(4, field)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u32(&mut self, field: &str) -> Result<u32, String> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i64(&mut self, field: &str) -> Result<i64, String> {
        let b = self.take(8, field)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(i64::from_le_bytes(a))
    }

    fn text(&mut self, max: usize, field: &str) -> Result<String, String> {
        let len = self.u16(field)? as usize;
        if len > max {
            return Err(format!("the {field} is longer than {max} bytes"));
        }
        let bytes = self.take(len, field)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| format!("the {field} is not UTF-8"))
    }
}

// ---------------------------------------------------------------------------
// Taking a session from the window
// ---------------------------------------------------------------------------

/// A workspace as the window has it.
#[derive(Debug, Clone)]
pub struct WorkspaceFacts {
    pub id: WorkspaceId,
    pub name: String,
}

/// A group as the window has it.
#[derive(Debug, Clone)]
pub struct GroupFacts {
    pub id: GroupId,
    pub workspace: WorkspaceId,
    pub name: String,
    pub color: Color,
    pub collapsed: bool,
    /// Its tabs share a private session.
    pub private: bool,
}

/// A tab as the window has it, in the tab list's order.
#[derive(Clone)]
pub struct TabFacts {
    pub workspace: WorkspaceId,
    pub session: Session,
    /// Its session is a protected container's, whose keyring seals its tabs itself.
    pub protected: bool,
    /// The address it shows, or the one it waits to load.
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub group: Option<GroupId>,
    /// It is the tab its window shows.
    pub active: bool,
    /// Index into the windows given to [`capture`].
    pub window: usize,
}

/// A window as the browser has it.
#[derive(Debug, Clone)]
pub struct WindowFacts {
    /// Where it is on the screen: x, y, width, height in DIP, if known.
    pub bounds: Option<(i32, i32, i32, i32)>,
    /// The workspace it shows.
    pub workspace: WorkspaceId,
    /// The user activated it last.
    pub focused: bool,
}

/// What a session left out, for the settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// Tabs beyond [`MAX_TABS`] or with an address longer than [`MAX_URL_LEN`].
    pub tabs: usize,
}

/// The session to keep of the tabs of `windows` taken at `now` (see the module
/// documentation for what is never kept). Workspaces, groups and windows are kept only
/// when a kept tab is in them; titles and names longer than the format holds are cut.
/// The shown tab is the one of the window the user activated last, if it is kept.
pub fn capture(
    now: i64,
    windows: &[WindowFacts],
    workspaces: &[WorkspaceFacts],
    groups: &[GroupFacts],
    tabs: &[TabFacts],
) -> (SavedSession, LeftOut) {
    let mut session = SavedSession {
        saved_at: now,
        ..SavedSession::default()
    };
    let mut left_out = LeftOut::default();
    let mut workspace_index: HashMap<WorkspaceId, usize> = HashMap::new();
    let mut group_index: HashMap<GroupId, usize> = HashMap::new();
    // Facts index -> kept index.
    let mut window_index: HashMap<usize, usize> = HashMap::new();
    for tab in tabs {
        let container = match tab.session {
            Session::Private { .. } => continue,
            Session::Container { .. } if tab.protected => continue,
            Session::Container { id } => Some(id),
            Session::Default => None,
        };
        let group = match tab.group {
            Some(g) => match groups.iter().find(|f| f.id == g) {
                Some(facts) if facts.private => continue,
                Some(facts) if facts.workspace == tab.workspace && !tab.pinned => Some(facts),
                _ => None,
            },
            None => None,
        };
        if tab.url.is_empty() || tab.url == BLANK {
            continue;
        }
        if tab.url.len() > MAX_URL_LEN || session.tabs.len() >= MAX_TABS {
            left_out.tabs += 1;
            continue;
        }
        let Some(name) = workspaces
            .iter()
            .find(|w| w.id == tab.workspace)
            .map(|w| cut(&w.name, MAX_WORKSPACE_NAME_LEN))
            .filter(|n| !n.is_empty())
        else {
            left_out.tabs += 1;
            continue;
        };
        let workspace = *workspace_index.entry(tab.workspace).or_insert_with(|| {
            session.workspaces.push(name);
            session.workspaces.len() - 1
        });
        let group = group.and_then(|facts| {
            if let Some(&i) = group_index.get(&facts.id) {
                return Some(i);
            }
            if session.groups.len() >= MAX_GROUPS {
                return None;
            }
            session.groups.push(SavedGroup {
                workspace,
                name: cut(&facts.name, MAX_TITLE_LEN),
                color: facts.color,
                collapsed: facts.collapsed,
            });
            group_index.insert(facts.id, session.groups.len() - 1);
            Some(session.groups.len() - 1)
        });
        let facts = windows.get(tab.window);
        let window = *window_index.entry(tab.window).or_insert_with(|| {
            if session.windows.len() >= MAX_WINDOWS {
                return MAX_WINDOWS - 1;
            }
            session.windows.push(SavedWindow {
                bounds: facts.and_then(|f| f.bounds).filter(|&b| bounds_fit(b)),
                workspace: None,
                active: None,
            });
            session.windows.len() - 1
        });
        if tab.active {
            let at = session.tabs.len();
            let kept = &mut session.windows[window];
            kept.active.get_or_insert(at);
            if facts.is_some_and(|f| f.focused) || session.active.is_none() {
                session.active = Some(at);
            }
        }
        session.tabs.push(SavedTab {
            workspace,
            container,
            url: tab.url.clone(),
            title: cut(&tab.title, MAX_TITLE_LEN),
            pinned: tab.pinned,
            group,
            window,
        });
    }
    for (i, f) in windows.iter().enumerate() {
        if let Some(&kept) = window_index.get(&i)
            && let Some(window) = session.windows.get_mut(kept)
            && window.workspace.is_none()
        {
            window.workspace = workspace_index.get(&f.workspace).copied();
        }
    }
    (session, left_out)
}

// ---------------------------------------------------------------------------
// Several sessions waiting at once
// ---------------------------------------------------------------------------

/// One session made of `sessions` (each run whose session was never restored leaves
/// one): the newest first, then the tabs of older ones that it does not have (same
/// workspace name, session and address), each with its group, in the window of the
/// same place in the newest session's (windows it lacks are added). The shown tab is
/// the newest session's.
pub fn merge(mut sessions: Vec<SavedSession>) -> SavedSession {
    sessions.sort_by_key(|s| std::cmp::Reverse(s.saved_at));
    let mut sessions = sessions.into_iter();
    let Some(mut merged) = sessions.next() else {
        return SavedSession::default();
    };
    let mut seen: HashSet<(String, Option<ContainerId>, String)> = merged
        .tabs
        .iter()
        .map(|t| {
            (
                merged.workspaces[t.workspace].clone(),
                t.container,
                t.url.clone(),
            )
        })
        .collect();
    for older in sessions {
        let mut group_map: HashMap<usize, Option<usize>> = HashMap::new();
        let mut window_map: HashMap<usize, usize> = HashMap::new();
        for tab in &older.tabs {
            let name = &older.workspaces[tab.workspace];
            let key = (name.clone(), tab.container, tab.url.clone());
            if merged.tabs.len() >= MAX_TABS || seen.contains(&key) {
                continue;
            }
            seen.insert(key);
            let workspace = match merged.workspaces.iter().position(|w| w == name) {
                Some(i) => i,
                None if merged.workspaces.len() < MAX_WORKSPACES => {
                    merged.workspaces.push(name.clone());
                    merged.workspaces.len() - 1
                }
                None => continue,
            };
            let group = tab.group.and_then(|g| {
                *group_map.entry(g).or_insert_with(|| {
                    if merged.groups.len() >= MAX_GROUPS {
                        return None;
                    }
                    let mut group = older.groups[g].clone();
                    group.workspace = workspace;
                    merged.groups.push(group);
                    Some(merged.groups.len() - 1)
                })
            });
            let window = *window_map
                .entry(tab.window)
                .or_insert_with(|| merged_window(&mut merged, &older, tab.window));
            let mut tab = tab.clone();
            tab.workspace = workspace;
            tab.group = group;
            tab.window = window;
            merged.tabs.push(tab);
        }
    }
    merged
}

/// The window of `merged` that the tabs of `older`'s window `window` join: the one at
/// the same place, else a new one with its bounds (the last one past `MAX_WINDOWS`).
fn merged_window(merged: &mut SavedSession, older: &SavedSession, window: usize) -> usize {
    // Without windows of its own, a session's tabs are in one window, the first.
    let have = merged
        .windows
        .len()
        .max(usize::from(!merged.tabs.is_empty()));
    if window < have {
        return window;
    }
    if merged.windows.is_empty() && !merged.tabs.is_empty() {
        // The window its tabs are in, made explicit before another joins it.
        merged.windows.push(SavedWindow {
            bounds: None,
            workspace: None,
            active: merged.active,
        });
    }
    if merged.windows.len() >= MAX_WINDOWS {
        return MAX_WINDOWS - 1;
    }
    let bounds = older.windows.get(window).and_then(|w| w.bounds);
    merged.windows.push(SavedWindow {
        bounds,
        workspace: None,
        active: None,
    });
    merged.windows.len() - 1
}

// ---------------------------------------------------------------------------
// Bringing a session back
// ---------------------------------------------------------------------------

/// A group to create when a session is restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedGroup {
    pub workspace: WorkspaceId,
    pub name: String,
    pub color: Color,
    pub collapsed: bool,
}

/// A tab to add, unloaded, when a session is restored.
#[derive(Clone, PartialEq, Eq)]
pub struct PlannedTab {
    pub workspace: WorkspaceId,
    pub session: Session,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    /// Index into [`Plan::groups`].
    pub group: Option<usize>,
    /// Index into [`Plan::windows`]; 0 when there are none.
    pub window: usize,
}

/// A window to open when a session is restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedWindow {
    /// Where it was: x, y, width, height in DIP, if kept.
    pub bounds: Option<(i32, i32, i32, i32)>,
    /// The workspace it showed, if it still exists.
    pub workspace: Option<WorkspaceId>,
    /// Index into [`Plan::tabs`] of the tab it showed.
    pub active: Option<usize>,
}

impl std::fmt::Debug for PlannedTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PlannedTab([redacted])")
    }
}

/// What restoring a session adds to the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub groups: Vec<PlannedGroup>,
    pub tabs: Vec<PlannedTab>,
    /// Index into `tabs` of the tab to show in the window the user last activated.
    pub active: Option<usize>,
    /// Tabs left out because their container no longer exists or is protected now.
    pub dropped: usize,
    /// The windows the tabs go to, each holding at least one; none: one window.
    pub windows: Vec<PlannedWindow>,
}

impl Plan {
    /// What window `window` of the plan gets: its tabs, their groups and the tab it
    /// shows (loaded); `windows` and `dropped` are left empty.
    pub fn part(&self, window: usize) -> Plan {
        let mut out = Plan::default();
        let mut group_map: HashMap<usize, usize> = HashMap::new();
        let active = match self.windows.get(window) {
            Some(w) => w.active,
            None => self.active,
        };
        for (i, tab) in self.tabs.iter().enumerate() {
            if tab.window != window {
                continue;
            }
            let group = tab.group.map(|g| {
                *group_map.entry(g).or_insert_with(|| {
                    out.groups.push(self.groups[g].clone());
                    out.groups.len() - 1
                })
            });
            if active == Some(i) {
                out.active = Some(out.tabs.len());
            }
            out.tabs.push(PlannedTab {
                group,
                window: 0,
                ..tab.clone()
            });
        }
        out
    }

    /// The window of the plan that goes into the window the user last activated: the
    /// one holding the tab to show, else the first.
    pub fn main_window(&self) -> usize {
        self.active
            .and_then(|a| self.tabs.get(a))
            .map_or(0, |t| t.window)
    }
}

/// How `session` comes back: each tab goes to the workspace of the same name (the first
/// one if several have it), else to `fallback`; a tab of a container that
/// `container_open` refuses (deleted, or protected since: its keyring keeps its own
/// tabs) is dropped, never moved to the default session. Groups and windows whose tabs
/// all went are not created.
pub fn plan(
    session: &SavedSession,
    workspaces: &[WorkspaceFacts],
    fallback: WorkspaceId,
    container_open: impl Fn(ContainerId) -> bool,
) -> Plan {
    let mut out = Plan::default();
    let mut group_map: HashMap<usize, usize> = HashMap::new();
    // Saved index -> planned index of the tabs kept.
    let mut planned_tab: Vec<(usize, usize)> = Vec::new();
    for (i, tab) in session.tabs.iter().enumerate() {
        let target = match tab.container {
            None => Session::Default,
            Some(id) if container_open(id) => Session::Container { id },
            Some(_) => {
                out.dropped += 1;
                continue;
            }
        };
        let name = &session.workspaces[tab.workspace];
        let workspace = workspaces
            .iter()
            .find(|w| &w.name == name)
            .map_or(fallback, |w| w.id);
        let group = tab.group.map(|g| {
            *group_map.entry(g).or_insert_with(|| {
                let saved = &session.groups[g];
                out.groups.push(PlannedGroup {
                    workspace,
                    name: saved.name.clone(),
                    color: saved.color,
                    collapsed: saved.collapsed,
                });
                out.groups.len() - 1
            })
        });
        if session.active == Some(i) {
            out.active = Some(out.tabs.len());
        }
        out.tabs.push(PlannedTab {
            workspace,
            session: target,
            url: tab.url.clone(),
            title: tab.title.clone(),
            pinned: tab.pinned,
            group,
            window: tab.window,
        });
        planned_tab.push((i, out.tabs.len() - 1));
    }
    // Windows that kept a tab, in order; their tabs renumbered.
    let mut window_map: HashMap<usize, usize> = HashMap::new();
    for (i, saved) in session.windows.iter().enumerate() {
        if !out.tabs.iter().any(|t| t.window == i) {
            continue;
        }
        window_map.insert(i, out.windows.len());
        let active = saved.active.and_then(|a| {
            planned_tab
                .iter()
                .find(|&&(from, _)| from == a)
                .map(|&(_, to)| to)
        });
        out.windows.push(PlannedWindow {
            bounds: saved.bounds,
            workspace: saved.workspace.and_then(|w| {
                let name = &session.workspaces[w];
                workspaces.iter().find(|f| &f.name == name).map(|f| f.id)
            }),
            active,
        });
    }
    for tab in &mut out.tabs {
        tab.window = window_map.get(&tab.window).copied().unwrap_or(0);
    }
    out
}
