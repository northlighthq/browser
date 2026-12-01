//! CEF application object, shared by the browser process and all subprocesses.

use crate::governor::Policy;
use crate::privacy;
#[cfg(target_os = "linux")]
use crate::scope;
use crate::settings::Settings;
use crate::shell;
use crate::tuning;
use cef::*;

wrap_app! {
    pub struct BrowserApp {
        start_url: String,
        policy: Policy,
        data_dir: std::path::PathBuf,
        settings: Settings,
        reserved_containers: Vec<u32>,
        // Print events to stderr (`--log-events`, throwaway profiles only).
        log_events: bool,
        throwaway: bool,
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
            // Background services stay off and GPC follows the profile preference; see
            // `privacy` and `docs/privacy.md`.
            let privacy = privacy::startup(&self.settings.privacy);
            for switch in tuning::SWITCHES.iter().chain(&privacy.switches) {
                command_line.append_switch(Some(&CefString::from(*switch)));
            }
            let disabled: Vec<&str> = tuning::DISABLED_FEATURES
                .iter()
                .chain(&privacy.disabled_features)
                .copied()
                .collect();
            merge_feature_switch(command_line, "disable-features", &disabled);
            merge_feature_switch(command_line, "enable-features", &privacy.enabled_features);
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(AppBrowserProcessHandler::new(
                self.start_url.clone(),
                self.policy,
                self.data_dir.clone(),
                self.settings.clone(),
                self.reserved_containers.clone(),
                self.log_events,
                self.throwaway,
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
        settings: Settings,
        reserved_containers: Vec<u32>,
        // Print events to stderr (`--log-events`, throwaway profiles only).
        log_events: bool,
        throwaway: bool,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            crate::heap::spawn_trimmer(has_switch(crate::heap::TRIM_ONLY_AFTER_FREES));
            // CEF has started the zygotes, whose sandbox setup needs this process
            // dumpable; nothing secret has existed in it yet, and the key vault starts
            // only if this succeeds (see `shell::open`).
            crate::guard::apply_ptrace_plan();
            shell::open(
                &self.start_url,
                self.policy,
                &self.data_dir,
                self.settings.clone(),
                &self.reserved_containers,
                self.log_events,
                self.throwaway,
            );
        }

        fn on_before_child_process_launch(&self, command_line: Option<&mut CommandLine>) {
            let Some(command_line) = command_line else {
                return;
            };
            let name = CefString::from("type");
            if CefString::from(&command_line.switch_value(Some(&name))).to_string() != "renderer" {
                return;
            }
            // Renderers start their own trimming thread (see `heap`); Chromium does not
            // pass our switches on.
            if has_switch(crate::heap::TRIM_ONLY_AFTER_FREES) {
                command_line.append_switch(Some(&CefString::from(crate::heap::TRIM_ONLY_AFTER_FREES)));
            }
            // Called on the UI thread for renderers; the placement thread then moves the
            // new process into a cgroup of its own (see `scope`).
            #[cfg(target_os = "linux")]
            scope::renderer_launching();
        }
    }
}

/// Whether this process's command line has the switch `name`. In a renderer forked
/// from the zygote, only CEF's global command line holds the renderer's own switches.
pub fn has_switch(name: &str) -> bool {
    command_line_get_global().is_some_and(|c| c.has_switch(Some(&CefString::from(name))) == 1)
}

/// Adds `ours` to the feature list switch `name`, keeping what is already there.
fn merge_feature_switch(command_line: &mut CommandLine, name: &str, ours: &[&str]) {
    let name = CefString::from(name);
    let existing = CefString::from(&command_line.switch_value(Some(&name))).to_string();
    let merged = tuning::merge_features(&existing, ours);
    command_line.append_switch_with_value(Some(&name), Some(&CefString::from(merged.as_str())));
}
