//! Context menus: what they offer and what their entries do.

use super::*;

/// The menu on screen, or the last one shown: choices are matched against it by
/// `token`, so a choice can arrive after the menu reported that it closed.
pub(super) struct OpenMenu {
    pub(super) token: u32,
    pub(super) target: MenuSubject,
    pub(super) built: Built,
    /// Still on screen.
    pub(super) open: bool,
    /// Shown by CEF as a native menu, because the surface is not available, rather
    /// than drawn by the UI page on the surface.
    pub(super) native: bool,
    /// Where it opened, in window coordinates (DIP).
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) opener: Opener,
    /// The first context, so tests can tell which menu is open.
    pub(super) context: &'static str,
    /// It belongs to a text field, which keeps the keyboard focus.
    pub(super) keep_focus: bool,
}

/// What a menu was opened for.
#[derive(Clone)]
pub(super) enum MenuSubject {
    /// Something in the interface: the UI page's document, or the top bar's.
    Ui {
        target: MenuTarget,
        top_bar: bool,
    },
    Page(Box<PageMenu>),
    Divider,
}

/// What a page menu needs after CEF's parameters are gone: CEF's context menu
/// parameters are valid only during the callback.
#[derive(Clone)]
pub(super) struct PageMenu {
    pub(super) browser: Browser,
    pub(super) frame: Option<Frame>,
    pub(super) link: String,
    /// The image, video or audio address.
    pub(super) source: String,
    pub(super) selection: String,
    pub(super) misspelled: String,
    pub(super) page_url: String,
    /// Where the pointer was, in the page (for "Inspect").
    pub(super) point: Point,
}

/// The open menu as the UI page sees it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiMenu<'a> {
    pub(super) token: u32,
    pub(super) items: &'a [MenuItem],
    pub(super) x: i32,
    pub(super) y: i32,
    /// Shown as a native menu (the surface is not available): the UI page draws
    /// nothing, but can mark the target.
    pub(super) native: bool,
    /// The menu belongs to a text field, which keeps the keyboard focus.
    pub(super) keep_focus: bool,
    pub(super) target: Option<&'a MenuTarget>,
    pub(super) context: &'static str,
}

/// An action the UI page carries out itself: inline renaming, animated closing, its
/// own settings items.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPerform<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"perform\""))]
    pub(super) kind: &'static str,
    pub(super) action: &'static str,
    pub(super) target: Option<&'a MenuTarget>,
    pub(super) value: Option<&'a str>,
}

/// Text for the UI page to put on the clipboard (CEF has no clipboard API).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiCopy<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"copy\""))]
    pub(super) kind: &'static str,
    pub(super) text: &'a str,
}

pub(super) fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Longest selection shown in a menu label, in characters.
pub(super) const MENU_SELECTION_CHARS: usize = 32;

/// The containers a menu offers new tabs and links in.
pub(super) fn container_choices(s: &Shell) -> Vec<ContainerChoice> {
    s.containers
        .list()
        .iter()
        .map(|c| ContainerChoice {
            id: c.id,
            name: c.name.clone(),
            color: c.color,
            locked: s
                .containers
                .unlock(c.id, &passwords::unlocked_keyrings(s))
                .is_err(),
        })
        .collect()
}

/// Facts and lists for a menu in the interface, from the UI page's target and the
/// browser's state.
pub(super) fn ui_menu_parts(
    s: &Shell,
    target: &MenuTarget,
) -> Result<(Vec<Context>, Facts, MenuData), String> {
    let mut facts = Facts::default();
    let mut data = MenuData {
        containers: container_choices(s),
        keymap: s.keymap.clone(),
        ..MenuData::default()
    };
    let contexts = target.describe(&mut facts, &mut data);
    facts.set("containers", !data.containers.is_empty());
    let page_url = s
        .tabs
        .active()
        .and_then(|id| s.entries.get(&id))
        .map_or("", |e| e.url.as_str());
    facts
        .set("closed_tabs", !s.closed.is_empty())
        .set("compact", s.compact)
        .set("theme.light", LIGHT_THEME.load(Ordering::Relaxed))
        .set("theme.system", s.follow_system)
        .set("workspace.last", s.spaces.workspaces().len() <= 1)
        .set(
            "page.has_address",
            !page_url.is_empty() && page_url != NEW_TAB_URL,
        );
    match target {
        MenuTarget::Tab { id } => {
            let entry = s.entries.get(id).ok_or_else(|| format!("no tab {id}"))?;
            let others = workspace_tabs(s, entry.workspace)
                .iter()
                .any(|t| t != id && s.entries.get(t).is_some_and(|e| !e.pinned));
            facts
                .set("tab.active", s.tabs.active() == Some(*id))
                .set("tab.pinned", entry.pinned)
                .set("tab.muted", entry.muted)
                .set("tab.audible", entry.audible)
                .set("tab.grouped", entry.group.is_some())
                .set("tab.private", entry.session.private_id().is_some())
                .set("tab.web", is_web(&entry.url))
                .set("tabs.others", others);
            data.workspaces = s
                .spaces
                .workspaces()
                .iter()
                .filter(|w| w.id != entry.workspace)
                .map(|w| WorkspaceChoice {
                    id: w.id,
                    name: w.name.clone(),
                    color: w.color,
                })
                .collect();
            facts.set("workspaces.others", !data.workspaces.is_empty());
        }
        MenuTarget::Group { id } => {
            let group = s
                .spaces
                .group(*id)
                .ok_or_else(|| format!("no group {id}"))?;
            facts
                .set("group.collapsed", group.collapsed)
                .set("group.private", group.private.is_some());
            data.color = Some(group.color);
        }
        MenuTarget::Workspace { id } => {
            let w = s
                .spaces
                .workspaces()
                .iter()
                .find(|w| w.id == *id)
                .ok_or_else(|| format!("no workspace {id}"))?;
            facts.set("workspace.active", *id == s.active_workspace);
            data.color = Some(w.color);
            data.icon = Some(w.icon);
        }
        MenuTarget::Download { id } => {
            let d = s
                .downloads
                .iter()
                .find(|d| d.id == *id)
                .ok_or_else(|| format!("no download {id}"))?;
            facts.set("download.running", d.state == DownloadState::Running);
        }
        _ => {}
    }
    Ok((contexts, facts, data))
}

/// Opens the menu for something in the interface, at `x`, `y` in the UI page's
/// document, or the top bar's.
pub(super) fn open_ui_menu(
    target: MenuTarget,
    x: i32,
    y: i32,
    top_bar: bool,
) -> Result<(), String> {
    target.validate()?;
    let keep_focus = matches!(target, MenuTarget::Field { .. });
    let (built, contexts, view) = with_shell(|s| {
        let (contexts, facts, data) = ui_menu_parts(s, &target)?;
        let built = menus::build(&contexts, &facts, &data);
        let view = if top_bar {
            View::from(&s.top_bar.clone().ok_or("there is no top bar")?)
        } else {
            View::from(&s.ui_view.clone().ok_or("the window is not ready")?)
        };
        Ok::<_, String>((built, contexts, view))
    })
    .map_err(|e| format!("cannot open a menu: {e}"))?;
    let opener = if top_bar { Opener::TopBar } else { Opener::Ui };
    show_menu(
        MenuSubject::Ui { target, top_bar },
        built,
        contexts[0],
        Anchor {
            view,
            x,
            y,
            opener,
            keep_focus,
        },
    );
    Ok(())
}

/// Where a menu opens: at `x`, `y` (DIP) in `view`, which `opener` names.
pub(super) struct Anchor {
    pub(super) view: View,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) opener: Opener,
    pub(super) keep_focus: bool,
}

/// Records a menu as the open one and shows it: drawn by the UI page on the surface,
/// or as a native menu when there is no surface (with a warning).
pub(super) fn show_menu(target: MenuSubject, built: Built, context: Context, anchor: Anchor) {
    if built.items.is_empty() {
        return;
    }
    // Any suggestions or site card on the surface make way for the menu.
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface();
    }
    dismiss_card();
    let (token, opener_area) = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        (s.next_menu, area_in_window(s, &anchor.view))
    });
    let at = Point {
        x: opener_area.x + anchor.x,
        y: opener_area.y + anchor.y,
    };
    let has_submenus = built
        .items
        .iter()
        .any(|i| matches!(i, MenuItem::Submenu { .. }));
    let reach_x = if has_submenus {
        MENU_REACH_WITH_SUBMENUS
    } else {
        MENU_REACH
    };
    let reach = surface::Area {
        x: at.x - reach_x,
        y: 0,
        width: 2 * reach_x,
        height: i32::MAX / 2,
    };
    let on_surface = begin_surface(token, false, anchor.keep_focus, reach);
    if !on_surface {
        eprintln!("warning: the menu surface is not available; showing a native menu");
    }
    let window = with_shell(|s| {
        s.menu = Some(OpenMenu {
            token,
            target,
            built,
            open: true,
            native: !on_surface,
            x: at.x,
            y: at.y,
            opener: anchor.opener,
            context: context.name(),
            keep_focus: anchor.keep_focus,
        });
        s.window.clone()
    });
    push_state();
    if on_surface {
        return;
    }
    let origin = anchor.view.bounds_in_screen();
    let screen = Point {
        x: origin.x + anchor.x,
        y: origin.y + anchor.y,
    };
    let Some(window) = window else {
        return eprintln!("error: cannot show a menu: the window is not ready");
    };
    let Some(mut model) = menu_model_create(Some(&mut NativeMenuDelegate::new(token))) else {
        return eprintln!("error: cannot create a native menu");
    };
    let items = with_shell(|s| s.menu.as_ref().map(|m| m.built.items.clone())).unwrap_or_default();
    fill_native_menu(&model, &items, &mut 0);
    window.show_menu(Some(&mut model), Some(&screen), MenuAnchorPosition::TOPLEFT);
}

/// Adds `items` to a native menu model; `submenus` counts the submenus added so far.
pub(super) fn fill_native_menu(model: &MenuModel, items: &[MenuItem], submenus: &mut usize) {
    for item in items {
        match item {
            MenuItem::Action {
                id,
                label,
                chord,
                checked,
                radio,
                enabled,
                ..
            } => {
                let command = menus::native_id(*id);
                let label = CefString::from(label.as_str());
                match checked {
                    // All radio items of a menu belong to one choice.
                    Some(on) if *radio => {
                        model.add_radio_item(command, Some(&label), 1);
                        model.set_checked(command, i32::from(*on));
                    }
                    Some(on) => {
                        model.add_check_item(command, Some(&label));
                        model.set_checked(command, i32::from(*on));
                    }
                    None => {
                        model.add_item(command, Some(&label));
                    }
                }
                model.set_enabled(command, i32::from(*enabled));
                if let Some(c) = chord {
                    model.set_accelerator(
                        command,
                        c.key,
                        i32::from(c.shift),
                        i32::from(c.ctrl),
                        i32::from(c.alt),
                    );
                }
            }
            MenuItem::Separator => {
                model.add_separator();
            }
            MenuItem::Submenu { label, items, .. } => {
                let Some(command) = menus::native_submenu_id(*submenus) else {
                    eprintln!(
                        "error: menu has more than {} submenus; the rest are left out",
                        menus::MAX_SUBMENUS
                    );
                    continue;
                };
                *submenus += 1;
                if let Some(sub) =
                    model.add_sub_menu(command, Some(&CefString::from(label.as_str())))
                {
                    fill_native_menu(&sub, items, submenus);
                }
            }
        }
    }
}

wrap_menu_model_delegate! {
    pub(super) struct NativeMenuDelegate {
        token: u32,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, command_id: i32, _flags: EventFlags) {
            if let Some(item) = menus::item_of_native(command_id) {
                post(Command::ChooseMenuItem { menu: self.token, item });
            }
        }

        fn menu_closed(&self, _model: Option<&mut MenuModel>) {
            post(Command::CloseMenu { menu: self.token, refocus: false });
        }
    }
}

/// Marks menu `token` closed. A native menu still on screen (when the UI page or a test
/// closes it) is taken down; after it closed by itself, that does nothing. A menu on
/// the surface plays its closing animation; the UI page then releases the surface (or
/// the browser does after `SURFACE_RELEASE_MS`). With `refocus`, the keyboard focus
/// goes back to where the menu was opened.
pub(super) fn close_menu(token: u32, refocus: bool) {
    let changed = with_shell(|s| match s.menu.as_mut() {
        Some(m) if m.token == token && m.open => {
            m.open = false;
            let window = m.native.then(|| s.window.clone()).flatten();
            Some((window, m.native, m.opener, m.keep_focus))
        }
        _ => None,
    });
    let Some((window, native, opener, keep_focus)) = changed else {
        return;
    };
    if let Some(window) = window {
        window.cancel_menu();
    }
    if !native {
        if refocus && !keep_focus {
            focus_opener(opener);
        }
        schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
    }
    push_state();
}

/// Runs the chosen item of a menu, wherever it was shown. This is the one place every
/// menu choice passes through.
pub(super) fn choose_menu_item(token: u32, item: u32) -> Result<(), String> {
    let chosen = with_shell(|s| {
        let menu = s.menu.as_mut().filter(|m| m.token == token)?;
        if !menus::is_enabled(&menu.built.items, item) {
            return None;
        }
        let (action, param) = menu.built.actions.get(item as usize)?.clone();
        // A native menu still open means the choice came from elsewhere (the UI page
        // or a test); it must not stay on screen.
        let cancel = (menu.native && menu.open)
            .then(|| s.window.clone())
            .flatten();
        let surface = (!menu.native && menu.open).then_some(menu.opener);
        menu.open = false;
        Some((action, param, menu.target.clone(), cancel, surface))
    });
    let Some((action, param, target, cancel, surface)) = chosen else {
        return Err(format!("menu {token} has no item {item} to choose"));
    };
    if let Some(window) = cancel {
        window.cancel_menu();
    }
    // The focus goes back first: edits (cut, paste) act on the opener's focused frame.
    if let Some(opener) = surface {
        focus_opener(opener);
        schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
    }
    push_state();
    // Event bus: once it exists, emit the activation (`contribution.menu_invoked`,
    // docs/plugins.md section 9) here, with the action id and the menu's context.
    perform(action, &param, &target).map_err(|e| format!("cannot run {}: {e}", action.id()))
}

/// Sends a message to the UI page.
pub(super) fn send_to_ui(message: &impl Serialize) {
    let (subscriber, json) = match with_shell(|s| s.subscriber.clone()) {
        Some(subscriber) => match serde_json::to_string(message) {
            Ok(json) => (subscriber, json),
            Err(e) => return eprintln!("error: cannot serialize a UI message: {e}"),
        },
        None => return eprintln!("error: the UI page is not listening"),
    };
    send(&subscriber, &json);
}

pub(super) fn copy_text(text: &str) {
    send_to_ui(&UiCopy { kind: "copy", text });
}

pub(super) fn perform_in_ui(action: MenuAction, target: Option<&MenuTarget>, value: Option<&str>) {
    send_to_ui(&UiPerform {
        kind: "perform",
        action: action.id(),
        target,
        value,
    });
}

/// The frame editing actions apply to: the page's, or the UI page's focused field.
pub(super) fn edit_frame(target: &MenuSubject) -> Option<Frame> {
    match target {
        MenuSubject::Page(page) => page.frame.clone().or_else(|| page.browser.focused_frame()),
        MenuSubject::Ui { top_bar, .. } => with_shell(|s| {
            if *top_bar {
                s.top_bar_browser.clone()
            } else {
                s.ui_browser.clone()
            }
        })
        .and_then(|b| b.focused_frame()),
        MenuSubject::Divider => None,
    }
}

/// Carries out a menu action on what the menu was opened for.
pub(super) fn perform(
    action: MenuAction,
    param: &Param,
    target: &MenuSubject,
) -> Result<(), String> {
    let ui = match target {
        MenuSubject::Ui { target, .. } => Some(target),
        _ => None,
    };
    let page = match target {
        MenuSubject::Page(p) => Some(p.as_ref()),
        _ => None,
    };
    let tab = match ui {
        Some(MenuTarget::Tab { id }) => Some(*id),
        _ => None,
    };
    let group = match ui {
        Some(MenuTarget::Group { id }) => Some(*id),
        _ => None,
    };
    let workspace = match ui {
        Some(MenuTarget::Workspace { id }) => {
            with_shell(|s| s.spaces.workspaces().iter().find(|w| w.id == *id).cloned())
        }
        _ => None,
    };
    let need = |what: &str| format!("needs {what}");
    let tab_url = |id: TabId| with_shell(|s| s.entries.get(&id).map(|e| e.url.clone()));
    // Pages opened from a tab or its page stay in its session and group, as popups do
    // (see `open_from`); a source that is gone opens nothing rather than guessing.
    let source = tab.or_else(|| page.and_then(|p| tab_of(&p.browser)));
    let open_from_source = |url: &str| {
        let (session, group) = source
            .and_then(|t| with_shell(|s| s.entries.get(&t).map(|e| (e.session, e.group))))
            .ok_or_else(|| need("the tab it was opened from"))?;
        let group = group.filter(|&g| with_shell(|s| s.spaces.group(g).is_some()));
        new_tab(url, Open::FromOpener(session), group)
    };
    let open_web = |url: &str| {
        if is_web(url) {
            open_from_source(url)
        } else {
            Err(format!("{url:?} is not a web address"))
        }
    };
    let host = || {
        page.and_then(|p| p.browser.host())
            .ok_or_else(|| need("a page"))
    };
    match action {
        MenuAction::TabNew => run(Command::NewTab),
        MenuAction::TabReopen => run(Command::ReopenClosedTab),
        MenuAction::TabNewPrivate => run(Command::NewPrivateTab),
        MenuAction::TabNewPrivateGroup => run(Command::NewPrivateGroup),
        MenuAction::TabNewInContainer => {
            let Param::Container(container) = param else {
                return Err(need("a container"));
            };
            run(Command::NewContainerTab {
                container: *container,
            });
        }
        MenuAction::WorkspaceNewForContainer => {
            let Param::Container(container) = param else {
                return Err(need("a container"));
            };
            run(Command::NewContainerWorkspace {
                container: *container,
            });
        }
        MenuAction::GroupNewTab => run(Command::NewTabInGroup {
            group: group.ok_or_else(|| need("a group"))?,
        }),
        MenuAction::LinkOpenInPrivateTab | MenuAction::LinkOpenInContainerTab => {
            let link = &page.ok_or_else(|| need("a link"))?.link;
            if !is_web(link) {
                return Err(format!("{link:?} is not a web address"));
            }
            let open = match (action, param) {
                (MenuAction::LinkOpenInPrivateTab, _) => Open::Private,
                (_, Param::Container(container)) => Open::InContainer(*container),
                _ => return Err(need("a container")),
            };
            return new_tab(link, open, None);
        }
        MenuAction::TabDuplicate => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            return open_web(&tab_url(id).unwrap_or_default());
        }
        MenuAction::TabSplit => run(Command::SplitWith {
            id: tab.ok_or_else(|| need("a tab"))?,
        }),
        MenuAction::TabPin | MenuAction::TabUnpin => run(Command::SetPinned {
            id: tab.ok_or_else(|| need("a tab"))?,
            pinned: action == MenuAction::TabPin,
        }),
        MenuAction::TabMute | MenuAction::TabUnmute => run(Command::SetMuted {
            id: tab.ok_or_else(|| need("a tab"))?,
            muted: action == MenuAction::TabMute,
        }),
        MenuAction::TabNewGroup => run(Command::NewGroup {
            tab: tab.ok_or_else(|| need("a tab"))?,
        }),
        MenuAction::TabUngroup => run(Command::MoveTab {
            id: tab.ok_or_else(|| need("a tab"))?,
            before: None,
            workspace: None,
            group: None,
        }),
        MenuAction::TabMoveToWorkspace => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            let Param::Workspace(to) = param else {
                return Err(need("a workspace"));
            };
            if with_shell(|s| s.entries.get(&id).is_some_and(|e| e.pinned)) {
                run(Command::SetPinned { id, pinned: false });
            }
            run(Command::MoveTab {
                id,
                before: None,
                workspace: Some(*to),
                group: None,
            });
        }
        MenuAction::TabCopyAddress => {
            copy_text(&tab_url(tab.ok_or_else(|| need("a tab"))?).unwrap_or_default())
        }
        MenuAction::TabCloseOthers => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            let others: Vec<TabId> = with_shell(|s| {
                let workspace = s
                    .entries
                    .get(&id)
                    .map_or(s.active_workspace, |e| e.workspace);
                workspace_tabs(s, workspace)
                    .into_iter()
                    .filter(|t| *t != id && s.entries.get(t).is_some_and(|e| !e.pinned))
                    .collect()
            });
            for other in others {
                close_tab(Some(other));
            }
        }
        // The UI page animates the row away before asking to close the tab.
        MenuAction::TabClose
        | MenuAction::GroupRename
        | MenuAction::WorkspaceRename
        | MenuAction::WorkspaceManage
        | MenuAction::ContainerPicker
        | MenuAction::WorkspaceDelete
        | MenuAction::SettingToggle
        | MenuAction::SettingReset => perform_in_ui(action, ui, None),
        MenuAction::SettingChoose => {
            let Param::Text(value) = param else {
                return Err(need("a value"));
            };
            perform_in_ui(action, ui, Some(value));
        }
        MenuAction::GroupCollapse | MenuAction::GroupExpand => run(Command::SetGroupCollapsed {
            id: group.ok_or_else(|| need("a group"))?,
            collapsed: action == MenuAction::GroupCollapse,
        }),
        MenuAction::GroupSetColor => {
            let Param::Color(color) = param else {
                return Err(need("a colour"));
            };
            run(Command::SetGroupColor {
                id: group.ok_or_else(|| need("a group"))?,
                color: *color,
            });
        }
        MenuAction::GroupUngroup => run(Command::Ungroup {
            id: group.ok_or_else(|| need("a group"))?,
        }),
        MenuAction::GroupClose => run(Command::CloseGroup {
            id: group.ok_or_else(|| need("a group"))?,
        }),
        MenuAction::WorkspaceNew => run(Command::NewWorkspace),
        MenuAction::WorkspaceSwitch => run(Command::SwitchWorkspace {
            id: workspace.ok_or_else(|| need("a workspace"))?.id,
            focus: true,
        }),
        MenuAction::WorkspaceSetIcon | MenuAction::WorkspaceSetColor => {
            let w = workspace.ok_or_else(|| need("a workspace"))?;
            let (icon, color) = match param {
                Param::Icon(icon) => (*icon, w.color),
                Param::Color(color) => (w.icon, *color),
                _ => return Err(need("an icon or a colour")),
            };
            run(Command::StyleWorkspace {
                id: w.id,
                icon,
                color,
            });
        }
        MenuAction::ContainerNew => run(Command::NewContainer),
        MenuAction::SidebarToggleCompact => run(Command::SetCompact {
            compact: !with_shell(|s| s.compact),
        }),
        MenuAction::ThemeSystem => run(Command::SetFollowSystemTheme { follow: true }),
        MenuAction::ThemeLight | MenuAction::ThemeDark => {
            run(Command::SetFollowSystemTheme { follow: false });
            run(Command::SetTheme {
                light: action == MenuAction::ThemeLight,
            });
        }
        MenuAction::SettingsOpen | MenuAction::SettingsClose => run(Command::SetSettingsOpen {
            open: action == MenuAction::SettingsOpen,
        }),
        MenuAction::DownloadCancel | MenuAction::DownloadCopyName => {
            let Some(MenuTarget::Download { id }) = ui else {
                return Err(need("a download"));
            };
            if action == MenuAction::DownloadCancel {
                run(Command::CancelDownload { id: *id });
            } else {
                let name = with_shell(|s| {
                    s.downloads
                        .iter()
                        .find(|d| d.id == *id)
                        .map(|d| d.name.clone())
                });
                copy_text(&name.ok_or_else(|| format!("no download {id}"))?);
            }
        }
        MenuAction::DownloadsShowFolder => run(Command::ShowDownloads),
        MenuAction::SplitCenter => run(Command::DragSplit { screen_x: None }),
        MenuAction::SplitClose => run(Command::CloseSplit),
        MenuAction::NavBack
        | MenuAction::NavForward
        | MenuAction::NavReload
        | MenuAction::NavStop => {
            let browser = &page.ok_or_else(|| need("a page"))?.browser;
            match action {
                MenuAction::NavBack => browser.go_back(),
                MenuAction::NavForward => browser.go_forward(),
                MenuAction::NavReload => browser.reload(),
                _ => browser.stop_load(),
            }
        }
        MenuAction::PageCopyAddress => {
            let url = match page {
                Some(p) => p.page_url.clone(),
                None => with_shell(|s| {
                    s.tabs
                        .active()
                        .and_then(|id| s.entries.get(&id))
                        .map(|e| e.url.clone())
                })
                .unwrap_or_default(),
            };
            copy_text(&url);
        }
        MenuAction::PageInspect => {
            // Checked again here (`devtools_allowed`): developer tools on the real
            // profile would expose its cookies and storage to anything that can drive
            // them.
            let page = page.ok_or_else(|| need("a page"))?;
            let tab = tab_of(&page.browser).ok_or_else(|| need("a tab"))?;
            return open_devtools(tab, Some(page.point.clone()));
        }
        MenuAction::AddressPasteAndGo => {
            let frame = edit_frame(target).ok_or_else(|| need("the address bar"))?;
            frame.select_all();
            frame.paste();
            // Processed by the UI page after the paste, which arrives first.
            perform_in_ui(action, ui, None);
        }
        MenuAction::LinkOpenInNewTab => return open_web(&page.ok_or_else(|| need("a link"))?.link),
        MenuAction::LinkDownload => {
            host()?.start_download(Some(&CefString::from(page.map_or("", |p| p.link.as_str()))))
        }
        MenuAction::LinkCopy => copy_text(&page.ok_or_else(|| need("a link"))?.link),
        MenuAction::ImageOpenInNewTab | MenuAction::MediaOpenInNewTab => {
            return open_web(&page.ok_or_else(|| need("an image or video"))?.source);
        }
        MenuAction::ImageDownload | MenuAction::MediaDownload => host()?.start_download(Some(
            &CefString::from(page.map_or("", |p| p.source.as_str())),
        )),
        MenuAction::ImageCopyAddress | MenuAction::MediaCopyAddress => {
            copy_text(&page.ok_or_else(|| need("an image or video"))?.source)
        }
        MenuAction::SelectionSearch => {
            let text = &page.ok_or_else(|| need("a selection"))?.selection;
            let search_url = with_shell(|s| default_engine(s).search_url.to_string());
            let template = Template::parse(&search_url)
                .map_err(|e| format!("cannot search: the search URL {e}"))?;
            return open_from_source(&omnibox::search(text, template));
        }
        MenuAction::SpellingReplace => {
            let Param::Text(word) = param else {
                return Err(need("a word"));
            };
            host()?.replace_misspelling(Some(&CefString::from(word.as_str())));
        }
        MenuAction::SpellingAddWord => {
            let word = page.map(|p| p.misspelled.clone()).unwrap_or_default();
            host()?.add_word_to_dictionary(Some(&CefString::from(word.as_str())));
        }
        MenuAction::EditUndo
        | MenuAction::EditRedo
        | MenuAction::EditCut
        | MenuAction::EditCopy
        | MenuAction::EditPaste
        | MenuAction::EditPastePlain
        | MenuAction::EditDelete
        | MenuAction::EditSelectAll => {
            let frame = edit_frame(target).ok_or_else(|| need("a text field"))?;
            match action {
                MenuAction::EditUndo => frame.undo(),
                MenuAction::EditRedo => frame.redo(),
                MenuAction::EditCut => frame.cut(),
                MenuAction::EditCopy => frame.copy(),
                MenuAction::EditPaste => frame.paste(),
                MenuAction::EditPastePlain => frame.paste_and_match_style(),
                MenuAction::EditDelete => frame.del(),
                _ => frame.select_all(),
            }
        }
    }
    Ok(())
}

/// Opens the menu for a page from CEF's context menu parameters.
pub(super) fn open_page_menu(browser: &Browser, frame: Option<&Frame>, params: &ContextMenuParams) {
    let string = |s: CefStringUserfree| CefString::from(&s).to_string();
    let type_flags = cef::sys::cef_context_menu_type_flags_t::from(params.type_flags()).0;
    let edit = cef::sys::cef_context_menu_edit_state_flags_t::from(params.edit_state_flags()).0;
    let has = |flag: cef::sys::cef_context_menu_type_flags_t| type_flags & flag.0 != 0;
    let can = |flag: cef::sys::cef_context_menu_edit_state_flags_t| edit & flag.0 != 0;
    let media_type = params.media_type();
    let link = string(params.link_url());
    let source = string(params.source_url());
    let selection = string(params.selection_text());
    let misspelled = string(params.misspelled_word());
    let page_url = string(params.page_url());
    let mut suggestions = CefStringList::new();
    params.dictionary_suggestions(Some(&mut suggestions));
    let (x, y) = (params.xcoord(), params.ycoord());

    use cef::sys::cef_context_menu_edit_state_flags_t as E;
    use cef::sys::cef_context_menu_type_flags_t as T;
    let image = media_type == ContextMenuMediaType::IMAGE;
    let media =
        media_type == ContextMenuMediaType::VIDEO || media_type == ContextMenuMediaType::AUDIO;
    let id = browser.identifier();
    let (engine, containers, keymap, throwaway, view, tab) = with_shell(|s| {
        let tab = s
            .entries
            .iter()
            .find(|(_, e)| e.browser.as_ref().is_some_and(|b| b.identifier() == id));
        (
            default_engine(s).name.to_string(),
            container_choices(s),
            s.keymap.clone(),
            s.throwaway,
            tab.and_then(|(id, e)| Some((*id, e.view.clone()?))),
            tab.map(|(_, e)| (e.loading, e.can_go_back, e.can_go_forward)),
        )
    });
    let Some((loading, can_go_back, can_go_forward)) = tab else {
        return eprintln!("error: context menu for a browser that is not a tab");
    };
    let mut facts = Facts::default();
    facts
        .set("link", has(T::CM_TYPEFLAG_LINK) && !link.is_empty())
        .set("link.web", is_web(&link))
        .set("image", image)
        .set("image.web", image && is_web(&source))
        .set(
            "image.has_address",
            image && !source.is_empty() && !source.starts_with("data:"),
        )
        .set("media", media)
        .set("media.web", media && is_web(&source))
        .set(
            "media.has_address",
            media && !source.is_empty() && !source.starts_with("blob:"),
        )
        .set(
            "media.noun",
            if media_type == ContextMenuMediaType::AUDIO {
                "audio"
            } else {
                "video"
            },
        )
        .set(
            "selection",
            has(T::CM_TYPEFLAG_SELECTION) && !selection.trim().is_empty(),
        )
        .set(
            "selection.text",
            menus::shorten(&selection, MENU_SELECTION_CHARS),
        )
        .set("editable", has(T::CM_TYPEFLAG_EDITABLE))
        .set("misspelled", !misspelled.is_empty())
        .set("can_undo", can(E::CM_EDITFLAG_CAN_UNDO))
        .set("can_redo", can(E::CM_EDITFLAG_CAN_REDO))
        .set("can_cut", can(E::CM_EDITFLAG_CAN_CUT))
        .set("can_copy", can(E::CM_EDITFLAG_CAN_COPY))
        .set("can_paste", can(E::CM_EDITFLAG_CAN_PASTE))
        .set("can_delete", can(E::CM_EDITFLAG_CAN_DELETE))
        .set("can_select_all", can(E::CM_EDITFLAG_CAN_SELECT_ALL))
        .set("can_go_back", can_go_back)
        .set("can_go_forward", can_go_forward)
        .set("loading", loading)
        .set("page.has_address", !page_url.is_empty())
        .set("search.engine", engine)
        .set("containers", !containers.is_empty());
    let data = MenuData {
        suggestions: suggestions
            .into_iter()
            .take(MAX_SPELLING_SUGGESTIONS)
            .collect(),
        containers,
        keymap,
        ..Default::default()
    };
    let mut contexts = menus::page_contexts(&facts, throwaway);
    let mut built = menus::build(&contexts, &facts, &data);
    // Something with nothing to offer (an inline image without an address): the page's
    // own entries rather than no menu at all.
    if built.items.is_empty() {
        facts
            .set("link", false)
            .set("image", false)
            .set("media", false);
        contexts = menus::page_contexts(&facts, throwaway);
        built = menus::build(&contexts, &facts, &data);
    }
    let Some((tab_id, view)) = view else {
        return eprintln!("error: context menu for a tab that has no view");
    };
    let page = PageMenu {
        browser: browser.clone(),
        frame: frame.cloned(),
        link,
        source,
        selection,
        misspelled,
        page_url,
        point: Point { x, y },
    };
    show_menu(
        MenuSubject::Page(Box::new(page)),
        built,
        contexts[0],
        Anchor {
            view: View::from(&view),
            x,
            y,
            opener: Opener::Tab(tab_id),
            keep_focus: false,
        },
    );
}

/// Gives CEF's own menu model an entry if it has none, so that CEF calls
/// `run_context_menu`, which replaces the menu; the entry is never shown.
pub(super) fn keep_model_non_empty(model: &MenuModel) {
    if model.count() == 0 {
        model.add_item(menus::NATIVE_ID_FIRST, Some(&CefString::from("")));
    }
}

/// Most spelling suggestions shown, as in Chromium's own menu.
pub(super) const MAX_SPELLING_SUGGESTIONS: usize = 5;

wrap_context_menu_handler! {
    pub(super) struct TabContextMenuHandler;

    impl ContextMenuHandler {
        // CEF's own menu is never shown (`run_context_menu` dismisses it), but it must
        // not be empty: CEF skips `run_context_menu` for an empty model.
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                keep_model_non_empty(model);
            }
        }

        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            // CEF waits for exactly one answer; its menu is replaced, so it is
            // dismissed at once and ours is shown separately.
            if let Some(callback) = callback {
                callback.cancel();
            }
            if let (Some(browser), Some(params)) = (browser, params) {
                open_page_menu(browser, frame.as_deref(), params);
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    pub(super) struct UiContextMenuHandler;

    impl ContextMenuHandler {
        // The UI page opens its own menus; Chromium's (back, reload, print, view source
        // of the UI page) must never appear, even if the page fails to.
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                model.clear();
            }
        }

        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    pub(super) struct DividerContextMenuHandler;

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                keep_model_non_empty(model);
            }
        }

        // The divider's bridge may only move the split, so its menu is opened here, in
        // the browser process, rather than by the divider page.
        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            let Some(params) = params else { return 1 };
            let (x, y) = (params.xcoord(), params.ycoord());
            let Some(view) = with_shell(|s| s.divider.as_ref().map(|(v, _)| View::from(v))) else {
                return 1;
            };
            let data = MenuData {
                keymap: with_shell(|s| s.keymap.clone()),
                ..MenuData::default()
            };
            let built = menus::build(&[Context::Divider], &Facts::default(), &data);
            let anchor = Anchor { view, x, y, opener: Opener::Divider, keep_focus: false };
            show_menu(MenuSubject::Divider, built, Context::Divider, anchor);
            1
        }
    }
}
