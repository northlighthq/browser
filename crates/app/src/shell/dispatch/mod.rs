//! Running commands: every command from the UI page, a menu or a hotkey runs here, as its
//! own UI-thread task, outside any CEF handler.

use super::*;

mod appearance;
mod navigation;
mod options;
#[cfg(target_os = "linux")]
mod plugin;
mod shortcut;
mod space;
mod tab;
use appearance::*;
pub(super) use appearance::{cycle_sidebar, overridden, set_sidebar_hidden, theme_refusal};
pub(super) use navigation::reload_page;
use navigation::*;
use options::*;
#[cfg(target_os = "linux")]
pub(super) use options::{save_search_engine, set_download_dir, set_search_engine};
#[cfg(target_os = "linux")]
pub(super) use plugin::carry;
use shortcut::*;
pub(super) use space::group_tabs;
use space::*;
pub(super) use tab::set_pinned;
use tab::*;

/// Posts `task` to run on the UI thread after `delay_ms`.
pub(super) fn schedule(mut task: Task, delay_ms: i64) {
    if post_delayed_task(ThreadId::UI, Some(&mut task), delay_ms) != 1 {
        eprintln!(
            "error: cannot schedule a task on the UI thread in {delay_ms} ms; it will not run"
        );
    }
}

/// Executes a command on the UI thread, outside any handler.
pub(super) fn run(command: Command) {
    let result = match command {
        Command::Subscribe => Ok(()),
        Command::NewTab => new_blank_tab(Open::Normal, None),
        Command::NewPrivateTab => new_blank_tab(Open::Private, None),
        Command::NewPrivateGroup => new_private_group(),
        Command::NewTabInGroup { group } => new_tab_in_group(group),
        Command::OpenTab { url } => new_tab(&url, Open::Normal, None),
        Command::NewContainerTab { container } => new_blank_tab(Open::InContainer(container), None),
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
        Command::SetContainerProtection { id, protection } => {
            passwords::set_protection(id, protection)
                .map_err(|e| format!("cannot change the protection of container {id}: {e}"))
        }
        Command::DeleteContainer { id } => delete_container(id),
        Command::SetWorkspaceContainer { id, container } => set_workspace_container(id, container),
        Command::DismissNotice => dismiss_notice(),
        Command::RestoreContainerTabs { container, restore } => {
            passwords::answer_offer(container, restore)
        }
        Command::RestoreSession { answer } => session_restore::answer(answer),
        Command::SetRestoreMode { mode } => session_restore::set_mode(mode),
        Command::DismissCrashLoop { start_normally } => {
            session_restore::dismiss_crash_loop(start_normally)
        }
        Command::CloseTab { id: None } => close_selection_or_active(),
        Command::CloseTab { id } => {
            close_tab(id);
            Ok(())
        }
        Command::CloseTabs { ids } => close_tabs(&ids),
        Command::CloseTabUnprompted => close_card_tab_unprompted(),
        Command::Activate { id, focus } => {
            activate(id, focus);
            Ok(())
        }
        Command::SetPinned { id, pinned } => set_pinned(id, pinned),
        Command::MoveTabs {
            ids,
            before,
            workspace,
            group,
        } => place_stack(ids, before, workspace, group),
        Command::SelectTab { id, mode } => select_tab(id, mode),
        Command::ClearSelection => clear_selection(),
        Command::MoveTab {
            id,
            before,
            workspace,
            group,
        } => place_tab(id, before, workspace, group),
        Command::NextTab => step_tab(1),
        Command::PreviousTab => step_tab(-1),
        Command::NewWorkspace => new_workspace(),
        Command::ToggleBookmark { id } => toggle_bookmark(id),
        Command::NewContainerWorkspace { container } => new_container_workspace(container),
        Command::SwitchWorkspace { id, focus } => switch_workspace(id, focus),
        Command::SwitchWorkspaceAt { index } => switch_workspace_at(index),
        Command::RenameWorkspace { id, name } => rename_workspace(id, name),
        Command::DeleteWorkspace { id } => delete_workspace(id),
        Command::MoveWorkspace { id, before } => move_workspace(id, before),
        Command::StyleWorkspace { id, icon, color } => style_workspace(id, icon, color),
        Command::NewGroup { tab } => group_tab(tab),
        Command::RenameGroup { id, name } => rename_group(id, name),
        Command::SetGroupColor { id, color } => set_group_color(id, color),
        Command::SetGroupCollapsed { id, collapsed } => set_group_collapsed(id, collapsed),
        Command::MoveGroup {
            id,
            before,
            workspace,
        } => place_group(id, before, workspace),
        Command::Ungroup { id } => ungroup(id),
        Command::CloseGroup { id } => close_group(id),
        Command::SplitWith { id } => split_with(id),
        Command::DragSplit { screen_x } => resize_split(screen_x),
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
        Command::CloseSplit => close_split(),
        Command::Navigate { input } => navigate(input),
        Command::Back => {
            with_active_browser(|b| b.go_back());
            Ok(())
        }
        Command::Forward => {
            with_active_browser(|b| b.go_forward());
            Ok(())
        }
        Command::Reload => {
            with_active_browser(reload_page);
            Ok(())
        }
        Command::ReloadBypassingCache => {
            with_active_browser(|b| b.reload_ignore_cache());
            Ok(())
        }
        Command::Stop => {
            with_active_browser(|b| b.stop_load());
            Ok(())
        }
        Command::FocusFind => focus_find(),
        Command::Print => {
            with_active_browser(|b| {
                print_page(b);
            });
            Ok(())
        }
        Command::Find {
            text,
            forward,
            next,
        } => find(text, forward, next),
        Command::StopFind => stop_find(),
        Command::ZoomIn => zoom_active_tab(Some(true)),
        Command::ZoomOut => zoom_active_tab(Some(false)),
        Command::ZoomReset => zoom_active_tab(None),
        Command::ReopenClosedTab => reopen_closed_tab(),
        Command::SetMuted { id, muted } => set_muted(id, muted),
        Command::SetKeepActive { id, keep } => set_keep_active(id, keep),
        Command::MinimizeWindow => minimize_window(),
        Command::ToggleMaximizeWindow => toggle_maximize_window(),
        Command::CloseWindow => close_window(),
        Command::SetCompact { compact } => set_compact(compact),
        Command::SetReplacements { enabled } => set_replacements(enabled),
        Command::SetAddressBar { position } => set_address_bar(position),
        Command::SetSidebarSide { side } => set_sidebar_side(side),
        Command::SetNewTabPosition { position } => set_new_tab_position(position),
        Command::SetAppearance {
            accent,
            density,
            corners,
            glass,
        } => set_appearance(accent, density, corners, glass),
        Command::AnswerPrompt {
            id,
            accept,
            text,
            remember,
        } => answer_prompt(id, accept, &text, remember),
        Command::Suggest { input } => update_suggestions(input),
        Command::SetTheme { light } => set_theme(light),
        Command::ChooseTheme { id } => choose_theme(&id),
        Command::SetThemeOverride {
            light,
            token,
            value,
        } => set_theme_override(light, &token, value.as_deref()),
        Command::ResetThemeOverrides => reset_theme_overrides(),
        Command::ExportTheme { name } => export_theme(&name),
        Command::SetReducedMotion { reduced } => set_reduced_motion(reduced),
        Command::SetFollowSystemTheme { follow } => set_follow_system_theme(follow),
        Command::SetSettingsOpen { open } => {
            show_settings(open);
            Ok(())
        }
        Command::SetSearchEngine { engine } => set_search_engine(engine),
        Command::SaveSearchEngine {
            id,
            name,
            search_url,
            suggest_url,
            keyword,
        } => save_search_engine(id, name, search_url, suggest_url, keyword),
        Command::RemoveSearchEngine { id } => remove_search_engine(id),
        Command::SetRemoteSuggestions { enabled } => set_remote_suggestions(enabled),
        Command::SetAdBlocking { enabled } => set_ad_blocking(enabled),
        Command::SetPrivacy { privacy } => set_privacy(privacy),
        Command::SetScamProtection { scam } => set_scam_protection(scam),
        Command::AnswerWarning { id, answer } => answer_warning(id, answer),
        Command::SetFilterList { list, enabled } => set_filter_list(list, enabled),
        Command::UpdateFilterLists => {
            shield::update_now();
            Ok(())
        }
        Command::SetSiteAllowed { allowed } => set_site_allowed(allowed),
        Command::SetDownloadDir { path } => set_download_dir(path),
        Command::SetMemoryBudget { mib } => set_memory_budget(mib),
        Command::SetChromiumOption { id, on } => set_chromium_option(&id, on),
        Command::ResetChromiumOptions => reset_chromium_options(),
        #[cfg(target_os = "linux")]
        Command::PluginGrant {
            plugin,
            capability,
            granted,
        } => plugin_hosts::grant(&plugin, &capability, granted),
        #[cfg(target_os = "linux")]
        Command::PluginSetting { plugin, key, value } => {
            plugin_hosts::set_setting(&plugin, &key, &value)
        }
        #[cfg(target_os = "linux")]
        Command::PluginHost {
            plugin,
            host,
            allow,
        } => plugin_hosts::answer_host(&plugin, &host, allow),
        #[cfg(target_os = "linux")]
        Command::PluginEvent { plugin, kind, on } => plugin_hosts::switch_event(&plugin, &kind, on),
        #[cfg(target_os = "linux")]
        Command::PluginNotice { id, command } => {
            plugin_hosts::answer_notice(id, command.as_deref())
        }
        #[cfg(not(target_os = "linux"))]
        Command::PluginGrant { .. }
        | Command::PluginSetting { .. }
        | Command::PluginHost { .. }
        | Command::PluginEvent { .. }
        | Command::PluginNotice { .. } => Err(format!(
            "plugins are not supported on {}",
            std::env::consts::OS
        )),
        #[cfg(target_os = "linux")]
        Command::Plugins { action } => plugin_install::run(action),
        #[cfg(not(target_os = "linux"))]
        Command::Plugins { .. } => Err(format!(
            "plugins are not supported on {}",
            std::env::consts::OS
        )),
        Command::PlacePluginWidget {
            plugin,
            widget,
            placement,
            size,
        } => plugin_widgets::place(&plugin, &widget, &placement, &size),
        Command::ChangePluginWidget {
            instance_key,
            placement,
            size,
        } => plugin_widgets::change(&instance_key, &placement, &size),
        Command::RemovePluginWidget { instance_key } => plugin_widgets::remove(&instance_key),
        Command::PluginAction {
            instance_key,
            modal,
            key,
            value,
        } => plugin_widgets::action(instance_key, modal, key, value),
        Command::LayoutPluginModal { token, height } => plugin_widgets::layout_modal(token, height),
        Command::ClosePluginModal { token, refocus } => {
            plugin_widgets::close_modal(token, refocus);
            Ok(())
        }
        Command::OpenPluginMenu {
            token,
            anchor,
            top_bar,
        } => plugin_widgets::open_menu_at(token, anchor, top_bar),
        Command::CancelDownload { id } => cancel_download(id),
        Command::OpenDownload { id } => open_download(id),
        Command::DeleteDownload { id } => delete_download(id),
        Command::ShowDownloads => match with_shell(|s| s.download_dir.clone()) {
            Some(dir) => show_directory(dir),
            None => Err("cannot show downloads: no download directory".to_string()),
        },
        Command::Home => go_home(),
        Command::FocusAddressBar => {
            // The field is in a hidden sidebar: show the sidebar first.
            if with_shell(|s| s.sidebar_hidden && !omnibox_in_top_bar(s)) {
                set_sidebar_hidden(false);
            }
            focus_address_bar();
            Ok(())
        }
        Command::RunAction { action } => run_action(action),
        Command::Gesture { gesture, clipboard } => run_gesture(gesture, clipboard),
        Command::RecordShortcut { action } => record_shortcut(action),
        Command::BindShortcut {
            action,
            chord,
            replace,
        } => bind_chord(action, chord, replace),
        Command::UnbindShortcut { action, chord } => unbind_chord(action, chord),
        Command::ResetShortcuts { action } => reset_shortcuts(action),
        Command::SetGesture { gesture, action } => set_gesture(gesture, action),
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
        Command::UiDrawn => {
            ui_drawn();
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
        Command::ForgetPermission { card, permission } => forget_card_permission(card, permission),
        Command::ClearSiteStorage { card, storage } => clear_card_storage(card, storage),
        Command::CopyCertificate { card, index } => copy_card_certificate(card, index),
        Command::PasswordCard { token, action } => passwords::card_action(token, action),
        Command::LayoutPasswordCard {
            token,
            size,
            field,
            top_bar,
        } => passwords::layout_card(token, size, field, top_bar),
        Command::Passwords { action, anchor } => passwords::run_settings(action, anchor),
        #[cfg(target_os = "linux")]
        Command::Import { action } => importer::run(action),
        #[cfg(not(target_os = "linux"))]
        Command::Import { .. } => Err(format!(
            "importing from other browsers is not supported on {}",
            std::env::consts::OS
        )),
        Command::Backups { action } => backups::run(action),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
    }
}

/// Posts a command to run as its own UI-thread task.
pub(super) fn post(command: Command) {
    let mut task = CommandTask::new(Arc::new(Mutex::new(Some(command))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post a browser command to the UI thread");
    }
}

wrap_task! {
    struct CommandTask {
        // Taken when the task runs, so the command (which can carry a password) is moved,
        // never copied.
        command: Arc<Mutex<Option<Command>>>,
    }

    impl Task {
        fn execute(&self) {
            let command = match self.command.lock() {
                Ok(mut command) => command.take(),
                Err(_) => return eprintln!("error: a browser command's lock is poisoned"),
            };
            match command {
                Some(command) => run(command),
                None => eprintln!("error: a browser command task ran twice"),
            }
        }
    }
}
