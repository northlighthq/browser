//! What a menu item does once chosen: one match over `MenuAction`, carried out on what the
//! menu was opened for. Actions the UI page must carry out itself (inline renaming,
//! animated closing, its own pickers) are handed back to it.

use super::*;

/// An action the UI page carries out itself: inline renaming, animated closing, its
/// own settings items.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPerform<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"perform\""))]
    kind: &'static str,
    action: &'static str,
    target: Option<&'a MenuTarget>,
    value: Option<&'a str>,
}

pub(in crate::shell) fn perform_in_ui(
    w: WindowId,
    action: MenuAction,
    target: Option<&MenuTarget>,
    value: Option<&str>,
) {
    send_to_ui(
        w,
        &UiPerform {
            kind: "perform",
            action: action.id(),
            target,
            value,
        },
    );
}

/// The frame editing actions apply to: the page's, or the UI page's focused field.
fn edit_frame(w: WindowId, target: &MenuSubject) -> Option<Frame> {
    match target {
        MenuSubject::Page(page) => page.frame.clone().or_else(|| page.browser.focused_frame()),
        MenuSubject::Ui { top_bar, .. } => with_shell(|s| {
            if *top_bar {
                s.win(w).top_bar_browser.clone()
            } else {
                s.win(w).ui_browser.clone()
            }
        })
        .and_then(|b| b.focused_frame()),
        MenuSubject::Divider | MenuSubject::Plugin { .. } => None,
    }
}

/// Runs a plugin's command for its menu entry, about a tab of `scope` (`None`: a tab
/// the browser does not know): refused unless the tab exists for the plugin
/// (`plugin_hosts::sees`).
#[cfg(target_os = "linux")]
fn run_plugin_command(
    plugin: &str,
    command: &str,
    context: ipc::delivery::CommandContext,
    scope: Option<Scope>,
) -> Result<(), String> {
    if !scope.is_some_and(|scope| plugin_hosts::sees(plugin, &[scope])) {
        return Err("plugins get nothing from this tab".to_string());
    }
    plugin_hosts::run_command(plugin, command, context)
}

#[cfg(not(target_os = "linux"))]
fn run_plugin_command(
    _plugin: &str,
    _command: &str,
    _context: ipc::delivery::CommandContext,
    _scope: Option<Scope>,
) -> Result<(), String> {
    Err(format!(
        "plugins are not supported on {}",
        std::env::consts::OS
    ))
}

/// Carries out a menu action on what the menu was opened for.
pub(super) fn perform(
    w: WindowId,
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
    // A menu opened on a tab of the selection acts on every selected tab, in list order.
    let targets = tab.map_or_else(Vec::new, |id| with_shell(|s| targets_of(s, w, id)));
    let entry_of = |id: TabId| {
        with_shell(|s| {
            s.entries
                .get(&id)
                .map(|e| (e.pinned, e.group.is_some(), is_web(&e.url)))
        })
    };
    let need = |what: &str| format!("needs {what}");
    let tab_url = |id: TabId| with_shell(|s| s.entries.get(&id).map(|e| e.url.clone()));
    // Pages opened from a tab or its page are links of that tab, as popups are (see
    // `link_tab`): in its session, placed by the "Links opened from a tab" setting. A
    // source that is gone opens nothing rather than guessing.
    let source = tab.or_else(|| page.and_then(|p| tab_of(&p.browser)));
    let open_from_source = |url: &str| {
        let opener = source.ok_or_else(|| need("the tab it was opened from"))?;
        link_tab(opener, url, true)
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
        MenuAction::PluginCommand => {
            let Param::Plugin(choice) = param else {
                return Err("a plugin's menu entry without its plugin".to_string());
            };
            let tab_url = |id: TabId| with_shell(|s| s.entries.get(&id).map(|e| e.url.clone()));
            // Tabs' own menus: the tab and its address. Nothing of a tab but to a
            // plugin it exists for (a private tab to one holding `tabs.private`, a
            // protected container's to none), whose entries alone its menus show;
            // checked again here.
            let (offered_tab, offered_url, scope) = match (page, tab) {
                (Some(p), _) => (Some(p.tab), Some(p.page_url.clone()), Some(p.scope)),
                (None, Some(id)) => (
                    Some(id),
                    tab_url(id),
                    with_shell(|s| {
                        s.entries
                            .get(&id)
                            .map(|e| s.containers.plugin_scope(e.session))
                    }),
                ),
                _ => (None, None, Some(Scope::Open)),
            };
            let offered = menus::Offered {
                link_url: page.map(|p| p.link.as_str()).filter(|l| !l.is_empty()),
                selection_text: page.map(|p| p.selection.as_str()),
                page_url: offered_url.as_deref(),
                tab_id: offered_tab,
                image_url: page.filter(|p| p.image).map(|p| p.source.as_str()),
            };
            let context = menus::command_context(&choice.receives, &offered);
            run_plugin_command(&choice.plugin, &choice.command, context, scope)?;
        }
        MenuAction::PluginItem => {
            let (
                MenuSubject::Plugin {
                    plugin,
                    instance_key,
                },
                Param::Text(key),
            ) = (target, param)
            else {
                return Err("a plugin's menu item without its plugin or key".to_string());
            };
            plugin_widgets::menu_chosen(plugin, instance_key, key)?;
        }
        MenuAction::TabNew => run(w, Command::NewTab),
        MenuAction::WindowNew => run(w, Command::NewWindow),
        MenuAction::AppQuit => run(w, Command::Quit),
        MenuAction::TabReopen => run(w, Command::ReopenClosedTab),
        MenuAction::TabNewPrivate => run(w, Command::NewPrivateTab),
        MenuAction::TabNewPrivateGroup => run(w, Command::NewPrivateGroup),
        MenuAction::TabNewInContainer => {
            let Param::Container(container) = param else {
                return Err(need("a container"));
            };
            run(
                w,
                Command::NewContainerTab {
                    container: *container,
                },
            );
        }
        MenuAction::WorkspaceNewForContainer => {
            let Param::Container(container) = param else {
                return Err(need("a container"));
            };
            run(
                w,
                Command::NewContainerWorkspace {
                    container: *container,
                },
            );
        }
        MenuAction::GroupNewTab => run(
            w,
            Command::NewTabInGroup {
                group: group.ok_or_else(|| need("a group"))?,
            },
        ),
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
            return new_tab(w, link, open, None);
        }
        MenuAction::TabDuplicate => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            let url = tab_url(id).unwrap_or_default();
            if !is_web(&url) {
                return Err(format!("{url:?} is not a web address"));
            }
            // A copy of the tab rather than a link of it: in its session and group,
            // next to it.
            let (session, group) = with_shell(|s| s.entries.get(&id).map(|e| (e.session, e.group)))
                .ok_or_else(|| need("a tab"))?;
            return new_tab(w, &url, Open::FromOpener(session), group);
        }
        // Two selected tabs are shown side by side, the upper one on the left.
        MenuAction::TabSplit => match targets[..] {
            [left, right] => {
                activate(left, true);
                run(w, Command::SplitWith { id: right });
            }
            _ => run(
                w,
                Command::SplitWith {
                    id: tab.ok_or_else(|| need("a tab"))?,
                },
            ),
        },
        MenuAction::TabPin | MenuAction::TabUnpin => {
            let pinned = action == MenuAction::TabPin;
            // Pinning a pinned tab again would move it to the end of the pinned tabs.
            for &id in targets
                .iter()
                .filter(|&&t| entry_of(t).is_some_and(|(p, _, _)| p != pinned))
            {
                run(w, Command::SetPinned { id, pinned });
            }
        }
        MenuAction::TabMute | MenuAction::TabUnmute => {
            for &id in &targets {
                run(
                    w,
                    Command::SetMuted {
                        id,
                        muted: action == MenuAction::TabMute,
                    },
                );
            }
        }
        MenuAction::TabKeepActive | MenuAction::TabAllowSleep => {
            let keep = action == MenuAction::TabKeepActive;
            // Only web pages are offered to be kept active.
            for &id in targets
                .iter()
                .filter(|&&t| !keep || entry_of(t).is_some_and(|(_, _, web)| web))
            {
                run(w, Command::SetKeepActive { id, keep });
            }
        }
        MenuAction::TabNewGroup => {
            let leader = if targets.len() > 1 {
                group_tabs(w, &targets)?;
                // Led by the first unpinned tab (see `spaces::new_group_members`).
                with_shell(|s| {
                    in_list_order(s, w, &targets)
                        .into_iter()
                        .find(|t| s.entries.get(t).is_some_and(|e| !e.pinned))
                })
            } else {
                let id = tab.ok_or_else(|| need("a tab"))?;
                run(w, Command::NewGroup { tab: id });
                Some(id)
            };
            // The new group's name (its tab's site) is ready to be typed over.
            if let Some(id) =
                leader.and_then(|t| with_shell(|s| s.entries.get(&t).and_then(|e| e.group)))
            {
                perform_in_ui(
                    w,
                    MenuAction::GroupRename,
                    Some(&MenuTarget::Group { id }),
                    None,
                );
            }
        }
        MenuAction::TabUngroup => {
            for &id in targets
                .iter()
                .filter(|&&t| entry_of(t).is_some_and(|(_, grouped, _)| grouped))
            {
                run(
                    w,
                    Command::MoveTab {
                        id,
                        before: None,
                        workspace: None,
                        group: None,
                    },
                );
            }
        }
        MenuAction::TabMoveToWorkspace => {
            let Param::Workspace(to) = param else {
                return Err(need("a workspace"));
            };
            if targets.is_empty() {
                return Err(need("a tab"));
            }
            for &id in &targets {
                if entry_of(id).is_some_and(|(pinned, _, _)| pinned) {
                    run(w, Command::SetPinned { id, pinned: false });
                }
                run(
                    w,
                    Command::MoveTab {
                        id,
                        before: None,
                        workspace: Some(*to),
                        group: None,
                    },
                );
            }
        }
        MenuAction::TabMoveToNewWindow => {
            if targets.is_empty() {
                return Err(need("a tab"));
            }
            run(
                w,
                Command::MoveTabsToNewWindow {
                    ids: targets.clone(),
                    screen: None,
                },
            );
        }
        MenuAction::TabCopyAddress => copy_text(
            w,
            &tab_url(tab.ok_or_else(|| need("a tab"))?).unwrap_or_default(),
        ),
        MenuAction::TabCloseOthers => {
            let id = tab.ok_or_else(|| need("a tab"))?;
            let others: Vec<TabId> = with_shell(|s| {
                let workspace = s
                    .entries
                    .get(&id)
                    .map_or(s.win(w).active_workspace, |e| e.workspace);
                workspace_tabs(s, w, workspace)
                    .into_iter()
                    .filter(|t| !targets.contains(t) && s.entries.get(t).is_some_and(|e| !e.pinned))
                    .collect()
            });
            for other in others {
                close_tab(w, Some(other));
            }
        }
        // The UI page animates the row away before asking to close the tab.
        MenuAction::TabClose
        | MenuAction::GroupRename
        | MenuAction::WorkspaceRename
        | MenuAction::WorkspaceManage
        | MenuAction::ContainerPicker
        | MenuAction::HistoryShow
        | MenuAction::TabsSearch
        | MenuAction::DownloadsShow
        | MenuAction::FindNext
        | MenuAction::FindPrevious
        | MenuAction::WidgetsArrange
        | MenuAction::WorkspaceDelete
        | MenuAction::SettingToggle
        | MenuAction::SettingReset => perform_in_ui(w, action, ui, None),
        MenuAction::SettingChoose => {
            let Param::Text(value) = param else {
                return Err(need("a value"));
            };
            perform_in_ui(w, action, ui, Some(value));
        }
        MenuAction::GroupCollapse | MenuAction::GroupExpand => run(
            w,
            Command::SetGroupCollapsed {
                id: group.ok_or_else(|| need("a group"))?,
                collapsed: action == MenuAction::GroupCollapse,
            },
        ),
        MenuAction::GroupSetColor => {
            let Param::Color(color) = param else {
                return Err(need("a colour"));
            };
            run(
                w,
                Command::SetGroupColor {
                    id: group.ok_or_else(|| need("a group"))?,
                    color: *color,
                },
            );
        }
        MenuAction::GroupUngroup => run(
            w,
            Command::Ungroup {
                id: group.ok_or_else(|| need("a group"))?,
            },
        ),
        MenuAction::GroupClose => run(
            w,
            Command::CloseGroup {
                id: group.ok_or_else(|| need("a group"))?,
            },
        ),
        MenuAction::GroupMoveToWorkspace => {
            let Param::Workspace(to) = param else {
                return Err(need("a workspace"));
            };
            run(
                w,
                Command::MoveGroup {
                    id: group.ok_or_else(|| need("a group"))?,
                    before: None,
                    workspace: Some(*to),
                },
            );
        }
        // The group goes with its tabs (see `windows::move_tabs_to_window`).
        MenuAction::GroupMoveToNewWindow => {
            let id = group.ok_or_else(|| need("a group"))?;
            let ids: Vec<TabId> = with_shell(|s| {
                s.win(w)
                    .tabs
                    .ids()
                    .iter()
                    .copied()
                    .filter(|t| s.entries.get(t).is_some_and(|e| e.group == Some(id)))
                    .collect()
            });
            run(w, Command::MoveTabsToNewWindow { ids, screen: None });
        }
        MenuAction::WorkspaceNew => run(w, Command::NewWorkspace),
        MenuAction::WorkspaceSwitch => run(
            w,
            Command::SwitchWorkspace {
                id: workspace.ok_or_else(|| need("a workspace"))?.id,
                focus: true,
            },
        ),
        MenuAction::WorkspaceSetIcon | MenuAction::WorkspaceSetColor => {
            let space = workspace.ok_or_else(|| need("a workspace"))?;
            let (icon, color) = match param {
                Param::Icon(icon) => (*icon, space.color),
                Param::Color(color) => (space.icon, *color),
                _ => return Err(need("an icon or a colour")),
            };
            run(
                w,
                Command::StyleWorkspace {
                    id: space.id,
                    icon,
                    color,
                },
            );
        }
        MenuAction::ContainerNew => run(w, Command::NewContainer),
        MenuAction::ContainersManage => {
            run(w, Command::SetSettingsOpen { open: true });
            perform_in_ui(w, action, ui, None);
        }
        MenuAction::SidebarToggleCompact => run(
            w,
            Command::SetCompact {
                compact: !with_shell(|s| s.compact),
            },
        ),
        MenuAction::ThemeSystem => run(w, Command::SetFollowSystemTheme { follow: true }),
        MenuAction::ThemeLight | MenuAction::ThemeDark => {
            run(w, Command::SetFollowSystemTheme { follow: false });
            run(
                w,
                Command::SetTheme {
                    light: action == MenuAction::ThemeLight,
                },
            );
        }
        MenuAction::SettingsOpen | MenuAction::SettingsClose => run(
            w,
            Command::SetSettingsOpen {
                open: action == MenuAction::SettingsOpen,
            },
        ),
        MenuAction::KeyringsLockAll => run(
            w,
            Command::Passwords {
                action: crate::ui::commands::PasswordsAction::Lock,
            },
        ),
        MenuAction::DownloadCancel | MenuAction::DownloadCopyName => {
            let Some(MenuTarget::Download { id }) = ui else {
                return Err(need("a download"));
            };
            if action == MenuAction::DownloadCancel {
                run(w, Command::CancelDownload { id: *id });
            } else {
                let name = with_shell(|s| {
                    s.downloads
                        .iter()
                        .find(|d| d.id == *id)
                        .map(|d| d.name.clone())
                });
                copy_text(w, &name.ok_or_else(|| format!("no download {id}"))?);
            }
        }
        MenuAction::DownloadsShowFolder => run(w, Command::ShowDownloads),
        MenuAction::SplitCenter => run(w, Command::DragSplit { screen_x: None }),
        MenuAction::SplitClose => run(w, Command::CloseSplit),
        MenuAction::NavBack
        | MenuAction::NavForward
        | MenuAction::NavReload
        | MenuAction::NavStop => {
            let browser = &page.ok_or_else(|| need("a page"))?.browser;
            match action {
                MenuAction::NavBack => browser.go_back(),
                MenuAction::NavForward => browser.go_forward(),
                MenuAction::NavReload => reload_page(browser),
                _ => browser.stop_load(),
            }
        }
        MenuAction::PageCopyAddress => {
            let url = match page {
                Some(p) => p.page_url.clone(),
                None => with_shell(|s| {
                    s.win(w)
                        .tabs
                        .active()
                        .and_then(|id| s.entries.get(&id))
                        .map(|e| e.url.clone())
                })
                .unwrap_or_default(),
            };
            copy_text(w, &url);
        }
        MenuAction::PageViewSource => {
            let url = &page.ok_or_else(|| need("a page"))?.page_url;
            let source = omnibox::view_source(url)
                .ok_or_else(|| "this page has no source to show".to_string())?;
            return open_from_source(&source);
        }
        MenuAction::PageSave => {
            save_page(&page.ok_or_else(|| need("a page"))?.browser)?;
        }
        MenuAction::PagePrint => {
            let page = page.ok_or_else(|| need("a page"))?;
            if !print_page(&page.browser) {
                return Err(need("the page's browser"));
            }
        }
        MenuAction::PageInspect => {
            // Checked again here (`devtools_allowed`): developer tools on the real
            // profile would expose its cookies and storage to anything that can drive
            // them.
            let page = page.ok_or_else(|| need("a page"))?;
            let tab = tab_of(&page.browser).ok_or_else(|| need("a tab"))?;
            return open_devtools(w, tab, Some(page.point.clone()));
        }
        MenuAction::AddressPasteAndGo => {
            let frame = edit_frame(w, target).ok_or_else(|| need("the address bar"))?;
            frame.select_all();
            frame.paste();
            // Processed by the UI page after the paste, which arrives first.
            perform_in_ui(w, action, ui, None);
        }
        MenuAction::LinkOpenInNewTab => return open_web(&page.ok_or_else(|| need("a link"))?.link),
        MenuAction::LinkDownload => {
            host()?.start_download(Some(&CefString::from(page.map_or("", |p| p.link.as_str()))))
        }
        MenuAction::LinkCopy => copy_text(w, &page.ok_or_else(|| need("a link"))?.link),
        MenuAction::ImageOpenInNewTab | MenuAction::MediaOpenInNewTab => {
            return open_web(&page.ok_or_else(|| need("an image or video"))?.source);
        }
        MenuAction::ImageDownload | MenuAction::MediaDownload => host()?.start_download(Some(
            &CefString::from(page.map_or("", |p| p.source.as_str())),
        )),
        MenuAction::ImageCopy => {
            let page = page.ok_or_else(|| need("an image"))?;
            copy_image(&page.browser, &page.source)?;
        }
        MenuAction::ImageCopyAddress | MenuAction::MediaCopyAddress => {
            copy_text(w, &page.ok_or_else(|| need("an image or video"))?.source)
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
            let frame = edit_frame(w, target).ok_or_else(|| need("a text field"))?;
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
