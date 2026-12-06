//! "Save page" in a page's context menu (see `navigation::saved_page`).
//!
//! One DevTools message, `Page.captureSnapshot`, goes to the page's browser; its id
//! runs from `FIRST_MESSAGE_ID` to `LAST_MESSAGE_ID`, apart from CEF's own (which count
//! up from 1) and every other feature's (`devtools_ids`), and is
//! recorded before it is sent through `send_dev_tools_message`: CEF can answer inside
//! the call. The answer is taken in a posted task and the file is written on the
//! downloads thread. One save runs at a time; a new one replaces it.

use super::*;
use crate::navigation::saved_page;

/// First and last id of the snapshot messages; see the module docs.
const FIRST_MESSAGE_ID: i32 = *devtools_ids::PAGE_SAVE.start();
const LAST_MESSAGE_ID: i32 = *devtools_ids::PAGE_SAVE.end();

/// The save under way.
pub(super) struct PageSave {
    /// The snapshot message it waits for.
    message: i32,
    /// The file the page is saved as.
    name: String,
    /// Where its tab lives for plugins (`plugins::scope`).
    scope: Option<Scope>,
    /// The tab's download folder when the save began (`download_folder`); the tab may
    /// be gone when the snapshot comes.
    dir: Option<std::path::PathBuf>,
    /// Observes the page's DevTools answers while the save waits; held only so that
    /// dropping the save ends the observation.
    _observer: Option<Registration>,
}

/// Saves the page `browser` shows, named after its title, in the download folder.
pub(super) fn save_page(browser: &Browser) -> Result<(), String> {
    let tab = tab_of(browser).ok_or("the page is not a tab")?;
    let title = with_shell(|s| s.entries.get(&tab).map(|e| e.title.clone())).unwrap_or_default();
    let host = browser.host().ok_or("the page has no browser")?;
    let observer = host.add_dev_tools_message_observer(Some(&mut SaveObserver::new()));
    if observer.is_none() {
        return Err("the page's developer channel cannot be observed".to_string());
    }
    let (message, replaced) = with_shell(|s| {
        let n = s.next_save_message.clamp(FIRST_MESSAGE_ID, LAST_MESSAGE_ID);
        s.next_save_message = if n >= LAST_MESSAGE_ID {
            FIRST_MESSAGE_ID
        } else {
            n + 1
        };
        let replaced = s.page_save.replace(PageSave {
            message: n,
            name: saved_page::file_name(&title),
            scope: s
                .entries
                .get(&tab)
                .map(|e| s.containers.plugin_scope(e.session)),
            dir: download_folder(s, s.entries.get(&tab).map(|e| e.session)),
            _observer: observer,
        });
        (n, replaced)
    });
    // Dropped once the shell is no longer borrowed: dropping a registration calls CEF.
    drop(replaced);
    let request = format!(
        r#"{{"id":{message},"method":"Page.captureSnapshot","params":{}}}"#,
        saved_page::SNAPSHOT_PARAMS
    );
    if host.send_dev_tools_message(Some(request.as_bytes())) != 1 {
        let ended = with_shell(|s| s.page_save.take());
        drop(ended);
        return Err("the page refused the snapshot".to_string());
    }
    Ok(())
}

/// Takes in DevTools answer `message`; an answer to any other message is ignored.
fn answer(message: i32, success: bool, result: &[u8]) {
    let ended = with_shell(|s| s.page_save.take_if(|p| p.message == message));
    let Some(save) = ended else {
        return;
    };
    let (name, scope, dir) = (save.name.clone(), save.scope, save.dir.clone());
    drop(save);
    let parsed = success
        .then(|| serde_json::from_slice::<serde_json::Value>(result).ok())
        .flatten();
    let Some(parsed) = parsed else {
        return page_not_saved("the page did not answer");
    };
    match saved_page::snapshot(&parsed) {
        Ok(text) => save_page_file(name, text.to_string(), scope, dir),
        Err(why) => page_not_saved(&why),
    }
}

wrap_dev_tools_message_observer! {
    struct SaveObserver {}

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
            let mut task = SaveAnswerTask::new(message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a page's snapshot to the UI thread");
            }
        }
    }
}

wrap_task! {
    struct SaveAnswerTask {
        message: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            answer(self.message, self.success, &self.result);
        }
    }
}
