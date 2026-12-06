//! Tabs' loading state, and the browser's own error page for failed loads.

use super::*;

wrap_load_handler! {
    pub(super) struct TabLoadHandler {}

    impl LoadHandler {
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition_type: TransitionType) {
            let w = browser.as_deref().and_then(tab_window);
            if frame.is_some_and(|f| f.is_main() == 1) {
                // A menu over the page belonged to the previous document.
                if browser.as_deref().and_then(tab_of).is_some_and(is_shown_tab) {
                    dismiss_menu(w.unwrap_or_default());
                }
                // So did its file choosers: the new document did not ask for them.
                #[cfg(target_os = "linux")]
                if let Some(browser) = browser.as_deref() {
                    withdraw_file_choosers(browser.identifier());
                }
                // A new document: typed input, audio and locks belonged to the previous one.
                let mut viewer = None;
                mark_tab(browser, |e| {
                    e.user_input = false;
                    e.played_audio = false;
                    e.typed.clear();
                    e.last_audible = None;
                    e.lock_probe = None;
                    // A page loads again: no crash page is owed for the previous one.
                    e.crashed = false;
                    viewer = e.pdf_viewer.take();
                });
                // Dropped once the shell is no longer borrowed: it holds a registration.
                drop(viewer);
            }
        }

        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            if let (Some(browser), Some(frame)) = (browser, frame) {
                viewer_loaded(browser, frame);
                // Segments sent while the document was being set up can be lost.
                if frame.is_main() == 1
                    && let Some(tab) = tab_of(browser)
                {
                    sponsorblock::page_changed(tab);
                    // Where the user would try to install a Chrome extension, say that
                    // it cannot be done, next to the page; once per load, not per
                    // in-page navigation, and once while it waits (the queue keeps one).
                    if web_store::is_store(&CefString::from(&frame.url()).to_string()) {
                        with_shell(|s| s.notices.push(Level::Info, Topic::Extensions, web_store::NOTICE));
                        push_state();
                    }
                }
            }
        }

        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: i32,
            can_go_back: i32,
            can_go_forward: i32,
        ) {
            let Some(w) = browser.as_deref().and_then(tab_window) else { return };
            let tab = browser.as_deref().and_then(tab_of);
            let page = browser.as_deref().cloned();
            update_tab(browser, |e| {
                e.loading = is_loading == 1;
                e.can_go_back = can_go_back == 1;
                e.can_go_forward = can_go_forward == 1;
            });
            // Chromium applies the host's zoom when the navigation commits; read it
            // once the load ends, whichever way it got there.
            if let Some(page) = page.filter(|_| is_loading == 0) {
                refresh_tab_zoom(&page);
            }
            if is_loading == 0 && tab.is_some_and(is_shown_tab) {
                // The suggestions' snapshots show the page as it was.
                refresh_dropdown(w);
            }
            match (tab, is_loading == 1) {
                (Some(tab), true) => emit(EventKind::TabLoading, || Event::TabLoading { tab }),
                (Some(tab), false) => emit(EventKind::TabLoaded, || Event::TabLoaded { tab }),
                (None, _) => {}
            }
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let code = sys::cef_errorcode_t::from(error_code);
            // Aborted loads (stop button, downloads, replaced navigations) are not errors.
            if code == sys::cef_errorcode_t::ERR_ABORTED {
                return;
            }
            let Some(frame) = frame.filter(|f| f.is_main() == 1) else {
                return;
            };
            let url = failed_url.map(|u| u.to_string()).unwrap_or_default();
            let text = error_text.map(|t| t.to_string()).unwrap_or_default();
            // A failed navigation never commits, so record the address that failed.
            let failed = url.clone();
            let tab = browser.as_deref().and_then(tab_of);
            update_tab(browser, |e| e.url = failed);
            if let Some(tab) = tab {
                emit(EventKind::NavigationFailed, || Event::NavigationFailed {
                    tab,
                    error: code as i32,
                    location: Location::of(&url, ""),
                });
            }
            let typed = crate::security::sites::site_of(&url).filter(|_| error_page::is_not_found(code as i32));
            let (look, meant) = with_shell(|s| {
                let meant = typed.as_deref().and_then(|typed| {
                    let mut candidates: Vec<String> = Vec::new();
                    let urls = s.bookmarks.iter().map(|b| b.url.as_str()).chain(s.history.iter().map(|v| v.url.as_str()));
                    for site in urls.filter_map(crate::security::sites::site_of) {
                        if !candidates.contains(&site) {
                            candidates.push(site);
                        }
                    }
                    crate::security::lookalike::mistyped(typed, &candidates).map(str::to_string)
                });
                (look_of(s), meant)
            });
            let meant = typed.as_deref().zip(meant.as_deref());
            let page = data_url(&error_page::render(&url, &text, code as i32, &look, meant));
            frame.load_url(Some(&CefString::from(page.as_str())));
        }
    }
}
