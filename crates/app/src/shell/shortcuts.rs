//! Bindable actions: running them from hotkeys and gestures, and binding the shortcuts the
//! user records in the settings (see `keymap`).

use super::*;
use crate::input::vim::Scroll;

/// An action's hotkeys as the settings show them.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiShortcut {
    pub(super) action: actions::Action,
    /// Chords as the browser prints them (`Ctrl+Shift+T`).
    pub(super) chords: Vec<String>,
    /// The user changed them; the defaults can be restored.
    pub(super) customized: bool,
}

/// A sidebar gesture and the action it runs (`None`: off).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiGesture {
    pub(super) gesture: Gesture,
    pub(super) action: Option<actions::Action>,
    pub(super) customized: bool,
    /// What it runs until the user changes it (`None`: off).
    pub(super) default: Option<actions::Action>,
}

/// Why a recorded shortcut was not bound: another action has it (`conflict`, which
/// the user can replace) or it cannot be a shortcut (`reason`).
#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiShortcutNotice {
    action: actions::Action,
    chord: String,
    conflict: Option<actions::Action>,
    reason: Option<String>,
}

impl UiShortcutNotice {
    pub(super) fn new(
        action: actions::Action,
        chord: String,
        conflict: Option<actions::Action>,
        reason: Option<String>,
    ) -> Self {
        Self {
            action,
            chord,
            conflict,
            reason,
        }
    }
}

/// Runs a bindable action. The clipboard action needs the text a gesture supplies
/// (`Command::Gesture`) and is refused here.
/// F11: the window fills the screen or gets its size back. A page that has the window
/// gives it back instead, as with Escape: making the window fullscreen again on top
/// would leave it fullscreen with the page's layout undone.
fn toggle_fullscreen(w: WindowId) -> Result<(), String> {
    if with_shell(|s| fullscreen_tab(s, w)).is_some() {
        leave_fullscreen(w);
        return Ok(());
    }
    let window = with_shell(|s| s.win(w).window.clone()).ok_or("the window is gone")?;
    window.set_fullscreen(i32::from(window.is_fullscreen() == 0));
    Ok(())
}

pub(super) fn run_action(w: WindowId, action: actions::Action) -> Result<(), String> {
    if action == actions::Action::ToggleFullscreen {
        return toggle_fullscreen(w);
    }
    // Zoom keeps the page's fullscreen; any other hotkey wants the browser back.
    if !matches!(
        action,
        actions::Action::ZoomIn | actions::Action::ZoomOut | actions::Action::ZoomReset
    ) {
        leave_fullscreen(w);
    }
    if let Some(scroll) = Scroll::of(action) {
        return vim_scroll(w, scroll);
    }
    match (action, action.command()) {
        (_, Some(command)) => {
            run(w, command);
            Ok(())
        }
        (actions::Action::ToggleCompact, None) => {
            let compact = with_shell(|s| !s.compact);
            run(w, Command::SetCompact { compact });
            Ok(())
        }
        (actions::Action::NewContainerTab, None) => {
            perform_in_ui(w, MenuAction::ContainerPicker, None, None);
            Ok(())
        }
        (actions::Action::ShowHistory, None) => {
            perform_in_ui(w, MenuAction::HistoryShow, None, None);
            Ok(())
        }
        (actions::Action::SavePage, None) => {
            let browser = active_tab(w)
                .and_then(|t| with_shell(|s| s.entries.get(&t)?.browser.clone()))
                .ok_or("no page is shown")?;
            save_page(&browser).inspect_err(|e| page_not_saved(e))
        }
        (actions::Action::ToggleBookmark, None) => {
            let id = active_tab(w).ok_or("no page is shown")?;
            run(w, Command::ToggleBookmark { id });
            Ok(())
        }
        (actions::Action::SearchTabs, None) => {
            perform_in_ui(w, MenuAction::TabsSearch, None, None);
            Ok(())
        }
        (actions::Action::GroupTab, None) => {
            let id = active_tab(w).ok_or("no tab is shown")?;
            let targets = with_shell(|s| targets_of(s, w, id));
            if targets.len() > 1 {
                group_tabs(w, &targets)?;
            } else if with_shell(|s| s.entries.get(&id).is_some_and(|e| e.group.is_some())) {
                return Err("the shown tab is already in a group".to_string());
            } else {
                group_tabs(w, &[id])?;
            }
            // As from the tab's menu: the new group's name is ready to be typed over.
            let group = with_shell(|s| {
                in_list_order(s, w, &targets)
                    .into_iter()
                    .find_map(|t| s.entries.get(&t).and_then(|e| e.group))
            });
            if let Some(group) = group {
                perform_in_ui(
                    w,
                    MenuAction::GroupRename,
                    Some(&MenuTarget::Group { id: group }),
                    None,
                );
            }
            Ok(())
        }
        (actions::Action::ToggleGroup, None) => {
            let id = active_tab(w).ok_or("no tab is shown")?;
            let (group, collapsed) = with_shell(|s| {
                let group = s.entries.get(&id)?.group?;
                Some((group, s.spaces.group(group)?.collapsed))
            })
            .ok_or("the shown tab is in no group")?;
            run(
                w,
                Command::SetGroupCollapsed {
                    id: group,
                    collapsed: !collapsed,
                },
            );
            Ok(())
        }
        (actions::Action::NewTabInGroup, None) => {
            let id = active_tab(w).ok_or("no tab is shown")?;
            let group = with_shell(|s| s.entries.get(&id).and_then(|e| e.group))
                .ok_or("the shown tab is in no group")?;
            run(w, Command::NewTabInGroup { group });
            Ok(())
        }
        (actions::Action::ShowDownloads, None) => {
            perform_in_ui(w, MenuAction::DownloadsShow, None, None);
            Ok(())
        }
        (actions::Action::FindNext, None) => {
            perform_in_ui(w, MenuAction::FindNext, None, None);
            Ok(())
        }
        (actions::Action::FindPrevious, None) => {
            perform_in_ui(w, MenuAction::FindPrevious, None, None);
            Ok(())
        }
        (actions::Action::FocusNextRegion, None) => ask_regions(w, true),
        (actions::Action::FocusPreviousRegion, None) => ask_regions(w, false),
        (actions::Action::ToggleCaretBrowsing, None) => toggle_caret_browsing(w),
        (actions::Action::ShowHints, None) => toggle_hints(w, false),
        (actions::Action::ShowHintsNewTab, None) => toggle_hints(w, true),
        (actions::Action::PassKeysToPage, None) => enter_insert(w),
        (other, None) => Err(format!(
            "cannot run {other:?} without a gesture: it needs the clipboard"
        )),
    }
}

/// Opens the clipboard's text in a new tab if it is a web address (see
/// `omnibox::clipboard_url`), otherwise a blank tab with the address bar focused. The
/// text is never logged, not even in errors.
pub(super) fn open_tab_from_clipboard(w: WindowId, clipboard: Option<&str>) -> Result<(), String> {
    match clipboard.and_then(omnibox::clipboard_url) {
        Some(url) => new_tab(w, &url, Open::Normal, None)
            .map_err(|_| "cannot open the clipboard's address in a new tab".to_string()),
        None => new_blank_tab(w, Open::Normal, None),
    }
}

/// Binds a recorded or chosen chord, or keeps the reason it was not bound for the
/// settings to show (which is not an error: the user is told there).
pub(super) fn bind_shortcut(
    action: actions::Action,
    chord: Chord,
    replace: bool,
) -> Result<(), String> {
    let bound = with_shell(|s| {
        s.recording = None;
        let result = s.keymap.bind(action, chord, replace);
        s.shortcut_notice = match &result {
            Ok(()) => None,
            Err(BindError::Conflict(other)) => Some(UiShortcutNotice {
                action,
                chord: chord.to_string(),
                conflict: Some(*other),
                reason: None,
            }),
            Err(BindError::Refused(why)) => Some(UiShortcutNotice {
                action,
                chord: chord.to_string(),
                conflict: None,
                reason: Some(why.clone()),
            }),
        };
        result.is_ok()
    });
    if bound {
        settings_changed(Setting::Shortcuts)
    } else {
        push_state();
        Ok(())
    }
}
