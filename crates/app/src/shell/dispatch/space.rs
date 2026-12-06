//! Commands on workspaces and tab groups: adding, switching, renaming, styling, moving
//! and removing them.

use super::*;

/// Sets the container workspace `id`'s new tabs open in.
pub(super) fn set_workspace_container(
    id: WorkspaceId,
    container: Option<ContainerId>,
) -> Result<(), String> {
    let bound = with_shell(|s| {
        if let Some(c) = container {
            s.containers.bindable(c, &passwords::unlocked_keyrings(s))?;
        }
        s.spaces.set_container(id, container)
    });
    spaces_changed(bound, true)
        .map_err(|e| format!("cannot set the container of workspace {id}: {e}"))
}

/// Adds a workspace, switches to it and opens a tab there.
pub(super) fn new_workspace(w: WindowId) -> Result<(), String> {
    let added = with_shell(|s| {
        let id = s.spaces.add_workspace()?;
        s.win_mut(w).active_workspace = id;
        Ok::<_, String>(id)
    });
    match added {
        Ok(workspace) => {
            save_settings();
            emit(EventKind::WorkspaceCreated, || Event::WorkspaceCreated {
                workspace,
            });
            emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                workspace,
            });
            new_blank_tab(w, Open::Normal, None)
        }
        Err(e) => Err(format!("cannot add a workspace: {e}")),
    }
}

/// Adds a workspace named and coloured after `container`, whose tabs open in it.
pub(super) fn new_container_workspace(w: WindowId, container: ContainerId) -> Result<(), String> {
    let added = with_shell(|s| {
        s.containers
            .bindable(container, &passwords::unlocked_keyrings(s))?;
        let (name, color) = s
            .containers
            .get(container)
            .map(|c| (c.name.clone(), c.color))
            .ok_or_else(|| format!("no container {container}"))?;
        let id = s.spaces.add_workspace()?;
        let icon = s
            .spaces
            .workspaces()
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.icon)
            .ok_or_else(|| format!("workspace {id} vanished"))?;
        s.spaces.rename_workspace(id, &name)?;
        s.spaces.style_workspace(id, icon, color)?;
        s.spaces.set_container(id, Some(container))?;
        s.win_mut(w).active_workspace = id;
        Ok::<_, String>(id)
    });
    match added {
        Ok(workspace) => {
            save_settings();
            emit(EventKind::WorkspaceCreated, || Event::WorkspaceCreated {
                workspace,
            });
            emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                workspace,
            });
            // The workspace's container makes this tab a container tab.
            new_blank_tab(w, Open::Normal, None)
        }
        Err(e) => Err(format!(
            "cannot add a workspace for container {container}: {e}"
        )),
    }
}

/// Shows workspace `id`.
pub(super) fn switch_workspace(w: WindowId, id: u32, focus: bool) -> Result<(), String> {
    let (known, switched) = with_shell(|s| {
        let known = s.spaces.has_workspace(id);
        let switched = known && s.win(w).active_workspace != id;
        if known {
            s.win_mut(w).active_workspace = id;
        }
        (known, switched)
    });
    if switched {
        emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
            workspace: id,
        });
    }
    if known {
        show_workspace(w, id, focus)
    } else {
        Err(format!(
            "cannot switch to workspace {id}: no such workspace"
        ))
    }
}

/// Shows the workspace at `index` in the list, if there is one.
pub(super) fn switch_workspace_at(w: WindowId, index: usize) -> Result<(), String> {
    match with_shell(|s| s.spaces.workspaces().get(index).map(|w| w.id)) {
        Some(id) => {
            post(w, Command::SwitchWorkspace { id, focus: true });
            Ok(())
        }
        // Alt+digit beyond the last workspace does nothing, like Ctrl+9 with few tabs.
        None => Ok(()),
    }
}

/// Renames workspace `id`.
pub(super) fn rename_workspace(id: u32, name: String) -> Result<(), String> {
    spaces_changed(with_shell(|s| s.spaces.rename_workspace(id, &name)), true)
        .map(|()| {
            if let Some(name) = with_shell(|s| workspace_name(s, id)) {
                emit(EventKind::WorkspaceRenamed, || Event::WorkspaceRenamed {
                    workspace: id,
                    name: Text::truncated(&name),
                });
            }
        })
        .map_err(|e| format!("cannot rename workspace {id}: {e}"))
}

/// Deletes workspace `id` and closes its tabs in every window, each window that shows
/// it showing another workspace first.
pub(super) fn delete_workspace(id: WorkspaceId) -> Result<(), String> {
    let removed = with_shell(|s| {
        s.spaces.remove_workspace(id)?;
        let first = s.spaces.first();
        let mut tabs = Vec::new();
        let mut switches = Vec::new();
        for w in s.window_ids() {
            tabs.extend(workspace_tabs(s, w, id));
            if s.win(w).active_workspace == id {
                s.win_mut(w).active_workspace = first;
                switches.push(w);
            }
        }
        Ok::<_, String>((tabs, switches, first))
    });
    match removed {
        Ok((tabs, switches, first)) => {
            save_settings();
            emit(EventKind::WorkspaceDeleted, || Event::WorkspaceDeleted {
                workspace: id,
            });
            if !switches.is_empty() {
                emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                    workspace: first,
                });
            }
            // Show another workspace first, so closing the tabs never leaves a
            // window without a tab on screen.
            let mut shown = Ok(());
            for w in switches {
                shown = shown.and(show_workspace(w, first, true));
            }
            for tab in tabs {
                close_tab_id(tab);
            }
            push_state();
            shown
        }
        Err(e) => Err(format!("cannot delete workspace {id}: {e}")),
    }
}

/// Moves workspace `id` before `before` (last: `None`).
pub(super) fn move_workspace(id: WorkspaceId, before: Option<WorkspaceId>) -> Result<(), String> {
    spaces_changed(with_shell(|s| s.spaces.move_workspace(id, before)), true)
        .map(|()| {
            emit(EventKind::WorkspaceMoved, || Event::WorkspaceMoved {
                workspace: id,
                before,
            })
        })
        .map_err(|e| format!("cannot move workspace {id}: {e}"))
}

/// Changes workspace `id`'s icon and colour.
pub(super) fn style_workspace(
    id: WorkspaceId,
    icon: spaces::Icon,
    color: spaces::Color,
) -> Result<(), String> {
    spaces_changed(
        with_shell(|s| s.spaces.style_workspace(id, icon, color)),
        true,
    )
    .map(|()| {
        emit(EventKind::WorkspaceStyled, || Event::WorkspaceStyled {
            workspace: id,
            icon: Text::truncated(&wire_name(icon)),
            color: Text::truncated(&wire_name(color)),
        })
    })
    .map_err(|e| format!("cannot restyle workspace {id}: {e}"))
}

/// Puts `tab` in a new group of its own.
pub(super) fn group_tab(w: WindowId, tab: TabId) -> Result<(), String> {
    spaces_changed(with_shell(|s| new_group(s, w, tab)), false)
        .map(|()| report_new_group(tab))
        .map_err(|e| format!("cannot group tab {tab}: {e}"))
}

/// Renames group `id`.
pub(super) fn rename_group(id: GroupId, name: String) -> Result<(), String> {
    spaces_changed(with_shell(|s| s.spaces.rename_group(id, &name)), false)
        .map(|()| {
            if let Some(name) = with_shell(|s| group_name(s, id)) {
                emit(EventKind::GroupRenamed, || Event::GroupRenamed {
                    group: id,
                    name: Text::truncated(&name),
                });
            }
        })
        .map_err(|e| format!("cannot rename group {id}: {e}"))
}

/// Recolours group `id`.
pub(super) fn set_group_color(id: GroupId, color: spaces::Color) -> Result<(), String> {
    spaces_changed(with_shell(|s| s.spaces.color_group(id, color)), false)
        .map(|()| {
            emit(EventKind::GroupRecoloured, || Event::GroupRecoloured {
                group: id,
                color: Text::truncated(&wire_name(color)),
            })
        })
        .map_err(|e| format!("cannot recolor group {id}: {e}"))
}

/// Collapses or expands group `id` in the tab list.
pub(super) fn set_group_collapsed(id: GroupId, collapsed: bool) -> Result<(), String> {
    spaces_changed(
        with_shell(|s| s.spaces.collapse_group(id, collapsed)),
        false,
    )
    .map(|()| {
        emit(EventKind::GroupCollapsed, || Event::GroupCollapsed {
            group: id,
            collapsed,
        })
    })
    .map_err(|e| format!("cannot collapse group {id}: {e}"))
}

/// Moves group `id` with its tabs (see `Command::MoveGroup`), showing another tab when
/// the active one leaves the screen.
pub(super) fn place_group(
    w: WindowId,
    id: GroupId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
) -> Result<(), String> {
    match with_shell(|s| move_group(s, w, id, before, workspace)) {
        Ok(left_screen) => {
            if let Some(to) = with_shell(|s| s.spaces.group(id).map(|g| g.workspace)) {
                let about = plugins::events::About {
                    split: None,
                    public_before: Some(with_shell(|s| s.public_before(w, before))),
                };
                emit_about(EventKind::GroupMoved, about, || Event::GroupMoved {
                    group: id,
                    before,
                    workspace: to,
                });
            }
            show_after_move(w, left_screen)
        }
        Err(e) => {
            push_state();
            Err(format!("cannot move group {id}: {e}"))
        }
    }
}

/// Dissolves group `id`, keeping its tabs.
pub(super) fn ungroup(id: GroupId) -> Result<(), String> {
    spaces_changed(
        with_shell(|s| {
            s.spaces.remove_group(id)?;
            for entry in s.entries.values_mut().filter(|e| e.group == Some(id)) {
                entry.group = None;
            }
            Ok(())
        }),
        false,
    )
    .map(|()| {
        emit(EventKind::GroupDissolved, || Event::GroupDissolved {
            group: id,
        })
    })
    .map_err(|e| format!("cannot ungroup {id}: {e}"))
}

/// Closes every tab of group `id`.
pub(super) fn close_group(w: WindowId, id: GroupId) -> Result<(), String> {
    let members: Vec<TabId> = with_shell(|s| {
        s.win(w)
            .tabs
            .ids()
            .iter()
            .copied()
            .filter(|t| s.entries.get(t).is_some_and(|e| e.group == Some(id)))
            .collect()
    });
    if members.is_empty() {
        Err(format!("cannot close group {id}: no such group"))
    } else {
        for tab in members {
            close_tab(w, Some(tab));
        }
        emit(EventKind::GroupClosed, || Event::GroupClosed { group: id });
        Ok(())
    }
}

/// Puts tabs `ids` in a new group, led by the first tab that is not pinned; the others
/// that may join it follow in list order (see `spaces::new_group_members`).
pub(in crate::shell) fn group_tabs(w: WindowId, ids: &[TabId]) -> Result<(), String> {
    let plan = with_shell(|s| {
        let tabs: Vec<_> = in_list_order(s, w, ids)
            .into_iter()
            .filter_map(|t| s.entries.get(&t).map(|e| (t, e.pinned, e.session)))
            .collect();
        spaces::new_group_members(&tabs)
    });
    let (leader, members) =
        plan.ok_or("cannot make a group of these tabs: pinned tabs are never grouped")?;
    group_tab(w, leader)?;
    let (group, workspace) = with_shell(|s| s.entries.get(&leader).map(|e| (e.group, e.workspace)))
        .and_then(|(g, w)| g.map(|g| (g, w)))
        .ok_or_else(|| format!("tab {leader} is in no group after grouping it"))?;
    for id in members {
        let before = with_shell(|s| {
            let order = workspace_tabs(s, w, workspace);
            let grouped: Vec<TabId> = order
                .iter()
                .copied()
                .filter(|t| s.entries.get(t).is_some_and(|e| e.group == Some(group)))
                .collect();
            spaces::group_end(&order, &grouped)
        });
        place_tab(w, id, before, Some(workspace), Some(group))?;
    }
    Ok(())
}
