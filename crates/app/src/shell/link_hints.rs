//! Link hints (see `input::hints`): one session per window labels what can be clicked
//! in the shown page and in the UI page, and takes the keys typed until a label is
//! complete.
//!
//! The page's targets are found and labelled by a script in an isolated world of its
//! main frame, created for the session through the tab's DevTools channel: the frame
//! tree, the world, then `Runtime.evaluate` calls in it. Nothing runs in the page's own
//! world, and the session's end takes the labels and the script's functions out. The
//! messages' ids run from `FIRST_MESSAGE_ID` to `LAST_MESSAGE_ID`, apart from CEF's own
//! (which count up from 1) and the other features' ranges, and go out through
//! `send_dev_tools_message`, so an id is recorded before its message is sent: CEF can
//! answer inside the call. Answers are taken in a posted task.
//!
//! The UI page finds and labels its own targets when asked (`hints-collect`, answered
//! with `Command::HintTargets`). Labels are given out once both have answered, the
//! page's first; a page that does not answer in `PAGE_DEADLINE_MS` is left without
//! labels. Keys are taken from every view of the window only while labels are shown
//! (`hint_key_event`).

use super::*;
use crate::input::hints::{self, Choice};
use serde_json::{Value, json};

/// First and last id of the sessions' DevTools messages; see the module docs.
const FIRST_MESSAGE_ID: i32 = *devtools_ids::LINK_HINTS.start();
const LAST_MESSAGE_ID: i32 = *devtools_ids::LINK_HINTS.end();

/// How long the page may take to report its targets, in ms; a page whose script is
/// stuck gets no labels, and the interface's are shown alone.
const PAGE_DEADLINE_MS: i64 = 1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    FrameTree,
    World,
    Collect,
    /// Drawing, dimming or removing labels: only a dimming's answer matters, as it says
    /// whether the page took its labels away after a click.
    Show,
    Filter,
    Choose,
}

/// The page's side of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageSide {
    /// Waiting for the page's targets.
    Asking,
    /// The page's world and its number of targets.
    Ready { context: i64, count: usize },
    /// No labels in the page: there is no page, or it did not answer.
    None,
}

/// The session under way in a window.
pub(super) struct LinkHints {
    /// Tells this session from one that replaced it.
    id: u32,
    window: WindowId,
    /// The tab whose page is labelled, if any.
    tab: Option<TabId>,
    /// A chosen link opens in a new tab.
    new_tab: bool,
    page: PageSide,
    /// The labels' world in the page, once created.
    context: Option<i64>,
    /// The UI page's number of targets, once it answered.
    ui: Option<usize>,
    /// The labels shown and what was typed; `None` until both sides answered.
    session: Option<hints::Session>,
    /// The page messages whose answers the session waits for.
    awaiting: Vec<(Step, i32)>,
    /// Observes the tab's DevTools answers; held only so that dropping the session ends
    /// the observation.
    _observer: Option<Registration>,
}

impl LinkHints {
    /// The window the labels are shown in.
    pub(super) fn window(&self) -> WindowId {
        self.window
    }
}

/// The hint hotkeys: starts a session in window `w`, or ends the one shown there.
pub(super) fn toggle_hints(w: WindowId, new_tab: bool) -> Result<(), String> {
    if with_shell(|s| s.link_hints.as_ref().is_some_and(|h| h.window == w)) {
        end_hints(w);
        return Ok(());
    }
    let subscriber =
        with_shell(|s| s.win(w).subscriber.clone()).ok_or("the interface is not ready")?;
    let (id, replaced) = with_shell(|s| {
        s.next_link_hints = s.next_link_hints.wrapping_add(1);
        (s.next_link_hints, s.link_hints.take())
    });
    // A session in another window ends; dropped once the shell is no longer borrowed:
    // dropping a registration calls CEF.
    if let Some(old) = replaced {
        finish_page(&old);
        notify_ui(old.window, json!({ "type": "hints-end" }));
        drop(old);
    }
    let shown = with_shell(|s| {
        let win = s.win(w);
        // The settings cover the page: only the interface is labelled.
        let tab = win.tabs.active().filter(|_| !win.settings_open)?;
        Some((tab, s.entries.get(&tab)?.browser.clone()?))
    });
    let observer = shown.as_ref().and_then(|(_, browser)| {
        browser
            .host()?
            .add_dev_tools_message_observer(Some(&mut HintsObserver::new(id)))
    });
    let page = if observer.is_some() {
        PageSide::Asking
    } else {
        PageSide::None
    };
    let replaced = with_shell(|s| {
        s.link_hints.replace(LinkHints {
            id,
            window: w,
            tab: shown.as_ref().map(|(t, _)| *t),
            new_tab,
            page,
            context: None,
            ui: None,
            session: None,
            awaiting: Vec::new(),
            _observer: observer,
        })
    });
    drop(replaced);
    send(&subscriber, &json!({ "type": "hints-collect" }).to_string());
    if page == PageSide::Asking {
        page_message(id, Step::FrameTree, "Page.getFrameTree", "{}".into());
        let mut task = PageDeadlineTask::new(id);
        if post_delayed_task(ThreadId::UI, Some(&mut task), PAGE_DEADLINE_MS) != 1 {
            eprintln!("error: cannot post the link hints' deadline to the UI thread");
        }
    }
    Ok(())
}

/// The UI page's answer to `hints-collect`: how many targets it labels.
pub(super) fn hint_targets(w: WindowId, count: usize) {
    let found = with_shell(|s| {
        let h = s
            .link_hints
            .as_mut()
            .filter(|h| h.window == w && h.ui.is_none())?;
        h.ui = Some(count.min(hints::MAX_TARGETS));
        Some(h.id)
    });
    if let Some(id) = found {
        show_when_ready(id);
    }
}

/// Gives out the labels once both documents reported their targets.
fn show_when_ready(id: u32) {
    let ready = with_shell(|s| {
        let h = s
            .link_hints
            .as_mut()
            .filter(|h| h.id == id && h.session.is_none())?;
        let page = match h.page {
            PageSide::Asking => return None,
            PageSide::Ready { count, .. } => count,
            PageSide::None => 0,
        };
        let ui = h.ui?;
        let session = hints::Session::new(page + ui);
        let labels = session.labels().to_vec();
        h.session = Some(session);
        Some((h.window, h.page, labels, page, h.new_tab, look_of(s)))
    });
    let Some((w, page, labels, page_count, new_tab, look)) = ready else {
        return;
    };
    if labels.is_empty() {
        notify_ui(w, json!({ "type": "hints-none" }));
        end_hints(w);
        return;
    }
    let split = page_count.min(labels.len());
    if let PageSide::Ready { context, .. } = page {
        let colours = hints::Colours::for_accent(look.colour(theme::Colour::Accent));
        let params = hints::show_params(context, &labels[..split], &colours);
        page_message(id, Step::Show, "Runtime.evaluate", params);
    }
    notify_ui(
        w,
        json!({ "type": "hints-show", "labels": &labels[split..], "total": labels.len(), "newTab": new_tab }),
    );
}

/// Whether the next character event is taken (`hints::route_key`). Key events of every
/// browser arrive on the UI thread, one after another.
static TAKE_NEXT_CHAR: AtomicBool = AtomicBool::new(false);

/// Takes a key event in window `w` while labels are shown there: every key goes to the
/// session, none to the page or the interface (`true`). Modifier keys alone pass. The
/// character of a key the session took is taken even if that key ended the session.
pub(super) fn hint_key_event(w: WindowId, event: &KeyEvent) -> bool {
    let kind = match event.type_ {
        KeyEventType::RAWKEYDOWN => hints::KeyKind::Down,
        KeyEventType::CHAR => hints::KeyKind::Char,
        _ => hints::KeyKind::Other,
    };
    let shown = with_shell(|s| {
        s.link_hints
            .as_ref()
            .is_some_and(|h| h.window == w && h.session.is_some())
    });
    let chord = Chord::new(event.windows_key_code, event.modifiers);
    let route = hints::route_key(
        kind,
        shown,
        chord.is_modifier_key(),
        TAKE_NEXT_CHAR.load(Ordering::Relaxed),
    );
    TAKE_NEXT_CHAR.store(route.take_next_char, Ordering::Relaxed);
    if route.to_session {
        let mut task = HintKeyTask::new(w, event.windows_key_code, event.modifiers);
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post a link hint's key to the UI thread");
        }
    }
    route.taken
}

/// Shift, Control and Alt in a key event's modifiers.
const SHIFT: u32 = 1 << 1;
const CONTROL_ALT: u32 = (1 << 2) | (1 << 3);

/// A key typed while labels are shown: a letter narrows them or chooses a target
/// (with Shift, a link opens in a new tab), Backspace takes a letter back, the hint
/// hotkeys and any other key end the session.
fn hint_key(w: WindowId, key_code: i32, modifiers: u32) {
    let letter = (0x41..=0x5A).contains(&key_code) && modifiers & CONTROL_ALT == 0;
    let step = with_shell(|s| {
        let active = s.win(w).tabs.active();
        let h = s.link_hints.as_mut().filter(|h| h.window == w)?;
        // The page labelled is no longer shown.
        if h.tab.is_some() && h.tab != active {
            return Some(None);
        }
        let session = h.session.as_mut()?;
        let step = match key_code {
            0x08 => session.back(),
            _ if letter => session.press(char::from(u8::try_from(key_code).ok()?)),
            _ => return Some(None),
        };
        Some(Some((
            step,
            h.id,
            h.page,
            h.new_tab || modifiers & SHIFT != 0,
        )))
    });
    match step {
        // No session here.
        None => {}
        Some(None) => end_hints(w),
        Some(Some((hints::Step::Unmatched, ..))) => {}
        Some(Some((hints::Step::Narrowed { typed, left }, id, page, _))) => {
            if let PageSide::Ready { context, .. } = page {
                page_message(
                    id,
                    Step::Filter,
                    "Runtime.evaluate",
                    hints::filter_params(context, &typed),
                );
            }
            notify_ui(
                w,
                json!({ "type": "hints-filter", "typed": typed, "left": left }),
            );
        }
        Some(Some((hints::Step::Chosen(index), id, page, new_tab))) => {
            choose(w, id, page, index, new_tab)
        }
    }
}

/// Acts on target `index`: the page's targets come first, then the interface's.
fn choose(w: WindowId, id: u32, page: PageSide, index: usize, new_tab: bool) {
    let in_page = match page {
        PageSide::Ready { context, count } if index < count => Some(context),
        _ => None,
    };
    let page_count = match page {
        PageSide::Ready { count, .. } => count,
        _ => 0,
    };
    match in_page {
        Some(context) => {
            // What the page does with the choice (a field taking the focus, a click
            // that needs the page focused) happens in the focused page.
            focus_active_tab(w);
            notify_ui(w, json!({ "type": "hints-end" }));
            page_message(
                id,
                Step::Choose,
                "Runtime.evaluate",
                hints::choose_params(context, index, new_tab),
            );
        }
        None => {
            let view = with_shell(|s| s.win(w).ui_view.clone());
            if let Some(view) = view {
                View::from(&view).request_focus();
            }
            notify_ui(
                w,
                json!({ "type": "hints-activate", "index": index - page_count }),
            );
            end_hints(w);
        }
    }
}

/// Ends the session of window `w`, taking every label away.
pub(super) fn end_hints(w: WindowId) {
    let ended = with_shell(|s| {
        if s.link_hints.as_ref().is_some_and(|h| h.window == w) {
            s.link_hints.take()
        } else {
            None
        }
    });
    let Some(ended) = ended else {
        return;
    };
    finish_page(&ended);
    notify_ui(w, json!({ "type": "hints-end" }));
    // Dropped once the shell is no longer borrowed: dropping a registration calls CEF.
    drop(ended);
}

/// Takes the labels and the script out of the session's page. The answer is not
/// awaited: the observer goes with the session.
fn finish_page(h: &LinkHints) {
    let PageSide::Ready { context, .. } = h.page else {
        return;
    };
    let Some(browser) = h
        .tab
        .and_then(|t| with_shell(|s| s.entries.get(&t)?.browser.clone()))
    else {
        return;
    };
    let n = with_shell(next_message_id);
    let message = json!({ "id": n, "method": "Runtime.evaluate", "params": serde_json::from_str::<Value>(&hints::end_params(context)).unwrap_or(Value::Null) });
    let sent = browser
        .host()
        .is_some_and(|host| host.send_dev_tools_message(Some(message.to_string().as_bytes())) == 1);
    if !sent {
        eprintln!("warning: cannot take the link hints out of the page");
    }
}

fn notify_ui(w: WindowId, message: Value) {
    if let Some(subscriber) = with_shell(|s| s.win(w).subscriber.clone()) {
        send(&subscriber, &message.to_string());
    }
}

/// The next id of the sessions' range.
fn next_message_id(s: &mut Shell) -> i32 {
    let n = s
        .next_hints_message
        .clamp(FIRST_MESSAGE_ID, LAST_MESSAGE_ID);
    s.next_hints_message = if n >= LAST_MESSAGE_ID {
        FIRST_MESSAGE_ID
    } else {
        n + 1
    };
    n
}

/// Sends `method` to the page of session `id`, recording its id first.
fn page_message(id: u32, step: Step, method: &str, params: String) {
    let recorded = with_shell(|s| {
        let n = next_message_id(s);
        let h = s.link_hints.as_mut().filter(|h| h.id == id)?;
        h.awaiting.push((step, n));
        let browser = s.entries.get(&h.tab?)?.browser.clone()?;
        Some((n, browser))
    });
    let Some((n, browser)) = recorded else {
        return;
    };
    let message = format!(r#"{{"id":{n},"method":"{method}","params":{params}}}"#);
    let sent = browser
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 1);
    if !sent {
        page_failed(id, &format!("the page refused {method}"));
    }
}

/// The page cannot be labelled: the interface's labels are shown alone, or, once
/// labels are shown, the session ends.
fn page_failed(id: u32, why: &str) {
    eprintln!("warning: link hints in the page: {why}");
    let state = with_shell(|s| {
        let h = s.link_hints.as_mut().filter(|h| h.id == id)?;
        let shown = h.session.is_some();
        if !shown {
            h.page = PageSide::None;
        }
        Some((h.window, shown))
    });
    match state {
        Some((w, true)) => end_hints(w),
        Some((_, false)) => show_when_ready(id),
        None => {}
    }
}

/// Takes in DevTools answer `message` for session `id`; answers to other messages, or
/// for a session that ended, are ignored.
fn answer(id: u32, message: i32, success: bool, result: &[u8]) {
    let step = with_shell(|s| {
        let h = s.link_hints.as_mut().filter(|h| h.id == id)?;
        let at = h.awaiting.iter().position(|&(_, n)| n == message)?;
        Some(h.awaiting.remove(at).0)
    });
    let Some(step) = step else {
        return;
    };
    let parsed = success
        .then(|| serde_json::from_slice::<Value>(result).ok())
        .flatten();
    let Some(parsed) = parsed else {
        return page_failed(id, &format!("no answer to {step:?}"));
    };
    match step {
        Step::FrameTree => match crate::memory::locks::main_frame_id(&parsed) {
            Some(frame) => page_message(
                id,
                Step::World,
                "Page.createIsolatedWorld",
                hints::world_params(frame),
            ),
            None => page_failed(id, "the page has no main frame"),
        },
        Step::World => match crate::memory::locks::context_id(&parsed) {
            Some(context) => {
                with_shell(|s| {
                    if let Some(h) = s.link_hints.as_mut().filter(|h| h.id == id) {
                        h.context = Some(context);
                    }
                });
                page_message(
                    id,
                    Step::Collect,
                    "Runtime.evaluate",
                    hints::collect_params(context),
                );
            }
            None => page_failed(id, "the page gave no world for the labels"),
        },
        Step::Collect => {
            let context = with_shell(|s| s.link_hints.as_ref().and_then(|h| h.context));
            match (hints::count(&parsed), context) {
                (Some(count), Some(context)) => {
                    let asking = with_shell(|s| {
                        let h = s
                            .link_hints
                            .as_mut()
                            .filter(|h| h.id == id && h.page == PageSide::Asking)?;
                        h.page = PageSide::Ready { context, count };
                        Some(())
                    });
                    if asking.is_some() {
                        show_when_ready(id);
                    }
                }
                _ => page_failed(id, "the page did not report its targets"),
            }
        }
        // A click in the page took its labels away: the session ends.
        Step::Filter if !hints::still_shown(&parsed) => {
            if let Some(w) = with_shell(|s| {
                s.link_hints
                    .as_ref()
                    .filter(|h| h.id == id)
                    .map(|h| h.window)
            }) {
                end_hints(w);
            }
        }
        Step::Choose => {
            let (w, tab) = match with_shell(|s| {
                s.link_hints
                    .as_ref()
                    .filter(|h| h.id == id)
                    .map(|h| (h.window, h.tab))
            }) {
                Some(found) => found,
                None => return,
            };
            match hints::choice(&parsed) {
                Ok(Choice::Done) => {}
                Ok(Choice::Open(url)) => open_link(w, tab, &url),
                Err(why) => eprintln!("warning: link hints in the page: {why}"),
            }
            end_hints(w);
        }
        Step::Show | Step::Filter => {}
    }
}

/// Opens a link the user chose with Shift in a new tab, in the session and group of
/// the tab it is in, as a link opened from the page would be. The address is never
/// logged.
fn open_link(w: WindowId, tab: Option<TabId>, url: &str) {
    if !is_web(url) {
        eprintln!("warning: a link chosen to open in a new tab is not a web address");
        return;
    }
    let source = tab.and_then(|t| with_shell(|s| s.entries.get(&t).map(|e| (e.session, e.group))));
    let Some((session, group)) = source else {
        eprintln!("warning: the tab of a chosen link is gone");
        return;
    };
    let group = group.filter(|&g| with_shell(|s| s.spaces.group(g).is_some()));
    if new_tab(w, url, Open::FromOpener(session), group).is_err() {
        eprintln!("warning: cannot open a chosen link in a new tab");
    }
}

wrap_task! {
    struct HintKeyTask {
        window: WindowId,
        key_code: i32,
        modifiers: u32,
    }

    impl Task {
        fn execute(&self) {
            hint_key(self.window, self.key_code, self.modifiers);
        }
    }
}

wrap_task! {
    struct PageDeadlineTask {
        id: u32,
    }

    impl Task {
        fn execute(&self) {
            let late = with_shell(|s| {
                s.link_hints
                    .as_ref()
                    .is_some_and(|h| h.id == self.id && h.page == PageSide::Asking)
            });
            if late {
                page_failed(self.id, "the page did not answer in time");
            }
        }
    }
}

wrap_dev_tools_message_observer! {
    struct HintsObserver {
        id: u32,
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
            let mut task = HintsAnswerTask::new(self.id, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a page's answer about link hints");
            }
        }
    }
}

wrap_task! {
    struct HintsAnswerTask {
        id: u32,
        message: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            answer(self.id, self.message, self.success, &self.result);
        }
    }
}
