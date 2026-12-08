//! CEF application object, shared by the browser process and all subprocesses.

use crate::memory::governor::Policy;
use crate::security::guard;
use crate::security::privacy;
use crate::settings::Settings;
use crate::shell;
use crate::system::contents;
use crate::system::flags;
#[cfg(target_os = "linux")]
use crate::system::scope;
use crate::system::tuning;
use cef::*;

wrap_app! {
    pub struct BrowserApp {
        start_url: String,
        policy: Policy,
        data_dir: std::path::PathBuf,
        settings: Settings,
        reserved_containers: Vec<u32>,
        launch: shell::Launch,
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
            // Components the user chose reach only a libcef that can limit the updater to
            // them (`security::components`, ADR 0078).
            let privacy = privacy::startup(&self.settings.privacy, contents::chooses_components());
            if let Some(refused) = privacy.refused {
                eprintln!("warning: {refused}");
            }
            for switch in guard::HARDENING_SWITCHES
                .iter()
                .chain(tuning::SWITCHES)
                .chain(&privacy.switches)
            {
                command_line.append_switch(Some(&CefString::from(*switch)));
            }
            for (name, value) in &privacy.valued {
                command_line.append_switch_with_value(
                    Some(&CefString::from(*name)),
                    Some(&CefString::from(value.as_str())),
                );
            }
            let disabled: Vec<&str> = tuning::DISABLED_FEATURES
                .iter()
                .chain(tuning::PLATFORM_DISABLED_FEATURES)
                .chain(&privacy.disabled_features)
                .copied()
                .collect();
            let mut enabled: Vec<&str> = tuning::ENABLED_FEATURES
                .iter()
                .chain(&privacy.enabled_features)
                .copied()
                .collect();
            // Chromium discards a page in place only with this feature, which is enabled by
            // default on Android only; without the patched libcef nothing uses it.
            if contents::can_discard_in_place() {
                enabled.push("WebContentsDiscard");
            }
            // The user's Chromium options (Settings, Chromium), validated against the
            // catalog when the settings were loaded. Safe mode starts Chromium as the
            // browser sets it, so a choice that keeps Chromium from starting can be undone.
            let no_choices = flags::Choices::new();
            let choices = if self.launch.safe_mode {
                &no_choices
            } else {
                &self.settings.chromium
            };
            let existing_disabled = CefString::from(
                &command_line.switch_value(Some(&CefString::from("disable-features"))),
            )
            .to_string();
            for warning in flags::overridden(choices, &existing_disabled) {
                eprintln!("warning: {warning}");
            }
            let features = flags::features(choices, &enabled, &disabled);
            merge_feature_switch(command_line, "disable-features", &features.disabled);
            merge_feature_switch(command_line, "enable-features", &features.enabled);
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(AppBrowserProcessHandler::new(
                self.start_url.clone(),
                self.policy,
                self.data_dir.clone(),
                self.settings.clone(),
                self.reserved_containers.clone(),
                self.launch.clone(),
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
        launch: shell::Launch,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            crate::system::heap::spawn_trimmer();
            // CEF has started the zygotes, whose sandbox setup needs this process
            // dumpable; nothing secret has existed in it yet, and the key vault starts
            // only if this succeeds (see `shell::open`).
            crate::security::guard::apply_ptrace_plan();
            shell::open(
                &self.start_url,
                self.policy,
                &self.data_dir,
                self.settings.clone(),
                &self.reserved_containers,
                self.launch.clone(),
            );
        }

        fn on_before_child_process_launch(&self, command_line: Option<&mut CommandLine>) {
            // Called on the UI thread for renderers; the placement thread then moves the
            // new process into a cgroup of its own (see `scope`).
            let Some(command_line) = command_line else {
                return;
            };
            let name = CefString::from("type");
            if CefString::from(&command_line.switch_value(Some(&name))).to_string() == "renderer" {
                // The scriptlet gate now: a tab's new renderer gets the tab's old
                // `extra_info`, and this is how it knows whether its index still holds.
                crate::security::shield::inject::add_gate_switch(command_line);
                // While SponsorBlock is on, the new renderer installs its page script's
                // early part in YouTube documents (`media::skipper`).
                if let Some(value) = shell::sponsorblock_renderer_switch() {
                    command_line.append_switch_with_value(
                        Some(&CefString::from(crate::media::sponsorblock::RENDERER_SWITCH)),
                        Some(&CefString::from(value.as_str())),
                    );
                }
                #[cfg(target_os = "linux")]
                scope::renderer_launching();
            }
        }

        fn on_already_running_app_relaunch(
            &self,
            command_line: Option<&mut CommandLine>,
            _current_directory: Option<&CefString>,
        ) -> std::os::raw::c_int {
            // Another start on this profile was handed to this browser by Chromium's
            // process singleton. Unhandled (cef-rs returns 0), CEF opens a Chrome-style
            // window with Chrome's new tab page, outside the browser's window, which no
            // tab closing ever closes. So it is always reported handled. Its command
            // line comes from another process: copied here (CEF's object lives only
            // for this call) and checked as hostile input by `security::relaunch`; the
            // directory is not used, since no relative path is ever opened.
            let mut argv = CefStringList::new();
            if let Some(command_line) = command_line {
                command_line.argv(Some(&mut argv));
            }
            shell::handed_over(argv.into_iter().collect());
            1
        }
    }
}

/// Adds `ours` to the feature list switch `name`, keeping what is already there.
fn merge_feature_switch(command_line: &mut CommandLine, name: &str, ours: &[&str]) {
    let name = CefString::from(name);
    let existing = CefString::from(&command_line.switch_value(Some(&name))).to_string();
    let merged = tuning::merge_features(&existing, ours);
    command_line.append_switch_with_value(Some(&name), Some(&CefString::from(merged.as_str())));
}
