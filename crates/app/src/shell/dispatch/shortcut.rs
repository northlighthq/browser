//! Commands on hotkeys and gestures: running gestures, recording and binding shortcuts.

use super::*;

/// Reports a sidebar gesture and runs the action bound to it.
pub(super) fn run_gesture(
    w: WindowId,
    gesture: Gesture,
    clipboard: Option<String>,
) -> Result<(), String> {
    match gesture {
        Gesture::SidebarEmptyMiddleClick => emit(EventKind::GestureSidebarEmptyMiddleClick, || {
            Event::GestureSidebarEmptyMiddleClick {}
        }),
        Gesture::SidebarEmptyDoubleClick => emit(EventKind::GestureSidebarEmptyDoubleClick, || {
            Event::GestureSidebarEmptyDoubleClick {}
        }),
    }
    match with_shell(|s| s.gestures.action(gesture)) {
        Some(actions::Action::OpenTabFromClipboard) => {
            open_tab_from_clipboard(w, clipboard.as_deref())
        }
        Some(action) => run_action(w, action),
        None => Ok(()),
    }
}

/// Makes the next key pressed in the UI the new shortcut of `action` (`None`: stop).
pub(super) fn record_shortcut(action: Option<actions::Action>) -> Result<(), String> {
    with_shell(|s| {
        s.recording = action;
        s.shortcut_notice = None;
    });
    push_state();
    Ok(())
}

/// Binds `chord`, as the UI page wrote it, to `action`.
pub(super) fn bind_chord(
    action: actions::Action,
    chord: String,
    replace: bool,
) -> Result<(), String> {
    match chord.parse::<Chord>() {
        Ok(chord) => bind_shortcut(action, chord, replace),
        Err(e) => Err(format!("cannot bind a shortcut to {action:?}: {e}")),
    }
}

/// Removes `chord`, as the UI page wrote it, from the shortcuts of `action`.
pub(super) fn unbind_chord(action: actions::Action, chord: String) -> Result<(), String> {
    match chord.parse::<Chord>() {
        Ok(chord) => {
            with_shell(|s| {
                s.keymap.unbind(action, chord);
                s.shortcut_notice = None;
            });
            settings_changed(Setting::Shortcuts)
        }
        Err(e) => Err(format!("cannot unbind a shortcut of {action:?}: {e}")),
    }
}

/// Restores the default shortcuts of `action`, or of every action.
pub(super) fn reset_shortcuts(action: Option<actions::Action>) -> Result<(), String> {
    with_shell(|s| {
        s.keymap.reset(action);
        s.shortcut_notice = None;
    });
    settings_changed(Setting::Shortcuts)
}

/// Binds `gesture` to `action` (`None`: off).
pub(super) fn set_gesture(gesture: Gesture, action: Option<actions::Action>) -> Result<(), String> {
    with_shell(|s| s.gestures.set(gesture, action));
    settings_changed(Setting::Gestures)
}
