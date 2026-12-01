//! Tab views: creating, activating, moving and closing tabs, workspaces and groups.

use super::*;

/// Opens a tab and activates it, in the session `open` calls for (see
/// `session::session_for`). In `group` it goes to the end of that group, in the group's
/// workspace; otherwise next to the active tab, or after the active tab's group so that
/// every group stays in one block.
pub(super) fn new_tab(url: &str, open: Open, group: Option<GroupId>) -> Result<(), String> {
    let mut closed = None;
    let opened = with_shell(|s| {
        let workspace = match group {
            Some(g) => s.spaces.group(g).ok_or("no such group")?.workspace,
            None => s.active_workspace,
        };
        let mut last = s.last_private;
        let session = session::session_for(open, s.spaces.container_of(workspace), || {
            last += 1;
            last
        });
        if let Session::Container { id } = session
            && let Err(e) = s.containers.unlock(id, &passwords::unlocked_keyrings(s))
        {
            let text = e.to_string();
            closed = Some(e);
            return Err(text);
        }
        s.spaces.check_placement(workspace, group, false, session)?;
        s.last_private = last;
        s.next_id += 1;
        let id = s.next_id;
        let mut entry = TabEntry::new(url, session);
        entry.workspace = workspace;
        entry.group = group;
        let beside = group.or_else(|| {
            let active = s.tabs.active()?;
            s.entries.get(&active).and_then(|e| e.group)
        });
        s.entries.insert(id, entry);
        s.tabs.add(id);
        if let Some(beside) = beside {
            let in_group = |t: &TabId| s.entries.get(t).is_some_and(|e| e.group == Some(beside));
            let members: Vec<TabId> = s
                .tabs
                .ids()
                .iter()
                .copied()
                .filter(|t| *t != id && in_group(t))
                .collect();
            let before = spaces::group_end(s.tabs.ids(), &members);
            if !members.is_empty() && before != Some(id) {
                s.tabs.move_before(id, before);
            }
        }
        Ok::<_, String>((id, workspace))
    });
    // A protected container opens once its keyring is unlocked; the tab opens then.
    if let Some(session::Closed::Locked { keyring, name }) = closed {
        let retry = url.to_string();
        let asked = passwords::unlock_then(
            &keyring,
            Box::new(move || {
                if let Err(e) = new_tab(&retry, open, group) {
                    eprintln!("error: {e}");
                }
            }),
        );
        if let Err(e) = &asked {
            // Shown to the user: a container that cannot be unlocked must not fail
            // silently.
            with_shell(|s| s.notice = Some(format!("Cannot open a tab in \"{name}\": {e}.")));
            push_state();
        }
        return asked;
    }
    let (id, workspace) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            push_state();
            return Err(format!("cannot open a tab for {url}: {e}"));
        }
    };
    if let Err(e) = create_view(id, url) {
        remove_tab(id);
        return Err(e);
    }
    let private = is_private_tab(id);
    emit(EventKind::TabCreated, || Event::TabCreated {
        tab: id,
        workspace,
        location: Location::of_tab(url, "", private),
    });
    activate(id, true);
    Ok(())
}

/// The new tab page's background photo (`assets/new-tab-braies.jpg`, CC0) as a `data:`
/// URL, encoded once. `None`, with a warning, if CEF cannot encode it: the page then
/// keeps its plain colour.
pub(super) fn new_tab_photo() -> Option<&'static str> {
    static PHOTO: OnceLock<Option<String>> = OnceLock::new();
    PHOTO
        .get_or_init(|| {
            let bytes = include_bytes!("../../assets/new-tab-braies.jpg");
            let encoded = CefString::from(&base64_encode(Some(bytes))).to_string();
            if encoded.is_empty() {
                eprintln!("warning: cannot encode the new tab page's photo; it shows without one");
                return None;
            }
            Some(format!("data:image/jpeg;base64,{encoded}"))
        })
        .as_deref()
}

/// Creates the browser view for a tab (new or discarded) and attaches it, hidden.
pub(super) fn create_view(id: TabId, url: &str) -> Result<(), String> {
    let (content, layout, session) = with_shell(|s| {
        (
            s.content.clone(),
            s.content_layout.clone(),
            s.entries.get(&id).map(|e| e.session),
        )
    });
    let (Some(content), Some(layout)) = (content, layout) else {
        return Err("the window is not ready".to_string());
    };
    let session = session.ok_or_else(|| format!("no tab {id}"))?;
    // A tab of another session must never fall back to the default context.
    let mut context = request_context(session)?;
    let mut client = TabClient::new();
    let mut delegate = TabViewDelegate::new(id);
    // A blank tab shows the new tab page. It is a data: URL, which `on_address_change`
    // never records, so the tab keeps `about:blank` as its address and the bar stays empty.
    let load = if url == NEW_TAB_URL {
        let html = with_shell(|s| {
            let engine = default_engine(s);
            let template = Template::parse(engine.search_url)
                .map_err(|e| format!("cannot show the new tab page: the search URL {e}"))?;
            // Only the profile's own session lists recent sites: a private tab or a
            // container must not show what was browsed elsewhere.
            let (marks, pinned, sites) = if session == Session::Default {
                let pinned: Vec<error_page::Pinned> = s
                    .tabs
                    .ids()
                    .iter()
                    .filter_map(|t| s.entries.get(t))
                    .filter(|e| {
                        e.pinned
                            && e.session == Session::Default
                            && e.workspace == s.active_workspace
                    })
                    .map(|e| error_page::Pinned {
                        title: &e.title,
                        url: &e.url,
                        favicon: e.favicon.as_deref(),
                    })
                    .collect();
                // History keeps no favicons: a recent site shows the one of an open
                // tab of the profile's session on the same host, if any.
                let favicon_of = |url: &str| {
                    let host = history::host_of(url);
                    s.entries
                        .values()
                        .filter(|e| {
                            e.session == Session::Default && history::host_of(&e.url) == host
                        })
                        .find_map(|e| e.favicon.as_deref())
                };
                let recent = history::recent_sites(&s.history, NEW_TAB_SITES)
                    .into_iter()
                    .map(|v| error_page::Pinned {
                        title: &v.title,
                        url: &v.url,
                        favicon: favicon_of(&v.url),
                    })
                    .collect();
                let marks = s
                    .bookmarks
                    .iter()
                    .take(NEW_TAB_SITES)
                    .map(|b| error_page::Pinned {
                        title: &b.title,
                        url: &b.url,
                        favicon: favicon_of(&b.url),
                    })
                    .collect();
                (marks, pinned, recent)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            Ok::<_, String>(error_page::new_tab(
                template,
                engine.name,
                &marks,
                &pinned,
                &sites,
                error_page::NewTabStats {
                    blocked: s
                        .entries
                        .values()
                        .filter_map(|e| e.browser.as_ref())
                        .map(|b| shield::blocked(b.identifier()))
                        .sum(),
                    asleep: s
                        .entries
                        .values()
                        .filter(|e| e.frozen || e.discarded())
                        .count(),
                    tabs: s.entries.len(),
                },
                new_tab_photo(),
                LIGHT_THEME.load(Ordering::Relaxed),
            ))
        })?;
        data_url(&html)
    } else {
        url.to_string()
    };
    let view = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(load.as_str())),
        Some(&BrowserSettings::default()),
        None,
        context.as_mut(),
        Some(&mut delegate),
    )
    .ok_or_else(|| format!("cannot create a tab for {url}"))?;

    // Register the view before it joins the window: CEF creates the browser (and
    // calls `on_browser_created`) once the view is attached.
    with_shell(|s| {
        if let Some(entry) = s.entries.get_mut(&id) {
            entry.view = Some(view.clone());
            entry.loading = true;
        }
    });
    let mut as_view = View::from(&view);
    as_view.set_visible(0);
    content.add_child_view(Some(&mut as_view));
    layout.set_flex_for_view(Some(&mut as_view), 1);
    Ok(())
}

/// The request context of `session`: `None` for the default session (CEF's global
/// context), else the session's own, created on first use and kept in `Shell::contexts`
/// while the session has tabs.
pub(super) fn request_context(session: Session) -> Result<Option<RequestContext>, String> {
    if session == Session::Default {
        return Ok(None);
    }
    let (existing, cache_path) = with_shell(|s| {
        let cache_path = match session {
            Session::Container { id } => s
                .containers
                .unlock(id, &passwords::unlocked_keyrings(s))
                .map(|()| Some(session::container_dir(&s.data_dir, id))),
            _ => Ok(None),
        };
        (s.contexts.get(&session).cloned(), cache_path)
    });
    // The gate applies to every browser of a container, also when a tab is recreated:
    // a locked keyring is asked for, and the tab is opened again by the user.
    let cache_path = match cache_path {
        Ok(path) => path,
        Err(session::Closed::Locked { keyring, name }) => {
            if let Err(e) = passwords::unlock_then(&keyring, Box::new(|| {})) {
                eprintln!("error: {e}");
            }
            return Err(format!(
                "the container \"{name}\" is locked; unlock its keyring and open the tab again"
            ));
        }
        Err(e) => return Err(e.to_string()),
    };
    if let Some(context) = existing {
        return Ok(Some(context));
    }
    // An empty `cache_path` makes CEF keep the context's cookies, storage and cache in
    // memory only (`cef_request_context_settings_t`, "incognito mode"); every context
    // created this way is a separate one. A container's path is inside the profile root,
    // as CEF requires, and CEF creates the directory.
    let settings = RequestContextSettings {
        cache_path: cache_path
            .map(|p| CefString::from(p.to_string_lossy().as_ref()))
            .unwrap_or_default(),
        ..Default::default()
    };
    let context = request_context_create_context(Some(&settings), None)
        .ok_or_else(|| format!("cannot create the request context of {session:?}"))?;
    with_shell(|s| s.contexts.insert(session, context.clone()));
    Ok(Some(context))
}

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
    let removed = with_shell(|s| {
        s.containers.remove(id)?;
        // Recorded before the settings are saved, so the data goes at the next start
        // and only because the user deleted the container.
        if !s.deleted_containers.contains(&id) {
            s.deleted_containers.push(id);
        }
        s.spaces.forget_container(id);
        let tabs: Vec<TabId> = s
            .tabs
            .ids()
            .iter()
            .copied()
            .filter(|t| s.entries.get(t).is_some_and(|e| e.session == session))
            .collect();
        Ok::<_, String>((tabs, s.contexts.remove(&session)))
    });
    match removed {
        Ok((tabs, context)) => {
            drop(context);
            for tab in tabs {
                close_tab(Some(tab));
            }
            containers_changed(Ok(()))
        }
        Err(e) => Err(format!("cannot delete container {id}: {e}")),
    }
}

/// Shows the first tab of `workspace`, or a new tab when it has none, so the window
/// never shows nothing. `focus` gives the page the keyboard focus (see `Command::Activate`).
pub(super) fn show_workspace(workspace: WorkspaceId, focus: bool) -> Result<(), String> {
    match with_shell(|s| workspace_tabs(s, workspace).first().copied()) {
        Some(tab) => {
            activate(tab, focus);
            Ok(())
        }
        None => new_tab(NEW_TAB_URL, Open::Normal, None),
    }
}

/// Places tab `id` (see `Command::MoveTab`). Returns whether the active tab left the
/// workspace on screen. On error nothing changes.
pub(super) fn move_tab(
    s: &mut Shell,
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
    let previous = s.tabs.clone();
    if !s.tabs.move_before(id, before) {
        return Err(format!("cannot place it before {before:?}"));
    }
    if let Some(entry) = s.entries.get_mut(&id) {
        entry.workspace = to;
        entry.group = group;
    }
    let pinned_ok = tabs::pinned_first(
        &s.tabs
            .ids()
            .iter()
            .map(|t| s.entries.get(t).is_some_and(|e| e.pinned))
            .collect::<Vec<_>>(),
    );
    let blocks_ok = [from, to].iter().all(|&w| {
        spaces::groups_contiguous(
            &workspace_tabs(s, w)
                .iter()
                .map(|t| s.entries.get(t).and_then(|e| e.group))
                .collect::<Vec<_>>(),
        )
    });
    if !pinned_ok || !blocks_ok {
        s.tabs = previous;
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
    if to != from && s.split == Some(id) {
        s.split = None;
    }
    Ok(to != s.active_workspace && s.tabs.active() == Some(id))
}

/// Moves group `id` with its tabs (see `Command::MoveGroup` and `spaces::move_group`).
/// Returns whether the active tab left the workspace on screen. On error nothing changes.
pub(super) fn move_group(
    s: &mut Shell,
    id: GroupId,
    before: Option<TabId>,
    workspace: Option<WorkspaceId>,
) -> Result<bool, String> {
    let placed = s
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
    if !s.tabs.reorder(moved.iter().map(|p| p.tab).collect()) {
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
    if to != from && s.split.is_some_and(|t| in_group(s, t)) {
        s.split = None;
    }
    Ok(to != Some(s.active_workspace) && s.tabs.active().is_some_and(|t| in_group(s, t)))
}

/// Puts `tab` in a new group of its own. A tab taken from the middle of another group is
/// first moved after that group, so both groups stay in one block.
pub(super) fn new_group(s: &mut Shell, tab: TabId) -> Result<(), String> {
    let entry = s.entries.get(&tab).ok_or("no such tab")?;
    if entry.pinned {
        return Err("pinned tabs cannot be in a group".to_string());
    }
    let (workspace, old_group) = (entry.workspace, entry.group);
    // A group made from a private tab is a private group of that tab's session.
    let group = s.spaces.add_group(workspace, entry.session.private_id())?;
    if let Some(old) = old_group {
        let members: Vec<TabId> = s
            .tabs
            .ids()
            .iter()
            .copied()
            .filter(|t| *t != tab && s.entries.get(t).is_some_and(|e| e.group == Some(old)))
            .collect();
        let before = spaces::group_end(s.tabs.ids(), &members);
        if before != Some(tab) {
            s.tabs.move_before(tab, before);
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
pub(super) fn workspace_tabs(s: &Shell, workspace: u32) -> Vec<TabId> {
    s.tabs
        .ids()
        .iter()
        .copied()
        .filter(|id| s.entries.get(id).is_some_and(|e| e.workspace == workspace))
        .collect()
}

/// Brings a tab back to life without activating it: recreates a discarded tab and
/// resumes a frozen one. Used for the tab shown in split view.
pub(super) fn wake(id: TabId) {
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&id)?;
        entry.background_since = None;
        let resume = entry.frozen.then(|| entry.browser.clone()).flatten();
        entry.frozen = false;
        Some((entry.discarded().then(|| entry.url.clone()), resume))
    });
    let Some((recreate, resume)) = found else {
        return;
    };
    revive(id, recreate, resume);
}

/// Recreates a discarded tab's view from `recreate` (its address) or resumes a frozen
/// tab's `resume` browser, and reports that the tab woke.
pub(super) fn revive(id: TabId, recreate: Option<String>, resume: Option<Browser>) {
    let woke = recreate.is_some() || resume.is_some();
    if let Some(url) = recreate
        && let Err(e) = create_view(id, &url)
    {
        eprintln!("error: {e}");
    }
    if let Some(browser) = resume {
        set_lifecycle_state(&browser, "active");
    }
    if woke {
        emit(EventKind::TabWoke, || Event::TabWoke { tab: id });
    }
}

/// Shows the given tab, hides the others and focuses its content. A discarded tab is
/// recreated; a frozen tab is resumed.
pub(super) fn activate(id: TabId, focus: bool) {
    dismiss_menu();
    let now = Instant::now();
    let mut changes = (None, None, false);
    let mut searched = None;
    let found = with_shell(|s| {
        let previous = s.tabs.active();
        let (previous_workspace, previous_split) = (s.active_workspace, s.split);
        if !s.tabs.activate(id) {
            return None;
        }
        // Search results and the hovered link belonged to the previous tab.
        if previous != Some(id) {
            s.find = None;
            s.status.clear();
            searched = s.searching.take();
        }
        // Activating the other half of a split swaps the halves; any other tab ends it.
        if s.split == Some(id) {
            s.split = previous.filter(|&p| p != id);
        } else if previous != Some(id) {
            s.split = None;
        }
        if let Some(workspace) = s.entries.get(&id).map(|e| e.workspace) {
            s.active_workspace = workspace;
        }
        changes = (
            (previous != Some(id)).then_some(id),
            (s.active_workspace != previous_workspace).then_some(s.active_workspace),
            previous_split.is_some() && s.split.is_none(),
        );
        if let Some(prev) = previous.filter(|&p| p != id)
            && let Some(entry) = s.entries.get_mut(&prev)
        {
            entry.background_since = Some(now);
        }
        let entry = s.entries.get_mut(&id)?;
        entry.background_since = None;
        let resume = entry.frozen.then(|| entry.browser.clone()).flatten();
        entry.frozen = false;
        Some((entry.discarded().then(|| entry.url.clone()), resume))
    });
    let Some((recreate, resume)) = found else {
        return;
    };
    revive(id, recreate, resume);
    let (activated, workspace, split_closed) = changes;
    if let Some(tab) = searched {
        emit(EventKind::FindEnded, || Event::FindEnded { tab });
    }
    if let Some(tab) = activated {
        emit(EventKind::TabActivated, || Event::TabActivated { tab });
    }
    if let Some(workspace) = workspace {
        emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
            workspace,
        });
    }
    if split_closed {
        emit(EventKind::SplitClosed, || Event::SplitClosed {});
    }

    let (views, content, window, title) = with_shell(|s| {
        let views: Vec<(BrowserView, bool)> = s
            .entries
            .iter()
            .filter_map(|(&tab, e)| {
                e.view
                    .clone()
                    .map(|v| (v, tab == id || s.split == Some(tab)))
            })
            .collect();
        let title = s
            .entries
            .get(&id)
            .map(|e| e.title.clone())
            .unwrap_or_default();
        (views, s.content.clone(), s.window.clone(), title)
    });
    for (view, visible) in &views {
        View::from(view).set_visible(i32::from(*visible));
    }
    if content.is_some() {
        sync_divider();
        sync_dock(false);
        layout_pages();
    }
    if let Some((view, _)) = views.iter().find(|(_, visible)| *visible).filter(|_| focus) {
        View::from(view).request_focus();
    }
    if window.is_some() {
        set_window_title(&title);
    }
    push_state();
}

pub(super) fn window_title(page_title: &str) -> String {
    if page_title.is_empty() {
        "Browser".to_string()
    } else {
        page_title.to_string()
    }
}

pub(super) fn set_window_title(page_title: &str) {
    if let Some(window) = with_shell(|s| s.window.clone()) {
        window.set_title(Some(&CefString::from(window_title(page_title).as_str())));
    }
}

/// Closes a tab. A live tab's browser runs `beforeunload` first, then CEF calls
/// `do_close`, where the view is detached (see `detach_tab`). A discarded tab has no
/// browser and is removed directly.
pub(super) fn close_tab(id: Option<TabId>) {
    dismiss_menu();
    if let Some(id) = id.or_else(|| with_shell(|s| s.tabs.active())) {
        passwords::tab_closed(id);
    }
    let target = with_shell(|s| {
        let id = id.or(s.tabs.active())?;
        let entry = s.entries.get(&id)?;
        Some((id, entry.browser.clone()))
    });
    match target {
        Some((_, Some(browser))) => {
            if let Some(host) = browser.host() {
                host.close_browser(0);
            }
        }
        Some((id, None)) => remove_tab(id),
        None => {}
    }
}

/// Detaches a closing tab's view, which destroys its browser. In CEF Views, detaching
/// the view is what closes a browser without closing the whole window. A discarded tab
/// keeps its entry; a closed tab is removed.
pub(super) fn detach_tab(browser_id: i32) {
    let found = with_shell(|s| {
        let (&id, entry) = s.entries.iter_mut().find(|(_, e)| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        })?;
        let discarding = entry.discarding;
        let view = if discarding {
            entry.discarding = false;
            entry.frozen = false;
            entry.user_input = false;
            entry.played_audio = false;
            entry.loading = false;
            entry.browser = None;
            entry.view.take()
        } else {
            entry.view.clone()
        };
        Some((id, discarding, view, s.content.clone()))
    });
    let Some((id, discarding, view, content)) = found else {
        return;
    };
    if let (Some(content), Some(view)) = (content, view) {
        content.remove_child_view(Some(&mut View::from(&view)));
    }
    if discarding {
        // Their page is gone: its DevTools close too.
        close_devtools(id);
        push_state();
    } else {
        remove_tab(id);
    }
}

/// Removes a tab entry and selects the next tab; closes the window after the last tab.
pub(super) fn remove_tab(id: TabId) {
    // Questions from the closing tab are declined.
    drop_prompts(|p| p.tab == id);
    let removed = with_shell(|s| {
        let entry = s.entries.remove(&id)?;
        if !s.closing && entry.session.records_history() {
            tabs::remember_closed(&mut s.closed, &entry.url, entry.session);
        }
        // The last tab of a private session: release its context, which discards the
        // session's data once CEF has destroyed the tab's browser.
        let ends = session::ends_with(entry.session, s.entries.values().map(|e| e.session));
        let ended = ends.then(|| s.contexts.remove(&entry.session)).flatten();
        if ends {
            // What the session's sites were allowed ends with it.
            s.permission_answers.retain(|a| a.session != entry.session);
        }
        if s.split == Some(id) {
            s.split = None;
        }
        let was_active = s.tabs.active() == Some(id);
        s.tabs.remove(id);
        let entries = &s.entries;
        s.spaces
            .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
        // The next tab comes from the same workspace while it has any left.
        let mut next = s.tabs.active();
        if was_active {
            let same = workspace_tabs(s, entry.workspace);
            if next.is_none_or(|n| !same.contains(&n))
                && let Some(&first) = same.first()
            {
                next = Some(first);
            }
        }
        Some((
            entry.view,
            entry.devtools,
            entry.devtools_browser,
            entry.bridge.map(Bridge::stop),
            s.content.clone(),
            next,
            s.tabs.is_empty(),
            s.closing,
            s.window.clone(),
            ended,
        ))
    });
    let Some((
        view,
        devtools,
        devtools_browser,
        bridge,
        content,
        next,
        empty,
        closing,
        window,
        ended,
    )) = removed
    else {
        return;
    };
    // Released outside the shell borrow: CEF objects may call back when they go.
    drop(ended);
    emit(EventKind::TabClosed, || Event::TabClosed { tab: id });
    if let (Some(content), Some(view)) = (content, view) {
        content.remove_child_view(Some(&mut View::from(&view)));
    }
    // Its DevTools close with it; their view leaves the dock once their browser closes
    // (`detach_devtools`), as a tab's does.
    drop(bridge);
    if let Some(devtools) = devtools {
        if let Some(host) = devtools_browser.as_ref().and_then(|b| b.host()) {
            host.close_browser(1);
        }
        with_shell(|s| s.dock.closing.push((devtools_browser, devtools)));
    }
    if empty && !closing {
        // Closing the last tab closes the window, as in other browsers.
        if let Some(window) = window {
            window.close();
        }
    } else if let Some(next) = next {
        activate(next, true);
    } else {
        push_state();
    }
}
