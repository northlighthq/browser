//! CEF application object, shared by the browser process and all subprocesses.

use crate::governor::Policy;
use crate::shell;
use crate::tuning;
use cef::*;

wrap_app! {
    pub struct BrowserApp {
        start_url: String,
        policy: Policy,
        data_dir: std::path::PathBuf,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            // Only the browser process: Chromium forwards what subprocesses need.
            let is_browser = process_type.is_none_or(|t| t.to_string().is_empty());
            let Some(command_line) = command_line.filter(|_| is_browser) else {
                return;
            };
            for switch in tuning::SWITCHES {
                command_line.append_switch(Some(&CefString::from(*switch)));
            }
            let name = CefString::from("disable-features");
            let existing = CefString::from(&command_line.switch_value(Some(&name))).to_string();
            let merged = tuning::merge_features(&existing, tuning::DISABLED_FEATURES);
            command_line.append_switch_with_value(Some(&name), Some(&CefString::from(merged.as_str())));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(AppBrowserProcessHandler::new(
                self.start_url.clone(),
                self.policy,
                self.data_dir.clone(),
            ))
        }

        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(shell::AppRenderProcessHandler::new())
        }
    }
}

wrap_browser_process_handler! {
    struct AppBrowserProcessHandler {
        start_url: String,
        policy: Policy,
        data_dir: std::path::PathBuf,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            shell::open(&self.start_url, self.policy, &self.data_dir);
        }
    }
}
