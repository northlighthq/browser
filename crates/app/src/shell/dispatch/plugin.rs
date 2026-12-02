//! Plugin requests only the browser can carry out (notices, tabs, workspaces, the
//! clipboard, the settings), on the UI thread. `plugin-io` checked the grants, the
//! rates and any gesture before handing them here; this module checks what only the
//! shell knows (the tab exists and is not private) and answers every request exactly
//! once.
//!
//! Private tabs and private groups do not exist for plugins: reads leave them out and
//! requests naming one get 404, the same answer as for an id that never existed.

use super::*;
use ipc::events::Location;
use ipc::request::{
    CallResult, ErrorCode, GroupInfo, PluginRequest, Response, TabInfo, WorkspaceInfo,
};
use ipc::text::List;
use plugins::broker::{self, Grants};

/// Not documented: tabs in one `tabs_list` answer; the rest comes with `after`. Kept
/// well under the protocol's list limit so that an answer with long addresses still
/// fits in one message.
const TABS_PER_ANSWER: usize = 100;

fn refused(code: ErrorCode, detail: &str) -> CallResult {
    CallResult::Err(broker::error(code, detail))
}

fn no_tab() -> CallResult {
    refused(ErrorCode::NotFound, "no such tab")
}

/// What a browser function's error means for the plugin: the request did not fit the
/// browser's state.
fn failed(e: String) -> CallResult {
    eprintln!("warning: a plugin request failed: {e}");
    refused(ErrorCode::Invalid, "the browser could not do this")
}

fn done(result: Result<(), String>) -> CallResult {
    match result {
        Ok(()) => CallResult::Ok(Response::Done {}),
        Err(e) => failed(e),
    }
}

/// A tab plugins may know of: it exists and is not private.
fn visible_tab(id: TabId) -> bool {
    with_shell(|s| s.entries.contains_key(&id)) && !is_private_tab(id)
}

fn visible_group(s: &Shell, id: GroupId) -> bool {
    s.spaces.group(id).is_some_and(|g| g.private.is_none())
}

/// Carries out `request` for `plugin`, which holds `grants`.
pub(in crate::shell) fn carry(plugin: &str, grants: &Grants, request: PluginRequest) -> CallResult {
    match request {
        PluginRequest::Notify { text, actions } => {
            let actions = actions
                .map(|a| a.iter().cloned().collect())
                .unwrap_or_default();
            super::super::plugin_hosts::notify(plugin, text.as_str(), actions);
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::ClipboardWrite { text, .. } => {
            copy_text(text.as_str());
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::SettingsOpen { .. } => {
            show_settings(true);
            super::super::plugin_hosts::show_category(plugin);
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::TabsList { workspace, after } => tabs_list(grants, workspace, after),
        PluginRequest::TabGet { tab } => match tab_info(grants, tab) {
            Some(tab) => CallResult::Ok(Response::Tab { tab }),
            None => no_tab(),
        },
        PluginRequest::TabOpen {
            url,
            workspace,
            background,
        } => tab_open(url.as_str(), workspace, background),
        PluginRequest::TabClose { tab } if visible_tab(tab) => {
            close_tab(Some(tab));
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::TabActivate { tab } if visible_tab(tab) => {
            let workspace = with_shell(|s| s.entries.get(&tab).map(|e| e.workspace));
            if workspace != Some(with_shell(|s| s.active_workspace)) {
                return refused(
                    ErrorCode::Invalid,
                    "the tab is in another workspace than the one on screen",
                );
            }
            activate(tab, true);
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::TabMove {
            tab,
            before,
            workspace,
            group,
        } if visible_tab(tab) => {
            if before.is_some_and(|b| !visible_tab(b))
                || group.is_some_and(|g| !with_shell(|s| visible_group(s, g)))
            {
                return refused(ErrorCode::NotFound, "no such tab or group");
            }
            done(place_tab(tab, before, Some(workspace), group))
        }
        PluginRequest::TabPin { tab, pinned } if visible_tab(tab) => done(set_pinned(tab, pinned)),
        PluginRequest::TabMute { tab, muted } if visible_tab(tab) => done(set_muted(tab, muted)),
        PluginRequest::TabClose { .. }
        | PluginRequest::TabActivate { .. }
        | PluginRequest::TabMove { .. }
        | PluginRequest::TabPin { .. }
        | PluginRequest::TabMute { .. } => no_tab(),
        PluginRequest::WorkspacesList {} => workspaces_list(),
        PluginRequest::GroupsList {} => groups_list(),
        PluginRequest::WorkspaceCreate { name } => workspace_create(name.as_str()),
        PluginRequest::WorkspaceRename { workspace, name } => {
            done(rename_workspace(workspace, name.as_str().to_string()))
        }
        PluginRequest::WorkspaceStyle {
            workspace,
            icon,
            color,
        } => match (wire_value(icon.as_str()), wire_value(color.as_str())) {
            (Some(icon), Some(color)) => done(style_workspace(workspace, icon, color)),
            _ => refused(ErrorCode::Invalid, "not an icon or colour of the browser"),
        },
        PluginRequest::GroupCreate { tab } if visible_tab(tab) => match group_tab(tab) {
            Ok(()) => match with_shell(|s| s.entries.get(&tab).and_then(|e| e.group)) {
                Some(group) => CallResult::Ok(Response::Created { id: group }),
                None => failed(format!("tab {tab} has no group after grouping it")),
            },
            Err(e) => failed(e),
        },
        PluginRequest::GroupCreate { .. } => no_tab(),
        PluginRequest::GroupRename { group, name } if with_shell(|s| visible_group(s, group)) => {
            done(rename_group(group, name.as_str().to_string()))
        }
        PluginRequest::GroupRecolour { group, color }
            if with_shell(|s| visible_group(s, group)) =>
        {
            match wire_value(color.as_str()) {
                Some(color) => done(set_group_color(group, color)),
                None => refused(ErrorCode::Invalid, "not a colour of the browser"),
            }
        }
        PluginRequest::GroupRename { .. } | PluginRequest::GroupRecolour { .. } => {
            refused(ErrorCode::NotFound, "no such group")
        }
        other => refused(
            ErrorCode::Unavailable,
            &format!("{} is not carried out by the browser", other.kind().name()),
        ),
    }
}

/// An icon or colour from its wire name (`wire_name`'s inverse).
fn wire_value<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
}

fn info_of(s: &Shell, grants: &Grants, id: TabId) -> Option<TabInfo> {
    let entry = s.entries.get(&id)?;
    if entry.session.private_id().is_some() {
        return None;
    }
    let mut location = Location::of_tab(&entry.url, &entry.title, false);
    plugins::events::redact_location(&mut location, &grants.capabilities);
    Some(TabInfo {
        tab: id,
        workspace: entry.workspace,
        group: entry.group,
        active: s.tabs.active() == Some(id),
        pinned: entry.pinned,
        muted: entry.muted,
        audible: entry.audible,
        sleeping: entry.view.is_none() || entry.frozen,
        location,
    })
}

fn tab_info(grants: &Grants, id: TabId) -> Option<TabInfo> {
    with_shell(|s| info_of(s, grants, id))
}

fn tabs_list(grants: &Grants, workspace: Option<WorkspaceId>, after: Option<TabId>) -> CallResult {
    let (tabs, more) = with_shell(|s| {
        let start = match after {
            Some(after) => match s.tabs.ids().iter().position(|t| *t == after) {
                Some(i) => i + 1,
                None => return Err(()),
            },
            None => 0,
        };
        let mut listed = s.tabs.ids()[start..]
            .iter()
            .filter_map(|id| info_of(s, grants, *id))
            .filter(|t| workspace.is_none_or(|w| t.workspace == w));
        let tabs: Vec<TabInfo> = listed.by_ref().take(TABS_PER_ANSWER).collect();
        let more = listed.next().is_some();
        Ok((tabs, more))
    })
    .unwrap_or_default();
    if after.is_some_and(|a| !visible_tab(a)) {
        return no_tab();
    }
    match List::new(tabs) {
        Ok(tabs) => CallResult::Ok(Response::Tabs { tabs, more }),
        Err(e) => failed(format!("too many tabs for one answer: {e}")),
    }
}

fn tab_open(url: &str, workspace: Option<WorkspaceId>, background: bool) -> CallResult {
    match ipc::url::parse_web_url(url) {
        Ok(parsed) if parsed.scheme == "https" || parsed.scheme == "http" => {}
        _ => {
            return refused(
                ErrorCode::Invalid,
                "plugins open http and https addresses only",
            );
        }
    }
    let (active_workspace, before, previous) =
        with_shell(|s| (s.active_workspace, s.next_id, s.tabs.active()));
    if workspace.is_some_and(|w| w != active_workspace) {
        return refused(
            ErrorCode::Unavailable,
            "opening a tab in another workspace than the one on screen is not available yet",
        );
    }
    if let Err(e) = new_tab(url, Open::Normal, None) {
        return failed(e);
    }
    let opened = with_shell(|s| s.next_id);
    if opened == before {
        // The workspace's container is locked: the browser asked the user to unlock it.
        return refused(ErrorCode::Locked, "the workspace's container is locked");
    }
    if background && let Some(previous) = previous {
        activate(previous, false);
    }
    CallResult::Ok(Response::Opened { tab: opened })
}

fn workspaces_list() -> CallResult {
    let workspaces: Vec<WorkspaceInfo> = with_shell(|s| {
        s.spaces
            .workspaces()
            .iter()
            .map(|w| WorkspaceInfo {
                workspace: w.id,
                name: ipc::text::Text::truncated(&w.name),
                icon: ipc::text::Text::truncated(&wire_name(w.icon)),
                color: ipc::text::Text::truncated(&wire_name(w.color)),
                active: w.id == s.active_workspace,
            })
            .collect()
    });
    match List::new(workspaces) {
        Ok(workspaces) => CallResult::Ok(Response::Workspaces { workspaces }),
        Err(e) => failed(format!("too many workspaces for one answer: {e}")),
    }
}

fn groups_list() -> CallResult {
    let groups: Vec<GroupInfo> = with_shell(|s| {
        s.spaces
            .groups()
            .iter()
            .filter(|g| g.private.is_none())
            .map(|g| GroupInfo {
                group: g.id,
                workspace: g.workspace,
                name: ipc::text::Text::truncated(&g.name),
                color: ipc::text::Text::truncated(&wire_name(g.color)),
                collapsed: g.collapsed,
            })
            .collect()
    });
    match List::new(groups) {
        Ok(groups) => CallResult::Ok(Response::Groups { groups }),
        Err(e) => failed(format!("too many groups for one answer: {e}")),
    }
}

/// Adds a workspace without switching to it: a plugin never changes what is on screen
/// by creating one.
fn workspace_create(name: &str) -> CallResult {
    let Some(name) = crate::workspace::tabs::workspace_name(name) else {
        return refused(ErrorCode::Invalid, "not a workspace name");
    };
    let added = with_shell(|s| {
        let id = s.spaces.add_workspace()?;
        s.spaces.rename_workspace(id, &name)?;
        Ok::<_, String>(id)
    });
    match added {
        Ok(workspace) => {
            save_settings();
            push_state();
            emit(EventKind::WorkspaceCreated, || Event::WorkspaceCreated {
                workspace,
            });
            CallResult::Ok(Response::Created { id: workspace })
        }
        Err(e) => failed(format!("cannot add a workspace: {e}")),
    }
}
