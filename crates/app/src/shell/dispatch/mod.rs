//! Running commands: every command from the UI page, a menu or a hotkey runs here, as its
//! own UI-thread task, outside any CEF handler.

use super::*;

mod appearance;
mod bookmarking;
mod navigation;
mod options;
#[cfg(target_os = "linux")]
mod plugin;
mod shortcut;
mod space;
mod tab;
use appearance::*;
pub(super) use appearance::{
    SidebarMotion, overridden, quit, sidebar_narrowing_from, sidebar_width, theme_refusal,
};
use bookmarking::*;
// What applying synced settings changes (`syncing`).
pub(super) use appearance::{
    set_address_bar, set_address_colours, set_compact, set_follow_system_contrast, set_link_tabs,
    set_new_tab_position, set_sidebar_side, set_theme,
};
pub(super) use navigation::reload_page;
use navigation::*;
pub(super) use options::folder_checked;
pub(super) use options::set_follow_system_theme;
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
pub(super) fn run(w: WindowId, command: Command) {
    let result = match command {
        Command::Subscribe => Ok(()),
        Command::NewTab => new_blank_tab(w, Open::Normal, None),
        Command::NewPrivateTab => new_blank_tab(w, Open::Private, None),
        Command::NewPrivateGroup => new_private_group(w),
        Command::NewTabInGroup { group } => new_tab_in_group(w, group),
        Command::OpenTab { url } => new_tab(w, &url, Open::Normal, None),
        Command::ListHistory { query } => list_history(w, &query),
        Command::ForgetVisit { url } => forget_visit(&url),
        Command::ClearHistory => clear_history(),
        Command::ListRemoteTabs => syncing::list_remote_tabs(w),
        Command::NewContainerTab { container } => {
            new_blank_tab(w, Open::InContainer(container), None)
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
        Command::SetContainerProtection { id, protection } => {
            passwords::set_protection(id, protection)
                .map_err(|e| format!("cannot change the protection of container {id}: {e}"))
        }
        Command::SetContainerDownloadDir { id, path } => {
            throwaway_path(&path).and_then(|()| set_container_download_dir(id, path))
        }
        Command::DeleteContainer { id } => delete_container(id),
        Command::SetWorkspaceContainer { id, container } => set_workspace_container(id, container),
        Command::DismissNotice { id } => dismiss_notice(id),
        Command::RestoreContainerTabs { container, restore } => {
            passwords::answer_offer(w, container, restore)
        }
        Command::RestoreSession { answer } => session_restore::answer(w, answer),
        Command::SetRestoreMode { mode } => session_restore::set_mode(mode),
        Command::AnswerProgramLink { id, open } => answer_program_link(w, id, open),
        Command::SetProgramLinks { mode } => set_program_links(mode),
        Command::SetProgramLinksPerMinute { limit } => set_program_links_per_minute(limit),
        Command::DismissCrashLoop { start_normally } => {
            session_restore::dismiss_crash_loop(start_normally)
        }
        Command::CloseTab { id: None } => close_selection_or_active(w),
        Command::CloseTab { id } => {
            close_tab(w, id);
            Ok(())
        }
        Command::CloseTabs { ids } => close_tabs(w, &ids),
        Command::ClearTabs => clear_tabs(w),
        Command::UndoClear { notice } => undo_clear(notice),
        Command::CloseTabUnprompted => close_card_tab_unprompted(w),
        Command::Activate { id, focus } => {
            activate(id, focus);
            Ok(())
        }
        Command::SetPinned { id, pinned } => set_pinned(w, id, pinned),
        Command::MoveTabs {
            ids,
            before,
            workspace,
            group,
        } => place_stack(w, ids, before, workspace, group),
        Command::NewWindow => open_window(Start::Url(NEW_TAB_URL.to_string()), None).map(drop),
        Command::MoveTabsToNewWindow { ids, screen } => tabs_to_new_window(w, ids, screen),
        Command::StartTabDrag { ids } => start_tab_drag(w, ids),
        Command::EndTabDrag { screen } => end_tab_drag(w, screen),
        Command::SelectTab { id, mode } => select_tab(w, id, mode),
        Command::ClearSelection => clear_selection(w),
        Command::MoveTab {
            id,
            before,
            workspace,
            group,
        } => place_tab(w, id, before, workspace, group),
        Command::NextTab => step_tab(w, 1),
        Command::ActivateTabAt { index } => activate_tab_at(w, index),
        Command::PreviousTab => step_tab(w, -1),
        Command::NewWorkspace => new_workspace(w),
        Command::ToggleBookmark { id } => toggle_bookmark(id),
        Command::BookmarkTab { id, folder } => bookmark_tab(id, folder),
        Command::BookmarkCard { id } => bookmark_card(w, id),
        Command::EditBookmark {
            url,
            title,
            colour,
            icon,
            tags,
            note,
            favourite,
            workspace,
        } => edit_bookmark(BookmarkEdit {
            url,
            title,
            colour,
            icon,
            tags,
            note,
            favourite,
            workspace,
        }),
        Command::MoveBookmarks {
            nodes,
            folder,
            before,
        } => move_bookmarks(nodes, folder, before),
        Command::RemoveBookmarks { nodes } => remove_bookmarks(nodes),
        Command::NewBookmarkFolder { name, parent, rule } => {
            new_bookmark_folder(name, parent, rule)
        }
        Command::EditBookmarkFolder {
            id,
            name,
            colour,
            icon,
            workspace,
            rule,
        } => edit_bookmark_folder(FolderEdit {
            id,
            name,
            colour,
            icon,
            workspace,
            rule,
        }),
        Command::SetBookmarkFolderCollapsed { id, collapsed } => {
            set_bookmark_folder_collapsed(id, collapsed)
        }
        Command::OpenBookmarkFolder { id } => open_bookmark_folder(w, id),
        Command::ImportBookmarkFile { folder } => bookmark_files::choose_import(w, folder),
        Command::ExportBookmarkFile => bookmark_files::choose_export(w),
        Command::NewContainerWorkspace { container } => new_container_workspace(w, container),
        Command::SwitchWorkspace { id, focus } => switch_workspace(w, id, focus),
        Command::SwitchWorkspaceAt { index } => switch_workspace_at(w, index),
        Command::RenameWorkspace { id, name } => rename_workspace(id, name),
        Command::DeleteWorkspace { id } => delete_workspace(id),
        Command::MoveWorkspace { id, before } => move_workspace(id, before),
        Command::StyleWorkspace { id, icon, color } => style_workspace(id, icon, color),
        Command::NewGroup { tab } => group_tab(w, tab),
        Command::RenameGroup { id, name } => rename_group(id, name),
        Command::SetGroupColor { id, color } => set_group_color(id, color),
        Command::SetGroupCollapsed { id, collapsed } => set_group_collapsed(id, collapsed),
        Command::MoveGroup {
            id,
            before,
            workspace,
        } => place_group(w, id, before, workspace),
        Command::Ungroup { id } => ungroup(id),
        Command::CloseGroup { id } => close_group(w, id),
        Command::SplitWith { id } => split_with(w, id),
        Command::DragSplit { screen_x } => resize_split(w, screen_x),
        Command::ToggleDevTools => toggle_devtools(w),
        Command::CloseDevTools => devtools_allowed(w).map(|()| slide_devtools_out(w)),
        Command::SetDockSide { side } => devtools_allowed(w).map(|()| {
            set_dock_side(w, side);
            push_state();
            save_settings();
        }),
        Command::DragDock { screen } => devtools_allowed(w)
            .and_then(|()| drag_dock(w, screen))
            .map(|()| save_dock_later(w)),
        Command::CloseSplit => close_split(w),
        Command::Navigate { input } => navigate(w, input),
        Command::Back => {
            with_active_browser(w, |b| b.go_back());
            Ok(())
        }
        Command::Forward => {
            with_active_browser(w, |b| b.go_forward());
            Ok(())
        }
        Command::Reload => {
            with_active_browser(w, reload_page);
            Ok(())
        }
        Command::ReloadBypassingCache => {
            with_active_browser(w, |b| b.reload_ignore_cache());
            Ok(())
        }
        Command::Stop => {
            with_active_browser(w, |b| b.stop_load());
            Ok(())
        }
        Command::FocusFind => focus_find(w),
        Command::Print => {
            with_active_browser(w, |b| {
                print_page(b);
            });
            Ok(())
        }
        Command::Find {
            text,
            forward,
            next,
        } => find(w, text, forward, next),
        Command::StopFind => stop_find(w),
        Command::ZoomIn => zoom_active_tab(w, Some(true)),
        Command::ZoomOut => zoom_active_tab(w, Some(false)),
        Command::ZoomReset => zoom_active_tab(w, None),
        Command::ReopenClosedTab => reopen_closed_tab(w),
        Command::SetMuted { id, muted } => set_muted(id, muted),
        Command::SetKeepActive { id, keep } => set_keep_active(id, keep),
        Command::MinimizeWindow => minimize_window(w),
        Command::ToggleMaximizeWindow => toggle_maximize_window(w),
        Command::CloseWindow => close_window(w),
        Command::Quit => quit(w),
        Command::SetCompact { compact } => set_compact(compact),
        Command::PeekSidebar { peek } => {
            peek_sidebar(w, peek);
            Ok(())
        }
        Command::SetReplacements { enabled } => set_replacements(enabled),
        Command::SetAddressBar { position } => set_address_bar(position),
        Command::SetSidebarSide { side } => set_sidebar_side(side),
        Command::SetNewTabPosition { position } => set_new_tab_position(position),
        Command::SetLinkTabs { links } => set_link_tabs(links),
        Command::SetFileChooser { chooser } => set_file_chooser(chooser),
        Command::SetAddressColours { on } => set_address_colours(on),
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
        Command::AnswerWebAuthn {
            request,
            generation,
            answer,
        } => answer_webauthn(request, generation, answer),
        Command::Suggest { input } => {
            address_typed(w, &input);
            update_suggestions(w, input)
        }
        #[cfg(target_os = "linux")]
        Command::ChooseSuggestion { index } => choose_suggestion(w, index as usize),
        #[cfg(not(target_os = "linux"))]
        Command::ChooseSuggestion { .. } => {
            Err("plugins are not supported on this platform".to_string())
        }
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
        Command::SetSystemContrast { more } => set_system_contrast(more),
        Command::SetFollowSystemContrast { follow } => set_follow_system_contrast(follow),
        Command::SetFollowSystemTheme { follow } => set_follow_system_theme(follow),
        Command::SetSettingsOpen { open } => {
            show_settings(w, open);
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
        Command::SetSponsorBlock {
            sponsorblock: choices,
        } => sponsorblock::set_sponsorblock(choices),
        Command::ResetSponsorBlockStats => sponsorblock::reset_sponsorblock_stats(),
        Command::SetUpdateCheck { enabled } => update_check::set_update_check(enabled),
        Command::RestartBrowser => components::restart(w),
        Command::DismissUpdateNotice => update_check::dismiss_update_notice(),
        Command::AnswerWarning { id, answer } => answer_warning(id, answer),
        Command::SetFilterList { list, enabled } => set_filter_list(list, enabled),
        Command::SetScriptlets { enabled } => set_scriptlets(enabled),
        Command::UpdateFilterLists => {
            shield::update_now();
            Ok(())
        }
        Command::SetSiteAllowed { allowed } => set_site_allowed(w, allowed),
        Command::SetDownloadDir { path } => {
            throwaway_path(&path).and_then(|()| set_download_dir(path))
        }
        Command::ChooseDownloadDir { container } => choose_download_dir(w, container),
        Command::SetMemoryBudget { mib } => set_memory_budget(mib),
        Command::SetChromiumOption { id, on } => set_chromium_option(&id, on),
        Command::ResetChromiumOptions => reset_chromium_options(),
        Command::SetExternalScheme { scheme, policy } => set_external_scheme(&scheme, policy),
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
        Command::PluginContainer {
            plugin,
            container,
            allowed,
        } => plugin_hosts::allow_container(&plugin, container, allowed),
        #[cfg(target_os = "linux")]
        Command::PluginList { plugin, key, on } => plugin_hosts::switch_list(&plugin, &key, on),
        #[cfg(target_os = "linux")]
        Command::PluginHotkey {
            plugin,
            command,
            on,
        } => plugin_hotkeys::switch(&plugin, &command, on),
        #[cfg(target_os = "linux")]
        Command::PluginPiece {
            plugin,
            piece,
            accepted,
        } => plugin_hosts::set_piece(&plugin, &piece, accepted),
        #[cfg(target_os = "linux")]
        Command::PluginPause {
            plugin,
            site,
            paused,
        } => plugin_hosts::set_paused(&plugin, &site, paused),
        #[cfg(target_os = "linux")]
        Command::PluginNotice { id, command } => {
            plugin_hosts::answer_notice(id, command.as_deref())
        }
        #[cfg(not(target_os = "linux"))]
        Command::PluginGrant { .. }
        | Command::PluginSetting { .. }
        | Command::PluginHost { .. }
        | Command::PluginEvent { .. }
        | Command::PluginContainer { .. }
        | Command::PluginList { .. }
        | Command::PluginHotkey { .. }
        | Command::PluginPiece { .. }
        | Command::PluginPause { .. }
        | Command::PluginNotice { .. } => Err(format!(
            "plugins are not supported on {}",
            std::env::consts::OS
        )),
        #[cfg(target_os = "linux")]
        Command::Plugins { action } => plugin_install::run(w, action),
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
        } => plugin_widgets::place(&plugin, &widget, &placement, &size).map(|_| ()),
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
        Command::LayoutPluginModal { token, height } => {
            plugin_widgets::layout_modal(w, token, height)
        }
        Command::ClosePluginModal { token, refocus } => {
            plugin_widgets::close_modal(w, token, refocus);
            Ok(())
        }
        Command::OpenPluginMenu {
            token,
            anchor,
            top_bar,
        } => plugin_widgets::open_menu_at(w, token, anchor, top_bar),
        Command::CancelDownload { id } => cancel_download(id),
        Command::PauseDownload { id, pause } => pause_download(id, pause),
        Command::OpenDownload { id } => open_download(w, id),
        Command::DeleteDownload { id } => delete_download(id),
        Command::LendDownloads { held } => lend_downloads(w, &held),
        Command::UploadMenu { token, action } => upload_menu_action(w, token, action),
        Command::LayoutUploadMenu { token, size } => layout_upload_menu(w, token, size),
        Command::ShowDownloads => match with_shell(|s| s.download_dir.clone()) {
            Some(dir) => show_directory(dir),
            None => Err("cannot show downloads: no download directory".to_string()),
        },
        Command::Home => go_home(w),
        Command::FocusAddressBar => {
            focus_address_bar(w);
            Ok(())
        }
        Command::CycleRegions {
            forward,
            current,
            open,
        } => cycle_regions(w, forward, current, open),
        Command::HintTargets { count } => {
            hint_targets(w, usize::try_from(count).unwrap_or(usize::MAX));
            Ok(())
        }
        Command::CancelHints => {
            end_hints(w);
            Ok(())
        }
        Command::RunAction { action } => run_action(w, action),
        Command::Gesture { gesture, clipboard } => run_gesture(w, gesture, clipboard),
        Command::RecordShortcut { action } => record_shortcut(action),
        Command::BindShortcut {
            action,
            chord,
            replace,
        } => bind_chord(action, chord, replace),
        Command::UnbindShortcut { action, chord } => unbind_chord(action, chord),
        Command::SetCaretBrowsing { on } => set_caret_browsing(on),
        Command::SetCaretBrowsingAsk { ask } => set_caret_browsing_ask(ask),
        Command::SetLandingMotion { motion } => set_landing_motion(motion),
        Command::CustomizeNewTab => open_landing_editor(w),
        Command::SetVimMode { on } => set_vim_mode(on),
        Command::BindVimKeys {
            action,
            keys,
            replace,
        } => bind_vim_keys(action, keys, replace),
        Command::UnbindVimKeys { action, keys } => unbind_vim_keys(action, keys),
        Command::ResetVimKeys { action } => reset_vim_keys(action),
        Command::ResetShortcuts { action } => reset_shortcuts(action),
        Command::SetGesture { gesture, action } => set_gesture(gesture, action),
        Command::OpenMenu {
            target,
            x,
            y,
            top_bar,
        } => open_ui_menu(w, target, x, y, top_bar),
        Command::ChooseMenuItem { menu, item } => choose_menu_item(w, menu, item),
        Command::CloseMenu { menu, refocus } => {
            close_menu(w, menu, refocus);
            Ok(())
        }
        Command::LayoutMenu { menu, root, subs } => layout_menu(w, menu, root, &subs),
        Command::MenuPanels { menu, open } => open_menu_panels(w, menu, &open),
        Command::ShowSurface { token, veil } => {
            show_surface(w, token, veil.as_deref());
            Ok(())
        }
        Command::UiDrawn => {
            ui_drawn(w);
            Ok(())
        }
        Command::SurfaceDrawn { token } => {
            hide_veil(w, Some(token));
            Ok(())
        }
        Command::ReleaseSurface { token } => {
            release_surface(w, token);
            Ok(())
        }
        Command::PlaceDropdown { area } => place_dropdown(w, area),
        Command::OpenSiteCard {
            card,
            anchor,
            field,
            top_bar,
        } => open_site_card(w, card, anchor, field, top_bar),
        Command::CloseSiteCard { card, refocus } => {
            close_site_card(w, card, refocus);
            Ok(())
        }
        Command::LayoutSiteCard { card, size } => layout_site_card(w, card, size),
        Command::ClearSiteData { card } => clear_site_data(w, card),
        Command::SiteCardAction {
            card,
            section,
            key,
            on,
        } => card_action(w, card, &section, &key, on),
        Command::DeleteCookie { card, index } => delete_card_cookie(w, card, index),
        Command::ForgetPermission { card, permission } => {
            forget_card_permission(w, card, permission)
        }
        Command::ClearSiteStorage { card, storage } => clear_card_storage(w, card, storage),
        Command::CopyCertificate { card, index } => copy_card_certificate(w, card, index),
        Command::PasswordCard { token, action } => passwords::card_action(w, token, action),
        Command::LayoutPasswordCard { token, size } => passwords::layout_card(w, token, size),
        Command::Passwords { action } => passwords::run_settings(w, action),
        #[cfg(target_os = "linux")]
        Command::Import { action } => importer::run(action),
        #[cfg(not(target_os = "linux"))]
        Command::Import { .. } => Err(format!(
            "importing from other browsers is not supported on {}",
            std::env::consts::OS
        )),
        Command::Sites { action } => run_sites(w, action),
        Command::Backups { action } => backups::run(w, action),
        Command::Sync { action } => syncing::run(w, action),
        Command::Installation { action } => installation::run(w, action),
        Command::CollectDiagnostics { plugin_ids } => diagnostics::collect(w, plugin_ids),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
    }
}

/// Posts a command to run as its own UI-thread task, for window `w` (the window whose
/// UI page, menu or hotkey gave it).
pub(super) fn post(w: WindowId, command: Command) {
    let mut task = CommandTask::new(w, Arc::new(Mutex::new(Some(command))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post a browser command to the UI thread");
    }
}

wrap_task! {
    struct CommandTask {
        window: WindowId,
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
                Some(command) => run(self.window, command),
                None => eprintln!("error: a browser command task ran twice"),
            }
        }
    }
}
