//! Page dialogs (`alert`, `confirm`, `prompt`, "Leave this page?"), asked in the UI instead
//! of Chrome's dialogs, which Alloy lacks.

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
            suppress_message: Option<&mut i32>,
        ) -> i32 {
            let (Some(tab), Some(callback)) = (browser.and_then(|b| tab_of(b)), callback) else {
                return 0;
            };
            if !dialog_allowed(tab) {
                // CEF prefers suppressing to answering at once: Chromium then treats the
                // page as one that spams dialogs.
                return match suppress_message {
                    Some(suppress) => {
                        *suppress = 1;
                        0
                    }
                    None => {
                        callback.cont(0, Some(&CefString::from("")));
                        1
                    }
                };
            }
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
            if !dialog_allowed(tab) {
                // A page whose dialogs are no longer shown does not keep the user either.
                callback.cont(1, Some(&CefString::from("")));
                return 1;
            }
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
