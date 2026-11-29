//! CEF application, browser-process handler and client.
//!
//! The browser uses CEF's Chrome style with a natively created window, which provides
//! Chrome's own UI (tab strip, omnibox, menus, downloads, find, print).

use cef::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Number of live browsers (one per tab). The message loop quits when it reaches zero.
static OPEN_BROWSERS: AtomicUsize = AtomicUsize::new(0);

wrap_app! {
    pub struct BrowserApp {
        start_url: String,
    }

    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(AppBrowserProcessHandler::new(self.start_url.clone()))
        }
    }
}

wrap_browser_process_handler! {
    struct AppBrowserProcessHandler {
        start_url: String,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            debug_assert_ne!(currently_on(ThreadId::UI), 0);

            let window_info = WindowInfo {
                runtime_style: RuntimeStyle::CHROME,
                ..Default::default()
            };
            let mut client = AppClient::new();
            let url = CefString::from(self.start_url.as_str());
            let created = browser_host_create_browser(
                Some(&window_info),
                Some(&mut client),
                Some(&url),
                Some(&BrowserSettings::default()),
                None,
                None,
            );
            if created != 1 {
                eprintln!("error: CEF failed to create the first browser window");
                quit_message_loop();
            }
        }

        // Tabs and windows opened from Chrome's UI use this client.
        fn default_client(&self) -> Option<Client> {
            Some(AppClient::new())
        }
    }
}

wrap_client! {
    pub struct AppClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(AppLifeSpanHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct AppLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            let previous = OPEN_BROWSERS.fetch_sub(1, Ordering::SeqCst);
            if previous == 1 {
                quit_message_loop();
            }
        }
    }
}
