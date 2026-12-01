//! Page dialogs, display, load and keyboard handlers of tabs.

use super::*;

wrap_jsdialog_handler! {
    pub(super) struct TabDialogHandler;

    impl JsdialogHandler {
        // `alert`, `confirm` and `prompt`: Alloy shows nothing, so the UI asks.
        fn on_jsdialog(
            &self,
            browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            _suppress_message: Option<&mut i32>,
        ) -> i32 {
            let (Some(tab), Some(callback)) = (browser.and_then(|b| tab_of(b)), callback) else {
                return 0;
            };
            let url = origin_url.map(|u| u.to_string()).unwrap_or_default();
            let kind = if dialog_type == JsdialogType::CONFIRM {
                PromptKind::Confirm
            } else if dialog_type == JsdialogType::PROMPT {
                PromptKind::Prompt
            } else {
                PromptKind::Alert
            };
            queue_prompt(
                tab,
                kind,
                governor::origin(&url).unwrap_or(&url).to_string(),
                message_text.map(|m| m.to_string()).unwrap_or_default(),
                default_prompt_text.map(|m| m.to_string()).unwrap_or_default(),
                PromptReply::Js(callback.clone()),
            );
            1
        }

        fn on_before_unload_dialog(
            &self,
            browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            _is_reload: i32,
            callback: Option<&mut JsdialogCallback>,
        ) -> i32 {
            let Some(browser) = browser else { return 0 };
            let (Some(tab), Some(callback)) = (tab_of(browser), callback) else {
                return 0;
            };
            let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
            // Browsers no longer show the page's own text here; it was used for scams.
            queue_prompt(
                tab,
                PromptKind::Leave,
                governor::origin(&url).unwrap_or(&url).to_string(),
                "Changes you made may not be saved.".to_string(),
                String::new(),
                PromptReply::Js(callback.clone()),
            );
            1
        }

        // The page navigated or closed: its open dialogs no longer apply.
        fn on_reset_dialog_state(&self, browser: Option<&mut Browser>) {
            if let Some(tab) = browser.and_then(|b| tab_of(b)) {
                drop_prompts(|p| p.tab == tab && !matches!(p.kind, PromptKind::Permission));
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
            }
            browser_closed();
        }
    }
}

wrap_task! {
    pub(super) struct FilterStatusTask {
        status: shield::FilterStatus,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|s| s.filters = self.status.clone());
            push_state();
        }
    }
}

// Shows the latest blocked-request counts; posted at most once per `BLOCKED_REFRESH_MS`
// (see `shield::record_blocked`).
wrap_task! {
    pub(super) struct BlockedCountTask {}

    impl Task {
        fn execute(&self) {
            shield::take_blocked_changes();
            push_state();
            refresh_shield_card();
        }
    }
}

wrap_task! {
    pub(super) struct GovernorTask {}

    impl Task {
        fn execute(&self) {
            govern();
        }
    }
}

wrap_task! {
    pub(super) struct DetachTabTask {
        browser_id: i32,
    }

    impl Task {
        fn execute(&self) {
            detach_tab(self.browser_id);
        }
    }
}

wrap_task! {
    pub(super) struct DetachTopBarTask {}

    impl Task {
        fn execute(&self) {
            let Some(view) = with_shell(|s| s.top_bar.take()) else { return };
            let mut view = View::from(&view);
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: the top bar has no parent panel to leave"),
            }
            if !with_shell(|s| s.closing) {
                apply_layout();
            }
        }
    }
}

wrap_task! {
    pub(super) struct DetachSurfaceTask {}

    impl Task {
        fn execute(&self) {
            let Some(overlay) = with_shell(|s| s.surface.take()) else { return };
            // Held while the overlay lets go of it, so that releasing it here destroys
            // the view, and with it the browser.
            let view = overlay.contents_view();
            overlay.destroy();
            drop(view);
        }
    }
}

wrap_task! {
    pub(super) struct DetachUiTask {}

    impl Task {
        fn execute(&self) {
            let Some(view) = with_shell(|s| s.ui_view.take()) else { return };
            let mut view = View::from(&view);
            // The UI view is a direct child of the window.
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: the browser UI view has no parent panel to leave"),
            }
        }
    }
}

pub(super) fn browser_closed() {
    if OPEN_BROWSERS.fetch_sub(1, Ordering::SeqCst) == 1 {
        // Request contexts are CEF objects: released after CEF shut down (with the
        // thread-local shell), they would crash.
        let contexts = with_shell(|s| std::mem::take(&mut s.contexts));
        drop(contexts);
        quit_message_loop();
    }
}

wrap_display_handler! {
    pub(super) struct TabDisplayHandler;

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            let mut url = String::new();
            let mut recorded = false;
            let active = update_tab(browser, |e| {
                e.title = title.clone();
                url = e.url.clone();
                recorded = e.session.records_history();
            });
            if recorded {
                with_shell(|s| history::retitle(&mut s.history, &url, &title));
            }
            if active == Some(true) {
                set_window_title(&title);
            }
        }

        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                let url = url.map(|u| u.to_string()).unwrap_or_default();
                // Error pages are data: URLs; keep showing the address that failed.
                if !url.starts_with("data:") {
                    let mut recorded = false;
                    let tab = browser.as_deref().and_then(tab_of);
                    let committed = url.clone();
                    update_tab(browser, |e| {
                        e.url = url;
                        recorded = e.session.records_history();
                    });
                    // Private pages never reach the address bar's suggestions.
                    if recorded {
                        with_shell(|s| history::record(&mut s.history, &committed, ""));
                    }
                    if let Some(tab) = tab {
                        let private = is_private_tab(tab);
                        emit(EventKind::NavigationCommitted, || Event::NavigationCommitted {
                            tab,
                            location: Location::of_tab(&committed, "", private),
                        });
                    }
                }
            }
        }

        // The link target under the pointer, shown at the bottom of the sidebar so the
        // destination is visible before clicking. Only the active tab's counts.
        fn on_status_message(&self, browser: Option<&mut Browser>, value: Option<&CefString>) {
            let Some(browser_id) = browser.map(|b| b.identifier()) else { return };
            let text = value.map(|v| v.to_string()).unwrap_or_default();
            let changed = with_shell(|s| {
                let active = s.tabs.active().and_then(|id| s.entries.get(&id))?;
                if active.browser.as_ref()?.identifier() != browser_id || s.status == text {
                    return None;
                }
                s.status = text;
                Some(())
            });
            if changed.is_some() {
                push_state();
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
    pub(super) struct FaviconCallback {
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
                Some(())
            });
            if changed.is_some() {
                push_state();
            }
        }
    }
}

wrap_load_handler! {
    pub(super) struct TabLoadHandler;

    impl LoadHandler {
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition_type: TransitionType) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                // A menu over the page belonged to the previous document.
                if browser.as_deref().and_then(tab_of).is_some_and(is_shown_tab) {
                    dismiss_menu();
                }
                // A new document: typed input and audio belonged to the previous one.
                mark_tab(browser, |e| {
                    e.user_input = false;
                    e.played_audio = false;
                });
            }
        }

        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: i32,
            can_go_back: i32,
            can_go_forward: i32,
        ) {
            let tab = browser.as_deref().and_then(tab_of);
            update_tab(browser, |e| {
                e.loading = is_loading == 1;
                e.can_go_back = can_go_back == 1;
                e.can_go_forward = can_go_forward == 1;
            });
            if is_loading == 0 && tab.is_some_and(is_shown_tab) {
                // The suggestions' snapshots show the page as it was.
                refresh_dropdown();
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
                let private = is_private_tab(tab);
                emit(EventKind::NavigationFailed, || Event::NavigationFailed {
                    tab,
                    error: code as i32,
                    location: Location::of_tab(&url, "", private),
                });
            }
            let page = data_url(&error_page::render(&url, &text, code as i32, LIGHT_THEME.load(Ordering::Relaxed)));
            frame.load_url(Some(&CefString::from(page.as_str())));
        }
    }
}

/// The native event CEF passes along with a key event.
#[cfg(target_os = "linux")]
pub(super) type OsEvent = sys::XEvent;
#[cfg(windows)]
pub(super) type OsEvent = sys::MSG;

wrap_keyboard_handler! {
    pub(super) struct ShortcutHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut OsEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(event) = event else {
                return 0;
            };
            if event.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            // The login dropdown's keys, while it is open over a page (see `passwords`).
            const SHIFT_CONTROL_ALT: u32 = (1 << 1) | (1 << 2) | (1 << 3);
            if !browser.as_deref().is_some_and(is_ui_browser) && event.modifiers & SHIFT_CONTROL_ALT == 0 {
                let key = match event.windows_key_code {
                    0x28 => "Down",
                    0x26 => "Up",
                    0x0D => "Enter",
                    0x1B => "Escape",
                    _ => "",
                };
                if !key.is_empty() && passwords::dropdown_key(key) {
                    return 1;
                }
            }
            let chord = Chord::new(event.windows_key_code, event.modifiers);
            // While the settings wait for a new shortcut, keys pressed in the UI are
            // taken as that shortcut instead of running one.
            let recording = browser.as_deref().is_some_and(is_ui_browser)
                && with_shell(|s| s.recording.is_some());
            if recording {
                if !chord.is_modifier_key() {
                    let mut task = RecordShortcutTask::new(event.windows_key_code, event.modifiers);
                    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                        eprintln!("error: cannot post a recorded shortcut to the UI thread");
                    }
                }
                return 1;
            }
            let target = with_shell(|s| {
                s.keymap.lookup(chord).map(|t| match t {
                    Target::Action(action) => Ok(action),
                    Target::Plugin { owner, command } => Err((owner.to_string(), command.to_string())),
                })
            });
            match target {
                Some(Ok(action)) => {
                    post_action(action);
                    1
                }
                // Only the plugin that owns the binding hears about it.
                Some(Err((owner, command))) => {
                    emit(EventKind::HotkeyPressed, || Event::HotkeyPressed { owner, command });
                    1
                }
                None => {
                    // Typing into a page's form: protect the tab from being discarded.
                    if event.focus_on_editable_field == 1 {
                        mark_tab(browser, |e| e.user_input = true);
                    }
                    0
                }
            }
        }
    }
}

/// Runs a hotkey's action as its own UI-thread task.
pub(super) fn post_action(action: actions::Action) {
    post(Command::RunAction { action });
}

wrap_task! {
    pub(super) struct RecordShortcutTask {
        key_code: i32,
        modifiers: u32,
    }

    impl Task {
        fn execute(&self) {
            let chord = Chord::new(self.key_code, self.modifiers);
            let Some(action) = with_shell(|s| s.recording) else { return };
            if chord == keymap::CANCEL {
                with_shell(|s| s.recording = None);
                push_state();
            } else if let Err(e) = bind_shortcut(action, chord, false) {
                eprintln!("error: {e}");
            }
        }
    }
}
