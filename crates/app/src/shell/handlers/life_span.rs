//! Tab browsers' life span: popups become tabs of the opener's session, and closing
//! browsers are detached and counted.

use super::*;

/// Opens `url`, which the page in `opener` asked for, in a new tab of the opener's
/// session and group. Refused when the opener is not a known tab: guessing a session
/// could carry a private page's cookies into the default one. Runs on the UI thread.
pub(in crate::shell) fn open_from(opener: Option<&Browser>, url: String) {
    let place = opener
        .and_then(tab_of)
        .and_then(|tab| with_shell(|s| s.entries.get(&tab).map(|e| (e.session, e.group))));
    let Some((session, group)) = place else {
        eprintln!("error: refused to open a page from an unknown tab");
        return;
    };
    let mut task = OpenTabTask::new(url, session, group);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post opening a tab to the UI thread");
    }
}

wrap_task! {
    struct OpenTabTask {
        url: String,
        session: Session,
        group: Option<GroupId>,
    }

    impl Task {
        fn execute(&self) {
            // The opener's group may have gone meanwhile; the session stays the same.
            let group = self.group.filter(|&g| with_shell(|s| s.spaces.group(g).is_some()));
            if let Err(e) = new_tab(&self.url, Open::FromOpener(self.session), group) {
                eprintln!("error: {e}");
            }
        }
    }
}

wrap_life_span_handler! {
    pub(super) struct TabLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // Popups and target=_blank links open as tabs in this window, in the
            // opener's session.
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            if !url.is_empty() {
                open_from(browser.as_deref(), url);
            }
            1
        }

        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            if let Some(browser) = browser {
                let mut task = DetachTabTask::new(browser.identifier());
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    eprintln!("error: cannot schedule closing a tab");
                }
            }
            // Handled: the view is detached instead of closing the window.
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                shield::reset_blocked(browser.identifier());
                passwords::tab_browser_closed(browser.identifier());
            }
            browser_closed();
        }
    }
}
