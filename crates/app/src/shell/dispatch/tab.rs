//! Commands on tabs: opening, pinning, moving, muting, and split view.

use super::*;

/// Opens a private tab in a new group of its own.
pub(super) fn new_private_group(w: WindowId) -> Result<(), String> {
    new_tab(w, NEW_TAB_URL, Open::Private, None).and_then(|()| {
        let grouped = with_shell(|s| {
            let tab = s.win(w).tabs.active().ok_or("no active tab")?;
            new_group(s, w, tab).map(|()| tab)
        });
        let tab = grouped.as_ref().ok().copied();
        spaces_changed(grouped.map(|_| ()), false)
            .map(|()| {
                if let Some(tab) = tab {
                    report_new_group(tab);
                }
                focus_address_bar(w);
            })
            .map_err(|e| format!("cannot make a private group: {e}"))
    })
}

/// Opens a new tab in `group`, in the group's private session if it has one.
pub(super) fn new_tab_in_group(w: WindowId, group: GroupId) -> Result<(), String> {
    match with_shell(|s| s.spaces.group(group).map(|g| g.private)) {
        Some(private) => {
            let open = private.map_or(Open::Normal, Open::InPrivateGroup);
            new_blank_tab(w, open, Some(group))
        }
        None => Err(format!("cannot add a tab to group {group}: no such group")),
    }
}

/// Pins or unpins tab `id`, keeping pinned tabs at the start of the list.
pub(in crate::shell) fn set_pinned(w: WindowId, id: TabId, pinned: bool) -> Result<(), String> {
    // Pinned tabs stay at the start of the list: a newly pinned tab joins the
    // end of that block, an unpinned one leads the rest.
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&id)?;
        entry.pinned = pinned;
        // Pinned tabs are listed apart, never in a group.
        if pinned {
            entry.group = None;
        }
        let entries = &s.entries;
        s.spaces
            .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
        let first_unpinned = s
            .win(w)
            .tabs
            .ids()
            .iter()
            .copied()
            .find(|&t| t != id && s.entries.get(&t).is_some_and(|e| !e.pinned));
        s.win_mut(w).tabs.move_before(id, first_unpinned);
        Some(())
    });
    match found {
        Some(()) => {
            push_state();
            emit(EventKind::TabPinned, || Event::TabPinned {
                tab: id,
                pinned,
            });
            Ok(())
        }
        None => Err(format!("cannot pin tab {id}: no such tab")),
    }
}

/// Moves tab `id` (see `Command::MoveTab`), showing another tab when it leaves the screen.
pub(super) fn place_tab(
    w: WindowId,
    id: TabId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
    group: Option<GroupId>,
) -> Result<(), String> {
    match with_shell(|s| move_tab(s, w, id, before, workspace, group)) {
        Ok(left_screen) => {
            if let Some(to) = with_shell(|s| s.entries.get(&id).map(|e| e.workspace)) {
                let about = plugins::events::About {
                    split: None,
                    following: Some(with_shell(|s| s.following(w, before))),
                };
                emit_about(EventKind::TabMoved, about, || Event::TabMoved {
                    tab: id,
                    before,
                    workspace: to,
                    group,
                });
            }
            show_after_move(w, left_screen)
        }
        Err(e) => {
            push_state();
            Err(format!("cannot move tab {id}: {e}"))
        }
    }
}

/// Activates the tab `step` places after the active one in the workspace on screen.
pub(super) fn step_tab(w: WindowId, step: isize) -> Result<(), String> {
    // Cycle through the tabs of the workspace on screen only.
    let next = with_shell(|s| {
        let ids = workspace_tabs(s, w, s.win(w).active_workspace);
        tabs::step_in(&ids, s.win(w).tabs.active(), step)
    });
    if let Some(id) = next {
        activate(id, true);
    }
    Ok(())
}

/// Shows the tab at `index` of the workspace on screen (the last for `None`).
pub(super) fn activate_tab_at(w: WindowId, index: Option<usize>) -> Result<(), String> {
    let tab =
        with_shell(|s| tabs::at_position(&workspace_tabs(s, w, s.win(w).active_workspace), index));
    if let Some(id) = tab {
        activate(id, true);
    }
    Ok(())
}

/// Shows tab `id` next to the active tab in split view.
pub(super) fn split_with(w: WindowId, id: TabId) -> Result<(), String> {
    leave_fullscreen(w);
    let ok = with_shell(|s| {
        let active = s.win(w).tabs.active()?;
        (active != id && s.entries.contains_key(&id)).then(|| s.win_mut(w).split = Some(id))
    });
    match ok {
        Some(()) => {
            let active = with_shell(|s| s.win(w).tabs.active());
            if let Some(active) = active {
                // The split tab may be frozen or discarded: bring it back first.
                wake(id);
                activate(active, true);
                emit(EventKind::SplitOpened, || Event::SplitOpened {
                    left: active,
                    right: id,
                });
            }
            Ok(())
        }
        None => Err(format!("cannot split with tab {id}")),
    }
}

/// Moves the split to the pointer (see `drag_split`) and reports the new ratio.
pub(super) fn resize_split(w: WindowId, screen_x: Option<i32>) -> Result<(), String> {
    drag_split(w, screen_x).map(|()| {
        let split = with_shell(|s| s.split_tabs(w));
        let about = plugins::events::About {
            split: Some(split),
            following: None,
        };
        emit_about(EventKind::SplitResized, about, || Event::SplitResized {
            // The ratio is clamped to [MIN_SPLIT, 1 - MIN_SPLIT].
            percent: (with_shell(|s| s.win(w).split_ratio).unwrap_or(0.5) * 100.0).round() as u32,
        })
    })
}

/// Ends split view, keeping the active tab on screen.
pub(super) fn close_split(w: WindowId) -> Result<(), String> {
    leave_fullscreen(w);
    let (active, split) = with_shell(|s| {
        let split = s.split_tabs(w);
        (
            s.win(w).tabs.active(),
            s.win_mut(w).split.take().map(|_| split),
        )
    });
    if let Some(active) = active {
        activate(active, true);
    }
    if let Some(split) = split {
        emit_about(
            EventKind::SplitClosed,
            plugins::events::About {
                split: Some(split),
                following: None,
            },
            || Event::SplitClosed {},
        );
    }
    Ok(())
}

/// Reopens the last closed tab in the session it was closed in: a container tab goes back
/// to its container.
pub(super) fn reopen_closed_tab(w: WindowId) -> Result<(), String> {
    match with_shell(|s| s.closed.pop()) {
        Some((url, session)) => new_tab(w, &url, Open::FromOpener(session), None),
        None => Ok(()),
    }
}

/// Mutes or unmutes tab `id`.
pub(super) fn set_muted(id: TabId, muted: bool) -> Result<(), String> {
    let browser = with_shell(|s| {
        let entry = s.entries.get_mut(&id)?;
        entry.muted = muted;
        Some(entry.browser.clone())
    });
    match browser {
        Some(browser) => {
            if let Some(host) = browser.and_then(|b| b.host()) {
                host.set_audio_muted(i32::from(muted));
            }
            push_state();
            emit(EventKind::TabMuted, || Event::TabMuted { tab: id, muted });
            Ok(())
        }
        None => Err(format!("cannot mute tab {id}: no such tab")),
    }
}

/// Marks tab `id` "keep active" (`keep`), waking it if it sleeps, or removes the mark.
pub(super) fn set_keep_active(id: TabId, keep: bool) -> Result<(), String> {
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&id)?;
        entry.keep_active = keep;
        Some(())
    });
    if found.is_none() {
        return Err(format!("cannot keep tab {id} active: no such tab"));
    }
    if keep {
        wake_kept(id);
    }
    push_state();
    Ok(())
}

/// Bookmarks the page of tab `id`, or removes its bookmark (see `bookmarks`). Pages of
/// private tabs and protected containers are refused: bookmarks are kept in the clear
/// in the settings file, so they would record where those sessions went.
pub(super) fn toggle_bookmark(id: TabId) -> Result<(), String> {
    let toggled = with_shell(|s| {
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
        bookmarks::toggle(
            &mut s.bookmarks,
            &mut s.bookmark_folders,
            &url,
            &title,
            favicon.as_deref(),
            syncing::now_ms(),
        )
    });
    match toggled {
        Ok(_) => {
            save_settings();
            push_state();
            Ok(())
        }
        Err(e) => Err(format!("cannot bookmark tab {id}: {e}")),
    }
}

/// Places the dropped stack `ids` (see `Command::MoveTabs`) and makes it the selection.
pub(super) fn place_stack(
    w: WindowId,
    ids: Vec<TabId>,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
    group: Option<GroupId>,
) -> Result<(), String> {
    if ids.len() > tabs::MAX_STACK {
        return Err(format!(
            "cannot move {} tabs at once: at most {} can be",
            ids.len(),
            tabs::MAX_STACK
        ));
    }
    let mut stack: Vec<TabId> = Vec::with_capacity(ids.len());
    for id in ids {
        if !stack.contains(&id) {
            stack.push(id);
        }
    }
    // Tabs dropped here from another window's sidebar join this window first.
    let foreign: Vec<TabId> = with_shell(|s| {
        stack
            .iter()
            .copied()
            .filter(|id| s.window_of_tab(*id).is_some_and(|o| o != w))
            .collect()
    });
    if !foreign.is_empty()
        && let Err(e) = take_dragged_tabs(w, &foreign, workspace)
    {
        push_state();
        return Err(format!("cannot move the dragged tabs: {e}"));
    }
    let plan = with_shell(|s| {
        let mut sessions = Vec::with_capacity(stack.len());
        for id in &stack {
            let entry = s.entries.get(id).ok_or_else(|| format!("no tab {id}"))?;
            sessions.push((*id, entry.session, entry.pinned));
        }
        let first = sessions.first().ok_or("no tabs")?.0;
        let to = workspace
            .or_else(|| s.entries.get(&first).map(|e| e.workspace))
            .ok_or_else(|| format!("no tab {first}"))?;
        let order = workspace_tabs(s, w, to);
        if before.is_some_and(|b| !order.contains(&b)) {
            return Err(format!("tab {before:?} is not in workspace {to}"));
        }
        let group_private = match group {
            Some(g) => Some(
                s.spaces
                    .group(g)
                    .ok_or_else(|| format!("no group {g}"))?
                    .private,
            ),
            None => None,
        };
        let (lands, stays) = spaces::stack_landing(
            &sessions
                .iter()
                .map(|&(id, session, _)| (id, session))
                .collect::<Vec<_>>(),
            group_private,
        );
        let landmark = tabs::stack_landmark(&order, &lands, before);
        let pinned: Vec<TabId> = sessions
            .iter()
            .filter(|&&(id, _, pinned)| pinned && lands.contains(&id))
            .map(|&(id, _, _)| id)
            .collect();
        Ok::<_, String>((to, lands, stays, landmark, pinned))
    });
    let (to, lands, stays, landmark, pinned) = match plan {
        Ok(plan) => plan,
        Err(e) => {
            push_state();
            return Err(format!("cannot move the dragged tabs: {e}"));
        }
    };
    let mut errors = Vec::new();
    for id in &lands {
        if pinned.contains(id)
            && let Err(e) = set_pinned(w, *id, false)
        {
            errors.push(e);
            continue;
        }
        if let Err(e) = place_tab(w, *id, landmark, Some(to), group) {
            errors.push(e);
        }
    }
    with_shell(|s| s.win_mut(w).selection.set(&lands));
    push_state();
    if !stays.is_empty() {
        errors.push(format!(
            "tabs {stays:?} stay where they are: their session may not join group {group:?}"
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// Changes the selection with a click on tab `id` (see `tabs::Selection::click`).
pub(super) fn select_tab(w: WindowId, id: TabId, mode: SelectMode) -> Result<(), String> {
    let found = with_shell(|s| {
        if !s.entries.contains_key(&id) {
            return false;
        }
        // Tabs that closed or left the workspace on screen leave the selection first.
        let listed = workspace_tabs(s, w, s.win(w).active_workspace);
        s.win_mut(w).selection.retain(|t| listed.contains(&t));
        let (shown, active) = (shown_tabs(s, w), s.win(w).tabs.active());
        s.win_mut(w).selection.click(id, mode, &shown, active);
        true
    });
    push_state();
    if found {
        Ok(())
    } else {
        Err(format!("cannot select tab {id}: no such tab"))
    }
}

/// Ends the selection.
pub(super) fn clear_selection(w: WindowId) -> Result<(), String> {
    with_shell(|s| s.win_mut(w).selection.clear());
    push_state();
    Ok(())
}

/// Closes tabs `ids`. When the active tab is among them, the nearest tab that stays
/// is shown first (see `tabs::after_closing`), so the others are not shown in turn.
pub(super) fn close_tabs(w: WindowId, ids: &[TabId]) -> Result<(), String> {
    if ids.len() > tabs::MAX_STACK {
        return Err(format!(
            "cannot close {} tabs at once: at most {} can be",
            ids.len(),
            tabs::MAX_STACK
        ));
    }
    let next = with_shell(|s| {
        tabs::after_closing(
            &workspace_tabs(s, w, s.win(w).active_workspace),
            ids,
            s.win(w).tabs.active(),
        )
    });
    if let Some(next) = next {
        activate(next, true);
    }
    for &id in ids {
        close_tab(w, Some(id));
    }
    Ok(())
}

/// How long the notice of a "Clear" stays, in ms; long enough to reach its Undo.
const CLEARED_NOTICE_MS: i64 = 6000;

/// Closes the unpinned tabs of the workspace on screen ("Clear" under the pinned tabs).
/// A workspace that would be left without tabs gets a new tab first, so that the window
/// stays open. The closed tabs are kept for the notice's Undo until it goes.
pub(super) fn clear_tabs(w: WindowId) -> Result<(), String> {
    let (ids, tabs, all) = with_shell(|s| {
        let all = workspace_tabs(s, w, s.win(w).active_workspace);
        let ids: Vec<TabId> = all
            .iter()
            .copied()
            .filter(|id| s.entries.get(id).is_some_and(|e| !e.pinned))
            .collect();
        let tabs = ids
            .iter()
            .filter_map(|id| s.entries.get(id))
            .filter(|e| records_history(s, e.session))
            .map(|e| (e.url.clone(), e.session))
            .collect::<Vec<_>>();
        (ids, tabs, all.len())
    });
    if ids.is_empty() {
        return Ok(());
    }
    let mut placeholder = None;
    if ids.len() == all {
        new_tab(w, NEW_TAB_URL, Open::Normal, None)?;
        placeholder = with_shell(|s| s.win(w).tabs.active());
    } else {
        let next = with_shell(|s| {
            tabs::after_closing(
                &workspace_tabs(s, w, s.win(w).active_workspace),
                &ids,
                s.win(w).tabs.active(),
            )
        });
        if let Some(next) = next {
            activate(next, true);
        }
    }
    for &id in &ids {
        close_tab(w, Some(id));
    }
    let notice = with_shell(|s| {
        s.next_cleared = s.next_cleared.wrapping_add(1);
        let id = s.next_cleared;
        s.cleared = Some(Cleared {
            id,
            window: w,
            count: ids.len(),
            tabs,
            placeholder,
        });
        id
    });
    push_state();
    schedule(ClearedExpiry::new(notice), CLEARED_NOTICE_MS);
    Ok(())
}

wrap_task! {
    struct ClearedExpiry {
        id: u32,
    }

    impl Task {
        fn execute(&self) {
            let id = self.id;
            let gone = with_shell(|s| s.cleared.take_if(|c| c.id == id).is_some());
            if gone {
                push_state();
            }
        }
    }
}

/// Reopens the tabs of "Clear" notice `notice` in its window, in their order, after the
/// active tab, and closes the new tab it opened if that is still unused. A notice that
/// is gone does nothing.
pub(super) fn undo_clear(notice: u32) -> Result<(), String> {
    let cleared = with_shell(|s| s.cleared.take_if(|c| c.id == notice));
    push_state();
    let Some(cleared) = cleared else {
        return Ok(());
    };
    if !with_shell(|s| s.windows.contains_key(&cleared.window)) {
        return Ok(());
    }
    for (url, session) in &cleared.tabs {
        new_tab(cleared.window, url, Open::FromOpener(*session), None)?;
    }
    let untouched = cleared
        .placeholder
        .filter(|&id| with_shell(|s| s.entries.get(&id).is_some_and(|e| e.url == NEW_TAB_URL)));
    if let Some(id) = untouched {
        close_tab(cleared.window, Some(id));
    }
    Ok(())
}

/// Closes the selection, or the active tab when nothing is selected (Ctrl+W).
pub(super) fn close_selection_or_active(w: WindowId) -> Result<(), String> {
    let selected = with_shell(|s| selected(s, w));
    if selected.is_empty() {
        close_tab(w, None);
        Ok(())
    } else {
        close_tabs(w, &selected)
    }
}
