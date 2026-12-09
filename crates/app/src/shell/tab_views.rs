//! Tabs' browser views: creating them (new tabs, and discarded tabs brought back), showing
//! the active one, and closing them.
//!
//! CEF creates a tab's browser when its view joins the window, so a tab is registered
//! before its view is attached and bound to its browser in `on_browser_created`. Closing
//! goes through the page's `beforeunload` first; the view is detached in a posted task,
//! because detaching it inside CEF's callback would close the whole window.

use super::*;

pub(super) const NEW_TAB_URL: &str = "about:blank";

/// Opens a blank tab (in the session `open` calls for, and in `group` if given) and
/// focuses the address bar, so the user can type where to go.
pub(super) fn new_blank_tab(w: WindowId, open: Open, group: Option<GroupId>) -> Result<(), String> {
    new_tab(w, NEW_TAB_URL, open, group).map(|()| focus_address_bar(w))
}

/// Opens a tab and activates it, in the session `open` calls for (see
/// `session::session_for`). In `group` it goes to the end of that group, in the group's
/// workspace; otherwise next to the active tab, or after the active tab's group so that
/// every group stays in one block.
pub(super) fn new_tab(
    w: WindowId,
    url: &str,
    open: Open,
    group: Option<GroupId>,
) -> Result<(), String> {
    open_tab(
        w,
        url,
        open,
        Place {
            group,
            ..Place::USUAL
        },
    )
}

/// Where `open_tab` puts a new tab, and whether it is shown.
#[derive(Debug, Clone, Copy)]
pub(super) struct Place {
    pub(super) group: Option<GroupId>,
    /// Its workspace; `None`: `group`'s, or else the one on screen.
    pub(super) workspace: Option<WorkspaceId>,
    /// `Some(before)`: just before tab `before` (`None`: the end of the list); `None`:
    /// the usual place (see `new_tab`).
    pub(super) before: Option<Option<TabId>>,
    /// The tab it was opened from as a link (see `TabEntry::opener`).
    pub(super) opener: Option<TabId>,
    /// Activate it; otherwise it opens in the background.
    pub(super) show: bool,
    /// Another program handed its address over (see `TabEntry::from_program`).
    pub(super) from_program: bool,
}

impl Place {
    const USUAL: Place = Place {
        group: None,
        workspace: None,
        before: None,
        opener: None,
        show: true,
        from_program: false,
    };
}

/// Opens a tab in the session `open` calls for, at `place` (see `new_tab` for the
/// usual place). A placement that would split a group or put the tab among the pinned
/// tabs is refused and nothing opens.
pub(super) fn open_tab(w: WindowId, url: &str, open: Open, place: Place) -> Result<(), String> {
    let (opened, closed) = register_tab(w, url, open, place);
    // A protected container opens once its keyring is unlocked; the tab opens then.
    if let Some(session::Closed::Locked { keyring, name }) = closed {
        let retry = url.to_string();
        let asked = passwords::unlock_then(
            w,
            &keyring,
            Box::new(move || {
                if let Err(e) = open_tab(w, &retry, open, place) {
                    eprintln!("error: {e}");
                }
            }),
        );
        if let Err(e) = &asked {
            // Shown to the user: a container that cannot be unlocked must not fail
            // silently.
            with_shell(|s| {
                s.notices.push(
                    Level::Error,
                    Topic::Containers,
                    format!("Cannot open a tab in \"{name}\": {e}."),
                )
            });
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
    tab_opened(id, workspace, url, place);
    Ok(())
}

/// Registers a tab in the session `open` calls for, at `place` (see `open_tab`), before
/// it has a view: its id and workspace, or why not, and the session that was closed
/// when that is why.
fn register_tab(
    w: WindowId,
    url: &str,
    open: Open,
    place: Place,
) -> (
    Result<(TabId, WorkspaceId), String>,
    Option<session::Closed>,
) {
    let Place { group, .. } = place;
    let mut closed = None;
    let opened = with_shell(|s| {
        let workspace = match (place.workspace, group) {
            (Some(workspace), _) => workspace,
            (None, Some(g)) => s.spaces.group(g).ok_or("no such group")?.workspace,
            (None, None) => s.win(w).active_workspace,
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
        entry.opener = place.opener;
        entry.from_program = place.from_program;
        if !place.show {
            entry.background_since = Some(Instant::now());
        }
        let beside = group.or_else(|| {
            let active = s.win(w).tabs.active()?;
            s.entries.get(&active).and_then(|e| e.group)
        });
        s.insert_tab(id, entry);
        s.win_mut(w).tabs.add(id);
        if let Some(before) = place.before {
            if before.is_some_and(|b| s.entries.get(&b).is_none_or(|e| e.workspace != workspace))
                || !s.win_mut(w).tabs.move_before(id, before)
                || !placement_holds(s, w, workspace)
            {
                s.win_mut(w).tabs.remove(id);
                s.entries.remove(&id);
                return Err(format!("cannot place it before {before:?}"));
            }
        } else if let Some(beside) = beside {
            let in_group = |t: &TabId| s.entries.get(t).is_some_and(|e| e.group == Some(beside));
            let members: Vec<TabId> = s
                .win(w)
                .tabs
                .ids()
                .iter()
                .copied()
                .filter(|t| *t != id && in_group(t))
                .collect();
            let before = spaces::group_end(s.win(w).tabs.ids(), &members);
            if !members.is_empty() && before != Some(id) {
                s.win_mut(w).tabs.move_before(id, before);
            }
        }
        Ok::<_, String>((id, workspace))
    });
    (opened, closed)
}

/// Reports tab `id`, which has its view now, and shows it if `place` says so.
fn tab_opened(id: TabId, workspace: WorkspaceId, url: &str, place: Place) {
    // Plugins may re-place a link's tab after the browser placed it. A private tab's
    // event, or its opener, reaches only plugins holding `tabs.private`, with the
    // fields of their other grants (`events::public_view`).
    emit(EventKind::TabCreated, || Event::TabCreated {
        tab: id,
        workspace,
        location: Location::of(url, ""),
        opener: place.opener,
    });
    if place.show {
        activate(id, true);
    } else {
        push_state();
    }
}

/// Whether window `w`'s list keeps its rules after a tab was placed in `workspace`:
/// pinned tabs first, and each group of the workspace in one block.
fn placement_holds(s: &Shell, w: WindowId, workspace: WorkspaceId) -> bool {
    let ids = s.win(w).tabs.ids();
    let pinned: Vec<bool> = ids
        .iter()
        .map(|t| s.entries.get(t).is_some_and(|e| e.pinned))
        .collect();
    let groups: Vec<Option<GroupId>> = workspace_tabs(s, w, workspace)
        .iter()
        .map(|t| s.entries.get(t).and_then(|e| e.group))
        .collect();
    tabs::pinned_first(&pinned) && spaces::groups_contiguous(&groups)
}

/// Opens `url`, a link that tab `opener` opened (its page asked for it, or it was
/// chosen in a menu of the tab or its page), in a new tab of the opener's session and
/// window, placed by the "Links opened from a tab" setting (see
/// `spaces::link_landing`): by default in the opener's group, or in a new group of the
/// two named after the opener's site. `show` activates the new tab; a link opened in
/// the background (middle click, Ctrl+click) leaves the opener on screen.
pub(super) fn link_tab(opener: TabId, url: &str, show: bool) -> Result<(), String> {
    let (w, session, place, formed) = link_place(opener, show)?;
    let opened = open_tab(w, url, Open::FromOpener(session), place);
    link_settled(opener, formed, opened.is_ok());
    opened
}

/// Where a link of tab `opener` goes (see `link_tab`): its window, its session, its
/// place, and the group formed for the two when the setting asks for one.
fn link_place(
    opener: TabId,
    show: bool,
) -> Result<(WindowId, Session, Place, Option<GroupId>), String> {
    let plan = with_shell(|s| {
        let w = s.window_of_tab(opener)?;
        let entry = s.entries.get(&opener)?;
        let (session, workspace) = (entry.session, entry.workspace);
        let listed: Vec<spaces::Listed> = workspace_tabs(s, w, workspace)
            .into_iter()
            .filter_map(|tab| {
                let e = s.entries.get(&tab)?;
                Some(spaces::Listed {
                    tab,
                    group: e.group,
                    pinned: e.pinned,
                    opener: e.opener,
                })
            })
            .collect();
        let room = s.spaces.groups().len() < spaces::MAX_GROUPS;
        let landing = spaces::link_landing(s.link_tabs, opener, &listed, room);
        if !room && s.link_tabs == LinkTabs::InGroup && entry.group.is_none() && !entry.pinned {
            eprintln!(
                "warning: a link opens next to its tab, not in a group: there are already {} groups",
                spaces::MAX_GROUPS
            );
        }
        Some((w, session, workspace, landing))
    });
    let (w, session, workspace, landing) =
        plan.ok_or_else(|| format!("cannot open a link from tab {opener}: the tab is gone"))?;
    let (group, before, formed) = match landing {
        LinkLanding::Place { group, before } => (group, before, None),
        LinkLanding::NewGroup { before } => {
            let group = with_shell(|s| {
                new_group(s, w, opener)?;
                s.entries
                    .get(&opener)
                    .and_then(|e| e.group)
                    .ok_or_else(|| format!("tab {opener} is in no group after grouping it"))
            })
            .map_err(|e| format!("cannot group a link with tab {opener}: {e}"))?;
            (Some(group), before, Some(group))
        }
    };
    let place = Place {
        group,
        workspace: Some(workspace),
        before: Some(before),
        opener: Some(opener),
        show,
        from_program: false,
    };
    Ok((w, session, place, formed))
}

/// Settles the group `formed` for a link of tab `opener` (see `link_place`): reported
/// when the link's tab `opened`, undone otherwise.
fn link_settled(opener: TabId, formed: Option<GroupId>, opened: bool) {
    let Some(group) = formed else {
        return;
    };
    if opened {
        report_new_group(opener);
    } else {
        // The opener goes back to no group, as it was.
        with_shell(|s| {
            if let Some(entry) = s.entries.get_mut(&opener) {
                entry.group = None;
            }
            if let Err(e) = s.spaces.remove_group(group) {
                eprintln!("warning: cannot remove the group a link did not join: {e}");
            }
        });
        push_state();
    }
}

/// The tab a page's pop-up becomes, registered before CEF creates its browser and
/// waiting for its view (see `popup_windows::popup_delegate`).
#[derive(Clone)]
pub(super) struct PopupTab {
    pub(super) id: TabId,
    workspace: WorkspaceId,
    opener: TabId,
    place: Place,
    formed: Option<GroupId>,
    url: String,
}

/// Registers the tab that a pop-up of tab `opener`'s page to `url` becomes, placed as a
/// link of it (`link_place`) and shown unless `show` is false. Chromium makes the
/// pop-up, so its first request is the page's own; its view comes from CEF afterwards
/// (`adopt_popup_tab`).
pub(super) fn register_popup_tab(opener: TabId, url: &str, show: bool) -> Result<PopupTab, String> {
    let (w, session, place, formed) = link_place(opener, show)?;
    match register_tab(w, url, Open::FromOpener(session), place).0 {
        Ok((id, workspace)) => Ok(PopupTab {
            id,
            workspace,
            opener,
            place,
            formed,
            url: url.to_string(),
        }),
        Err(e) => {
            link_settled(opener, formed, false);
            Err(e)
        }
    }
}

/// Puts the view CEF made for pop-up tab `tab` in the page area, hidden, as
/// `create_view` does for other tabs; the tab is reported and shown from a task, since
/// CEF is handing the view over while this runs. A view that cannot be placed has its
/// browser closed and its tab removed.
pub(super) fn adopt_popup_tab(view: &BrowserView, tab: PopupTab) {
    let id = tab.id;
    let placed = (|| {
        let w = with_shell(|s| s.window_of_tab(id)).ok_or("its tab is gone")?;
        let (content, layout) =
            with_shell(|s| (s.win(w).content.clone(), s.win(w).content_layout.clone()));
        let (Some(content), Some(layout)) = (content, layout) else {
            return Err("the window is not ready".to_string());
        };
        with_shell(|s| {
            if let Some(entry) = s.entries.get_mut(&id) {
                entry.view = Some(view.clone());
                entry.loading = true;
            }
        });
        frame_page(&content, &layout, view)
    })();
    if let Err(e) = &placed {
        eprintln!("error: cannot show a pop-up as a tab: {e}");
        if let Some(host) = view.browser().and_then(|b| b.host()) {
            host.close_browser(1);
        }
    }
    let mut task = PopupTabTask::new(Arc::new(Mutex::new(Some((tab, placed.is_ok())))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post showing a pop-up's tab to the UI thread");
    }
}

/// Removes pop-up tab `tab`, which will get no view, and undoes the group formed for it.
pub(super) fn abandon_popup_tab(tab: PopupTab) {
    remove_tab(tab.id);
    push_state();
    link_settled(tab.opener, tab.formed, false);
}

wrap_task! {
    struct PopupTabTask {
        tab: Arc<Mutex<Option<(PopupTab, bool)>>>,
    }

    impl Task {
        fn execute(&self) {
            // A poisoned lock still holds the tab: taking it out cannot leave it
            // half-written.
            let Some((tab, placed)) = self.tab.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                return;
            };
            if placed {
                tab_opened(tab.id, tab.workspace, &tab.url, tab.place);
                link_settled(tab.opener, tab.formed, true);
            } else {
                abandon_popup_tab(tab);
            }
        }
    }
}

/// Creates the browser view for a tab (new or discarded) and attaches it, hidden.
fn create_view(id: TabId, url: &str) -> Result<(), String> {
    let (content, layout, session) = with_shell(|s| {
        let w = s.window_of_tab(id).unwrap_or_default();
        (
            s.win(w).content.clone(),
            s.win(w).content_layout.clone(),
            s.entries.get(&id).map(|e| e.session),
        )
    });
    let (Some(content), Some(layout)) = (content, layout) else {
        return Err("the window is not ready".to_string());
    };
    let session = session.ok_or_else(|| format!("no tab {id}"))?;
    // A tab of another session must never fall back to the default context.
    let mut context = match session_context(session)? {
        SessionContext::Global => None,
        SessionContext::Ready(context) => Some(context),
        SessionContext::Preparing => {
            // Created by `context_ready`.
            with_shell(|s| {
                if let Some(entry) = s.entries.get_mut(&id) {
                    entry.awaiting = Some(url.to_string());
                    entry.loading = true;
                }
            });
            return Ok(());
        }
    };
    let scope = with_shell(|s| s.containers.plugin_scope(session));
    let mut client = TabClient::new(shield::plugin_lists::Reach::of_tab(scope), session);
    let mut delegate = TabViewDelegate::new(id);
    // A blank tab shows the new tab page. It is a data: URL, which `on_address_change`
    // never records, so the tab keeps `about:blank` as its address and the bar stays empty.
    let load = if url == NEW_TAB_URL {
        // Plugins' pieces only in the profile's own session: a private tab or a
        // container shows nothing plugins drew.
        let from_plugins = (session == Session::Default)
            .then(|| plugin_widgets::new_tab_from_plugins(Instant::now()));
        let drawn = from_plugins.as_ref().and_then(|p| match p.page.as_ref() {
            Some((name, plugins::newtab::Page::Drawn(body))) => Some(with_shell(|s| {
                error_page::plugin_new_tab(name, body, &look_of(s))
            })),
            _ => None,
        });
        // The browser's own page (ADR 0071) asks for what it shows once it runs.
        let html = match drawn {
            Some(html) => html,
            None => landing_document()?,
        };
        data_url(&html)
    } else {
        url.to_string()
    };
    // The scriptlet index, so the tab's renderers run a site's scriptlets before its
    // first script (see `shield::inject`).
    let mut extra = inject::extra_info();
    let view = browser_view_create(
        Some(&mut client),
        Some(&CefString::from(load.as_str())),
        Some(&BrowserSettings::default()),
        extra.as_mut(),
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
    frame_page(&content, &layout, &view)
}

/// The id CEF Views gives a page's frame, to tell it from the page area's other children.
const PAGE_FRAME_ID: i32 = 0x5046;

/// Puts the hidden page `view` in a frame `PAGE_EDGE` wide in the page edge's colour,
/// and the frame in the page area: the frame keeps the page apart from the window around
/// it even where the page's own background has the window's colour. The corner masks
/// round the frame with the page (see `corners`).
fn frame_page(content: &Panel, layout: &BoxLayout, view: &BrowserView) -> Result<(), String> {
    let frame =
        panel_create(Some(&mut PageFrameDelegate::new())).ok_or("cannot create a page frame")?;
    let frame_layout = frame
        .set_to_box_layout(Some(&frame_layout(PAGE_EDGE)))
        .ok_or("cannot set a page frame's layout")?;
    let mut frame_view = View::from(&frame);
    frame_view.set_id(PAGE_FRAME_ID);
    frame_view.set_background_color(page_edge());
    frame_view.set_visible(0);
    let mut as_view = View::from(view);
    as_view.set_visible(0);
    frame.add_child_view(Some(&mut as_view));
    frame_layout.set_flex_for_view(Some(&mut as_view), 1);
    content.add_child_view(Some(&mut frame_view));
    layout.set_flex_for_view(Some(&mut frame_view), 1);
    Ok(())
}

/// The layout of a page's frame: the page inside an edge `edge` DIP wide.
fn frame_layout(edge: i32) -> BoxLayoutSettings {
    BoxLayoutSettings {
        horizontal: 1,
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: Insets {
            top: edge,
            left: edge,
            bottom: edge,
            right: edge,
        },
        ..Default::default()
    }
}

/// Gives page `view`'s frame an edge `edge` DIP wide: `PAGE_EDGE`, or 0 while the page
/// has the whole window (see `fullscreen`). A box layout's insets are fixed when it is
/// made, so a new one replaces it. Does nothing for a page without a frame.
pub(super) fn set_frame_edge(view: &BrowserView, edge: i32) {
    let mut page = View::from(view);
    let Some(frame) = page_frame(&page).and_then(|f| f.as_panel()) else {
        return;
    };
    match frame.set_to_box_layout(Some(&frame_layout(edge))) {
        Some(layout) => layout.set_flex_for_view(Some(&mut page), 1),
        None => eprintln!("error: cannot set a page frame's layout; its edge stays as it was"),
    }
}

/// The frame page `view` sits in, if it is in one (pages made for sealing site data are
/// never shown and have none).
pub(super) fn page_frame(view: &View) -> Option<View> {
    view.parent_view().filter(|p| p.id() == PAGE_FRAME_ID)
}

/// What stands for page `view` in the page area: its frame, or the page itself.
pub(super) fn page_in_area(view: &BrowserView) -> View {
    let view = View::from(view);
    page_frame(&view).unwrap_or(view)
}

/// The frames of every tab's page.
pub(super) fn page_frames() -> Vec<View> {
    let views: Vec<BrowserView> =
        with_shell(|s| s.entries.values().filter_map(|e| e.view.clone()).collect());
    views
        .iter()
        .filter_map(|v| page_frame(&View::from(v)))
        .collect()
}

wrap_panel_delegate! {
    struct PageFrameDelegate {}

    impl ViewDelegate {
        // The page area shares its width by flex weight (`layout_pages`), which only
        // hands out the room left after each child's preferred width. A frame's own
        // layout would prefer its page's current width, leaving no room to share; one
        // DIP (a zero side means "use the default") keeps the split ratio in charge.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(page_edge());
            }
        }
    }

    impl PanelDelegate {}
}

/// The request context of `session` for a browser that is about to be created: `None`
/// for the default session (CEF's global context), else the session's own, once it is
/// ready. Fails while the session's context is still being prepared (see
/// [`session_context`]).
pub(super) fn request_context(session: Session) -> Result<Option<RequestContext>, String> {
    match session_context(session)? {
        SessionContext::Global => Ok(None),
        SessionContext::Ready(context) => Ok(Some(context)),
        SessionContext::Preparing => Err("the tab's session is still being opened".into()),
    }
}

/// What [`session_context`] found.
pub(super) enum SessionContext {
    /// The default session: CEF's global context.
    Global,
    Ready(RequestContext),
    /// The context is being prepared; tabs of the session wait for [`context_ready`].
    Preparing,
}

/// How long a session's context may take to be ready before the user is told, in ms.
const CONTEXT_DEADLINE_MS: i64 = 10_000;

/// Where the context of `session` keeps its data: the directory of a plain container or
/// of a protected one at level `Passwords` (which keeps only its logins sealed), or
/// `None` (memory only) for private sessions and protected containers at levels
/// `Cookies` and `Everything`, whose cookies and storage must not reach the disk
/// unencrypted (what they keep is sealed apart, see `passwords::sealed`).
pub(super) fn cache_path_of(s: &Shell, session: Session) -> Option<std::path::PathBuf> {
    match session {
        Session::Container { id } => s
            .containers
            .get(id)
            .filter(|c| !c.protection().is_some_and(session::Protection::memory_only))
            .map(|_| session::container_dir(&s.data_dir, id)),
        Session::Default | Session::Private { .. } => None,
    }
}

/// The context of `session`, created on first use and kept in `Shell::contexts` while
/// the session has tabs. CEF initializes a context asynchronously (a browser created
/// before fails), so a new one is [`SessionContext::Preparing`] until
/// [`context_ready`] has checked it and applied the privacy preferences.
pub(super) fn session_context(session: Session) -> Result<SessionContext, String> {
    if session == Session::Default {
        return Ok(SessionContext::Global);
    }
    let gate = with_shell(|s| match session {
        Session::Container { id } => s.containers.unlock(id, &passwords::unlocked_keyrings(s)),
        _ => Ok(()),
    });
    // The gate applies to every browser of a container, also when a tab is recreated:
    // a locked keyring is asked for, and the tab is opened again by the user.
    match gate {
        Ok(()) => {}
        Err(session::Closed::Locked { keyring, name }) => {
            let w = with_shell(|s| s.focused_window()).unwrap_or_default();
            if let Err(e) = passwords::unlock_then(w, &keyring, Box::new(|| {})) {
                eprintln!("error: {e}");
            }
            return Err(format!(
                "the container \"{name}\" is locked; unlock its keyring and open the tab again"
            ));
        }
        Err(e) => return Err(e.to_string()),
    }
    let (ready, started, cache_path, seed) = with_shell(|s| {
        let ready = s
            .ready
            .contains(&session)
            .then(|| s.contexts.get(&session).cloned())
            .flatten();
        let started = s.preparing.contains(&session) || s.contexts.contains_key(&session);
        let cache_path = cache_path_of(s, session);
        let seed = crate::security::privacy::first_run_preferences(
            &crate::security::privacy::context_preferences(&s.privacy, session),
        );
        (ready, started, cache_path, seed)
    });
    if let Some(context) = ready {
        return Ok(SessionContext::Ready(context));
    }
    if started {
        return Ok(SessionContext::Preparing);
    }
    with_shell(|s| s.preparing.insert(session));
    // A sealed container's cookies are read from its sealed state while CEF prepares
    // the context; its tabs wait for both (see `passwords::sealed`).
    if let Session::Container { id } = session
        && with_shell(|s| passwords::is_sealed(s, id))
        && let Err(e) = passwords::begin_restore(id)
    {
        context_failed(session, &format!("its saved state cannot be read: {e}"));
        return Err(format!("cannot open the container: {e}"));
    }
    match cache_path {
        // A new profile directory starts with the privacy preferences: some services
        // read theirs once, when the profile is created, before `set_preference` can
        // reach them (see `privacy::first_run_preferences`). Written off the UI thread.
        Some(dir) => {
            let spawned = std::thread::Builder::new()
                .name("seed-profile".into())
                .spawn(move || {
                    if let Err(e) = crate::seed_preferences(&dir, &seed) {
                        eprintln!(
                            "warning: {e}; Chromium starts the profile with its own defaults"
                        );
                    }
                    let mut task = CreateContextTask::new(session);
                    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                        eprintln!("error: cannot post the creation of a session's context");
                    }
                });
            if let Err(e) = spawned {
                context_failed(
                    session,
                    &format!("cannot start preparing its directory: {e}"),
                );
                return Err(format!("cannot open the session: {e}"));
            }
        }
        None => create_context(session),
    }
    Ok(SessionContext::Preparing)
}

/// Creates the context of `session`; [`context_ready`] runs once CEF initialized it.
fn create_context(session: Session) {
    let Some(cache_path) = with_shell(|s| {
        s.preparing
            .contains(&session)
            .then(|| cache_path_of(s, session))
    }) else {
        // The session ended (its tabs closed, the container was deleted) meanwhile.
        return;
    };
    // An empty `cache_path` makes CEF keep the context's cookies, storage and cache in
    // memory only (`cef_request_context_settings_t`, "incognito mode"); every context
    // created this way is a separate one. A container's path is a direct child of the
    // profile root, as CEF requires, and CEF creates the directory.
    let settings = RequestContextSettings {
        cache_path: cache_path
            .map(|p| CefString::from(p.to_string_lossy().as_ref()))
            .unwrap_or_default(),
        ..Default::default()
    };
    let mut handler = ContextHandler::new(session);
    match request_context_create_context(Some(&settings), Some(&mut handler)) {
        Some(context) => {
            with_shell(|s| {
                s.contexts.insert(session, context);
                // A new context counts its downloads from 1 again (a container
                // reopened after a lock).
                s.download_ids.forget(session);
            });
            schedule(ContextDeadlineTask::new(session), CONTEXT_DEADLINE_MS);
        }
        None => context_failed(session, "CEF did not create its request context"),
    }
}

/// The context of `session` is initialized: checks that CEF uses the directory it was
/// given, applies the privacy preferences before any browser uses it, and creates the
/// browsers of the tabs that waited.
fn context_ready(session: Session) {
    let (context, expected, choices) = with_shell(|s| {
        (
            s.contexts.get(&session).cloned(),
            cache_path_of(s, session),
            s.privacy,
        )
    });
    // Released before it was ready.
    let Some(context) = context else {
        return;
    };
    let actual = CefString::from(&context.cache_path()).to_string();
    if let Err(e) = session::cache_path_matches(expected.as_deref(), &actual) {
        context_failed(session, &e);
        return;
    }
    // GPC, cookies and the rest apply from the first request.
    apply_privacy(&context, session, &choices);
    apply_chromium(&context);
    if let Err(e) = apply_caret_browsing(&context) {
        eprintln!("warning: caret browsing in a new session: {e}");
    }
    apply_site_permissions(&context, session);
    watch_zoom(&context, session);
    // A sealed container's tabs wait until its cookies are set again.
    if let Session::Container { id } = session
        && with_shell(|s| passwords::is_sealed(s, id))
    {
        passwords::restore_context_ready(id);
        return;
    }
    open_waiting(session);
}

/// The context of `session` can take browsers: the tabs that waited for it get theirs.
pub(super) fn open_waiting(session: Session) {
    let (waiting, shown) = with_shell(|s| {
        s.preparing.remove(&session);
        s.ready.insert(session);
        let waiting: Vec<(TabId, String)> = s
            .entries
            .iter_mut()
            .filter(|(_, e)| e.session == session)
            .filter_map(|(&id, e)| e.awaiting.take().map(|url| (id, url)))
            .collect();
        (waiting, s.shown_tabs())
    });
    let mut show = Vec::new();
    for (id, url) in waiting {
        if let Err(e) = create_view(id, &url) {
            eprintln!("error: {e}");
            remove_tab(id);
            continue;
        }
        if shown.contains(&id) {
            show.extend(with_shell(|s| s.window_of_tab(id)));
        }
    }
    // Its view was created hidden: show its window's active tab (or split page) again.
    show.dedup();
    for w in show {
        if let Some(active) = active_tab(w) {
            activate(active, true);
        }
    }
    sites_context_ready(session);
}

/// The context of `session` cannot be used: its waiting tabs close and the user is told
/// why. A tab of another session never falls back to the default context.
pub(super) fn context_failed(session: Session, why: &str) {
    eprintln!("error: cannot open the storage of {session:?}: {why}");
    if let Session::Container { id } = session {
        passwords::forget_sealed(id);
    }
    let (context, waiting) = with_shell(|s| {
        s.preparing.remove(&session);
        s.ready.remove(&session);
        let waiting: Vec<TabId> = s
            .entries
            .iter()
            .filter(|(_, e)| e.session == session && e.awaiting.is_some())
            .map(|(&id, _)| id)
            .collect();
        let name = match session {
            Session::Container { id } => s
                .containers
                .get(id)
                .map_or_else(|| "a container".to_string(), |c| format!("\"{}\"", c.name)),
            _ => "a private tab".to_string(),
        };
        s.notices.push(Level::Error, Topic::Containers, format!(
            "Cannot open the tabs of {name}: its cookies and site data could not be opened ({why})."
        ));
        s.zoom_watches.remove(&session);
        s.sponsorblock.session_ended(session);
        (s.contexts.remove(&session), waiting)
    });
    drop(context);
    for id in waiting {
        remove_tab(id);
    }
    push_state();
}

wrap_request_context_handler! {
    struct ContextHandler {
        session: Session,
    }

    impl RequestContextHandler {
        // Called on the UI thread, possibly from inside `request_context_create_context`:
        // the work is posted, so the context is in `Shell::contexts` by then.
        fn on_request_context_initialized(&self, _request_context: Option<&mut RequestContext>) {
            let mut task = ContextReadyTask::new(self.session);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post that a session's context is ready; its tabs stay blank");
            }
        }
    }
}

wrap_task! {
    struct ContextReadyTask {
        session: Session,
    }

    impl Task {
        fn execute(&self) {
            context_ready(self.session);
        }
    }
}

wrap_task! {
    struct CreateContextTask {
        session: Session,
    }

    impl Task {
        fn execute(&self) {
            create_context(self.session);
        }
    }
}

wrap_task! {
    struct ContextDeadlineTask {
        session: Session,
    }

    impl Task {
        fn execute(&self) {
            let late = with_shell(|s| {
                s.preparing.contains(&self.session) && s.contexts.contains_key(&self.session)
            });
            if late {
                // The tabs keep waiting: CEF may still finish, and then they open.
                eprintln!(
                    "error: the request context of {:?} is not ready after {CONTEXT_DEADLINE_MS} ms",
                    self.session
                );
                with_shell(|s| {
                    s.notices.push(Level::Info, Topic::Containers,
                        "A container or private tab is still waiting for its cookies and site data to open."
                            ,
                    );
                });
                push_state();
            }
        }
    }
}

/// A tab's renderer ended without the browser asking (a crash, the kernel's out-of-memory
/// killer). A shown tab gets the crash page at once; a background one when it is next
/// shown, so tabs that shared a killed renderer do not each start a new renderer at the
/// same moment. A tab the governor discards is not crashed.
pub(super) fn renderer_ended(tab: TabId, status: TerminationStatus, code: i32) {
    let crashed = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        if entry.discarding || entry.discarded_in_place {
            return None;
        }
        entry.crashed = true;
        // Nothing is left to freeze or to wake.
        entry.frozen = false;
        Some(())
    });
    if crashed.is_none() {
        return;
    }
    let status = sys::cef_termination_status_t::from(status);
    eprintln!("warning: the renderer of tab {tab} ended ({status:?}, exit code {code})");
    if is_shown_tab(tab) {
        // Not from inside CEF's callback: loading a page starts a new renderer.
        let mut task = ShowCrashedTask::new(tab);
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the crash page of tab {tab}; it shows a dead page");
        }
    }
    push_state();
}

wrap_task! {
    struct ShowCrashedTask {
        tab: TabId,
    }

    impl Task {
        fn execute(&self) {
            show_if_crashed(self.tab);
        }
    }
}

/// Shows the crash page in `tab` if its renderer ended since its page last loaded (see
/// `renderer_ended`). The tab keeps its address, so Reload loads it again.
fn show_if_crashed(tab: TabId) {
    let found = with_shell(|s| {
        let look = look_of(s);
        let entry = s.entries.get_mut(&tab)?;
        std::mem::take(&mut entry.crashed).then(|| (entry.browser.clone(), entry.url.clone(), look))
    });
    let Some((browser, url, look)) = found else {
        return;
    };
    match browser.and_then(|b| b.main_frame()) {
        Some(frame) => {
            let page = data_url(&error_page::crashed(&url, &look));
            frame.load_url(Some(&CefString::from(page.as_str())));
        }
        None => eprintln!("error: tab {tab} has no page to show its crash page in"),
    }
}

/// Brings a tab back to life without activating it: recreates or reloads a discarded tab
/// and resumes a frozen one. Used for the tab shown in split view.
pub(super) fn wake(id: TabId) {
    wake_in_background(id, true);
}

/// Like `wake`, for a tab the user marked "keep active": it stays in the background, so
/// its background time is kept and counts again once the mark is removed.
pub(super) fn wake_kept(id: TabId) {
    wake_in_background(id, false);
}

/// `wake`, resetting the tab's background time when it is `shown`.
fn wake_in_background(id: TabId, shown: bool) {
    let found = with_shell(|s| {
        let entry = s.entries.get_mut(&id)?;
        if shown {
            entry.background_since = None;
        }
        let resume = entry.frozen.then(|| entry.browser.clone()).flatten();
        entry.frozen = false;
        let reload = std::mem::take(&mut entry.discarded_in_place)
            .then(|| entry.browser.clone())
            .flatten();
        Some((entry.discarded().then(|| entry.url.clone()), resume, reload))
    });
    let Some((recreate, resume, reload)) = found else {
        return;
    };
    revive(id, recreate, resume, reload);
    if shown {
        show_if_crashed(id);
    }
}

/// Recreates a discarded tab's view from `recreate` (its address), reloads the page of a
/// tab discarded in place in its `reload` browser or resumes a frozen tab's `resume`
/// browser, and reports that the tab woke.
fn revive(id: TabId, recreate: Option<String>, resume: Option<Browser>, reload: Option<Browser>) {
    let woke = recreate.is_some() || resume.is_some() || reload.is_some();
    if let Some(url) = recreate
        && let Err(e) = create_view(id, &url)
    {
        eprintln!("error: {e}");
    }
    // Showing the view would reload the page too (Chromium reloads a discarded page when
    // it becomes visible); a tab woken in the background stays hidden, so the load is
    // asked for in every case.
    if let Some(browser) = reload
        && contents::load_if_discarded(browser.identifier()).is_none()
    {
        eprintln!("error: cannot reload the discarded page of tab {id}");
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
    let Some(w) = with_shell(|s| s.window_of_tab(id)) else {
        return;
    };
    dismiss_menu(w);
    if with_shell(|s| fullscreen_tab(s, w)).is_some_and(|t| t != id) {
        leave_fullscreen(w);
    }
    let now = Instant::now();
    let mut changes = (None, None, None);
    let mut searched = None;
    let mut status_cleared = false;
    let found = with_shell(|s| {
        let previous = s.win(w).tabs.active();
        let (previous_workspace, previous_split) = (s.win(w).active_workspace, s.win(w).split);
        if !s.win_mut(w).tabs.activate(id) {
            return None;
        }
        s.win_mut(w).selection.activated(id);
        // Search results and the hovered link belonged to the previous tab.
        if previous != Some(id) {
            s.win_mut(w).find = None;
            status_cleared = !s.win(w).status.is_empty();
            s.win_mut(w).status.clear();
            searched = s.win_mut(w).searching.take();
        }
        // Activating the other half of a split swaps the halves; any other tab ends it.
        if s.win(w).split == Some(id) {
            s.win_mut(w).split = previous.filter(|&p| p != id);
        } else if previous != Some(id) {
            s.win_mut(w).split = None;
        }
        if let Some(workspace) = s.entries.get(&id).map(|e| e.workspace) {
            s.win_mut(w).active_workspace = workspace;
        }
        changes = (
            (previous != Some(id)).then_some(id),
            (s.win(w).active_workspace != previous_workspace).then_some(s.win(w).active_workspace),
            // The tabs of the split that ended, for the event about it.
            previous_split
                .filter(|_| s.win(w).split.is_none())
                .map(|split| previous.into_iter().chain([split]).collect::<Vec<_>>()),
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
        let reload = std::mem::take(&mut entry.discarded_in_place)
            .then(|| entry.browser.clone())
            .flatten();
        Some((entry.discarded().then(|| entry.url.clone()), resume, reload))
    });
    let Some((recreate, resume, reload)) = found else {
        return;
    };
    // Search's skeleton belongs to the tab it covers.
    search_skin::tab_shown(w);
    revive(id, recreate, resume, reload);
    show_if_crashed(id);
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
    if let Some(split) = split_closed {
        emit_about(
            EventKind::SplitClosed,
            plugins::events::About {
                split: Some(split),
                following: None,
            },
            || Event::SplitClosed {},
        );
    }

    let (views, focused, content, window, title) = with_shell(|s| {
        // This window's pages only: the other windows show theirs.
        let mine = s.win(w).tabs.ids();
        let views: Vec<(BrowserView, bool)> = s
            .entries
            .iter()
            .filter(|(tab, _)| mine.contains(tab))
            .filter_map(|(&tab, e)| {
                e.view
                    .clone()
                    .map(|v| (v, tab == id || s.win(w).split == Some(tab)))
            })
            .collect();
        let title = s
            .entries
            .get(&id)
            .map(|e| e.title.clone())
            .unwrap_or_default();
        // The page asked for, not the other page of split view.
        let focused = s.entries.get(&id).and_then(|e| e.view.clone());
        (
            views,
            focused,
            s.win(w).content.clone(),
            s.win(w).window.clone(),
            title,
        )
    });
    // A page that has the keyboard focus and is hidden passes it on to the next view
    // that can take it, the top bar's popup, whose first button Chromium then focuses
    // as if reached with Tab, ring and all. The page shown takes it first instead,
    // even when the caller did not ask for the focus (a plugin opening a tab in the
    // background, a tab moved to another window).
    let hidden_focus = views
        .iter()
        .any(|(view, visible)| !*visible && View::from(view).has_focus() == 1);
    let set_visible = |view: &BrowserView, visible: bool| {
        View::from(view).set_visible(i32::from(visible));
        if let Some(frame) = page_frame(&View::from(view)) {
            frame.set_visible(i32::from(visible));
        }
    };
    for (view, _) in views.iter().filter(|(_, visible)| *visible) {
        set_visible(view, true);
    }
    if let Some(view) = focused.filter(|_| focus || hidden_focus) {
        View::from(&view).request_focus();
    }
    for (view, _) in views.iter().filter(|(_, visible)| !*visible) {
        set_visible(view, false);
    }
    if content.is_some() {
        sync_divider(w);
        sync_dock(w, false);
        layout_pages(w);
    }
    if window.is_some() {
        set_window_title(w, &title);
    }
    push_state();
    if status_cleared {
        send_status(w);
    }
}

/// Closes a tab. A live tab's browser runs `beforeunload` first, then CEF calls
/// `do_close`, where the view is detached (see `detach_tab`). A discarded tab has no
/// browser and is removed directly.
pub(super) fn close_tab(w: WindowId, id: Option<TabId>) {
    close(w, id, false);
}

/// Closes tab `id`, in whichever window it is (see `close_tab`).
pub(super) fn close_tab_id(id: TabId) {
    if let Some(w) = with_shell(|s| s.window_of_tab(id)) {
        close(w, Some(id), false);
    }
}

/// Closes a tab at once, without running its page's `beforeunload` handler.
pub(super) fn close_tab_unprompted(id: TabId) {
    if let Some(w) = with_shell(|s| s.window_of_tab(id)) {
        close(w, Some(id), true);
    }
}

/// Closes tab `id` (the active tab if `None`); with `force`, without asking its page.
/// `w` is the window whose active tab `None` means.
fn close(w: WindowId, id: Option<TabId>, force: bool) {
    let w = id
        .and_then(|id| with_shell(|s| s.window_of_tab(id)))
        .unwrap_or(w);
    dismiss_menu(w);
    if let Some(id) = id.or_else(|| with_shell(|s| s.win(w).tabs.active())) {
        passwords::tab_closed(id);
    }
    let target = with_shell(|s| {
        let id = id.or(s.win(w).tabs.active())?;
        let entry = s.entries.get(&id)?;
        Some((id, entry.browser.clone()))
    });
    match target {
        Some((_, Some(browser))) => {
            if let Some(host) = browser.host() {
                host.close_browser(i32::from(force));
            }
        }
        Some((id, None)) => remove_tab(id),
        None => {}
    }
}

/// Detaches a closing tab's view, which destroys its browser. In CEF Views, detaching
/// the view is what closes a browser without closing the whole window. A discarded tab
/// keeps its entry; a closed tab is removed.
fn detach_tab(browser_id: i32) {
    let found = with_shell(|s| {
        let w = s
            .entries
            .iter()
            .find(|(_, e)| {
                e.browser
                    .as_ref()
                    .is_some_and(|b| b.identifier() == browser_id)
            })
            .and_then(|(&id, _)| s.window_of_tab(id))?;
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
            entry.last_audible = None;
            entry.lock_probe = None;
            entry.loading = false;
            entry.browser = None;
            entry.view.take()
        } else {
            entry.view.clone()
        };
        Some((id, discarding, view, s.win(w).content.clone()))
    });
    let Some((id, discarding, view, content)) = found else {
        return;
    };
    if let (Some(content), Some(view)) = (content, view) {
        content.remove_child_view(Some(&mut page_in_area(&view)));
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
fn remove_tab(id: TabId) {
    let Some(w) = with_shell(|s| s.window_of_tab(id)) else {
        return;
    };
    if with_shell(|s| fullscreen_tab(s, w)) == Some(id) {
        leave_fullscreen(w);
    }
    // Questions from the closing tab are declined; its warnings go with it.
    drop_prompts(|p| p.tab == id);
    drop_warnings(id);
    forget_webauthn_of(id);
    with_shell(|s| s.pressure.remove(&id));
    let removed = with_shell(|s| {
        let entry = s.entries.remove(&id)?;
        if !s.closing && !s.win(w).closing && records_history(s, entry.session) {
            tabs::remember_closed(&mut s.closed, &entry.url, entry.session);
        }
        // The last tab of a private session: release its context, which discards the
        // session's data once CEF has destroyed the tab's browser.
        let ends = session::ends_with(entry.session, s.entries.values().map(|e| e.session));
        let ended = ends.then(|| s.contexts.remove(&entry.session)).flatten();
        if ends {
            s.ready.remove(&entry.session);
            s.preparing.remove(&entry.session);
            s.zoom_watches.remove(&entry.session);
            // What the session's sites were allowed ends with it.
            s.permission_answers.retain(|a| a.session != entry.session);
            s.visit_answers
                .retain(|(session, _, _)| *session != entry.session);
            s.site_permissions.forget_session(entry.session);
            s.sponsorblock.session_ended(entry.session);
        }
        if s.win(w).split == Some(id) {
            s.win_mut(w).split = None;
        }
        let was_active = s.win(w).tabs.active() == Some(id);
        s.win_mut(w).tabs.remove(id);
        let entries = &s.entries;
        s.spaces
            .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
        // The next tab comes from the same workspace while it has any left.
        let mut next = s.win(w).tabs.active();
        if was_active {
            let same = workspace_tabs(s, w, entry.workspace);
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
            s.win(w).content.clone(),
            next,
            s.win(w).tabs.is_empty(),
            s.closing || s.win(w).closing,
            s.win(w).window.clone(),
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
    // What Chromium was told for a visit of a site no tab shows any more is forgotten.
    release_visit_answers();
    if let (Some(content), Some(view)) = (content, view) {
        content.remove_child_view(Some(&mut page_in_area(&view)));
    }
    // Its DevTools close with it; their view leaves the dock once their browser closes
    // (`detach_devtools`), as a tab's does.
    drop(bridge);
    if let Some(devtools) = devtools {
        // Listed first: CEF may ask `do_close` before `close_browser` returns, and
        // their window is found from this list once their tab is gone.
        let host = devtools_browser.as_ref().and_then(|b| b.host());
        with_shell(|s| s.win_mut(w).dock.closing.push((devtools_browser, devtools)));
        if let Some(host) = host {
            host.close_browser(1);
        }
    }
    if closing {
        // The window is closing and every tab with a page is closing with it. Showing
        // the next tab would give a discarded or restored one a new browser view, whose
        // focus request then ran during CEF's shutdown on a widget already gone and
        // crashed the browser (SIGSEGV in `CefBrowserViewImpl::RequestFocusSync`).
    } else if empty {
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

pub(super) fn focus_active_tab(w: WindowId) {
    let view = with_shell(|s| {
        let id = s.win(w).tabs.active()?;
        s.entries.get(&id).and_then(|e| e.view.clone())
    });
    if let Some(view) = view {
        View::from(&view).request_focus();
    }
}

wrap_task! {
    pub(super) struct DetachTabTask {
        browser_id: i32,
    }

    impl Task {
        fn execute(&self) {
            detach_tab(self.browser_id);
        }
    }
}
