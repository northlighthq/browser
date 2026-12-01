//! The UI page's queries to the browser.

use super::*;

// ---------------------------------------------------------------------------
// UI <-> browser bridge
// ---------------------------------------------------------------------------

pub(super) struct UiQueryHandler;

impl BrowserSideHandler for UiQueryHandler {
    fn on_query_str(
        &self,
        browser: Option<Browser>,
        frame: Option<Frame>,
        _query_id: i64,
        request: &str,
        persistent: bool,
        callback: Arc<Mutex<dyn BrowserSideCallback>>,
    ) -> bool {
        // Only the main frame of the UI browser may drive the browser; the split view
        // divider may only move the split.
        let main_frame = frame.as_ref().is_some_and(|f| f.is_main() == 1);
        let divider = main_frame
            && browser.as_ref().is_some_and(|b| {
                with_shell(|s| {
                    s.divider_browser
                        .as_ref()
                        .is_some_and(|d| d.is_same(Some(&mut b.clone())) == 1)
                })
            });
        if divider {
            return match commands::parse(request) {
                Ok(command @ Command::DragSplit { .. }) => {
                    post(command);
                    if let Ok(cb) = callback.lock() {
                        cb.success_str("ok");
                    }
                    true
                }
                _ => {
                    if let Ok(cb) = callback.lock() {
                        cb.failure(403, "not allowed");
                    }
                    true
                }
            };
        }
        let trusted = browser.as_ref().is_some_and(is_ui_browser) && main_frame;
        let fail = |code: i32, message: &str| match callback.lock() {
            Ok(cb) => cb.failure(code, message),
            Err(_) => eprintln!("error: UI query callback lock is poisoned"),
        };
        if !trusted {
            fail(403, "not allowed");
            return true;
        }
        match commands::parse(request) {
            Ok(Command::Subscribe) if persistent => {
                with_shell(|s| s.subscriber = Some(callback.clone()));
                push_state();
                // The UI page is ready: open the top bar if the settings put it there.
                ensure_top_bar();
                ensure_surface();
            }
            Ok(Command::Subscribe) => fail(400, "subscribe must be a persistent query"),
            Ok(command) => match refusal(&command) {
                Some(reason) => fail(400, &reason),
                None => {
                    post(command);
                    match callback.lock() {
                        Ok(cb) => cb.success_str("ok"),
                        Err(_) => eprintln!("error: UI query callback lock is poisoned"),
                    }
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                fail(400, &e);
            }
        }
        true
    }

    fn on_query_canceled(&self, _browser: Option<Browser>, _frame: Option<Frame>, _query_id: i64) {
        with_shell(|s| s.subscriber = None);
    }
}

/// Why a command from the UI is refused before it runs, so the UI can show it. Only
/// saving a search engine is checked here (the settings page shows the problem next to
/// the form); `run` checks it again against the engines as they are by then.
pub(super) fn refusal(command: &Command) -> Option<String> {
    let Command::SaveSearchEngine {
        id,
        name,
        search_url,
        suggest_url,
        keyword,
    } = command
    else {
        return None;
    };
    with_shell(|s| {
        search::saved(
            &s.custom_engines,
            *id,
            name.clone(),
            search_url.clone(),
            suggest_url.clone(),
            keyword.clone(),
        )
        .err()
    })
}

wrap_task! {
    pub(super) struct CommandTask {
        command: Command,
    }

    impl Task {
        fn execute(&self) {
            run(self.command.clone());
        }
    }
}
