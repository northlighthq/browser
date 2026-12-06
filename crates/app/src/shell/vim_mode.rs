//! Vim mode in tabs (see `input::vim`): the keyboard handler's part, insert mode, the
//! settings' commands, and scrolling.
//!
//! A key Vim may want is marked as a shortcut before the page sees it, so that the page
//! hears it first and CEF holds back the character it would type; Vim acts only in
//! `on_key_event`, which CEF calls when the page did not take the key. Keys Vim cannot
//! use are never marked, so they reach pages unchanged.
//!
//! Pages are scrolled by a script in an isolated world of the tab's main frame, created
//! through the tab's DevTools channel once per document and kept while the tab is the
//! one scrolled; nothing runs in the page's own world, whose `scrollBy` the page could
//! replace. The messages' ids run from `FIRST_MESSAGE_ID` to `LAST_MESSAGE_ID`, apart
//! from CEF's own and the other features' ranges, and are recorded before they are sent,
//! as CEF can answer inside the call; answers are taken in a posted task. A scroll sent
//! to a world that went with its document is sent again once, in a new world.

use super::*;
use crate::input::vim::{self, Context, Resolution, Scroll, VimMap};
use serde_json::json;
use std::sync::OnceLock;

/// First and last id of the scrolls' DevTools messages; see the module docs.
const FIRST_MESSAGE_ID: i32 = *devtools_ids::VIM_MODE.start();
const LAST_MESSAGE_ID: i32 = *devtools_ids::VIM_MODE.end();

/// Ctrl, Alt and Command in a key event's modifiers: a key held with them is a chord.
const CHORD_MODIFIERS: u32 = (1 << 2) | (1 << 3) | (1 << 7);

/// Milliseconds on a monotonic clock, for the sequences' timeout.
fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The key `event` types, if it types a visible character.
fn typed(event: &KeyEvent) -> Option<char> {
    char::from_u32(u32::from(event.character)).filter(|c| !c.is_control() && !c.is_whitespace())
}

/// What Vim's rules need to know about a key typed in tab `tab` of window `w`.
fn context(s: &Shell, w: WindowId, tab: TabId, event: &KeyEvent) -> Context {
    Context {
        enabled: s.vim_mode,
        editable: event.focus_on_editable_field == 1,
        insert: s.vim_insert == Some(tab),
        fullscreen: fullscreen_tab(s, w).is_some(),
        hints: s.link_hints.as_ref().is_some_and(|h| h.window() == w),
        chord: event.modifiers & CHORD_MODIFIERS != 0,
    }
}

/// Before the page sees a key typed in `browser`: whether Vim may want it, in which case
/// the caller marks it as a shortcut and lets the page hear it first. Escape leaves
/// insert mode and goes on to the page.
pub(super) fn vim_may_take(w: WindowId, browser: Option<&Browser>, event: &KeyEvent) -> bool {
    if event.type_ != KeyEventType::RAWKEYDOWN || browser.is_none_or(is_ui_browser) {
        return false;
    }
    let Some(tab) = browser.and_then(tab_of) else {
        return false;
    };
    if is_plain_escape(event) {
        leave_insert(w, tab);
        return false;
    }
    let Some(key) = typed(event) else {
        return false;
    };
    with_shell(|s| {
        // Insert mode belongs to the tab it started in.
        if s.vim_insert.is_some_and(|t| t != tab) {
            s.vim_insert = None;
        }
        context(s, w, tab, event).listens()
            && (s.vim_pending.is_some() || s.vim.starts_binding(key))
    })
}

/// A key the page left (`on_key_event`): runs what Vim binds to it. Returns whether
/// Vim took it.
pub(super) fn vim_key(w: WindowId, browser: Option<&Browser>, event: &KeyEvent) -> bool {
    let Some(tab) = browser.filter(|b| !is_ui_browser(b)).and_then(tab_of) else {
        return false;
    };
    let Some(key) = typed(event) else {
        return false;
    };
    let resolution = with_shell(|s| {
        let context = context(s, w, tab, event);
        let mut pending = s.vim_pending.take();
        let resolution = vim::resolve(&s.vim, context, &mut pending, key, now_ms());
        s.vim_pending = pending;
        resolution
    });
    match resolution {
        Resolution::Run(action) => {
            post_action(w, action);
            true
        }
        Resolution::Wait => true,
        Resolution::Pass => false,
    }
}

/// `i`: keys go to the shown page until Escape.
pub(super) fn enter_insert(w: WindowId) -> Result<(), String> {
    let tab = active_tab(w).ok_or("no page is shown")?;
    with_shell(|s| {
        s.vim_insert = Some(tab);
        s.vim_pending = None;
    });
    notify_insert(w, true);
    Ok(())
}

/// Escape in tab `tab`: insert mode ends there.
fn leave_insert(w: WindowId, tab: TabId) {
    let left = with_shell(|s| {
        let was = s.vim_insert == Some(tab);
        if was {
            s.vim_insert = None;
        }
        was
    });
    if left {
        let mut task = InsertTask::new(w, false);
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the end of insert mode to the UI thread");
        }
    }
}

/// Tells the UI page whether insert mode is on, for its status line.
fn notify_insert(w: WindowId, on: bool) {
    if let Some(subscriber) = with_shell(|s| s.win(w).subscriber.clone()) {
        send(
            &subscriber,
            &json!({ "type": "vim-insert", "on": on }).to_string(),
        );
    }
}

/// Turns Vim mode on or off.
pub(super) fn set_vim_mode(on: bool) -> Result<(), String> {
    with_shell(|s| {
        s.vim_mode = on;
        s.vim_pending = None;
        s.vim_insert = None;
    });
    settings_changed(Setting::Shortcuts)
}

/// Binds Vim keys `keys` to `action`; a refusal or conflict is kept for the settings
/// to show (which is not an error: the user is told there).
pub(super) fn bind_vim_keys(
    action: actions::Action,
    keys: String,
    replace: bool,
) -> Result<(), String> {
    let bound = with_shell(|s| {
        let result = s.vim.bind(action, &keys, replace);
        s.vim_notice = match &result {
            Ok(()) => None,
            Err(vim::BindError::Conflict(other)) => Some(UiShortcutNotice::new(
                action,
                keys.clone(),
                Some(*other),
                None,
            )),
            Err(vim::BindError::Refused(why)) => Some(UiShortcutNotice::new(
                action,
                keys.clone(),
                None,
                Some(why.clone()),
            )),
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

/// Removes Vim keys `keys` from `action`.
pub(super) fn unbind_vim_keys(action: actions::Action, keys: String) -> Result<(), String> {
    with_shell(|s| {
        s.vim.unbind(action, &keys);
        s.vim_notice = None;
    });
    settings_changed(Setting::Shortcuts)
}

/// Restores the default Vim keys of `action`, or of every action.
pub(super) fn reset_vim_keys(action: Option<actions::Action>) -> Result<(), String> {
    with_shell(|s| {
        s.vim.reset(action);
        s.vim_notice = None;
    });
    settings_changed(Setting::Shortcuts)
}

/// Loads Vim mode from the settings.
pub(super) fn restore_vim(s: &mut Shell, prefs: &Settings) {
    s.vim_mode = prefs.vim_mode;
    s.vim = VimMap::restore(&prefs.vim_keys).0;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    FrameTree,
    World,
    Scroll(Scroll, bool),
}

/// The world a tab is scrolled from.
pub(super) struct VimWorld {
    tab: TabId,
    /// The world's context, once created; `None` again when its document went.
    context: Option<i64>,
    /// The scroll waiting for the world, and whether it was sent once already.
    waiting: Option<(Scroll, bool)>,
    /// The messages whose answers are awaited.
    awaiting: Vec<(Step, i32)>,
    /// Observes the tab's DevTools answers; held only so that dropping the world ends
    /// the observation.
    _observer: Option<Registration>,
}

/// Scrolls the page shown in window `w`.
pub(super) fn vim_scroll(w: WindowId, scroll: Scroll) -> Result<(), String> {
    let tab = active_tab(w).ok_or("no page is shown")?;
    let browser =
        with_shell(|s| s.entries.get(&tab)?.browser.clone()).ok_or("the page is not loaded")?;
    if with_shell(|s| s.vim_world.as_ref().map(|v| v.tab)) != Some(tab) {
        let observer = browser
            .host()
            .and_then(|h| h.add_dev_tools_message_observer(Some(&mut ScrollObserver::new(tab))))
            .ok_or("the page's developer channel cannot be observed")?;
        let replaced = with_shell(|s| {
            s.vim_world.replace(VimWorld {
                tab,
                context: None,
                waiting: None,
                awaiting: Vec::new(),
                _observer: Some(observer),
            })
        });
        // Dropped once the shell is no longer borrowed: dropping a registration calls CEF.
        drop(replaced);
    }
    scroll_in(tab, scroll, false);
    Ok(())
}

/// Sends `scroll` to the world of `tab`, or creates the world first.
fn scroll_in(tab: TabId, scroll: Scroll, retried: bool) {
    let next = with_shell(|s| {
        let world = s.vim_world.as_mut().filter(|v| v.tab == tab)?;
        match world.context {
            Some(context) => Some(Some((
                Step::Scroll(scroll, retried),
                vim::scroll_params(context, scroll),
            ))),
            None => {
                let creating = world
                    .awaiting
                    .iter()
                    .any(|(step, _)| matches!(step, Step::FrameTree | Step::World));
                world.waiting = Some((scroll, retried));
                Some((!creating).then(|| (Step::FrameTree, "{}".to_string())))
            }
        }
    });
    if let Some(Some((step, params))) = next {
        scroll_message(tab, step, params);
    }
}

fn scroll_message(tab: TabId, step: Step, params: String) {
    let method = match step {
        Step::FrameTree => "Page.getFrameTree",
        Step::World => "Page.createIsolatedWorld",
        Step::Scroll(..) => "Runtime.evaluate",
    };
    let recorded = with_shell(|s| {
        let n = s.next_vim_message.clamp(FIRST_MESSAGE_ID, LAST_MESSAGE_ID);
        s.next_vim_message = if n >= LAST_MESSAGE_ID {
            FIRST_MESSAGE_ID
        } else {
            n + 1
        };
        let world = s.vim_world.as_mut().filter(|v| v.tab == tab)?;
        world.awaiting.push((step, n));
        Some((n, s.entries.get(&tab)?.browser.clone()?))
    });
    let Some((n, browser)) = recorded else {
        return;
    };
    let message = format!(r#"{{"id":{n},"method":"{method}","params":{params}}}"#);
    let sent = browser
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 1);
    if !sent {
        scroll_failed(tab, &format!("the page refused {method}"));
    }
}

/// The page cannot be scrolled: the world is forgotten, to be created again by the next
/// scroll.
fn scroll_failed(tab: TabId, why: &str) {
    eprintln!("warning: cannot scroll the page: {why}");
    let ended = with_shell(|s| {
        if s.vim_world.as_ref().is_some_and(|v| v.tab == tab) {
            s.vim_world.take()
        } else {
            None
        }
    });
    drop(ended);
}

/// Takes in DevTools answer `message` for the world of `tab`.
fn scroll_answer(tab: TabId, message: i32, success: bool, result: &[u8]) {
    let step = with_shell(|s| {
        let world = s.vim_world.as_mut().filter(|v| v.tab == tab)?;
        let at = world.awaiting.iter().position(|&(_, n)| n == message)?;
        Some(world.awaiting.remove(at).0)
    });
    let Some(step) = step else {
        return;
    };
    let parsed = success
        .then(|| serde_json::from_slice::<serde_json::Value>(result).ok())
        .flatten();
    match (step, parsed) {
        (Step::FrameTree, Some(parsed)) => match crate::memory::locks::main_frame_id(&parsed) {
            Some(frame) => scroll_message(tab, Step::World, vim::world_params(frame)),
            None => scroll_failed(tab, "the page has no main frame"),
        },
        (Step::World, Some(parsed)) => match crate::memory::locks::context_id(&parsed) {
            Some(context) => {
                let waiting = with_shell(|s| {
                    let world = s.vim_world.as_mut().filter(|v| v.tab == tab)?;
                    world.context = Some(context);
                    world.waiting.take()
                });
                if let Some((scroll, retried)) = waiting {
                    scroll_in(tab, scroll, retried);
                }
            }
            None => scroll_failed(tab, "the page gave no world to scroll from"),
        },
        (Step::Scroll(..), Some(parsed)) if parsed.get("exceptionDetails").is_none() => {}
        // The world went with its document (the page navigated): once more in a new one.
        (Step::Scroll(scroll, false), _) => {
            with_shell(|s| {
                if let Some(world) = s.vim_world.as_mut().filter(|v| v.tab == tab) {
                    world.context = None;
                }
            });
            scroll_in(tab, scroll, true);
        }
        (step, _) => scroll_failed(tab, &format!("no answer to {step:?}")),
    }
}

wrap_task! {
    struct InsertTask {
        window: WindowId,
        on: bool,
    }

    impl Task {
        fn execute(&self) {
            notify_insert(self.window, self.on);
        }
    }
}

wrap_dev_tools_message_observer! {
    struct ScrollObserver {
        tab: TabId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            if !(FIRST_MESSAGE_ID..=LAST_MESSAGE_ID).contains(&message_id) {
                return;
            }
            let result = result.unwrap_or_default().to_vec();
            let mut task = ScrollAnswerTask::new(self.tab, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a page's answer about scrolling");
            }
        }
    }
}

wrap_task! {
    struct ScrollAnswerTask {
        tab: TabId,
        message: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            scroll_answer(self.tab, self.message, self.success, &self.result);
        }
    }
}
