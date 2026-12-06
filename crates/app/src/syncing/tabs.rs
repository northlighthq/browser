//! A device's open tabs as sync carries them: the value of its own `tabs` record
//! (`::sync::Kind::Tabs`), which the other devices of the group show apart from their
//! own tabs ("Tabs on other devices") and never merge into their windows.
//!
//! Only tabs of the default session are carried: never a private tab, a tab of a
//! container, a private group or a page that is not `http` or `https` (blank tabs,
//! internal and `file:` pages). Workspaces and groups go along as names, so the other
//! devices can show the tabs as they are arranged here; they stay this device's own.
//!
//! The value is read back on other devices, so it is input from another computer: every
//! count, length and index is checked, and a value that breaks a rule is refused whole
//! rather than shown in part. The writer keeps well below the format's limit on one
//! value (`::sync::payload::MAX_VALUE_BYTES`) and counts the tabs it left out.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::workspace::container_state::cut;
use crate::workspace::saved_session::{GroupFacts, TabFacts, WorkspaceFacts};
use crate::workspace::session::Session;
use crate::workspace::spaces::{Color, GroupId, MAX_GROUPS, MAX_WORKSPACES, WorkspaceId};

/// The record's one field, which holds the value.
pub const FIELD: &str = "v";
/// Most tabs one device sends; the rest are counted in [`DeviceTabs::more`].
pub const MAX_TABS: usize = 500;
/// Longest address sent, in bytes; a tab with a longer one is left out and counted.
pub const MAX_URL_LEN: usize = 2048;
/// Longest title, group or workspace name sent, in bytes; longer ones are cut.
pub const MAX_TEXT_LEN: usize = 200;
/// Most bytes of the value's JSON; tabs past it are left out and counted. Below the
/// format's 256 KiB for one value, so that a value this device writes always fits.
pub const MAX_BYTES: usize = 192 * 1024;

/// A device's open tabs, in the order of its tab lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceTabs {
    /// Names of the workspaces that hold at least one of the tabs.
    pub workspaces: Vec<String>,
    pub groups: Vec<TabGroup>,
    pub tabs: Vec<SyncedTab>,
    /// Tabs of the default session that were left out: past [`MAX_TABS`] or
    /// [`MAX_BYTES`], or with an address longer than [`MAX_URL_LEN`].
    pub more: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabGroup {
    pub name: String,
    pub color: Color,
    /// Index into [`DeviceTabs::workspaces`].
    pub workspace: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedTab {
    pub url: String,
    pub title: String,
    /// Index into [`DeviceTabs::workspaces`].
    pub workspace: usize,
    /// Index into [`DeviceTabs::groups`]; the group is in the same workspace.
    pub group: Option<usize>,
    pub pinned: bool,
}

// The value as JSON, with short names: hundreds of tabs share the 256 KiB a value may
// take. Unknown fields are ignored, so a later version may add some.
#[derive(Serialize, Deserialize)]
struct Wire {
    w: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    g: Vec<GroupWire>,
    t: Vec<TabWire>,
    #[serde(default, skip_serializing_if = "is_zero")]
    more: u32,
}

#[derive(Serialize, Deserialize)]
struct GroupWire {
    n: String,
    c: Color,
    w: usize,
}

#[derive(Serialize, Deserialize)]
struct TabWire {
    u: String,
    t: String,
    w: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    g: Option<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    p: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Whether `url` is an address another device may open: `http` or `https` in lower
/// case, a host, no user name or password, no white space or control character, at
/// most [`MAX_URL_LEN`] bytes.
pub fn is_openable(url: &str) -> bool {
    if url.len() > MAX_URL_LEN || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@') && !authority.starts_with(':')
}

/// The tabs of the default session among `tabs` (window by window, each in its list's
/// order), with the workspaces and groups that hold them.
pub fn capture(
    workspaces: &[WorkspaceFacts],
    groups: &[GroupFacts],
    tabs: &[TabFacts],
) -> DeviceTabs {
    let mut out = DeviceTabs::default();
    let mut workspace_index: HashMap<WorkspaceId, usize> = HashMap::new();
    let mut group_index: HashMap<GroupId, usize> = HashMap::new();
    // `{"w":[],"t":[],"more":NNNNNNNNNN}` and the commas between items, roughly.
    let mut bytes = 40usize;
    for tab in tabs {
        if tab.session != Session::Default || !is_openable(&tab.url) {
            if tab.session == Session::Default && tab.url.len() > MAX_URL_LEN {
                out.more += 1;
            }
            continue;
        }
        // A tab of a workspace that is gone is not the user's to see anywhere.
        let Some(facts) = workspaces.iter().find(|w| w.id == tab.workspace) else {
            continue;
        };
        // What the tab adds: itself, and its workspace and group the first time.
        let title = cut(&tab.title, MAX_TEXT_LEN);
        let mut size = json_len(&tab.url) + json_len(&title) + 40;
        let new_workspace =
            (!workspace_index.contains_key(&tab.workspace)).then(|| cut(&facts.name, MAX_TEXT_LEN));
        size += new_workspace.as_deref().map_or(0, json_len);
        let group = tab
            .group
            .filter(|_| !tab.pinned)
            .and_then(|id| groups.iter().find(|g| g.id == id))
            .filter(|g| !g.private && g.workspace == tab.workspace);
        let new_group = group
            .filter(|g| !group_index.contains_key(&g.id) && out.groups.len() < MAX_GROUPS)
            .map(|g| cut(&g.name, MAX_TEXT_LEN));
        size += new_group.as_deref().map_or(0, |n| json_len(n) + 24);
        let full = out.tabs.len() >= MAX_TABS
            || bytes + size > MAX_BYTES
            || (new_workspace.is_some() && out.workspaces.len() >= MAX_WORKSPACES);
        if full {
            out.more += 1;
            continue;
        }
        let workspace = match new_workspace {
            Some(name) => {
                out.workspaces.push(name);
                workspace_index.insert(tab.workspace, out.workspaces.len() - 1);
                out.workspaces.len() - 1
            }
            // Not new: it is in the index.
            None => match workspace_index.get(&tab.workspace) {
                Some(&i) => i,
                None => continue,
            },
        };
        bytes += size;
        let group = match (group, new_group) {
            (Some(g), Some(name)) => {
                out.groups.push(TabGroup {
                    name,
                    color: g.color,
                    workspace,
                });
                group_index.insert(g.id, out.groups.len() - 1);
                Some(out.groups.len() - 1)
            }
            (Some(g), None) => group_index.get(&g.id).copied(),
            (None, _) => None,
        };
        out.tabs.push(SyncedTab {
            url: tab.url.clone(),
            title,
            workspace,
            group,
            pinned: tab.pinned,
        });
    }
    out
}

/// Bytes of `text` as a JSON string.
fn json_len(text: &str) -> usize {
    serde_json::to_string(text).map_or(text.len() * 6 + 2, |s| s.len())
}

/// The record's value for `tabs`.
///
/// # Errors
/// The value does not serialize (not expected: it holds strings, numbers and booleans).
pub fn encode(tabs: &DeviceTabs) -> Result<Value, String> {
    let wire = Wire {
        w: tabs.workspaces.clone(),
        g: tabs
            .groups
            .iter()
            .map(|g| GroupWire {
                n: g.name.clone(),
                c: g.color,
                w: g.workspace,
            })
            .collect(),
        t: tabs
            .tabs
            .iter()
            .map(|t| TabWire {
                u: t.url.clone(),
                t: t.title.clone(),
                w: t.workspace,
                g: t.group,
                p: t.pinned,
            })
            .collect(),
        more: tabs.more,
    };
    serde_json::to_value(wire).map_err(|e| format!("cannot encode the open tabs: {e}"))
}

/// Another device's record value, checked.
///
/// # Errors
/// The value is not a tabs value, or breaks a rule: more items than the limits, an
/// address another device may not open (see [`is_openable`]), text longer than
/// [`MAX_TEXT_LEN`], an index that names nothing, or a group in another workspace
/// than its tab.
pub fn parse(value: &Value) -> Result<DeviceTabs, String> {
    let wire = Wire::deserialize(value).map_err(|e| format!("not a list of tabs: {e}"))?;
    if wire.w.len() > MAX_WORKSPACES || wire.g.len() > MAX_GROUPS || wire.t.len() > MAX_TABS {
        return Err("more tabs, groups or workspaces than a device sends".to_string());
    }
    let long = |s: &str| s.len() > MAX_TEXT_LEN;
    if wire.w.iter().any(|n| long(n)) || wire.g.iter().any(|g| long(&g.n)) {
        return Err("a name longer than a device sends".to_string());
    }
    if wire.g.iter().any(|g| g.w >= wire.w.len()) {
        return Err("a group in no workspace".to_string());
    }
    let mut tabs = Vec::with_capacity(wire.t.len());
    for t in wire.t {
        if !is_openable(&t.u) {
            return Err("an address that is not an http or https page".to_string());
        }
        if long(&t.t) {
            return Err("a title longer than a device sends".to_string());
        }
        if t.w >= wire.w.len() {
            return Err("a tab in no workspace".to_string());
        }
        if let Some(g) = t.g
            && wire.g.get(g).is_none_or(|group| group.w != t.w)
        {
            return Err("a tab in a group of another workspace".to_string());
        }
        tabs.push(SyncedTab {
            url: t.u,
            title: t.t,
            workspace: t.w,
            group: t.g,
            pinned: t.p,
        });
    }
    Ok(DeviceTabs {
        workspaces: wire.w,
        groups: wire
            .g
            .into_iter()
            .map(|g| TabGroup {
                name: g.n,
                color: g.c,
                workspace: g.w,
            })
            .collect(),
        tabs,
        more: wire.more,
    })
}

#[cfg(test)]
mod tests;
