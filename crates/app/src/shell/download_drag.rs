//! Dragging finished downloads out of the downloads sheet: into another application (a
//! file manager, a chat) or onto a page in a tab, as files.
//!
//! In windowed mode CEF has no way to start a native drag from the browser process
//! (`StartDragging` and the `DragSource*` calls exist for off-screen rendering only),
//! so a drag that carries files must start in a renderer, as an HTML drag. Chromium
//! keeps a dragged file only when the renderer that started the drag may read it
//! (`RenderWidgetHostImpl::StartDragging` checks `ChildProcessSecurityPolicy::
//! CanReadFile`), and drops a `file:` URL in a drag from a renderer that may not load
//! one (it arrives as `about:blank#blocked`). So the UI page holds a `File` for each
//! finished download and puts it in the drag of its row.
//!
//! The browser gives the UI page those files through its own DevTools channel to the
//! page: `DOM.setFileInputFiles` on a hidden file input of the page, which also lets the
//! page's renderer read them. A file chooser cannot do it: Chromium refuses choosers in
//! a view smaller than 400x300 DIP, which the sidebar is. The files are the finished
//! downloads the browser lists itself; nothing the UI page sends names a path, and web
//! content never shares the UI page's renderer.

use super::*;

/// First id of the DevTools messages that lend files to the UI page. Far above the ids
/// CEF gives `execute_dev_tools_method` calls on the same browser, which count up from 1.
const FIRST_MESSAGE_ID: i32 = 1 << 27;

/// Most downloads lent in one go; the list of a session is never near it.
const MAX_LENT: usize = 1_000;

/// Files on their way to window `w`'s UI page (see the module docs).
pub(super) struct Lend {
    paths: Vec<std::path::PathBuf>,
    /// The message the lend waits for, and whether it is the last step.
    awaiting: i32,
    setting: bool,
    /// A lend the page never answered (it was reloaded) stops blocking the next one
    /// after `LEND_WAIT`.
    started: Instant,
}

/// How long a lend may wait for the UI page's answers.
const LEND_WAIT: Duration = Duration::from_secs(10);

/// Gives window `w`'s UI page a `File` for every finished download it does not hold
/// yet (`held`, by download id), for dragging them out of the downloads sheet.
pub(super) fn lend_downloads(w: WindowId, held: &[u32]) -> Result<(), String> {
    if held.len() > MAX_LENT {
        return Err("cannot lend downloads: too many held".to_string());
    }
    let (ui, lent, busy) = with_shell(|s| {
        let lent = lendable_downloads(&s.downloads, held, MAX_LENT);
        (
            s.win(w).ui_browser.clone(),
            lent,
            s.win(w)
                .lend
                .as_ref()
                .is_some_and(|l| l.started.elapsed() < LEND_WAIT),
        )
    });
    let ui = ui.ok_or("cannot lend downloads: the UI page is not ready")?;
    // The page asks again when the files it waits for arrive.
    if lent.is_empty() || busy {
        return Ok(());
    }
    let ids: Vec<u32> = lent.iter().map(|(id, _)| *id).collect();
    let params = serde_json::json!({
        "expression": format!("lendTarget({})", serde_json::json!(ids)),
        "objectGroup": "lend",
    });
    with_shell(|s| {
        s.win_mut(w).lend = Some(Lend {
            paths: lent.into_iter().map(|(_, path)| path).collect(),
            awaiting: 0,
            setting: false,
            started: Instant::now(),
        });
    });
    send_lend(w, &ui, false, "Runtime.evaluate", &params);
    Ok(())
}

/// Sends a step of window `w`'s lend, recording its id first: CEF can answer inside
/// `send_dev_tools_message`.
fn send_lend(w: WindowId, ui: &Browser, setting: bool, method: &str, params: &serde_json::Value) {
    let n = with_shell(|s| {
        let n = s.next_lend_message.max(FIRST_MESSAGE_ID);
        s.next_lend_message = n.checked_add(1).unwrap_or(FIRST_MESSAGE_ID);
        let lend = s.win_mut(w).lend.as_mut()?;
        lend.awaiting = n;
        lend.setting = setting;
        Some(n)
    });
    let Some(n) = n else {
        return;
    };
    let message = serde_json::json!({ "id": n, "method": method, "params": params }).to_string();
    let sent = ui
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 1);
    if !sent {
        with_shell(|s| s.win_mut(w).lend = None);
        eprintln!(
            "warning: DevTools refused to give the UI page its downloads ({method}); they cannot be dragged"
        );
    }
}

/// Whether DevTools message `id` on window `w`'s UI page belongs to a lend, whose answer
/// then goes to [`lend_answered`] in a posted task.
pub(super) fn is_lend_message(id: i32) -> bool {
    id >= FIRST_MESSAGE_ID && id < FIRST_MESSAGE_ID.saturating_mul(2)
}

/// Takes in the UI page's DevTools answer to lend message `id`.
pub(super) fn lend_answered(w: WindowId, id: i32, success: bool, result: &[u8]) {
    let found = with_shell(|s| {
        let lend = s.win(w).lend.as_ref().filter(|l| l.awaiting == id)?;
        Some((
            lend.setting,
            lend.paths.clone(),
            s.win(w).ui_browser.clone()?,
        ))
    });
    let Some((setting, paths, ui)) = found else {
        return;
    };
    let parsed = serde_json::from_slice::<serde_json::Value>(result)
        .ok()
        .filter(|_| success);
    if setting {
        with_shell(|s| s.win_mut(w).lend = None);
        if parsed.is_none() {
            eprintln!(
                "warning: the UI page did not take its downloads' files; they cannot be dragged"
            );
        }
        devtools(
            &ui,
            "Runtime.releaseObjectGroup",
            &[("objectGroup", "lend")],
        );
        return;
    }
    let Some(object) = parsed
        .as_ref()
        .and_then(|v| v["result"]["objectId"].as_str())
        .map(str::to_string)
    else {
        with_shell(|s| s.win_mut(w).lend = None);
        eprintln!(
            "warning: the UI page has no input for its downloads' files; they cannot be dragged"
        );
        return;
    };
    let files: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let params = serde_json::json!({ "files": files, "objectId": object });
    send_lend(w, &ui, true, "DOM.setFileInputFiles", &params);
}

wrap_task! {
    pub(super) struct LendAnswerTask {
        window: WindowId,
        message: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            lend_answered(self.window, self.message, self.success, &self.result);
        }
    }
}
