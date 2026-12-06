//! Hotkeys (see `keymap`), matched before pages and the UI page see the key, and the key a
//! shortcut is being recorded from. The chords of `keymap::PAGE_FIRST` pressed in a tab
//! go to the page first and run in `on_key_event` only if the page left them.

use super::*;

/// The native event CEF passes along with a key event.
#[cfg(target_os = "linux")]
pub(in crate::shell) type OsEvent = sys::XEvent;

#[cfg(windows)]
pub(in crate::shell) type OsEvent = sys::MSG;

wrap_keyboard_handler! {
    pub(in crate::shell) struct ShortcutHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(event) = event else {
                return 0;
            };
            let Some(w) = browser.as_deref().and_then(browser_window) else {
                return 0;
            };
            if escape_chord(w, event) {
                return 1;
            }
            // While link hints are shown, every key is theirs (see `link_hints`).
            if hint_key_event(w, event) {
                return 1;
            }
            // What is typed into a page is compared with the saved passwords.
            if !browser.as_deref().is_some_and(is_ui_browser) {
                typed_key(browser.as_deref(), event);
            }
            if event.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            // Escape takes the window back from a page in fullscreen, before the page
            // sees the key (see `fullscreen`).
            if is_plain_escape(event) && escape_leaves_fullscreen(w) {
                return 1;
            }
            // The login dropdown's keys, while it is open over a page (see `passwords`).
            if !browser.as_deref().is_some_and(is_ui_browser) && event.modifiers & SHIFT_CONTROL_ALT == 0 {
                let key = match event.windows_key_code {
                    0x28 => "Down",
                    0x26 => "Up",
                    0x0D => "Enter",
                    0x1B => "Escape",
                    _ => "",
                };
                if !key.is_empty() && passwords::dropdown_key(w, key) {
                    return 1;
                }
            }
            // Escape stops a page that is still loading, as in other browsers. It is no
            // shortcut: the page gets the key too, to close its own dialogs.
            if event.windows_key_code == 0x1B && event.modifiers & SHIFT_CONTROL_ALT == 0 {
                let loading = browser
                    .as_deref()
                    .filter(|b| !is_ui_browser(b))
                    .and_then(tab_of)
                    .is_some_and(|t| with_shell(|s| s.entries.get(&t).is_some_and(|e| e.loading)));
                if loading {
                    post(w, Command::Stop);
                }
            }
            let chord = Chord::new(event.windows_key_code, event.modifiers);
            // While the settings wait for a new shortcut, keys pressed in the UI are
            // taken as that shortcut instead of running one.
            let recording = browser.as_deref().is_some_and(is_ui_browser)
                && with_shell(|s| s.recording.is_some());
            if recording {
                if !chord.is_modifier_key() {
                    let mut task = RecordShortcutTask::new(event.windows_key_code, event.modifiers);
                    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                        eprintln!("error: cannot post a recorded shortcut to the UI thread");
                    }
                }
                return 1;
            }
            match bound_target(event) {
                // The page hears the key first; CEF calls `on_key_event` if it did
                // not take it. Marked as a shortcut so that CEF holds back the
                // character the key would type.
                Some(Ok(action))
                    if keymap::PAGE_FIRST.contains(&action)
                        && !browser.as_deref().is_some_and(is_ui_browser) =>
                {
                    if let Some(shortcut) = is_keyboard_shortcut {
                        *shortcut = 1;
                    }
                    0
                }
                Some(Ok(action)) => {
                    post_action(w, action);
                    1
                }
                // Only the plugin that owns the binding hears about it; with a private
                // tab shown the key goes to the page instead.
                Some(Err((owner, command))) => {
                    #[cfg(target_os = "linux")]
                    if !plugin_hotkeys::pressed(w, &owner, &command) {
                        return 0;
                    }
                    emit(EventKind::HotkeyPressed, || Event::HotkeyPressed {
                        owner: Text::truncated(&owner),
                        command: Text::truncated(&command),
                    });
                    1
                }
                None => {
                    // A Vim key: the page hears it first, as for `PAGE_FIRST`, and
                    // `on_key_event` runs it if the page left it (see `vim_mode`).
                    if vim_may_take(w, browser.as_deref(), event)
                        && let Some(shortcut) = is_keyboard_shortcut
                    {
                        *shortcut = 1;
                    }
                    // Typing into a page's form: protect the tab from being discarded.
                    if event.focus_on_editable_field == 1 {
                        mark_tab(browser, |e| e.user_input = true);
                    }
                    0
                }
            }
        }

        // Called with a key the page did not take (see `on_pre_key_event`).
        fn on_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
        ) -> i32 {
            let (Some(event), Some(w)) = (event, browser.as_deref().and_then(browser_window)) else {
                return 0;
            };
            if event.type_ != KeyEventType::RAWKEYDOWN || browser.as_deref().is_some_and(is_ui_browser) {
                return 0;
            }
            match bound_target(event) {
                Some(Ok(action)) if keymap::PAGE_FIRST.contains(&action) => {
                    post_action(w, action);
                    1
                }
                Some(_) => 0,
                None => i32::from(vim_key(w, browser.as_deref(), event)),
            }
        }
    }
}

/// What the keymap binds `event`'s chord to: a built-in action, or the plugin and
/// command of a plugin's binding. Nothing for a key typed with AltGr.
fn bound_target(event: &KeyEvent) -> Option<Result<actions::Action, (String, String)>> {
    let chord = Chord::new(event.windows_key_code, event.modifiers);
    let altgr = keymap::types_with_altgr(event.modifiers, cfg!(windows));
    with_shell(|s| {
        s.keymap.lookup(chord).filter(|_| !altgr).map(|t| match t {
            Target::Action(action) => Ok(action),
            Target::Plugin { owner, command } => Err((owner.to_string(), command.to_string())),
        })
    })
}

/// Shift, Control and Alt in a key event's modifiers.
const SHIFT_CONTROL_ALT: u32 = (1 << 1) | (1 << 2) | (1 << 3);

/// Whether `event` presses Escape without Shift, Control or Alt: the key that takes
/// the window back from a page in fullscreen.
pub(in crate::shell) fn is_plain_escape(event: &KeyEvent) -> bool {
    event.type_ == KeyEventType::RAWKEYDOWN
        && event.windows_key_code == 0x1B
        && event.modifiers & SHIFT_CONTROL_ALT == 0
}

/// Whether `event` presses the escape chord (`keymap::ESCAPE`).
pub(in crate::shell) fn is_escape_chord(event: &KeyEvent) -> bool {
    event.type_ == KeyEventType::RAWKEYDOWN
        && Chord::new(event.windows_key_code, event.modifiers) == keymap::ESCAPE
}

/// Whether `event` is the escape chord (`keymap::ESCAPE`); if it is, the browser's own
/// lock card is asked for (`site_cards::escape`). Every keyboard handler of the
/// browser's views calls this first, so nothing a view or plugin does can take the
/// chord.
pub(in crate::shell) fn escape_chord(w: WindowId, event: &KeyEvent) -> bool {
    if !is_escape_chord(event) {
        return false;
    }
    let mut task = EscapeTask::new(w);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post the escape chord to the UI thread");
    }
    true
}

wrap_task! {
    struct EscapeTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            escape(w);
        }
    }
}

// The surface's keys: only the escape chord. Menus and cards on the surface handle
// their other keys themselves, and shortcuts do not run while they have the focus.
wrap_keyboard_handler! {
    pub(in crate::shell) struct EscapeKeyHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(w) = browser.as_deref().and_then(browser_window) else {
                return 0;
            };
            i32::from(event.is_some_and(|event| escape_chord(w, event)))
        }
    }
}

/// Runs a hotkey's action as its own UI-thread task.
pub(in crate::shell) fn post_action(w: WindowId, action: actions::Action) {
    post(w, Command::RunAction { action });
}

wrap_task! {
    struct RecordShortcutTask {
        key_code: i32,
        modifiers: u32,
    }

    impl Task {
        fn execute(&self) {
            let chord = Chord::new(self.key_code, self.modifiers);
            let Some(action) = with_shell(|s| s.recording) else { return };
            if chord == keymap::CANCEL {
                with_shell(|s| s.recording = None);
                push_state();
            } else if let Err(e) = bind_shortcut(action, chord, false) {
                eprintln!("error: {e}");
            }
        }
    }
}
