//! More than one browser window (ADR 0051): opening another, moving tabs into a window,
//! tab drags from one window's sidebar to another's or out of every window, and closing
//! one window while others stay open.
//!
//! Each window owns its tabs (`WindowState::tabs`) and shows one workspace of its own;
//! workspaces, groups and containers are shared by every window. A tab moves between
//! windows with its browser: its view leaves one window's page area and joins the
//! other's, and CEF keeps the same browser and page (nothing reloads). Closing a window
//! closes its tabs; closing the last one ends the browser as before (see
//! `MainWindowDelegate::can_close`).
//!
//! A window's page may move another window's tabs only as the drop of a drag the
//! browser registered from the window they are in (`TabDrag`): a drag a web page
//! starts can carry the sidebar's media type, so the ids never come from the drag.

use super::*;
use crate::workspace::saved_session;

/// What a new window shows first.
#[derive(Debug, Clone)]
pub(super) enum Start {
    /// A new tab at this address.
    Url(String),
    /// Tabs moved from other windows, in this order; the first is shown.
    Tabs(Vec<TabId>),
    /// A window of a restored session: its tabs, showing `workspace` if it still exists.
    Restored {
        plan: saved_session::Plan,
        workspace: Option<WorkspaceId>,
    },
}

/// How long a closing window waits for its browsers to close before it goes anyway, in
/// ms: closing the window destroys the views of those still open.
const CLOSE_WAIT_MS: u64 = 5000;
/// How often a closing window looks whether its browsers have closed, in ms.
const CLOSE_POLL_MS: i64 = 30;

/// Opens a new window showing `start`. With `bounds` (DIP: x, y, width, height on the
/// screen) the window is placed there; otherwise the desktop places it. The dock keeps
/// the side and sizes of the window the user last activated.
pub(super) fn open_window(
    start: Start,
    bounds: Option<(i32, i32, i32, i32)>,
) -> Result<WindowId, String> {
    let w = with_shell(|s| {
        let like = s.win(s.focused_window().unwrap_or_default());
        let workspace = match &start {
            Start::Tabs(ids) => ids
                .first()
                .and_then(|id| s.entries.get(id))
                .map(|e| e.workspace),
            Start::Url(_) => None,
            // The shown tab's, which showing it switches to anyway.
            Start::Restored { plan, workspace } => plan
                .active
                .and_then(|a| plan.tabs.get(a))
                .map(|t| t.workspace)
                .or(*workspace),
        }
        .unwrap_or(like.active_workspace);
        let mut win = WindowState {
            active_workspace: workspace,
            ..WindowState::default()
        };
        win.dock.setting = like.dock.setting;
        win.dock.share_right = like.dock.share_right;
        win.dock.share_bottom = like.dock.share_bottom;
        let w = s.add_window_state(win);
        arrange(s, w);
        w
    });
    let mut delegate = MainWindowDelegate::new(w, start, bounds);
    if window_create_top_level(Some(&mut delegate)).is_none() {
        drop(with_shell(|s| s.windows.remove(&w)));
        return Err("CEF did not create the window".into());
    }
    Ok(w)
}

/// Where a window of `size` goes when tabs are let go at `point` on the screen (DIP):
/// the pointer lands over its sidebar, near the top, as if it still held the tab row.
/// The window stays inside `work` (see `fit_into`).
pub(super) fn torn_off_bounds(
    point: (i32, i32),
    size: (i32, i32),
    work: Option<(i32, i32, i32, i32)>,
) -> (i32, i32, i32, i32) {
    // About the middle of the first tab row of the sidebar.
    const GRAB: (i32, i32) = (60, 60);
    fit_into(
        (
            point.0.saturating_sub(GRAB.0),
            point.1.saturating_sub(GRAB.1),
            size.0,
            size.1,
        ),
        work,
    )
}

/// `bounds` (x, y, width, height in DIP) moved inside `work`, the work area of a
/// display, and made no larger than it; unchanged without a work area.
pub(super) fn fit_into(
    (mut x, mut y, mut width, mut height): (i32, i32, i32, i32),
    work: Option<(i32, i32, i32, i32)>,
) -> (i32, i32, i32, i32) {
    if let Some((wx, wy, ww, wh)) = work.filter(|&(_, _, ww, wh)| ww > 0 && wh > 0) {
        width = width.min(ww);
        height = height.min(wh);
        x = x.clamp(wx, wx.saturating_add(ww - width));
        y = y.clamp(wy, wy.saturating_add(wh - height));
    }
    (x, y, width, height)
}

/// `bounds` kept on the display nearest to their centre, or else the primary display: a
/// window restored on a screen that is gone or smaller comes back where it can be seen.
/// `None` when no display is known: the desktop places the window then.
pub(super) fn on_display(bounds: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (x, y, width, height) = bounds;
    let centre = (x.saturating_add(width / 2), y.saturating_add(height / 2));
    let work = work_area_near(centre).or_else(|| {
        let r = display_get_primary()?.work_area();
        Some((r.x, r.y, r.width, r.height))
    });
    restored_bounds(bounds, work)
}

/// A restored window's `bounds` (DIP) at least the minimum window size, then fitted into
/// `work`, the work area of a display (see `fit_into`): a display smaller than the
/// minimum wins over it. `None` without a usable work area.
pub(super) fn restored_bounds(
    (x, y, width, height): (i32, i32, i32, i32),
    work: Option<(i32, i32, i32, i32)>,
) -> Option<(i32, i32, i32, i32)> {
    let work = work.filter(|&(_, _, ww, wh)| ww > 0 && wh > 0)?;
    Some(fit_into(
        (
            x,
            y,
            width.max(MIN_WINDOW_SIZE.width),
            height.max(MIN_WINDOW_SIZE.height),
        ),
        Some(work),
    ))
}

/// The work area (DIP) of the display nearest to `point` on the screen.
fn work_area_near(point: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let display = display_get_nearest_point(
        Some(&Point {
            x: point.0,
            y: point.1,
        }),
        0,
    )?;
    let r = display.work_area();
    Some((r.x, r.y, r.width, r.height))
}

/// The window's size in DIP, for a window that should look like it.
pub(super) fn window_bounds(w: WindowId) -> Option<(i32, i32, i32, i32)> {
    let window = with_shell(|s| s.win(w).window.clone())?;
    let r = window.bounds();
    Some((r.x, r.y, r.width, r.height))
}

/// Moves tabs `ids` into window `to`, after its own tabs (pinned ones after its pinned
/// tabs), into `workspace` when given, and shows the first of them. A window left
/// without tabs closes. Tabs already in `to` stay where they are.
pub(super) fn move_tabs_to_window(
    to: WindowId,
    ids: &[TabId],
    workspace: Option<WorkspaceId>,
) -> Result<(), String> {
    if !with_shell(|s| s.windows.contains_key(&to)) {
        return Err(format!("no window {to}"));
    }
    let mut left: Vec<WindowId> = Vec::new();
    let mut moved: Vec<TabId> = Vec::new();
    // The tabs of the splits that ended, for the event about it.
    let mut split_closed: Vec<TabId> = Vec::new();
    // A group goes with its tabs when they all move together, in its own workspace
    // (see `spaces::whole_groups`).
    let whole: Vec<GroupId> = with_shell(|s| {
        let tabs: Vec<(TabId, Option<GroupId>)> =
            s.entries.iter().map(|(&t, e)| (t, e.group)).collect();
        spaces::whole_groups(ids, &tabs)
            .into_iter()
            .filter(|&g| {
                workspace.is_none_or(|to| s.spaces.group(g).is_some_and(|g| g.workspace == to))
            })
            .collect()
    });
    // The private groups made in `to` for the tabs of each private group that arrive.
    let mut arrived: HashMap<GroupId, GroupId> = HashMap::new();
    for &id in ids {
        let Some(from) = with_shell(|s| s.window_of_tab(id)) else {
            return Err(format!("no tab {id}"));
        };
        if from == to {
            continue;
        }
        // What the tab had open in its window goes: menus, its fullscreen, its DevTools
        // (their view is in that window's dock).
        dismiss_menu(from);
        if with_shell(|s| fullscreen_tab(s, from)) == Some(id) {
            leave_fullscreen(from);
        }
        close_devtools(id);
        let kept =
            with_shell(|s| s.entries.get(&id).and_then(|e| e.group)).filter(|g| whole.contains(g));
        let joins = match kept {
            Some(group) => Some(group),
            None => with_shell(|s| arrival_group(s, id, workspace, &mut arrived))
                .map_err(|e| format!("cannot move tab {id} to another window: {e}"))?,
        };
        let taken = with_shell(|s| {
            let was_active = s.win(from).tabs.active() == Some(id);
            let (old_workspace, pinned) = s.entries.get(&id).map(|e| (e.workspace, e.pinned))?;
            let split = s.split_tabs(from);
            let source = s.win_mut(from);
            if source.split == Some(id) || (was_active && source.split.is_some()) {
                source.split = None;
                split_closed.extend(split);
            }
            source.tabs.remove(id);
            source.selection.retain(|t| t != id);
            if was_active {
                source.find = None;
                source.status.clear();
            }
            // The next tab of the window comes from the same workspace while it has any.
            let mut next = s.win(from).tabs.active();
            if was_active {
                let same = workspace_tabs(s, from, old_workspace);
                if next.is_none_or(|n| !same.contains(&n))
                    && let Some(&first) = same.first()
                {
                    next = Some(first);
                }
            }
            // Pinned tabs stay first: a pinned tab lands before the first unpinned one. A
            // tab joining a group that arrived before it lands after that group's tabs.
            let before = match joins {
                Some(group) => after_group(s, to, group),
                None => pinned
                    .then(|| {
                        s.win(to)
                            .tabs
                            .ids()
                            .iter()
                            .copied()
                            .find(|t| s.entries.get(t).is_some_and(|e| !e.pinned))
                    })
                    .flatten(),
            };
            let target = s.win_mut(to);
            target.tabs.add(id);
            target.tabs.move_before(id, before);
            let entry = s.entries.get_mut(&id)?;
            // Groups are laid out per window; a tab arrives in none, unless its whole
            // group moves with it or it shares a private group's session (see
            // `arrival_group`).
            entry.group = joins;
            if let Some(workspace) = workspace {
                entry.workspace = workspace;
            }
            let view = entry.view.clone();
            let entries = &s.entries;
            s.spaces
                .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
            Some((
                view,
                s.win(from).content.clone(),
                s.win(to).content.clone(),
                s.win(to).content_layout.clone(),
                next.filter(|_| was_active),
            ))
        });
        let Some((view, from_content, to_content, to_layout, next)) = taken else {
            return Err(format!("no tab {id}"));
        };
        if let Some(view) = view {
            // The page moves with its frame, which is what the page area holds (see
            // `frame_page`).
            let mut in_area = page_in_area(&view);
            if let Some(content) = from_content {
                content.remove_child_view(Some(&mut in_area));
            }
            in_area.set_visible(0);
            View::from(&view).set_visible(0);
            if let (Some(content), Some(layout)) = (to_content, to_layout) {
                content.add_child_view(Some(&mut in_area));
                layout.set_flex_for_view(Some(&mut in_area), 1);
            }
        }
        if let Some(next) = next {
            activate(next, false);
        }
        if !left.contains(&from) {
            left.push(from);
        }
        moved.push(id);
    }
    if let Some(&first) = moved.first() {
        activate(first, true);
        with_shell(|s| s.win_mut(to).selection.set(&moved));
    }
    for w in left {
        let (empty, window) = with_shell(|s| (s.win(w).tabs.is_empty(), s.win(w).window.clone()));
        if empty && let Some(window) = window {
            // As closing its last tab does.
            window.close();
        } else {
            sync_divider(w);
            layout_pages(w);
        }
    }
    for &tab in &moved {
        if let Some((workspace, before, following)) = with_shell(|s| {
            let ids = s.win(to).tabs.ids();
            let at = ids.iter().position(|t| *t == tab)?;
            let before = ids.get(at + 1).copied();
            Some((
                s.entries.get(&tab)?.workspace,
                before,
                s.following(to, before),
            ))
        }) {
            let group = with_shell(|s| s.entries.get(&tab).and_then(|e| e.group));
            let about = plugins::events::About {
                split: None,
                following: Some(following),
            };
            emit_about(EventKind::TabMoved, about, || Event::TabMoved {
                tab,
                before,
                workspace,
                group,
            });
        }
    }
    if !split_closed.is_empty() {
        let split = split_closed;
        emit_about(
            EventKind::SplitClosed,
            plugins::events::About {
                split: Some(split),
                following: None,
            },
            || Event::SplitClosed {},
        );
    }
    push_state();
    Ok(())
}

/// The group tab `id` joins in the window it moves to: none, unless it is a tab of a
/// private group. Such a tab keeps the group's private session (its cookies and storage
/// live in it), so it arrives in a private group of that session, made for the first tab
/// of its group that arrives (`arrived` maps the old group to the new one), in the
/// workspace it moves to: a lone tab would look like a private tab of its own session.
fn arrival_group(
    s: &mut Shell,
    id: TabId,
    workspace: Option<WorkspaceId>,
    arrived: &mut HashMap<GroupId, GroupId>,
) -> Result<Option<GroupId>, String> {
    let entry = s.entries.get(&id).ok_or(format!("no tab {id}"))?;
    let (Some(old), Some(private)) = (entry.group, entry.session.private_id()) else {
        return Ok(None);
    };
    if s.spaces.group(old).and_then(|g| g.private) != Some(private) {
        return Ok(None);
    }
    if let Some(&group) = arrived.get(&old) {
        return Ok(Some(group));
    }
    let group = s.add_group(workspace.unwrap_or(entry.workspace), Some(private))?;
    arrived.insert(old, group);
    Ok(Some(group))
}

/// The tab of window `w` after the last tab of `group` in its list (`None`: the end).
fn after_group(s: &Shell, w: WindowId, group: GroupId) -> Option<TabId> {
    let ids = s.win(w).tabs.ids();
    let last = ids
        .iter()
        .rposition(|t| s.entries.get(t).is_some_and(|e| e.group == Some(group)))?;
    ids.get(last + 1).copied()
}

/// Moves tabs `ids` of window `w` (at most `tabs::MAX_STACK`), in that order, into a new
/// window (see `Command::MoveTabsToNewWindow`). A window keeps at least one tab of its
/// own: moving all of them would only move the window.
pub(super) fn tabs_to_new_window(
    w: WindowId,
    ids: Vec<TabId>,
    screen: Option<(i32, i32)>,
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
        if with_shell(|s| s.window_of_tab(id)) != Some(w) {
            return Err(format!(
                "cannot move tab {id} to a new window: it is not a tab of this window"
            ));
        }
        if !stack.contains(&id) {
            stack.push(id);
        }
    }
    if stack.is_empty() {
        return Err("no tabs to move to a new window".into());
    }
    if with_shell(|s| s.win(w).tabs.ids().iter().all(|t| stack.contains(t))) {
        return Err("cannot move every tab of a window to a new window".into());
    }
    let bounds = match (screen, window_bounds(w)) {
        (Some(point), Some((_, _, width, height))) => Some(torn_off_bounds(
            point,
            (width, height),
            work_area_near(point),
        )),
        _ => None,
    };
    open_window(Start::Tabs(stack), bounds).map(drop)
}

/// How long the tabs of a drag that ended can still be dropped on another window, in
/// ms: that window's page reports the drop on its own, in any order with the end the
/// dragging window reports.
const DRAG_CLAIM_MS: i64 = 1000;
/// How long tabs let go outside every window wait before a window opens for them, in
/// ms: a drop on another window's sidebar, reported late, takes them instead.
const TEAR_OFF_WAIT_MS: i64 = 200;

/// Window `w`'s sidebar started dragging tabs `ids`, or picked up more on the way: the
/// other windows' sidebars learn which tabs a drop of theirs would take.
pub(super) fn start_tab_drag(w: WindowId, ids: Vec<TabId>) -> Result<(), String> {
    if ids.is_empty() || ids.len() > tabs::MAX_STACK {
        return Err(format!(
            "cannot drag {} tabs: between 1 and {} can be",
            ids.len(),
            tabs::MAX_STACK
        ));
    }
    let mut stack: Vec<TabId> = Vec::with_capacity(ids.len());
    for id in ids {
        if with_shell(|s| s.window_of_tab(id)) != Some(w) {
            return Err(format!(
                "cannot drag tab {id}: it is not a tab of this window"
            ));
        }
        if !stack.contains(&id) {
            stack.push(id);
        }
    }
    let others = with_shell(|s| {
        s.last_tab_drag += 1;
        s.tab_drag = Some(TabDrag {
            from: w,
            ids: stack.clone(),
            serial: s.last_tab_drag,
        });
        s.window_ids()
            .into_iter()
            .filter(|&o| o != w)
            .collect::<Vec<_>>()
    });
    tell_foreign_drag(&others, Some(&stack));
    Ok(())
}

/// Window `w`'s sidebar ended its drag, let go at `screen` (DIP) outside every window
/// when given. Tabs let go outside open in a new window there, unless another window's
/// sidebar took them; otherwise the drag stays claimable for `DRAG_CLAIM_MS`.
pub(super) fn end_tab_drag(w: WindowId, screen: Option<(i32, i32)>) -> Result<(), String> {
    let found = with_shell(|s| {
        let drag = s.tab_drag.as_ref().filter(|d| d.from == w)?;
        Some((
            drag.serial,
            s.window_ids()
                .into_iter()
                .filter(|&o| o != w)
                .collect::<Vec<_>>(),
        ))
    });
    // Taken by another window already, or never registered (a drag within the window).
    let Some((serial, others)) = found else {
        return Ok(());
    };
    tell_foreign_drag(&others, None);
    match screen {
        Some((x, y)) => schedule(TearOffTask::new(serial, x, y), TEAR_OFF_WAIT_MS),
        None => schedule(DragExpiryTask::new(serial), DRAG_CLAIM_MS),
    }
    Ok(())
}

/// Takes tabs `ids` of another window into window `w`, in `workspace`, for a drop on
/// `w`'s sidebar: only the tabs of the drag in progress, which the drop then ends. On
/// error nothing moves.
pub(super) fn take_dragged_tabs(
    w: WindowId,
    ids: &[TabId],
    workspace: Option<WorkspaceId>,
) -> Result<(), String> {
    let taken = with_shell(|s| {
        let drag = s.tab_drag.as_ref()?;
        let theirs = drag.from != w
            && ids
                .iter()
                .all(|id| drag.ids.contains(id) && s.window_of_tab(*id) == Some(drag.from));
        if theirs { s.tab_drag.take() } else { None }
    });
    let Some(drag) = taken else {
        return Err(format!(
            "tabs {ids:?} are in another window, and no drag of theirs is in progress"
        ));
    };
    // The drag is over for every other window too.
    let others: Vec<WindowId> = with_shell(|s| {
        s.window_ids()
            .into_iter()
            .filter(|&o| o != drag.from)
            .collect()
    });
    tell_foreign_drag(&others, None);
    move_tabs_to_window(w, ids, workspace)
}

/// Sends the other windows' pages the tabs a drag carries, or `None` once it ended.
fn tell_foreign_drag(windows: &[WindowId], ids: Option<&[TabId]>) {
    let message = serde_json::json!({ "type": "foreign_drag", "ids": ids });
    for &w in windows {
        if with_shell(|s| s.win(w).subscriber.is_some()) {
            send_to_ui(w, &message);
        }
    }
}

wrap_task! {
    struct TearOffTask {
        serial: u64,
        x: i32,
        y: i32,
    }

    impl Task {
        fn execute(&self) {
            let serial = self.serial;
            let drag = with_shell(|s| {
                if s.tab_drag.as_ref().is_some_and(|d| d.serial == serial) {
                    s.tab_drag.take()
                } else {
                    None
                }
            });
            // Another window's sidebar took the tabs.
            let Some(drag) = drag else {
                return;
            };
            if let Err(e) = tabs_to_new_window(drag.from, drag.ids, Some((self.x, self.y))) {
                eprintln!("warning: cannot open a window for the dragged tabs: {e}");
            }
        }
    }
}

wrap_task! {
    struct DragExpiryTask {
        serial: u64,
    }

    impl Task {
        fn execute(&self) {
            let serial = self.serial;
            with_shell(|s| {
                if s.tab_drag.as_ref().is_some_and(|d| d.serial == serial) {
                    s.tab_drag = None;
                }
            });
        }
    }
}

/// The browsers of window `w` still open: its tabs' pages and their DevTools, the UI
/// page and the windows it opened (top bar, surface, dock parts), the split view's
/// divider.
fn window_browsers(s: &Shell, w: WindowId) -> Vec<Browser> {
    let win = s.win(w);
    let mut all: Vec<Browser> = win
        .tabs
        .ids()
        .iter()
        .filter_map(|id| s.entries.get(id))
        .flat_map(|e| [e.browser.clone(), e.devtools_browser.clone()])
        .flatten()
        .collect();
    all.extend(
        [
            &win.ui_browser,
            &win.divider_browser,
            &win.dock.header_browser,
            &win.dock.splitter_browser,
            &win.top_bar_browser,
            &win.surface_browser,
            &win.search_card_browser,
        ]
        .into_iter()
        .flatten()
        .cloned(),
    );
    all
}

/// Whether window `w` may close now, while other windows stay open. The first time it
/// is asked, its tabs and the browsers of its interface are closed and the window waits
/// for them (`WindowClosingTask` closes it again once they are gone, or after
/// `CLOSE_WAIT_MS`). Its tabs are not offered by "reopen closed tab".
pub(super) fn close_one_window(w: WindowId) -> bool {
    let first = with_shell(|s| {
        let win = s.win_mut(w);
        let first = win.closing_since.is_none();
        win.closing = true;
        win.closing_since.get_or_insert_with(Instant::now);
        first
    });
    let (browsers, waited) = with_shell(|s| {
        let waited = s
            .win(w)
            .closing_since
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(CLOSE_WAIT_MS));
        (window_browsers(s, w), waited)
    });
    if browsers.is_empty() || waited {
        if waited && !browsers.is_empty() {
            eprintln!(
                "warning: {} browser(s) of a closing window did not close in time; the window closes anyway",
                browsers.len()
            );
        }
        return true;
    }
    if first {
        dismiss_menu(w);
        // Tabs without a page have no browser to wait for.
        let asleep: Vec<TabId> = with_shell(|s| {
            s.win(w)
                .tabs
                .ids()
                .iter()
                .copied()
                .filter(|id| s.entries.get(id).is_some_and(|e| e.browser.is_none()))
                .collect()
        });
        for id in asleep {
            close_tab_unprompted(id);
        }
        for browser in browsers {
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
        }
        schedule(WindowClosingTask::new(w), CLOSE_POLL_MS);
    }
    false
}

wrap_task! {
    struct WindowClosingTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let (window, done) = with_shell(|s| {
                let waited = s
                    .win(w)
                    .closing_since
                    .is_some_and(|t| t.elapsed() >= Duration::from_millis(CLOSE_WAIT_MS));
                (s.win(w).window.clone(), window_browsers(s, w).is_empty() || waited)
            });
            let Some(window) = window else {
                return;
            };
            if done {
                window.close();
            } else {
                schedule(WindowClosingTask::new(w), CLOSE_POLL_MS);
            }
        }
    }
}

/// Window `w` is gone: its state goes with it (CEF objects are released now, while CEF
/// runs), and what it showed for the whole browser closes. Not for the last window,
/// whose state stays until the browser has shut down.
pub(super) fn window_destroyed(w: WindowId) {
    let gone = with_shell(|s| {
        if s.closing {
            return None;
        }
        passwords::window_gone(s, w);
        s.windows.remove(&w)
    });
    let Some(gone) = gone else {
        return;
    };
    forget_pushes(w);
    plugin_widgets::window_gone(w);
    drop(gone);
    push_state();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torn_off_window_puts_its_sidebar_under_the_pointer() {
        let work = Some((0, 0, 1400, 900));
        assert_eq!(
            torn_off_bounds((500, 300), (800, 500), work),
            (440, 240, 800, 500)
        );
    }

    #[test]
    fn a_torn_off_window_stays_on_the_display() {
        let work = Some((0, 0, 1400, 900));
        // Let go near the bottom right corner: the window moves back inside.
        assert_eq!(
            torn_off_bounds((1390, 880), (1280, 800), work),
            (120, 100, 1280, 800)
        );
        // Near the top left, past the grab offset.
        assert_eq!(torn_off_bounds((10, 5), (800, 500), work), (0, 0, 800, 500));
        // A second display to the right, with a panel at its top.
        let right = Some((1400, 40, 1920, 1040));
        assert_eq!(
            torn_off_bounds((1450, 50), (800, 500), right),
            (1400, 40, 800, 500)
        );
    }

    #[test]
    fn a_torn_off_window_larger_than_the_display_shrinks_to_it() {
        assert_eq!(
            torn_off_bounds((700, 400), (1600, 1000), Some((0, 0, 1400, 900))),
            (0, 0, 1400, 900)
        );
    }

    #[test]
    fn a_restored_window_is_never_smaller_than_the_minimum_nor_off_its_display() {
        let work = Some((0, 0, 1400, 900));
        // A session file may hold a 1 x 1 window far away: it comes back at the minimum
        // size, on the display.
        assert_eq!(
            restored_bounds((1_000_000, -1_000_000, 1, 1), work),
            Some((1400 - 468, 0, 468, 348))
        );
        assert_eq!(
            restored_bounds((100, 50, 1280, 800), work),
            Some((100, 50, 1280, 800))
        );
        // A display smaller than the minimum wins over it.
        assert_eq!(
            restored_bounds((0, 0, 1, 1), Some((10, 20, 400, 300))),
            Some((10, 20, 400, 300))
        );
        // Without a display, the desktop places it.
        assert_eq!(restored_bounds((5, 5, 800, 600), None), None);
        assert_eq!(restored_bounds((5, 5, 800, 600), Some((0, 0, 0, 0))), None);
    }

    #[test]
    fn without_a_display_the_window_goes_where_it_was_let_go() {
        assert_eq!(
            torn_off_bounds((30, 20), (800, 500), None),
            (-30, -40, 800, 500)
        );
        assert_eq!(
            torn_off_bounds((30, 20), (800, 500), Some((0, 0, 0, 0))),
            (-30, -40, 800, 500)
        );
    }
}
