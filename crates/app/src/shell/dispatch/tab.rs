//! Commands on tabs: opening, pinning, moving, muting, and split view.

use super::*;

/// Opens a private tab in a new group of its own.
pub(super) fn new_private_group() -> Result<(), String> {
    new_tab(NEW_TAB_URL, Open::Private, None).and_then(|()| {
        let grouped = with_shell(|s| {
            let tab = s.tabs.active().ok_or("no active tab")?;
            new_group(s, tab).map(|()| tab)
        });
        let tab = grouped.as_ref().ok().copied();
        spaces_changed(grouped.map(|_| ()), false)
            .map(|()| {
                if let Some(tab) = tab {
                    report_new_group(tab);
                }
                focus_address_bar();
            })
            .map_err(|e| format!("cannot make a private group: {e}"))
    })
}

/// Opens a new tab in `group`, in the group's private session if it has one.
pub(super) fn new_tab_in_group(group: GroupId) -> Result<(), String> {
    match with_shell(|s| s.spaces.group(group).map(|g| g.private)) {
        Some(private) => {
            let open = private.map_or(Open::Normal, Open::InPrivateGroup);
            new_blank_tab(open, Some(group))
        }
        None => Err(format!("cannot add a tab to group {group}: no such group")),
    }
}

/// Pins or unpins tab `id`, keeping pinned tabs at the start of the list.
pub(in crate::shell) fn set_pinned(id: TabId, pinned: bool) -> Result<(), String> {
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
            .tabs
            .ids()
            .iter()
            .copied()
            .find(|&t| t != id && s.entries.get(&t).is_some_and(|e| !e.pinned));
        s.tabs.move_before(id, first_unpinned);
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
    id: TabId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
    group: Option<GroupId>,
) -> Result<(), String> {
    match with_shell(|s| move_tab(s, id, before, workspace, group)) {
        Ok(left_screen) => {
            if let Some(to) = with_shell(|s| s.entries.get(&id).map(|e| e.workspace)) {
                emit(EventKind::TabMoved, || Event::TabMoved {
                    tab: id,
                    before,
                    workspace: to,
                    group,
                });
            }
            show_after_move(left_screen)
        }
        Err(e) => {
            push_state();
            Err(format!("cannot move tab {id}: {e}"))
        }
    }
}

/// Activates the tab `step` places after the active one in the workspace on screen.
pub(super) fn step_tab(step: isize) -> Result<(), String> {
    // Cycle through the tabs of the workspace on screen only.
    let next = with_shell(|s| {
        let ids = workspace_tabs(s, s.active_workspace);
        tabs::step_in(&ids, s.tabs.active(), step)
    });
    if let Some(id) = next {
        activate(id, true);
    }
    Ok(())
}

/// Shows tab `id` next to the active tab in split view.
pub(super) fn split_with(id: TabId) -> Result<(), String> {
    let ok = with_shell(|s| {
        let active = s.tabs.active()?;
        (active != id && s.entries.contains_key(&id)).then(|| s.split = Some(id))
    });
    match ok {
        Some(()) => {
            let active = with_shell(|s| s.tabs.active());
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
pub(super) fn resize_split(screen_x: Option<i32>) -> Result<(), String> {
    drag_split(screen_x).map(|()| {
        emit(EventKind::SplitResized, || Event::SplitResized {
            // The ratio is clamped to [MIN_SPLIT, 1 - MIN_SPLIT].
            percent: (with_shell(|s| s.split_ratio).unwrap_or(0.5) * 100.0).round() as u32,
        })
    })
}

/// Ends split view, keeping the active tab on screen.
pub(super) fn close_split() -> Result<(), String> {
    let (active, was_split) = with_shell(|s| (s.tabs.active(), s.split.take().is_some()));
    if let Some(active) = active {
        activate(active, true);
    }
    if was_split {
        emit(EventKind::SplitClosed, || Event::SplitClosed {});
    }
    Ok(())
}

/// Reopens the last closed tab in the session it was closed in: a container tab goes back
/// to its container.
pub(super) fn reopen_closed_tab() -> Result<(), String> {
    match with_shell(|s| s.closed.pop()) {
        Some((url, session)) => new_tab(&url, Open::FromOpener(session), None),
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
        bookmarks::toggle(&mut s.bookmarks, &url, &title, favicon.as_deref())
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
