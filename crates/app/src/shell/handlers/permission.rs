//! Permission requests from pages. Alloy shows no prompts of its own, so each request is
//! asked in the UI (see `prompt_queue`); one that `prompts` cannot describe is denied
//! without asking.

use super::*;

wrap_permission_handler! {
    pub(in crate::shell) struct PromptPermissionHandler;

    impl PermissionHandler {
        // Requests the UI can describe (`prompts`) are asked about; anything else, a
        // request from a browser that is not a tab, or one the page presses on the user
        // (`permission_pressed`), is denied without asking.
        fn on_request_media_access_permission(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            match (browser.and_then(|b| tab_of(b)), prompts::media_words(requested_permissions)) {
                (Some(tab), Ok(words)) if permission_pressed(tab, &origin, &prompts::sentence(&words)) => {
                    callback.cancel();
                }
                (Some(tab), Ok(words)) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    prompts::sentence(&words),
                    String::new(),
                    PromptReply::Media(callback.clone(), requested_permissions),
                ),
                (tab, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
                    if let Some(tab) = tab {
                        remember_permission(tab, &origin, UNDESCRIBED_PERMISSION, false, true);
                    }
                    callback.cancel();
                }
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            match (browser.and_then(|b| tab_of(b)), prompts::permission_words(requested_permissions)) {
                (Some(tab), Ok(words)) if permission_pressed(tab, &origin, &prompts::sentence(&words)) => {
                    callback.cont(PermissionRequestResult::DENY);
                }
                (Some(tab), Ok(words)) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    prompts::sentence(&words),
                    String::new(),
                    PromptReply::Permission(callback.clone()),
                ),
                (tab, result) => {
                    log_denied(&origin, result.err().unwrap_or(0));
                    if let Some(tab) = tab {
                        remember_permission(tab, &origin, UNDESCRIBED_PERMISSION, false, true);
                    }
                    callback.cont(PermissionRequestResult::DENY);
                }
            }
            1
        }
    }
}

/// What the lock card says a site asked for when the browser could not describe it.
const UNDESCRIBED_PERMISSION: &str = "use something the browser cannot describe";

fn log_denied(origin: &str, unknown: u32) {
    eprintln!(
        "warning: denied a permission request from {origin} for unsupported permissions {unknown:#x}"
    );
}
