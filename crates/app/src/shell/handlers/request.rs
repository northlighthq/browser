//! Tabs' network requests, checked against content blocking (see `shield`) on the IO
//! thread, where CEF asks about each one.
//!
//! The IO thread must never block or touch the shell state, so the UI is told about
//! blocked requests through a delayed UI-thread task: a few times per page rather than
//! once per request.

use super::*;

/// Delay before blocked-request counts are shown, so a page that triggers hundreds of
/// blocks refreshes the UI a few times, not once per request.
const BLOCKED_REFRESH_MS: i64 = 500;

wrap_request_handler! {
    pub(super) struct TabRequestHandler;

    impl RequestHandler {
        // Called on the IO thread for every request of a tab.
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            let initiator = request_initiator.map(|i| i.to_string()).unwrap_or_default();
            Some(BlockingResourceHandler::new(initiator))
        }
    }
}

wrap_resource_request_handler! {
    struct BlockingResourceHandler {
        initiator: String,
    }

    impl ResourceRequestHandler {
        // Every path returns explicitly: the cef crate's default value means cancel.
        fn on_before_resource_load(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CONTINUE;
            };
            let browser_id = browser.as_deref().map(|b| b.identifier());
            let Some(kind) = shield::request_type(request.resource_type()) else {
                // A top-level navigation: the count starts again with the new page.
                if let Some(id) = browser_id {
                    shield::reset_blocked(id);
                }
                strip_navigation(request, &self.initiator);
                return ReturnValue::CONTINUE;
            };
            let url = CefString::from(&request.url()).to_string();
            let is_main = frame.as_deref().is_some_and(|f| f.is_main() == 1);
            let source = if self.initiator.is_empty() {
                frame.map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default()
            } else {
                self.initiator.clone()
            };
            // Per-site exceptions follow the tab's top-level page. A main-frame request comes
            // from that page (its initiator is current even while the browser's record of
            // the frame still shows the previous page); a subframe's is asked of the browser.
            let top = if is_main {
                source.clone()
            } else {
                browser
                    .as_deref()
                    .and_then(|b| b.main_frame())
                    .map(|f| CefString::from(&f.url()).to_string())
                    .unwrap_or_default()
            };
            let method = CefString::from(&request.method()).to_string();
            let Some(blocked) = shield::should_block(&url, &source, &top, kind, &method) else {
                return ReturnValue::CONTINUE;
            };
            if let Some(id) = browser_id
                && shield::record_blocked(id, &blocked)
            {
                let mut task = BlockedCountTask::new();
                post_delayed_task(ThreadId::UI, Some(&mut task), BLOCKED_REFRESH_MS);
            }
            ReturnValue::CANCEL
        }
    }
}

// Shows the latest blocked-request counts; posted at most once per `BLOCKED_REFRESH_MS`
// (see `shield::record_blocked`).
wrap_task! {
    struct BlockedCountTask {}

    impl Task {
        fn execute(&self) {
            shield::take_blocked_changes();
            push_state();
            refresh_shield_card();
        }
    }
}
