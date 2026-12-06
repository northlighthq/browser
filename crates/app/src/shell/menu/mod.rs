//! Menus: for pages (CEF's context menu) and for parts of the interface (asked for by the
//! UI page), built by `menus` and drawn by the UI page on the surface, or natively where
//! the surface cannot be used.
//!
//! Every menu has a token. A choice is matched against the open menu's token and the items
//! it was built with, so a late or forged choice for another menu is ignored.

use super::*;

mod page;
mod perform;
pub(super) use page::*;
pub(super) use perform::*;

/// Gives the keyboard focus back to where a menu was opened.
pub(super) fn focus_opener(w: WindowId, opener: Opener) {
    let view = with_shell(|s| opener_view(s, w, opener));
    if let Some(view) = view {
        view.request_focus();
    }
}

/// Closes the open menu, if any, without a choice: what it was opened over changed
/// (another tab, a navigation, a new window size, the settings).
pub(super) fn dismiss_menu(w: WindowId) {
    let token = with_shell(|s| s.win(w).menu.as_ref().filter(|m| m.open).map(|m| m.token));
    if let Some(token) = token {
        close_menu(w, token, false);
    }
    // A site card or a plugin modal covers the same views from the same snapshots, so
    // it closes for the same reasons.
    dismiss_card(w);
    plugin_widgets::dismiss_modal(w);
    passwords::page_changed();
    dismiss_upload_menu(w);
}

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
    opener: Opener,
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
    /// A menu a plugin opened from its widget copy `instance_key`.
    Plugin {
        plugin: String,
        instance_key: String,
    },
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

pub(super) fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Plugins' context menu entries; when the menu's subject is tabs of `scopes`, only
/// those of plugins every one of them exists for: private tabs for plugins holding
/// `tabs.private` (ADR 0062), protected containers' tabs for none (ADR 0065).
pub(super) fn plugin_menus(scopes: &[Scope]) -> Vec<menus::PluginMenu> {
    #[cfg(target_os = "linux")]
    return plugin_hosts::menu_entries(scopes);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = scopes;
        Vec::new()
    }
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
fn ui_menu_parts(
    s: &Shell,
    w: WindowId,
    target: &MenuTarget,
) -> Result<(Vec<Context>, Facts, MenuData), String> {
    let mut facts = Facts::default();
    let mut data = MenuData {
        containers: container_choices(s),
        keymap: s.keymap.clone(),
        ..MenuData::default()
    };
    let contexts = target.describe(&mut facts, &mut data);
    // A tab's menu replaces these with those of the plugins its tabs exist for.
    data.plugins = plugin_menus(&[]);
    facts.set("containers", !data.containers.is_empty());
    facts.set("widgets", plugin_widgets::offers_widgets());
    let page_url = s
        .win(w)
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
            // A tab of the selection stands for every selected tab: the facts tell
            // whether all of them are pinned (muted, kept active), whether any is
            // audible (grouped, a web page), and whether the group they would make
            // is private.
            let targets = targets_of(s, w, *id);
            let entries: Vec<&TabEntry> = targets.iter().filter_map(|t| s.entries.get(t)).collect();
            let all = |f: fn(&TabEntry) -> bool| entries.iter().all(|e| f(e));
            let any = |f: fn(&TabEntry) -> bool| entries.iter().any(|e| f(e));
            let others = workspace_tabs(s, w, entry.workspace)
                .iter()
                .any(|t| !targets.contains(t) && s.entries.get(t).is_some_and(|e| !e.pinned));
            let group = spaces::new_group_members(
                &targets
                    .iter()
                    .filter_map(|t| s.entries.get(t).map(|e| (*t, e.pinned, e.session)))
                    .collect::<Vec<_>>(),
            );
            let private = group
                .as_ref()
                .and_then(|(leader, _)| s.entries.get(leader))
                .map_or(entry.session, |e| e.session)
                .private_id()
                .is_some();
            facts
                .set(
                    "tab.active",
                    s.win(w).tabs.active().is_some_and(|a| targets.contains(&a)),
                )
                .set("tab.pinned", all(|e| e.pinned))
                .set("tab.muted", all(|e| e.muted))
                .set("tab.keep_active", all(|e| e.keep_active))
                .set("tab.audible", any(|e| e.audible))
                .set("tab.grouped", any(|e| e.group.is_some()))
                .set("tab.private", private)
                .set("tab.web", any(|e| is_web(&e.url)))
                .set("tabs.others", others)
                .set(
                    "window.more_tabs",
                    s.win(w).tabs.ids().iter().any(|t| !targets.contains(t)),
                )
                .set("tabs.selection", targets.len() > 1)
                .set("tabs.count", targets.len().to_string())
                .set("tabs.pair", targets.len() == 2)
                .set("tabs.groupable", targets.len() > 1 && group.is_some());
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
            let scopes: Vec<Scope> = entries
                .iter()
                .map(|e| s.containers.plugin_scope(e.session))
                .chain(private.then_some(Scope::Private))
                .collect();
            data.plugins = plugin_menus(&scopes);
        }
        MenuTarget::Group { id } => {
            let group = s
                .spaces
                .group(*id)
                .ok_or_else(|| format!("no group {id}"))?;
            facts
                .set("group.collapsed", group.collapsed)
                .set("group.private", group.private.is_some())
                .set(
                    "window.more_tabs",
                    s.win(w)
                        .tabs
                        .ids()
                        .iter()
                        .any(|t| s.entries.get(t).is_some_and(|e| e.group != Some(*id))),
                );
            data.color = Some(group.color);
            data.workspaces = s
                .spaces
                .workspaces()
                .iter()
                .filter(|space| space.id != group.workspace)
                .map(|space| WorkspaceChoice {
                    id: space.id,
                    name: space.name.clone(),
                    color: space.color,
                })
                .collect();
            facts.set("workspaces.others", !data.workspaces.is_empty());
        }
        MenuTarget::Workspace { id } => {
            let space = s
                .spaces
                .workspaces()
                .iter()
                .find(|space| space.id == *id)
                .ok_or_else(|| format!("no workspace {id}"))?;
            facts.set("workspace.active", *id == s.win(w).active_workspace);
            data.color = Some(space.color);
            data.icon = Some(space.icon);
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
    w: WindowId,
    target: MenuTarget,
    x: i32,
    y: i32,
    top_bar: bool,
) -> Result<(), String> {
    target.validate()?;
    let keep_focus = matches!(target, MenuTarget::Field { .. });
    let (built, contexts, view) = with_shell(|s| {
        let (contexts, facts, data) = ui_menu_parts(s, w, &target)?;
        let built = menus::build(&contexts, &facts, &data);
        let view = if top_bar {
            View::from(&s.win(w).top_bar.clone().ok_or("there is no top bar")?)
        } else {
            View::from(&s.win(w).ui_view.clone().ok_or("the window is not ready")?)
        };
        Ok::<_, String>((built, contexts, view))
    })
    .map_err(|e| format!("cannot open a menu: {e}"))?;
    let opener = if top_bar { Opener::TopBar } else { Opener::Ui };
    show_menu(
        w,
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
pub(super) fn show_menu(
    w: WindowId,
    target: MenuSubject,
    built: Built,
    context: Context,
    anchor: Anchor,
) {
    if built.items.is_empty() {
        return;
    }
    // Any suggestions or site card on the surface make way for the menu.
    if with_shell(|s| s.win(w).surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface(w);
    }
    dismiss_card(w);
    let (token, opener_area) = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        (s.next_menu, area_in_window(s, w, &anchor.view))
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
    let on_surface = begin_surface(w, token, false, anchor.keep_focus, reach);
    if !on_surface {
        eprintln!("warning: the menu surface is not available; showing a native menu");
    }
    let window = with_shell(|s| {
        s.win_mut(w).menu = Some(OpenMenu {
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
        s.win(w).window.clone()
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
    let Some(mut model) = menu_model_create(Some(&mut NativeMenuDelegate::new(w, token))) else {
        return eprintln!("error: cannot create a native menu");
    };
    let items =
        with_shell(|s| s.win(w).menu.as_ref().map(|m| m.built.items.clone())).unwrap_or_default();
    fill_native_menu(&model, &items, &mut 0);
    window.show_menu(Some(&mut model), Some(&screen), MenuAnchorPosition::TOPLEFT);
}

/// Adds `items` to a native menu model; `submenus` counts the submenus added so far.
fn fill_native_menu(model: &MenuModel, items: &[MenuItem], submenus: &mut usize) {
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
            // Its buttons leave the menu open, which a native menu cannot; the zoom
            // shortcuts still work.
            MenuItem::Zoom { .. } => {}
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
    struct NativeMenuDelegate {
        window: WindowId,
        token: u32,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, command_id: i32, _flags: EventFlags) {
            let w = self.window;
            if let Some(item) = menus::item_of_native(command_id) {
                post(w, Command::ChooseMenuItem { menu: self.token, item });
            }
        }

        fn menu_closed(&self, _model: Option<&mut MenuModel>) {
            let w = self.window;
            post(w, Command::CloseMenu { menu: self.token, refocus: false });
        }
    }
}

/// Marks menu `token` closed. A native menu still on screen (when the UI page or a test
/// closes it) is taken down; after it closed by itself, that does nothing. A menu on
/// the surface plays its closing animation; the UI page then releases the surface (or
/// the browser does after `SURFACE_RELEASE_MS`). With `refocus`, the keyboard focus
/// goes back to where the menu was opened.
pub(super) fn close_menu(w: WindowId, token: u32, refocus: bool) {
    let changed = with_shell(|s| {
        let win = s.win_mut(w);
        match win.menu.as_mut() {
            Some(m) if m.token == token && m.open => {
                m.open = false;
                let window = m.native.then(|| win.window.clone()).flatten();
                Some((window, m.native, m.opener, m.keep_focus))
            }
            _ => None,
        }
    });
    let Some((window, native, opener, keep_focus)) = changed else {
        return;
    };
    if let Some(window) = window {
        window.cancel_menu();
    }
    if !native {
        if refocus && !keep_focus {
            focus_opener(w, opener);
        } else {
            surface_closing(w, token);
        }
        schedule(ReleaseSurfaceTask::new(w, token), SURFACE_RELEASE_MS);
    }
    push_state();
}

/// Runs the chosen item of a menu, wherever it was shown. This is the one place every
/// menu choice passes through.
pub(super) fn choose_menu_item(w: WindowId, token: u32, item: u32) -> Result<(), String> {
    let chosen = with_shell(|s| {
        let win = s.win_mut(w);
        let menu = win.menu.as_mut().filter(|m| m.token == token)?;
        if !menus::is_enabled(&menu.built.items, item) {
            return None;
        }
        let (action, param) = menu.built.actions.get(item as usize)?.clone();
        // A native menu still open means the choice came from elsewhere (the UI page
        // or a test); it must not stay on screen.
        let cancel = (menu.native && menu.open)
            .then(|| win.window.clone())
            .flatten();
        let surface = (!menu.native && menu.open).then_some(menu.opener);
        menu.open = false;
        let at = (!menu.native).then_some((menu.x, menu.y));
        Some((action, param, menu.target.clone(), cancel, surface, at))
    });
    let Some((action, param, target, cancel, surface, at)) = chosen else {
        return Err(format!("menu {token} has no item {item} to choose"));
    };
    if let Some(window) = cancel {
        window.cancel_menu();
    }
    // The focus goes back first: edits (cut, paste) act on the opener's focused frame.
    if let Some(opener) = surface {
        focus_opener(w, opener);
        schedule(ReleaseSurfaceTask::new(w, token), SURFACE_RELEASE_MS);
    }
    push_state();
    // Event bus: once it exists, emit the activation (`contribution.menu_invoked`,
    // docs/plugins.md section 9) here, with the action id and the menu's context.
    perform(w, action, &param, &target).map_err(|e| format!("cannot run {}: {e}", action.id()))?;
    if let (true, Some((x, y)), MenuSubject::Ui { target, top_bar }) =
        (reopens_menu(action), at, target)
    {
        reopen_ui_menu(w, target, top_bar, x, y)?;
    }
    Ok(())
}

/// Actions after which their menu opens again where it was, rebuilt, so it shows what
/// the action added: "New container" in the container picker lists the new container,
/// ready to be picked, instead of making the user open the picker again.
fn reopens_menu(action: MenuAction) -> bool {
    matches!(action, MenuAction::ContainerNew)
}

/// Opens the menu for `target` again at `x`, `y` in window coordinates (DIP), where
/// the previous one opened.
fn reopen_ui_menu(
    w: WindowId,
    target: MenuTarget,
    top_bar: bool,
    x: i32,
    y: i32,
) -> Result<(), String> {
    let origin = with_shell(|s| {
        let view = if top_bar {
            View::from(&s.win(w).top_bar.clone()?)
        } else {
            View::from(&s.win(w).ui_view.clone()?)
        };
        Some(area_in_window(s, w, &view))
    })
    .ok_or("cannot open the menu again: its view is gone")?;
    open_ui_menu(w, target, x - origin.x, y - origin.y, top_bar)
}
