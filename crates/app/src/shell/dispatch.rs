//! Runs the commands the UI page sends.

use super::*;

pub(super) fn with_active_browser(f: impl FnOnce(&Browser)) {
    let browser = with_shell(|s| {
        let id = s.tabs.active()?;
        s.entries.get(&id).and_then(|e| e.browser.clone())
    });
    if let Some(browser) = browser {
        f(&browser);
    }
}

/// Executes a command on the UI thread, outside any handler.
pub(super) fn run(command: Command) {
    let result = match command {
        Command::Subscribe => Ok(()),
        Command::NewTab => new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar()),
        Command::NewPrivateTab => {
            new_tab(NEW_TAB_URL, Open::Private, None).map(|()| focus_address_bar())
        }
        Command::NewPrivateGroup => new_tab(NEW_TAB_URL, Open::Private, None).and_then(|()| {
            let grouped = with_shell(|s| {
                let tab = s.tabs.active().ok_or("no active tab")?;
                new_group(s, tab).map(|()| tab)
            });
            let tab = grouped.as_ref().ok().copied();
            spaces_changed(grouped.map(|_| ()), false)
                .map(|()| {
                    let placed = tab.and_then(|t| {
                        with_shell(|s| s.entries.get(&t).map(|e| (e.group, e.workspace)))
                    });
                    if let Some((Some(group), workspace)) = placed {
                        emit(EventKind::GroupCreated, || Event::GroupCreated {
                            group,
                            workspace,
                        });
                    }
                    focus_address_bar();
                })
                .map_err(|e| format!("cannot make a private group: {e}"))
        }),
        Command::NewTabInGroup { group } => {
            match with_shell(|s| s.spaces.group(group).map(|g| g.private)) {
                Some(private) => {
                    let open = private.map_or(Open::Normal, Open::InPrivateGroup);
                    new_tab(NEW_TAB_URL, open, Some(group)).map(|()| focus_address_bar())
                }
                None => Err(format!("cannot add a tab to group {group}: no such group")),
            }
        }
        Command::OpenTab { url } => new_tab(&url, Open::Normal, None),
        Command::NewContainerTab { container } => {
            new_tab(NEW_TAB_URL, Open::InContainer(container), None).map(|()| focus_address_bar())
        }
        Command::NewContainer => containers_changed(with_shell(|s| s.containers.add().map(|_| ())))
            .map_err(|e| format!("cannot add a container: {e}")),
        Command::RenameContainer { id, name } => {
            containers_changed(with_shell(|s| s.containers.rename(id, &name)))
                .map_err(|e| format!("cannot rename container {id}: {e}"))
        }
        Command::SetContainerColor { id, color } => {
            containers_changed(with_shell(|s| s.containers.recolor(id, color)))
                .map_err(|e| format!("cannot recolor container {id}: {e}"))
        }
        Command::DeleteContainer { id } => delete_container(id),
        Command::SetWorkspaceContainer { id, container } => {
            let bound = with_shell(|s| {
                if let Some(c) = container {
                    s.containers.bindable(c, &passwords::unlocked_keyrings(s))?;
                }
                s.spaces.set_container(id, container)
            });
            spaces_changed(bound, true)
                .map_err(|e| format!("cannot set the container of workspace {id}: {e}"))
        }
        Command::DismissNotice => {
            with_shell(|s| s.notice = None);
            push_state();
            Ok(())
        }
        Command::CloseTab { id } => {
            close_tab(id);
            Ok(())
        }
        Command::Activate { id, focus } => {
            activate(id, focus);
            Ok(())
        }
        Command::SetPinned { id, pinned } => {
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
        Command::MoveTab {
            id,
            before,
            workspace,
            group,
        } => match with_shell(|s| move_tab(s, id, before, workspace, group)) {
            Ok(left_screen) => {
                if let Some(to) = with_shell(|s| s.entries.get(&id).map(|e| e.workspace)) {
                    emit(EventKind::TabMoved, || Event::TabMoved {
                        tab: id,
                        before,
                        workspace: to,
                        group,
                    });
                }
                // The active tab went to another workspace: show one of this workspace.
                if left_screen {
                    show_workspace(with_shell(|s| s.active_workspace), true)
                } else {
                    push_state();
                    Ok(())
                }
            }
            Err(e) => {
                push_state();
                Err(format!("cannot move tab {id}: {e}"))
            }
        },
        Command::NextTab | Command::PreviousTab => {
            let step = if command == Command::NextTab { 1 } else { -1 };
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
        Command::NewWorkspace => {
            let added = with_shell(|s| {
                let id = s.spaces.add_workspace()?;
                s.active_workspace = id;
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
                    new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar())
                }
                Err(e) => Err(format!("cannot add a workspace: {e}")),
            }
        }
        Command::ToggleBookmark { id } => {
            let toggled = with_shell(|s| {
                let entry = s.entries.get(&id).ok_or_else(|| format!("no tab {id}"))?;
                let (url, title) = (entry.url.clone(), entry.title.clone());
                bookmarks::toggle(&mut s.bookmarks, &url, &title)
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
        Command::NewContainerWorkspace { container } => {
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
                s.active_workspace = id;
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
                    new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar())
                }
                Err(e) => Err(format!(
                    "cannot add a workspace for container {container}: {e}"
                )),
            }
        }
        Command::SwitchWorkspace { id, focus } => {
            let (known, switched) = with_shell(|s| {
                let known = s.spaces.has_workspace(id);
                let switched = known && s.active_workspace != id;
                if known {
                    s.active_workspace = id;
                }
                (known, switched)
            });
            if switched {
                emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                    workspace: id,
                });
            }
            if known {
                show_workspace(id, focus)
            } else {
                Err(format!(
                    "cannot switch to workspace {id}: no such workspace"
                ))
            }
        }
        Command::SwitchWorkspaceAt { index } => {
            match with_shell(|s| s.spaces.workspaces().get(index).map(|w| w.id)) {
                Some(id) => {
                    post(Command::SwitchWorkspace { id, focus: true });
                    Ok(())
                }
                // Alt+digit beyond the last workspace does nothing, like Ctrl+9 with few tabs.
                None => Ok(()),
            }
        }
        Command::RenameWorkspace { id, name } => {
            spaces_changed(with_shell(|s| s.spaces.rename_workspace(id, &name)), true)
                .map(|()| {
                    if let Some(name) = with_shell(|s| workspace_name(s, id)) {
                        emit(EventKind::WorkspaceRenamed, || Event::WorkspaceRenamed {
                            workspace: id,
                            name,
                        });
                    }
                })
                .map_err(|e| format!("cannot rename workspace {id}: {e}"))
        }
        Command::DeleteWorkspace { id } => {
            let removed = with_shell(|s| {
                s.spaces.remove_workspace(id)?;
                let tabs = workspace_tabs(s, id);
                let shown = s.active_workspace == id;
                if shown {
                    s.active_workspace = s.spaces.first();
                }
                Ok::<_, String>((tabs, shown.then_some(s.active_workspace)))
            });
            match removed {
                Ok((tabs, switch_to)) => {
                    save_settings();
                    emit(EventKind::WorkspaceDeleted, || Event::WorkspaceDeleted {
                        workspace: id,
                    });
                    if let Some(workspace) = switch_to {
                        emit(EventKind::WorkspaceSwitched, || Event::WorkspaceSwitched {
                            workspace,
                        });
                    }
                    // Show another workspace first, so closing the tabs never leaves the
                    // window without a tab on screen.
                    let shown = switch_to.map_or(Ok(()), |w| show_workspace(w, true));
                    for tab in tabs {
                        close_tab(Some(tab));
                    }
                    push_state();
                    shown
                }
                Err(e) => Err(format!("cannot delete workspace {id}: {e}")),
            }
        }
        Command::MoveWorkspace { id, before } => {
            spaces_changed(with_shell(|s| s.spaces.move_workspace(id, before)), true)
                .map(|()| {
                    emit(EventKind::WorkspaceMoved, || Event::WorkspaceMoved {
                        workspace: id,
                        before,
                    })
                })
                .map_err(|e| format!("cannot move workspace {id}: {e}"))
        }
        Command::StyleWorkspace { id, icon, color } => spaces_changed(
            with_shell(|s| s.spaces.style_workspace(id, icon, color)),
            true,
        )
        .map(|()| {
            emit(EventKind::WorkspaceStyled, || Event::WorkspaceStyled {
                workspace: id,
                icon: wire_name(icon),
                color: wire_name(color),
            })
        })
        .map_err(|e| format!("cannot restyle workspace {id}: {e}")),
        Command::NewGroup { tab } => spaces_changed(with_shell(|s| new_group(s, tab)), false)
            .map(|()| {
                let placed = with_shell(|s| s.entries.get(&tab).map(|e| (e.group, e.workspace)));
                if let Some((Some(group), workspace)) = placed {
                    emit(EventKind::GroupCreated, || Event::GroupCreated {
                        group,
                        workspace,
                    });
                }
            })
            .map_err(|e| format!("cannot group tab {tab}: {e}")),
        Command::RenameGroup { id, name } => {
            spaces_changed(with_shell(|s| s.spaces.rename_group(id, &name)), false)
                .map(|()| {
                    if let Some(name) = with_shell(|s| group_name(s, id)) {
                        emit(EventKind::GroupRenamed, || Event::GroupRenamed {
                            group: id,
                            name,
                        });
                    }
                })
                .map_err(|e| format!("cannot rename group {id}: {e}"))
        }
        Command::SetGroupColor { id, color } => {
            spaces_changed(with_shell(|s| s.spaces.color_group(id, color)), false)
                .map(|()| {
                    emit(EventKind::GroupRecoloured, || Event::GroupRecoloured {
                        group: id,
                        color: wire_name(color),
                    })
                })
                .map_err(|e| format!("cannot recolor group {id}: {e}"))
        }
        Command::SetGroupCollapsed { id, collapsed } => spaces_changed(
            with_shell(|s| s.spaces.collapse_group(id, collapsed)),
            false,
        )
        .map(|()| {
            emit(EventKind::GroupCollapsed, || Event::GroupCollapsed {
                group: id,
                collapsed,
            })
        })
        .map_err(|e| format!("cannot collapse group {id}: {e}")),
        Command::MoveGroup {
            id,
            before,
            workspace,
        } => match with_shell(|s| move_group(s, id, before, workspace)) {
            Ok(left_screen) => {
                if let Some(to) = with_shell(|s| s.spaces.group(id).map(|g| g.workspace)) {
                    emit(EventKind::GroupMoved, || Event::GroupMoved {
                        group: id,
                        before,
                        workspace: to,
                    });
                }
                // The active tab went to another workspace: show one of this workspace.
                if left_screen {
                    show_workspace(with_shell(|s| s.active_workspace), true)
                } else {
                    push_state();
                    Ok(())
                }
            }
            Err(e) => {
                push_state();
                Err(format!("cannot move group {id}: {e}"))
            }
        },
        Command::Ungroup { id } => spaces_changed(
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
        .map_err(|e| format!("cannot ungroup {id}: {e}")),
        Command::CloseGroup { id } => {
            let members: Vec<TabId> = with_shell(|s| {
                s.tabs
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
                    close_tab(Some(tab));
                }
                emit(EventKind::GroupClosed, || Event::GroupClosed { group: id });
                Ok(())
            }
        }
        Command::SplitWith { id } => {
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
        Command::DragSplit { screen_x } => drag_split(screen_x).map(|()| {
            emit(EventKind::SplitResized, || Event::SplitResized {
                // The ratio is clamped to [MIN_SPLIT, 1 - MIN_SPLIT].
                percent: (with_shell(|s| s.split_ratio).unwrap_or(0.5) * 100.0).round() as u32,
            })
        }),
        Command::ToggleDevTools => toggle_devtools(),
        Command::CloseDevTools => devtools_allowed().map(|()| slide_devtools_out()),
        Command::SetDockSide { side } => devtools_allowed().map(|()| {
            set_dock_side(side);
            push_state();
            save_settings();
        }),
        Command::DragDock { screen } => devtools_allowed()
            .and_then(|()| drag_dock(screen))
            .map(|()| save_dock_later()),
        Command::CloseSplit => {
            let (active, was_split) = with_shell(|s| (s.tabs.active(), s.split.take().is_some()));
            if let Some(active) = active {
                activate(active, true);
            }
            if was_split {
                emit(EventKind::SplitClosed, || Event::SplitClosed {});
            }
            Ok(())
        }
        Command::Navigate { input } => with_shell(|s| {
            let engine = default_engine(s);
            let template = Template::parse(engine.search_url)
                .map_err(|e| format!("cannot search with {}: the search URL {e}", engine.name))?;
            omnibox::resolve(&input, template, &s.custom_engines).map_err(|refused| {
                // Shown to the user: the input is neither opened nor searched. The input
                // itself is not repeated, in the notice or in the log.
                let message = refused.to_string();
                s.notice = Some(format!("{}{}.", message[..1].to_uppercase(), &message[1..]));
                format!("address bar input refused: {message}")
            })
        })
        .inspect_err(|_| push_state())
        .map(|resolved| {
            if let Some(url) = resolved {
                with_active_browser(|b| {
                    if let Some(frame) = b.main_frame() {
                        frame.load_url(Some(&CefString::from(url.as_str())));
                    }
                });
                focus_active_tab();
            }
        }),
        Command::Back => {
            with_active_browser(|b| b.go_back());
            Ok(())
        }
        Command::Forward => {
            with_active_browser(|b| b.go_forward());
            Ok(())
        }
        Command::Reload => {
            with_active_browser(|b| b.reload());
            Ok(())
        }
        Command::Stop => {
            with_active_browser(|b| b.stop_load());
            Ok(())
        }
        Command::FocusFind => {
            let (view, subscriber) = with_shell(|s| (s.ui_view.clone(), s.subscriber.clone()));
            if let Some(view) = view {
                View::from(&view).request_focus();
            }
            if let Some(subscriber) = subscriber {
                send(&subscriber, r#"{"type":"focus-find"}"#);
            }
            Ok(())
        }
        Command::Find {
            text,
            forward,
            next,
        } => {
            if text.is_empty() {
                with_active_browser(|b| {
                    if let Some(host) = b.host() {
                        host.stop_finding(1);
                    }
                });
                with_shell(|s| s.find = None);
                push_state();
                end_search();
            } else {
                with_active_browser(|b| {
                    if let Some(host) = b.host() {
                        let text = CefString::from(text.as_str());
                        host.find(Some(&text), i32::from(forward), 0, i32::from(next));
                    }
                });
                let started = with_shell(|s| {
                    let active = s.tabs.active()?;
                    (s.searching != Some(active)).then(|| {
                        s.searching = Some(active);
                        active
                    })
                });
                if let Some(tab) = started {
                    emit(EventKind::FindStarted, || Event::FindStarted { tab });
                }
            }
            Ok(())
        }
        Command::StopFind => {
            with_active_browser(|b| {
                if let Some(host) = b.host() {
                    host.stop_finding(1);
                }
            });
            with_shell(|s| s.find = None);
            push_state();
            end_search();
            Ok(())
        }
        Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
            let target = with_shell(|s| {
                let entry = s.entries.get_mut(&s.tabs.active()?)?;
                let level = match command {
                    Command::ZoomIn => zoom::step(entry.zoom, true)?,
                    Command::ZoomOut => zoom::step(entry.zoom, false)?,
                    _ => 0.0,
                };
                entry.zoom = level;
                Some((entry.browser.clone()?, level))
            });
            if let Some((browser, level)) = target {
                if let Some(host) = browser.host() {
                    host.set_zoom_level(level);
                }
                push_state();
                if let Some(tab) = tab_of(&browser) {
                    emit(EventKind::NavigationZoomChanged, || {
                        Event::NavigationZoomChanged {
                            tab,
                            // Bounded by the largest zoom step (500 %).
                            percent: zoom::percent(level).round() as u32,
                        }
                    });
                }
            }
            Ok(())
        }
        // In the session it was closed in: a container tab goes back to its container.
        Command::ReopenClosedTab => match with_shell(|s| s.closed.pop()) {
            Some((url, session)) => new_tab(&url, Open::FromOpener(session), None),
            None => Ok(()),
        },
        Command::SetMuted { id, muted } => {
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
        Command::MinimizeWindow => match with_shell(|s| s.window.clone()) {
            Some(window) => {
                window.minimize();
                Ok(())
            }
            None => Err("cannot minimize: the window is not ready".to_string()),
        },
        Command::ToggleMaximizeWindow => match with_shell(|s| s.window.clone()) {
            Some(window) if window.is_maximized() == 1 => {
                window.restore();
                Ok(())
            }
            Some(window) => {
                window.maximize();
                Ok(())
            }
            None => Err("cannot maximize: the window is not ready".to_string()),
        },
        Command::CloseWindow => match with_shell(|s| s.window.clone()) {
            Some(window) => {
                window.close();
                Ok(())
            }
            None => Err("cannot close: the window is not ready".to_string()),
        },
        Command::SetCompact { compact } => {
            let (view, window) = with_shell(|s| {
                s.compact = compact;
                (s.ui_view.clone(), s.window.clone())
            });
            // The UI view's preferred width depends on `compact`; relayout to apply it.
            if let Some(view) = view {
                View::from(&view).invalidate_layout();
            }
            if let Some(window) = window {
                window.layout();
            }
            push_state();
            save_settings();
            emit(EventKind::WindowCompactChanged, || {
                Event::WindowCompactChanged { compact }
            });
            Ok(())
        }
        Command::SetAddressBar { position } => {
            with_shell(|s| s.address_bar = position);
            ensure_top_bar();
            apply_layout();
            settings_changed(Setting::AddressBar)
        }
        Command::SetAppearance {
            accent,
            density,
            corners,
            glass,
        } => {
            with_shell(|s| {
                s.accent = accent;
                s.density = density;
                s.corners = corners;
                s.glass = glass;
            });
            settings_changed(Setting::Appearance)
        }
        Command::SetSidebarSide { side } => {
            with_shell(|s| s.sidebar_side = side);
            apply_layout();
            settings_changed(Setting::SidebarSide)
        }
        Command::AnswerPrompt { id, accept, text } => answer_prompt(id, accept, &text),
        Command::Suggest { input } => {
            with_shell(|s| {
                let open: Vec<(TabId, &str, &str)> = s
                    .tabs
                    .ids()
                    .iter()
                    .filter_map(|id| {
                        // Private pages are never suggested, not even as open tabs.
                        s.entries
                            .get(id)
                            .filter(|e| e.session.records_history())
                            .map(|e| (*id, e.url.as_str(), e.title.as_str()))
                    })
                    .collect();
                let found = history::suggest(&s.history, &open, &input, MAX_SUGGESTIONS);
                s.suggestions = found
                    .into_iter()
                    .map(|f| UiSuggestion {
                        kind: if f.tab.is_some() {
                            SuggestionKind::Tab
                        } else {
                            SuggestionKind::History
                        },
                        url: f.url,
                        title: f.title,
                        tab: f.tab,
                    })
                    .collect();
            });
            ask_for_suggestions(&input);
            push_state();
            Ok(())
        }
        Command::SetTheme { light } => {
            LIGHT_THEME.store(light, Ordering::Relaxed);
            let (window, content, masks) =
                with_shell(|s| (s.window.clone(), s.content.clone(), s.corner_masks.clone()));
            if let Some(window) = window {
                View::from(&window).set_background_color(background());
            }
            if let Some(content) = content {
                View::from(&content).set_background_color(background());
            }
            for mask in masks {
                let button = mask.overlay.contents_view().and_then(|v| v.as_button());
                if let Some(button) = button.and_then(|b| b.as_label_button()) {
                    paint_corner(&button, mask.corner);
                }
            }
            let (panels, dock_masks, devtools) = with_shell(|s| {
                let d = &s.dock;
                let panels: Vec<View> = [&s.stage, &d.spacer, &d.panel, &d.column]
                    .into_iter()
                    .filter_map(|p| p.as_ref().map(View::from))
                    .collect();
                let devtools: Vec<Browser> = s
                    .entries
                    .values()
                    .filter_map(|e| e.devtools_browser.clone())
                    .collect();
                (panels, d.masks.clone(), devtools)
            });
            for panel in panels {
                panel.set_background_color(background());
            }
            for (corner, mask) in dock_masks {
                let button = mask.contents_view().and_then(|v| v.as_button());
                if let Some(button) = button.and_then(|b| b.as_label_button()) {
                    paint_corner(&button, corner);
                }
            }
            for browser in &devtools {
                theme_devtools(browser);
            }
            push_state();
            save_settings();
            emit(EventKind::WindowThemeChanged, || {
                Event::WindowThemeChanged { light }
            });
            Ok(())
        }
        Command::SetFollowSystemTheme { follow } => {
            with_shell(|s| s.follow_system = follow);
            settings_changed(Setting::FollowSystemTheme)
        }
        Command::SetSettingsOpen { open } => {
            show_settings(open);
            Ok(())
        }
        Command::SetSearchEngine { engine } => {
            if with_shell(|s| search::engine(engine, &s.custom_engines).is_some()) {
                with_shell(|s| s.search = engine);
                settings_changed(Setting::SearchEngine)
            } else {
                Err(format!(
                    "cannot search with {engine:?}: there is no such engine"
                ))
            }
        }
        Command::SaveSearchEngine {
            id,
            name,
            search_url,
            suggest_url,
            keyword,
        } => with_shell(|s| {
            search::saved(
                &s.custom_engines,
                id,
                name,
                search_url,
                suggest_url,
                keyword,
            )
            .map(|engines| s.custom_engines = engines)
            .map_err(|e| format!("cannot save the search engine: {e}"))
        })
        .and_then(|()| settings_changed(Setting::SearchEngines)),
        Command::RemoveSearchEngine { id } => {
            let removed = with_shell(|s| {
                let before = s.custom_engines.len();
                s.custom_engines.retain(|e| e.id != id);
                if s.search == EngineId::Custom(CustomRef { custom: id }) {
                    s.search = EngineId::default();
                }
                s.custom_engines.len() < before
            });
            if removed {
                settings_changed(Setting::SearchEngines)
            } else {
                Err(format!(
                    "cannot remove search engine {id}: there is no such engine"
                ))
            }
        }
        Command::SetRemoteSuggestions { enabled } => {
            let request = with_shell(|s| {
                s.remote_suggestions = enabled;
                if enabled {
                    return None;
                }
                s.suggestions.retain(|x| x.kind != SuggestionKind::Search);
                s.suggest_pending.take().and_then(|p| p.request)
            });
            if let Some(request) = request {
                request.cancel();
            }
            settings_changed(Setting::RemoteSuggestions)
        }
        Command::SetAdBlocking { enabled } => {
            with_shell(|s| s.ad_blocking = enabled);
            shield::set_enabled(enabled);
            settings_changed(Setting::AdBlocking)
        }
        Command::SetFilterList { list, enabled } => {
            let lists = with_shell(|s| {
                s.filter_lists.retain(|l| *l != list);
                if enabled {
                    s.filter_lists.push(list);
                }
                s.filter_lists.clone()
            });
            shield::configure(lists);
            settings_changed(Setting::FilterLists)
        }
        Command::UpdateFilterLists => {
            shield::update_now();
            Ok(())
        }
        Command::SetSiteAllowed { allowed } => {
            let active = with_shell(|s| {
                let id = s.tabs.active()?;
                s.entries
                    .get(&id)
                    .map(|e| (e.url.clone(), e.browser.clone()))
            });
            match active.and_then(|(url, browser)| Some((shield::site(&url)?, browser))) {
                Some((site, browser)) => {
                    shield::set_site_allowed(&site, allowed);
                    // Rules already applied to the page stay until it loads again.
                    if let Some(browser) = browser {
                        browser.reload();
                    }
                    push_state();
                    Ok(())
                }
                None => {
                    Err("the active tab shows no web page whose site could be allowed".to_string())
                }
            }
        }
        Command::SetDownloadDir { path } => match path.map(std::path::PathBuf::from) {
            Some(dir) if !dir.is_absolute() => Err(format!(
                "cannot save downloads in {}: not an absolute path",
                dir.display()
            )),
            custom => {
                let dir = match &custom {
                    Some(dir) => Some(dir.clone()),
                    None => download_directory()
                        .map_err(|e| {
                            eprintln!(
                                "warning: no download directory ({e}); downloads are disabled"
                            )
                        })
                        .ok(),
                };
                with_shell(|s| {
                    s.custom_download_dir = custom;
                    s.download_dir = dir;
                });
                settings_changed(Setting::DownloadDir)
            }
        },
        Command::SetMemoryBudget { mib } => set_memory_budget(mib),
        Command::CancelDownload { id } => {
            match with_shell(|s| {
                s.downloads
                    .iter_mut()
                    .find(|d| d.id == id)
                    .map(|d| d.cancel.take())
            }) {
                Some(Some(callback)) => {
                    callback.cancel();
                    Ok(())
                }
                Some(None) => Err(format!("cannot cancel download {id}: it is not running")),
                None => Err(format!("cannot cancel download {id}: no such download")),
            }
        }
        Command::OpenDownload { id } => {
            let found = with_shell(|s| {
                s.downloads
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| (d.state, d.path.clone()))
            });
            match found {
                Some((DownloadState::Done, path)) => match downloads::file_url(&path) {
                    Some(url) => new_tab(&url, Open::Normal, None),
                    None => Err(format!(
                        "cannot open download {id}: its path is not absolute"
                    )),
                },
                Some(_) => Err(format!("cannot open download {id}: it has not finished")),
                None => Err(format!("cannot open download {id}: no such download")),
            }
        }
        Command::DeleteDownload { id } => {
            let removed = with_shell(|s| {
                let index = s
                    .downloads
                    .iter()
                    .position(|d| d.id == id)
                    .ok_or_else(|| "no such download".to_string())?;
                if s.downloads[index].state == DownloadState::Running {
                    return Err("it is still running; cancel it first".to_string());
                }
                Ok(s.downloads.remove(index))
            });
            match removed {
                Ok(entry) => {
                    push_state();
                    // A canceled download left no file behind. The file is removed on a
                    // thread of its own: the UI thread does no file I/O.
                    if entry.state == DownloadState::Done {
                        let path = entry.path;
                        let spawned = std::thread::Builder::new()
                            .name("delete-download".into())
                            .spawn(move || {
                                if let Err(e) = std::fs::remove_file(&path) {
                                    eprintln!("error: cannot delete download {id}: {e}");
                                }
                            });
                        if let Err(e) = spawned {
                            eprintln!("error: cannot delete download {id}: no thread for it: {e}");
                        }
                    }
                    Ok(())
                }
                Err(e) => Err(format!("cannot delete download {id}: {e}")),
            }
        }
        Command::ShowDownloads => match with_shell(|s| s.download_dir.clone()) {
            Some(dir) => open_directory(&dir),
            None => Err("cannot show downloads: no download directory".to_string()),
        },
        Command::Home => with_shell(|s| match s.search {
            EngineId::Builtin(engine) => Ok(engine.home_url().to_string()),
            EngineId::Custom(_) => {
                let engine = default_engine(s);
                Template::parse(engine.search_url)
                    .map(|t| format!("{}/", t.origin()))
                    .map_err(|e| {
                        format!(
                            "cannot open the start page of {}: the search URL {e}",
                            engine.name
                        )
                    })
            }
        })
        .map(|home| {
            with_active_browser(|b| {
                if let Some(frame) = b.main_frame() {
                    frame.load_url(Some(&CefString::from(home.as_str())));
                }
            });
            focus_active_tab();
        }),
        Command::FocusAddressBar => {
            focus_address_bar();
            Ok(())
        }
        Command::RunAction { action } => run_action(action),
        Command::Gesture { gesture, clipboard } => {
            match gesture {
                Gesture::SidebarEmptyMiddleClick => {
                    emit(EventKind::GestureSidebarEmptyMiddleClick, || {
                        Event::GestureSidebarEmptyMiddleClick {}
                    })
                }
                Gesture::SidebarEmptyDoubleClick => {
                    emit(EventKind::GestureSidebarEmptyDoubleClick, || {
                        Event::GestureSidebarEmptyDoubleClick {}
                    })
                }
            }
            match with_shell(|s| s.gestures.action(gesture)) {
                Some(actions::Action::OpenTabFromClipboard) => {
                    open_tab_from_clipboard(clipboard.as_deref())
                }
                Some(action) => run_action(action),
                None => Ok(()),
            }
        }
        Command::RecordShortcut { action } => {
            with_shell(|s| {
                s.recording = action;
                s.shortcut_notice = None;
            });
            push_state();
            Ok(())
        }
        Command::BindShortcut {
            action,
            chord,
            replace,
        } => match chord.parse::<Chord>() {
            Ok(chord) => bind_shortcut(action, chord, replace),
            Err(e) => Err(format!("cannot bind a shortcut to {action:?}: {e}")),
        },
        Command::UnbindShortcut { action, chord } => match chord.parse::<Chord>() {
            Ok(chord) => {
                with_shell(|s| {
                    s.keymap.unbind(action, chord);
                    s.shortcut_notice = None;
                });
                settings_changed(Setting::Shortcuts)
            }
            Err(e) => Err(format!("cannot unbind a shortcut of {action:?}: {e}")),
        },
        Command::ResetShortcuts { action } => {
            with_shell(|s| {
                s.keymap.reset(action);
                s.shortcut_notice = None;
            });
            settings_changed(Setting::Shortcuts)
        }
        Command::SetGesture { gesture, action } => {
            with_shell(|s| s.gestures.set(gesture, action));
            settings_changed(Setting::Gestures)
        }
        Command::OpenMenu {
            target,
            x,
            y,
            top_bar,
        } => open_ui_menu(target, x, y, top_bar),
        Command::ChooseMenuItem { menu, item } => choose_menu_item(menu, item),
        Command::CloseMenu { menu, refocus } => {
            close_menu(menu, refocus);
            Ok(())
        }
        Command::LayoutMenu { menu, root, subs } => layout_menu(menu, root, &subs),
        Command::MenuPanels { menu, open } => open_menu_panels(menu, &open),
        Command::ShowSurface { token, veil } => {
            show_surface(token, veil.as_deref());
            Ok(())
        }
        Command::SurfaceDrawn { token } => {
            hide_veil(Some(token));
            Ok(())
        }
        Command::ReleaseSurface { token } => {
            release_surface(token);
            Ok(())
        }
        Command::PlaceDropdown { area } => place_dropdown(area),
        Command::OpenSiteCard {
            card,
            anchor,
            field,
            top_bar,
        } => open_site_card(card, anchor, field, top_bar),
        Command::CloseSiteCard { card, refocus } => {
            close_site_card(card, refocus);
            Ok(())
        }
        Command::LayoutSiteCard { card, size } => layout_site_card(card, size),
        Command::ClearSiteData { card } => clear_site_data(card),
        Command::SiteCardAction {
            card,
            section,
            key,
            on,
        } => card_action(card, &section, &key, on),
        Command::DeleteCookie { card, index } => delete_card_cookie(card, index),
        Command::ClearSiteStorage { card, storage } => clear_card_storage(card, storage),
        Command::CopyCertificate { card, index } => copy_card_certificate(card, index),
        Command::PasswordCard { token, action } => passwords::card_action(token, action),
        Command::LayoutPasswordCard { token, size } => passwords::layout_card(token, size),
        Command::Passwords { action } => passwords::run_settings(action),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
    }
}
