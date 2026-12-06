//! Workspaces, tab groups and containers as the window shows them: placing tabs and groups
//! (see `spaces`), showing a workspace, and saving after a change.

use super::*;

/// Pushes the state after a change to workspaces or groups, and saves the workspaces
/// when `save` (groups are not kept between sessions).
pub(super) fn spaces_changed(result: Result<(), String>, save: bool) -> Result<(), String> {
    if result.is_ok() && save {
        save_settings();
    }
    push_state();
    result
}

/// Pushes the state after a change to the containers and saves them.
pub(super) fn containers_changed(result: Result<(), String>) -> Result<(), String> {
    if result.is_ok() {
        save_settings();
    }
    push_state();
    result
}

/// Forgets a container and closes its tabs. Its data stays on disk until the next start
/// removes it (see `session::remove_leftovers`): CEF may still be writing to it.
pub(super) fn delete_container(id: ContainerId) -> Result<(), String> {
    let session = Session::Container { id };
    // While the container is still defined, so the file learns it is gone.
    forget_session_permissions(session);
    sites_session_ended(session);
    let removed = with_shell(|s| {
        s.containers.remove(id)?;
        // Recorded before the settings are saved, so the data goes at the next start
        // and only because the user deleted the container.
        if !s.deleted_containers.contains(&id) {
            s.deleted_containers.push(id);
        }
        s.spaces.forget_container(id);
        let tabs: Vec<TabId> = s
            .all_tabs()
            .into_iter()
            .filter(|t| s.entries.get(t).is_some_and(|e| e.session == session))
            .collect();
        s.ready.remove(&session);
        s.preparing.remove(&session);
        s.zoom_watches.remove(&session);
        s.sponsorblock.session_ended(session);
        Ok::<_, String>((tabs, s.contexts.remove(&session)))
    });
    match removed {
        Ok((tabs, context)) => {
            drop(context);
            passwords::forget_sealed(id);
            // Before its tabs close: deleting a container turns it off for every plugin,
            // so nothing about it is queued, as for a switch turned off.
            #[cfg(target_os = "linux")]
            plugin_hosts::container_deleted(id);
            for tab in tabs {
                close_tab_id(tab);
            }
            containers_changed(Ok(()))
        }
        Err(e) => Err(format!("cannot delete container {id}: {e}")),
    }
}

/// Shows the first tab of `workspace`, or a new tab when it has none, so the window
/// never shows nothing. `focus` gives the page the keyboard focus (see `Command::Activate`).
pub(super) fn show_workspace(
    w: WindowId,
    workspace: WorkspaceId,
    focus: bool,
) -> Result<(), String> {
    match with_shell(|s| workspace_tabs(s, w, workspace).first().copied()) {
        Some(tab) => {
            activate(tab, focus);
            Ok(())
        }
        None => new_tab(w, NEW_TAB_URL, Open::Normal, None),
    }
}

/// Places tab `id` (see `Command::MoveTab`). Returns whether the active tab left the
/// workspace on screen. On error nothing changes.
pub(super) fn move_tab(
    s: &mut Shell,
    w: WindowId,
    id: TabId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
    group: Option<GroupId>,
) -> Result<bool, String> {
    let entry = s.entries.get(&id).ok_or("no such tab")?;
    let (from, old_group, pinned) = (entry.workspace, entry.group, entry.pinned);
    let to = workspace.unwrap_or(from);
    s.spaces.check_placement(to, group, pinned, entry.session)?;
    if before.is_some_and(|b| s.entries.get(&b).is_none_or(|e| e.workspace != to)) {
        return Err(format!("tab {before:?} is not in workspace {to}"));
    }
    let previous = s.win(w).tabs.clone();
    if !s.win_mut(w).tabs.move_before(id, before) {
        return Err(format!("cannot place it before {before:?}"));
    }
    if let Some(entry) = s.entries.get_mut(&id) {
        entry.workspace = to;
        entry.group = group;
    }
    let pinned_ok = tabs::pinned_first(
        &s.win(w)
            .tabs
            .ids()
            .iter()
            .map(|t| s.entries.get(t).is_some_and(|e| e.pinned))
            .collect::<Vec<_>>(),
    );
    let blocks_ok = [from, to].iter().all(|&space| {
        spaces::groups_contiguous(
            &workspace_tabs(s, w, space)
                .iter()
                .map(|t| s.entries.get(t).and_then(|e| e.group))
                .collect::<Vec<_>>(),
        )
    });
    if !pinned_ok || !blocks_ok {
        s.win_mut(w).tabs = previous;
        if let Some(entry) = s.entries.get_mut(&id) {
            entry.workspace = from;
            entry.group = old_group;
        }
        return Err(if pinned_ok {
            "a group's tabs stay together".to_string()
        } else {
            "pinned tabs stay first".to_string()
        });
    }
    let entries = &s.entries;
    s.spaces
        .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
    if to != from && s.win(w).split == Some(id) {
        s.win_mut(w).split = None;
    }
    Ok(to != s.win(w).active_workspace && s.win(w).tabs.active() == Some(id))
}

/// Moves group `id` with its tabs (see `Command::MoveGroup` and `spaces::move_group`).
/// Returns whether the active tab left the workspace on screen. On error nothing changes.
pub(super) fn move_group(
    s: &mut Shell,
    w: WindowId,
    id: GroupId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
) -> Result<bool, String> {
    let placed = s
        .win(w)
        .tabs
        .ids()
        .iter()
        .map(|&tab| {
            let e = s
                .entries
                .get(&tab)
                .ok_or(format!("no entry for tab {tab}"))?;
            Ok(spaces::Placement {
                tab,
                workspace: e.workspace,
                group: e.group,
                pinned: e.pinned,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let from = s.spaces.group(id).map(|g| g.workspace);
    // Applied to a copy first: `reorder` can still refuse, and then nothing changes.
    let mut spaces = s.spaces.clone();
    let moved = spaces.move_group(id, before, workspace, &placed)?;
    if !s
        .win_mut(w)
        .tabs
        .reorder(moved.iter().map(|p| p.tab).collect())
    {
        return Err("the tab list changed during the move".to_string());
    }
    let to = spaces.group(id).map(|g| g.workspace);
    s.spaces = spaces;
    for p in &moved {
        if let Some(entry) = s.entries.get_mut(&p.tab) {
            entry.workspace = p.workspace;
        }
    }
    let in_group = |s: &Shell, tab: TabId| s.entries.get(&tab).is_some_and(|e| e.group == Some(id));
    if to != from && s.win(w).split.is_some_and(|t| in_group(s, t)) {
        s.win_mut(w).split = None;
    }
    Ok(to != Some(s.win(w).active_workspace)
        && s.win(w).tabs.active().is_some_and(|t| in_group(s, t)))
}

/// Puts `tab` in a new group of its own, named after the tab's site when it shows one
/// (see `spaces::site_group_name`). A tab taken from the middle of another group is
/// first moved after that group, so both groups stay in one block.
pub(super) fn new_group(s: &mut Shell, w: WindowId, tab: TabId) -> Result<(), String> {
    let entry = s.entries.get(&tab).ok_or("no such tab")?;
    if entry.pinned {
        return Err("pinned tabs cannot be in a group".to_string());
    }
    let (workspace, old_group) = (entry.workspace, entry.group);
    let site = spaces::site_group_name(&entry.url);
    // A group made from a private tab is a private group of that tab's session.
    let private = entry.session.private_id();
    let group = s.add_group(workspace, private)?;
    if let Some(site) = site {
        s.spaces.rename_group(group, &site)?;
    }
    if let Some(old) = old_group {
        let members: Vec<TabId> = s
            .win(w)
            .tabs
            .ids()
            .iter()
            .copied()
            .filter(|t| *t != tab && s.entries.get(t).is_some_and(|e| e.group == Some(old)))
            .collect();
        let before = spaces::group_end(s.win(w).tabs.ids(), &members);
        if before != Some(tab) {
            s.win_mut(w).tabs.move_before(tab, before);
        }
    }
    if let Some(entry) = s.entries.get_mut(&tab) {
        entry.group = Some(group);
    }
    let entries = &s.entries;
    s.spaces
        .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
    Ok(())
}

pub(super) fn workspace_name(s: &Shell, id: WorkspaceId) -> Option<String> {
    let workspace = s.spaces.workspaces().iter().find(|w| w.id == id)?;
    Some(workspace.name.clone())
}

pub(super) fn group_name(s: &Shell, id: GroupId) -> Option<String> {
    let group = s.spaces.groups().iter().find(|g| g.id == id)?;
    Some(group.name.clone())
}

/// The name a unit enum (an icon, a colour) has on the wire: `home`, `blue`.
pub(super) fn wire_name(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        other => format!("{other:?}"),
    }
}

/// Tabs of `workspace` in list order.
pub(super) fn workspace_tabs(s: &Shell, w: WindowId, workspace: u32) -> Vec<TabId> {
    s.win(w)
        .tabs
        .ids()
        .iter()
        .copied()
        .filter(|id| s.entries.get(id).is_some_and(|e| e.workspace == workspace))
        .collect()
}

/// The tabs of the workspace on screen as the sidebar shows them (see
/// `tabs::shown_order`).
pub(super) fn shown_tabs(s: &Shell, w: WindowId) -> Vec<TabId> {
    let tabs: Vec<(TabId, Option<GroupId>)> = workspace_tabs(s, w, s.win(w).active_workspace)
        .into_iter()
        .map(|t| (t, s.entries.get(&t).and_then(|e| e.group)))
        .collect();
    tabs::shown_order(
        &tabs,
        |g| s.spaces.group(g).is_some_and(|g| g.collapsed),
        s.win(w).tabs.active(),
    )
}

/// The selection, without the tabs that closed or left the workspace on screen.
fn current_selection(s: &Shell, w: WindowId) -> Selection {
    let mut selection = s.win(w).selection.clone();
    selection.retain(|t| {
        s.entries
            .get(&t)
            .is_some_and(|e| e.workspace == s.win(w).active_workspace)
    });
    selection
}

/// The selected tabs (see `current_selection`), in the order they were picked.
pub(super) fn selected(s: &Shell, w: WindowId) -> Vec<TabId> {
    current_selection(s, w).ids().to_vec()
}

/// The tabs an action on tab `id` applies to, in list order: the selection when `id`
/// is part of it, otherwise `id` alone (see `tabs::Selection::targets`).
pub(super) fn targets_of(s: &Shell, w: WindowId, id: TabId) -> Vec<TabId> {
    in_list_order(s, w, &current_selection(s, w).targets(id))
}

/// `ids` in list order.
pub(super) fn in_list_order(s: &Shell, w: WindowId, ids: &[TabId]) -> Vec<TabId> {
    s.win(w)
        .tabs
        .ids()
        .iter()
        .copied()
        .filter(|t| ids.contains(t))
        .collect()
}

/// Reports the group `tab` was just put in, if it is in one.
pub(super) fn report_new_group(tab: TabId) {
    let placed = with_shell(|s| s.entries.get(&tab).map(|e| (e.group, e.workspace)));
    if let Some((Some(group), workspace)) = placed {
        emit(EventKind::GroupCreated, || Event::GroupCreated {
            group,
            workspace,
        });
    }
}

/// Updates the window after tabs moved: when the active tab went to another workspace
/// (`left_screen`), shows a tab of the workspace on screen; otherwise only the state is
/// pushed.
pub(super) fn show_after_move(w: WindowId, left_screen: bool) -> Result<(), String> {
    if left_screen {
        show_workspace(w, with_shell(|s| s.win(w).active_workspace), true)
    } else {
        push_state();
        Ok(())
    }
}
