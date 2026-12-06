//! Tab browsers' life span: popups become tabs of the opener's session, and closing
//! browsers are detached and counted.

use super::*;

/// Opens `url`, which the page in `opener` asked for, in a new tab of the opener's
/// session and group. Refused when the opener is not a known tab: guessing a session
/// could carry a private page's cookies into the default one. Runs on the UI thread.
pub(in crate::shell) fn open_from(opener: Option<&Browser>, url: String) {
    let place = opener.and_then(tab_of).and_then(|tab| {
        with_shell(|s| {
            let e = s.entries.get(&tab)?;
            Some((s.window_of_tab(tab)?, e.session, e.group))
        })
    });
    let Some((w, session, group)) = place else {
        eprintln!("error: refused to open a page from an unknown tab");
        return;
    };
    open_in_session(w, url, session, group);
}

/// Opens `url` in a new tab of `session` and `group`, from a task: CEF is asking about
/// a pop-up while this runs. Runs on the UI thread.
pub(in crate::shell) fn open_in_session(
    w: WindowId,
    url: String,
    session: Session,
    group: Option<GroupId>,
) {
    let mut task = OpenTabTask::new(w, url, session, group);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post opening a tab to the UI thread");
    }
}

wrap_task! {
    struct OpenTabTask {
        window: WindowId,
        url: String,
        session: Session,
        group: Option<GroupId>,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            // The opener's group may have gone meanwhile; the session stays the same.
            let group = self.group.filter(|&g| with_shell(|s| s.spaces.group(g).is_some()));
            if let Err(e) = new_tab(w, &self.url, Open::FromOpener(self.session), group) {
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
            target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // `window.open` with window features opens a pop-up window (see
            // `popup_windows`); other pop-ups and target=_blank links open as tabs in
            // this window, in the opener's session.
            if let Some(client) = client
                && take_popup(browser.as_deref(), target_disposition, popup_features)
            {
                *client = Some(PopupClient::new());
                // The current scriptlet index, not the opener's, which CEF would copy.
                if let Some(extra_info) = extra_info {
                    *extra_info = inject::extra_info();
                }
                return 0;
            }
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
                #[cfg(target_os = "linux")]
                super::super::page_scripts::browser_closed(browser.identifier());
            }
            browser_closed();
        }
    }
}
