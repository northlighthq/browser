//! Chromium's PDF viewer in the theme's appearance (ADR 0042): a style sheet of the
//! browser's in the viewer's document, which sets the design tokens the viewer is drawn
//! with (`ui::theme::pdf_viewer_sheet`). Only CSS: no script runs in the viewer.
//!
//! The viewer is a frame of its own inside the tab (`ui::pdf_viewer`). The browser
//! reaches it through the tab's DevTools session: it finds the frame's target, attaches
//! a session to it (`Target.attachToTarget` with `flatten`), creates the style sheet or
//! refills the one it made before, and detaches; the sheet stays in the document. A
//! session per run, never auto-attaching, so no other frame or worker of the page is
//! touched.
//!
//! The messages carry ids from the viewer's range (`devtools_ids`), apart from every
//! other feature's and from the ids CEF gives `execute_dev_tools_method` calls and the
//! ones DevTools' frontend uses; they go out through `send_dev_tools_message`, so
//! that an id is recorded before it is sent (CEF can answer inside the call). Answers
//! are taken in a posted task. A failed step leaves Chromium's appearance and says why.

use super::*;
use crate::ui::pdf_viewer;
use serde_json::{Value, json};

/// First id of the viewer's DevTools messages; see the module docs.
const FIRST_MESSAGE_ID: i32 = *devtools_ids::PDF_VIEWER.start();
/// The ids end below the dock bridge's own (`devtools_ids`).
const LAST_MESSAGE_ID: i32 = *devtools_ids::PDF_VIEWER.end();

/// The PDF viewer a tab shows.
pub(super) struct PdfViewer {
    /// The browser's style sheet in the viewer's document, once made; refilled when
    /// the theme changes.
    sheet: Option<String>,
    /// The protocol requests on their way, if a run is going on.
    run: Option<Run>,
}

/// One run of styling a viewer: the step whose answer it waits for, what the earlier
/// answers gave, and the observer of the tab's DevTools answers while it waits.
struct Run {
    step: Step,
    awaiting: i32,
    /// The viewer frame's target and the session attached to it.
    target: Option<String>,
    session: Option<String>,
    _observer: Registration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// `Target.getTargetInfo`: the page's own target id.
    Page,
    /// `Target.getTargets`: the viewer frame's target.
    Targets,
    /// `Target.attachToTarget`: a session in the viewer frame.
    Attach,
    /// `CSS.enable`: answered once the document's style sheets are known.
    Css,
    /// `Page.getFrameTree`: the viewer's frame id, to create the style sheet in.
    Frame,
    /// `CSS.createStyleSheet`.
    Create,
    /// `CSS.setStyleSheetText`.
    Text,
}

/// The tab of `browser` loaded `frame`: when it is the viewer of the tab's PDF, the
/// viewer gets the theme's appearance. A viewer embedded deeper in a page keeps
/// Chromium's (`ui::pdf_viewer::viewer_target`).
pub(super) fn viewer_loaded(browser: &Browser, frame: &Frame) {
    let url = CefString::from(&frame.url()).to_string();
    if !pdf_viewer::is_viewer(&url) || !frame.parent().is_some_and(|p| p.is_main() == 1) {
        return;
    }
    let Some(tab) = tab_of(browser) else { return };
    let mut task = StyleViewerTask::new(tab);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot schedule the PDF viewer's appearance; it keeps Chromium's");
    }
}

/// Gives every tab's PDF viewer the current theme again. Run when the theme changes.
pub(super) fn restyle_pdf_viewers() {
    let tabs: Vec<TabId> = with_shell(|s| {
        s.entries
            .iter()
            .filter(|(_, e)| e.pdf_viewer.is_some())
            .map(|(&id, _)| id)
            .collect()
    });
    for tab in tabs {
        style_viewer(tab);
    }
}

/// The style sheet's text: the chosen theme's look of the viewer's variant.
fn sheet_text() -> String {
    let look = with_shell(|s| {
        let (look, _) = looks::resolve(
            &s.themes,
            &s.theme,
            &s.theme_overrides,
            looks::PDF_VIEWER_VARIANT,
        );
        look
    });
    looks::pdf_viewer_sheet(&look)
}

/// Starts styling the viewer of tab `tab`. A run already going on is given up: its
/// answers no longer match, and its session, if it has one, is detached.
fn style_viewer(tab: TabId) {
    let Some(browser) = with_shell(|s| s.entries.get(&tab).and_then(|e| e.browser.clone())) else {
        return;
    };
    let Some(host) = browser.host() else { return };
    let Some(observer) = host.add_dev_tools_message_observer(Some(&mut ViewerObserver::new(tab)))
    else {
        return eprintln!(
            "warning: cannot watch a tab's DevTools answers; its PDF viewer keeps Chromium's appearance"
        );
    };
    let old = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        let viewer = entry.pdf_viewer.get_or_insert(PdfViewer {
            sheet: None,
            run: None,
        });
        viewer.run.replace(Run {
            step: Step::Page,
            awaiting: 0,
            target: None,
            session: None,
            _observer: observer,
        })
    });
    // Dropped once the shell is no longer borrowed: dropping a registration calls CEF.
    if let Some(session) = old.as_ref().and_then(|r| r.session.clone()) {
        detach(&browser, &session);
    }
    drop(old);
    send(
        tab,
        &browser,
        Step::Page,
        "Target.getTargetInfo",
        json!({}),
        None,
    );
}

/// The next message id, recorded as the one `step` of tab `tab`'s run waits for.
fn next_id(tab: TabId, step: Step) -> Option<i32> {
    with_shell(|s| {
        let n = s.next_viewer_message.max(FIRST_MESSAGE_ID);
        let run = s.entries.get_mut(&tab)?.pdf_viewer.as_mut()?.run.as_mut()?;
        run.step = step;
        run.awaiting = n;
        // Wraps back to the first id long before CEF's own ids could get there.
        s.next_viewer_message = if n >= LAST_MESSAGE_ID {
            FIRST_MESSAGE_ID
        } else {
            n + 1
        };
        Some(n)
    })
}

/// Sends `method` with `params` for `step` of tab `tab`'s run, in the viewer's session
/// if `session` names it, recording its id first.
fn send(
    tab: TabId,
    browser: &Browser,
    step: Step,
    method: &str,
    params: Value,
    session: Option<&str>,
) {
    let Some(n) = next_id(tab, step) else { return };
    let message = message(n, method, params, session);
    let sent = browser
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 1);
    if !sent {
        failed(tab, &format!("DevTools refused {method}"));
    }
}

/// A DevTools message: id `n`, `method` with `params`, in `session` if given.
fn message(n: i32, method: &str, params: Value, session: Option<&str>) -> String {
    let mut message = json!({ "id": n, "method": method, "params": params });
    if let Some(session) = session {
        message["sessionId"] = Value::from(session);
    }
    message.to_string()
}

/// Sends a message whose answer nothing waits for, with an id of the viewer's range.
fn send_unanswered(browser: &Browser, method: &str, params: Value, session: Option<&str>) {
    let n = with_shell(|s| {
        let n = s.next_viewer_message.max(FIRST_MESSAGE_ID);
        s.next_viewer_message = if n >= LAST_MESSAGE_ID {
            FIRST_MESSAGE_ID
        } else {
            n + 1
        };
        n
    });
    if let Some(host) = browser.host() {
        host.send_dev_tools_message(Some(message(n, method, params, session).as_bytes()));
    }
}

/// Ends the viewer's session `session`; the style sheet stays in its document.
fn detach(browser: &Browser, session: &str) {
    let params = json!({ "sessionId": session });
    send_unanswered(browser, "Target.detachFromTarget", params, None);
}

/// Ends tab `tab`'s run: Chromium's appearance stays, said once with why.
fn failed(tab: TabId, why: &str) {
    eprintln!("warning: a PDF viewer keeps Chromium's appearance: {why}");
    finish(tab);
}

/// Ends tab `tab`'s run, detaching its session if it has one.
fn finish(tab: TabId) {
    let (browser, run) = with_shell(|s| {
        let entry = s.entries.get_mut(&tab);
        let browser = entry.as_ref().and_then(|e| e.browser.clone());
        let run = entry.and_then(|e| e.pdf_viewer.as_mut()?.run.take());
        (browser, run)
    });
    if let (Some(browser), Some(session)) = (browser, run.as_ref().and_then(|r| r.session.clone()))
    {
        for method in ["CSS.disable", "DOM.disable"] {
            send_unanswered(&browser, method, json!({}), Some(&session));
        }
        detach(&browser, &session);
    }
    drop(run);
}

/// Takes in DevTools answer `message` of tab `tab`. Answers to messages other than the
/// one the run waits for are ignored.
fn answer(tab: TabId, message: i32, success: bool, result: &[u8]) {
    let waiting = with_shell(|s| {
        let entry = s.entries.get(&tab)?;
        let viewer = entry.pdf_viewer.as_ref()?;
        let run = viewer.run.as_ref()?;
        (run.awaiting == message).then(|| {
            (
                run.step,
                entry.browser.clone(),
                run.target.clone(),
                run.session.clone(),
                viewer.sheet.clone(),
            )
        })
    });
    let Some((step, Some(browser), target, session, sheet)) = waiting else {
        return;
    };
    let value = serde_json::from_slice::<Value>(result).unwrap_or_default();
    if !success {
        // A sheet made in an earlier document of the same viewer frame is gone: make
        // a new one.
        if step == Step::Text && sheet.is_some() {
            with_shell(|s| {
                if let Some(viewer) = s.entries.get_mut(&tab).and_then(|e| e.pdf_viewer.as_mut()) {
                    viewer.sheet = None;
                }
            });
            let session = session.unwrap_or_default();
            return send(
                tab,
                &browser,
                Step::Frame,
                "Page.getFrameTree",
                json!({}),
                Some(&session),
            );
        }
        let error = value["message"].as_str().unwrap_or("no reason given");
        return failed(tab, &format!("{step:?} failed: {error}"));
    }
    match step {
        Step::Page => {
            let Some(page) = value["targetInfo"]["targetId"].as_str() else {
                return failed(tab, "the tab's target has no id");
            };
            // The page's id rides on the run as its target until the viewer's is known.
            set_run(tab, |r| r.target = Some(page.to_string()));
            send(
                tab,
                &browser,
                Step::Targets,
                "Target.getTargets",
                json!({}),
                None,
            );
        }
        Step::Targets => {
            let page = target.unwrap_or_default();
            let Some(viewer) = pdf_viewer::viewer_target(&value, &page) else {
                // The viewer went away (the tab navigated) before it was reached.
                return finish(tab);
            };
            set_run(tab, |r| r.target = Some(viewer.to_string()));
            let params = json!({ "targetId": viewer, "flatten": true });
            send(
                tab,
                &browser,
                Step::Attach,
                "Target.attachToTarget",
                params,
                None,
            );
        }
        Step::Attach => {
            let Some(session) = value["sessionId"].as_str() else {
                return failed(tab, "no session in the viewer");
            };
            set_run(tab, |r| r.session = Some(session.to_string()));
            // The CSS domain needs the DOM domain, enabled first on the same session.
            // `CSS.enable` answers once the document's style sheets have loaded.
            send_unanswered(&browser, "DOM.enable", json!({}), Some(session));
            send(
                tab,
                &browser,
                Step::Css,
                "CSS.enable",
                json!({}),
                Some(session),
            );
        }
        Step::Css => {
            let session = session.unwrap_or_default();
            match sheet {
                Some(sheet) => fill(tab, &browser, &sheet, &session),
                None => send(
                    tab,
                    &browser,
                    Step::Frame,
                    "Page.getFrameTree",
                    json!({}),
                    Some(&session),
                ),
            }
        }
        Step::Frame => {
            let Some(frame) = value["frameTree"]["frame"]["id"].as_str() else {
                return failed(tab, "no frame in the viewer's frame tree");
            };
            let params = json!({ "frameId": frame });
            let session = session.unwrap_or_default();
            send(
                tab,
                &browser,
                Step::Create,
                "CSS.createStyleSheet",
                params,
                Some(&session),
            );
        }
        Step::Create => {
            let Some(sheet) = value["styleSheetId"].as_str() else {
                return failed(tab, "no style sheet was created");
            };
            with_shell(|s| {
                if let Some(viewer) = s.entries.get_mut(&tab).and_then(|e| e.pdf_viewer.as_mut()) {
                    viewer.sheet = Some(sheet.to_string());
                }
            });
            fill(tab, &browser, sheet, &session.unwrap_or_default());
        }
        Step::Text => finish(tab),
    }
}

/// Fills the browser's style sheet `sheet` in the viewer with the current theme.
fn fill(tab: TabId, browser: &Browser, sheet: &str, session: &str) {
    let params = json!({ "styleSheetId": sheet, "text": sheet_text() });
    send(
        tab,
        browser,
        Step::Text,
        "CSS.setStyleSheetText",
        params,
        Some(session),
    );
}

/// Changes tab `tab`'s run with `change`.
fn set_run(tab: TabId, change: impl FnOnce(&mut Run)) {
    with_shell(|s| {
        if let Some(run) = s
            .entries
            .get_mut(&tab)
            .and_then(|e| e.pdf_viewer.as_mut())
            .and_then(|v| v.run.as_mut())
        {
            change(run);
        }
    });
}

wrap_task! {
    struct StyleViewerTask {
        tab: TabId,
    }

    impl Task {
        fn execute(&self) {
            style_viewer(self.tab);
        }
    }
}

// Answers to the viewer's messages, handled in a task of their own: CEF can answer
// inside `send_dev_tools_message`, before its id is known. Read from the raw messages:
// CEF passes answers from a frame's session (they carry a `sessionId`) to observers
// only as raw messages, never to `on_dev_tools_method_result`.
wrap_dev_tools_message_observer! {
    struct ViewerObserver {
        tab: TabId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            let Some(message) = message else { return 0 };
            let Some((id, success, result)) = answer_of(message) else { return 0 };
            let mut task = ViewerAnswerTask::new(self.tab, id, success, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a PDF viewer's DevTools answer");
            }
            // Other observers of the tab still see it.
            0
        }
    }
}

/// The answer in the raw DevTools message `message` if it answers one of the viewer's
/// messages: its id, whether it succeeded, and its result or error as JSON.
fn answer_of(message: &[u8]) -> Option<(i32, bool, Vec<u8>)> {
    let value: Value = serde_json::from_slice(message).ok()?;
    let id = i32::try_from(value["id"].as_i64()?).ok()?;
    if !(FIRST_MESSAGE_ID..=LAST_MESSAGE_ID).contains(&id) {
        return None;
    }
    let (success, body) = match value.get("error") {
        Some(error) => (false, error),
        None => (true, &value["result"]),
    };
    Some((id, success, body.to_string().into_bytes()))
}

wrap_task! {
    struct ViewerAnswerTask {
        tab: TabId,
        message_id: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            answer(self.tab, self.message_id, self.success, &self.result);
        }
    }
}
