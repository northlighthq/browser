//! CEF application object, shared by the browser process and all subprocesses.

use crate::shell;
use cef::*;

wrap_app! {
    pub struct BrowserApp {
        start_url: String,
    }

    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(AppBrowserProcessHandler::new(self.start_url.clone()))
        }

        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(shell::AppRenderProcessHandler::new())
        }
    }
}

wrap_browser_process_handler! {
    struct AppBrowserProcessHandler {
        start_url: String,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            shell::open(&self.start_url);
        }
    }
}
