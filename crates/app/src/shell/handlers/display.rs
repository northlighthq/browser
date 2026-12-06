//! What a tab's page reports about itself: its title, address, status text, favicon and
//! fullscreen.
//! Favicons are downloaded and re-encoded by the browser process, so the UI
//! page only ever sees PNG `data:` URLs.

use super::*;

/// Largest favicon edge requested from a page, in pixels (16 DIP at 2x scale).
const FAVICON_SIZE: u32 = 32;

wrap_display_handler! {
    pub(super) struct TabDisplayHandler {}

    impl DisplayHandler {
        // Alloy style leaves the window to the browser (see `fullscreen`).
        fn on_fullscreen_mode_change(&self, browser: Option<&mut Browser>, fullscreen: i32) {
            if let Some(browser) = browser {
                page_fullscreen_changed(browser, fullscreen == 1);
            }
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(w) = browser.as_deref().and_then(tab_window) else { return };
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            let mut url = String::new();
            let mut session = None;
            let active = update_tab(browser, |e| {
                e.title = title.clone();
                url = e.url.clone();
                session = Some(e.session);
            });
            let recorded = session.is_some_and(|session| with_shell(|s| records_history(s, session)));
            if recorded {
                with_shell(|s| history::retitle(&mut s.history, &url, &title));
            }
            if active == Some(true) {
                set_window_title(w, &title);
            }
        }

        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                let url = url.map(|u| u.to_string()).unwrap_or_default();
                // Error pages are data: URLs; keep showing the address that failed.
                if !url.starts_with("data:") {
                    let mut session = None;
                    let tab = browser.as_deref().and_then(tab_of);
                    let committed = url.clone();
                    let page = browser.as_deref().cloned();
                    update_tab(browser, |e| {
                        e.url = url;
                        session = Some(e.session);
                    });
                    // The new host may have a zoom of its own.
                    if let Some(page) = &page {
                        refresh_tab_zoom(page);
                        // Search's skin follows the tab onto and off its results pages.
                        super::super::search_skin::address_changed(page, &committed);
                    }
                    // What Chromium was told for a visit of a site the tab left.
                    release_visit_answers();
                    if let Some(tab) = tab {
                        pressure_follows_site(tab);
                    }
                    let recorded = session.is_some_and(|session| with_shell(|s| records_history(s, session)));
                    // Browsing in a protected container counts as using its keyring,
                    // so auto-lock does not close it in the middle of the work.
                    if let Some(Session::Container { id }) = session
                        && with_shell(|s| s.containers.get(id).is_some_and(|c| c.keyring.is_some()))
                    {
                        passwords::used();
                        // Its origin's site data is sealed with the container's (level
                        // "everything"); the address is the one the browser committed.
                        passwords::visited_origin(id, &committed);
                    }
                    // Private pages never reach the address bar's suggestions.
                    if recorded {
                        with_shell(|s| history::record(&mut s.history, &committed, "", unix_seconds()));
                    }
                    if let Some(tab) = tab {
                        emit(EventKind::NavigationCommitted, || Event::NavigationCommitted {
                            tab,
                            location: Location::of(&committed, ""),
                        });
                        // YouTube changes videos without loading a page.
                        sponsorblock::page_changed(tab);
                    }
                }
            }
        }

        // The link target under the pointer, shown at the bottom of the sidebar so the
        // destination is visible before clicking. Only the active tab's counts.
        fn on_status_message(&self, browser: Option<&mut Browser>, value: Option<&CefString>) {
            let Some(w) = browser.as_deref().and_then(tab_window) else { return };
            let Some(browser_id) = browser.map(|b| b.identifier()) else { return };
            let text = value.map(|v| v.to_string()).unwrap_or_default();
            let changed = with_shell(|s| {
                let active = s.win(w).tabs.active().and_then(|id| s.entries.get(&id))?;
                if active.browser.as_ref()?.identifier() != browser_id || s.win(w).status == text {
                    return None;
                }
                s.win_mut(w).status = text;
                Some(())
            });
            if changed.is_some() {
                send_status(w);
            }
        }

        // Fetches the page's first http(s) favicon through the browser process, which
        // decodes it; the UI only ever receives a re-encoded PNG.
        fn on_favicon_urlchange(&self, browser: Option<&mut Browser>, icon_urls: Option<&mut CefStringList>) {
            let Some(browser) = browser else { return };
            // A list built from the raw pointer borrows CEF's list and does not free it.
            let url = icon_urls
                .map(|list| {
                    let raw: *mut cef::sys::_cef_string_list_t = list.into();
                    CefStringList::from(raw).into_iter().collect::<Vec<_>>()
                })
                .unwrap_or_default()
                .into_iter()
                .find(|u| u.starts_with("https://") || u.starts_with("http://"));
            let Some(url) = url else {
                update_tab(Some(browser), |e| e.favicon = None);
                return;
            };
            let Some(host) = browser.host() else { return };
            let mut callback = FaviconCallback::new(browser.identifier());
            host.download_image(Some(&CefString::from(url.as_str())), 1, FAVICON_SIZE, 0, Some(&mut callback));
        }
    }
}

wrap_download_image_callback! {
    struct FaviconCallback {
        browser_id: i32,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(&self, _image_url: Option<&CefString>, _http_status_code: i32, image: Option<&mut Image>) {
            let favicon = image.and_then(|image| {
                // CEF returns nothing unless both size out-parameters are provided.
                let (mut width, mut height) = (0, 0);
                let png = image.as_png(1.0, 1, Some(&mut width), Some(&mut height))?;
                let mut bytes = vec![0u8; png.size()];
                png.data(Some(&mut bytes), 0);
                let encoded = CefString::from(&base64_encode(Some(&bytes))).to_string();
                Some(format!("data:image/png;base64,{encoded}"))
            });
            let changed = with_shell(|s| {
                let entry = s.entries.values_mut().find(|e| {
                    e.browser.as_ref().is_some_and(|b| b.identifier() == self.browser_id)
                })?;
                entry.favicon = favicon;
                // A bookmarked page keeps its bookmark's logo current, from the sessions
                // whose pages may be bookmarked at all (see `toggle_bookmark`).
                let (url, favicon, session) = (entry.url.clone(), entry.favicon.clone(), entry.session);
                let bookmark = match favicon {
                    Some(favicon) if records_history(s, session) => {
                        bookmarks::set_favicon(&mut s.bookmarks, &url, &favicon)
                    }
                    _ => false,
                };
                Some(bookmark)
            });
            if let Some(bookmark) = changed {
                if bookmark {
                    save_settings();
                }
                push_state();
            }
        }
    }
}

/// Now, in seconds since the Unix epoch, for the time of a visit; 0 for a clock set
/// before 1970, which only sorts that visit oddly in the history sheet.
fn unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
