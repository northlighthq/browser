//! DevTools' appearance: the browser's stylesheet (`ui/devtools-theme.css`) applied to each
//! frontend through its own DevTools protocol, and its theme kept in step with the
//! browser's.
//!
//! Applying it is a short chain of protocol requests whose answers arrive later; a failed
//! step leaves Chromium's appearance and says why once.

use super::*;

/// DevTools' appearance (`ui/devtools-theme.css`, its fonts inlined by the UI build).
const DEVTOOLS_THEME: &str = include_str!("../../../ui/dist/devtools-theme.css");

/// Applying `DEVTOOLS_THEME` to one DevTools frontend: the protocol requests on their
/// way, in order (the CSS domain, the frame, the stylesheet, its text).
pub(in crate::shell) struct StyleRun {
    browser: Browser,
    _registration: Registration,
    enable: Option<i32>,
    frame: Option<i32>,
    sheet: Option<i32>,
    text: Option<i32>,
}

/// Gives the DevTools frontend in `browser` the browser's appearance: a stylesheet of
/// its document, created and filled through the DevTools protocol (`CSS.createStyleSheet`,
/// `CSS.setStyleSheetText`), that overrides its design tokens (see
/// `ui/devtools-theme.css`). Only CSS: no script runs in the frontend. The stylesheet
/// stays when the protocol domains are turned off again, and follows the light and dark
/// switch by itself (DevTools switch a class on their root). Run each time the frontend
/// has loaded, which makes a new stylesheet.
fn style_devtools(browser: &Browser) {
    with_shell(|s| s.devtools_sheets.remove(&browser.identifier()));
    restyle_devtools(browser);
}

/// The text of the browser's stylesheet in DevTools: `DEVTOOLS_THEME` and, for a look
/// other than the built-in one, the design tokens it gives (`ui::theme::devtools_sheet`).
fn devtools_sheet_text() -> String {
    let tokens = with_shell(|s| s.look.as_ref().map(looks::devtools_sheet)).unwrap_or_default();
    format!("{DEVTOOLS_THEME}{tokens}")
}

/// Fills the browser's stylesheet in the DevTools frontend in `browser` with the
/// current look, the one made when it loaded, or a new one if there is none yet. Run
/// when the theme changes.
pub(in crate::shell) fn restyle_devtools(browser: &Browser) {
    let Some(host) = browser.host() else { return };
    let mut observer = DevToolsStyleObserver::new(browser.identifier());
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut observer)) else {
        return eprintln!(
            "warning: cannot watch DevTools' own session; they keep Chromium's appearance"
        );
    };
    with_shell(|s| {
        s.devtools_styles.insert(
            browser.identifier(),
            StyleRun {
                browser: browser.clone(),
                _registration: registration,
                enable: None,
                frame: None,
                sheet: None,
                text: None,
            },
        )
    });
    // The CSS domain needs the DOM domain, enabled first on the same session. Its
    // `CSS.enable` answers only once the document's stylesheets have loaded, and until
    // then `CSS.createStyleSheet` fails ("No target stylesheet found"): the next step
    // waits for that answer.
    host.execute_dev_tools_method(0, Some(&CefString::from("DOM.enable")), None);
    let id = host.execute_dev_tools_method(0, Some(&CefString::from("CSS.enable")), None);
    if id == 0 {
        return style_failed(browser.identifier(), "the CSS domain was not enabled");
    }
    with_shell(|s| {
        if let Some(run) = s.devtools_styles.get_mut(&browser.identifier()) {
            run.enable = Some(id);
        }
    });
}

/// The next step of `style_devtools` once the previous one is answered.
fn style_answer(browser_id: i32, message_id: i32, success: bool, result: &str) {
    let Some((browser, enable, frame, sheet, text)) = with_shell(|s| {
        let run = s.devtools_styles.get(&browser_id)?;
        Some((
            run.browser.clone(),
            run.enable,
            run.frame,
            run.sheet,
            run.text,
        ))
    }) else {
        return;
    };
    let step = Some(message_id);
    if step != enable && step != frame && step != sheet && step != text {
        return;
    }
    if !success {
        return style_failed(browser_id, result);
    }
    let Some(host) = browser.host() else { return };
    if step == enable {
        let id =
            host.execute_dev_tools_method(0, Some(&CefString::from("Page.getFrameTree")), None);
        if id == 0 {
            return style_failed(browser_id, "the frame tree was not requested");
        }
        with_shell(|s| {
            if let Some(run) = s.devtools_styles.get_mut(&browser_id) {
                run.frame = Some(id);
            }
        });
        return;
    }
    let value = serde_json::from_str::<serde_json::Value>(result).unwrap_or_default();
    let Some(mut params) = dictionary_value_create() else {
        return style_failed(browser_id, "cannot create DevTools parameters");
    };
    let known = with_shell(|s| s.devtools_sheets.get(&browser_id).cloned());
    let (method, next) = if let (true, Some(sheet_id)) = (step == frame, known) {
        // The stylesheet made when the frontend loaded is refilled.
        params.set_string(
            Some(&CefString::from("styleSheetId")),
            Some(&CefString::from(sheet_id.as_str())),
        );
        params.set_string(
            Some(&CefString::from("text")),
            Some(&CefString::from(devtools_sheet_text().as_str())),
        );
        ("CSS.setStyleSheetText", 2)
    } else if step == frame {
        let Some(frame_id) = value["frameTree"]["frame"]["id"].as_str() else {
            return style_failed(browser_id, "no frame in the frame tree");
        };
        params.set_string(
            Some(&CefString::from("frameId")),
            Some(&CefString::from(frame_id)),
        );
        ("CSS.createStyleSheet", 1)
    } else if step == sheet {
        let Some(sheet_id) = value["styleSheetId"].as_str() else {
            return style_failed(browser_id, "no stylesheet was created");
        };
        with_shell(|s| s.devtools_sheets.insert(browser_id, sheet_id.to_string()));
        params.set_string(
            Some(&CefString::from("styleSheetId")),
            Some(&CefString::from(sheet_id)),
        );
        params.set_string(
            Some(&CefString::from("text")),
            Some(&CefString::from(devtools_sheet_text().as_str())),
        );
        ("CSS.setStyleSheetText", 2)
    } else {
        // Applied: the domains go off again, the stylesheet stays.
        for method in ["CSS.disable", "DOM.disable"] {
            host.execute_dev_tools_method(0, Some(&CefString::from(method)), None);
        }
        let run = with_shell(|s| s.devtools_styles.remove(&browser_id));
        drop(run);
        return;
    };
    let id = host.execute_dev_tools_method(0, Some(&CefString::from(method)), Some(&mut params));
    if id == 0 {
        return style_failed(browser_id, &format!("{method} was not sent"));
    }
    with_shell(|s| {
        if let Some(run) = s.devtools_styles.get_mut(&browser_id) {
            if next == 1 {
                run.sheet = Some(id);
            } else {
                run.text = Some(id);
            }
        }
    });
}

/// DevTools keep Chromium's appearance; said once, with why.
fn style_failed(browser_id: i32, why: &str) {
    eprintln!("warning: DevTools keep Chromium's appearance: {why}");
    let run = with_shell(|s| s.devtools_styles.remove(&browser_id));
    drop(run);
}

/// Makes DevTools follow the browser's theme: their own theme setting follows the
/// `prefers-color-scheme` media feature, which is emulated in their browser through
/// the DevTools protocol (no script runs in them).
pub(in crate::shell) fn theme_devtools(browser: &Browser) {
    let Some(host) = browser.host() else {
        return;
    };
    let scheme = if LIGHT_THEME.load(Ordering::Relaxed) {
        "light"
    } else {
        "dark"
    };
    let message = serde_json::json!({
        "id": *devtools_ids::DEVTOOLS_THEME.start(),
        "method": "Emulation.setEmulatedMedia",
        "params": { "features": [{ "name": "prefers-color-scheme", "value": scheme }] },
    })
    .to_string();
    if host.send_dev_tools_message(Some(message.as_bytes())) == 0 {
        eprintln!("warning: cannot give DevTools the browser's theme; they follow the system's");
    }
}

wrap_task! {
    pub(super) struct StyleDevToolsTask {
        browser: Browser,
    }

    impl Task {
        fn execute(&self) {
            style_devtools(&self.browser);
        }
    }
}

// Answers to the steps of `style_devtools`, handled in a task of their own: CEF can
// answer inside `execute_dev_tools_method`, before its id is known.
wrap_dev_tools_message_observer! {
    struct DevToolsStyleObserver {
        browser_id: i32,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let result = String::from_utf8_lossy(result.unwrap_or_default()).into_owned();
            let mut task = StyleAnswerTask::new(self.browser_id, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule DevTools' appearance; they keep Chromium's");
            }
        }
    }
}

wrap_task! {
    struct StyleAnswerTask {
        browser_id: i32,
        message_id: i32,
        success: bool,
        result: String,
    }

    impl Task {
        fn execute(&self) {
            style_answer(self.browser_id, self.message_id, self.success, &self.result);
        }
    }
}
