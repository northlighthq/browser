//! The CEF client of tab browsers and its handlers, one module per handler family.
//!
//! Handlers run on the threads CEF calls them on: most on the UI thread, resource requests
//! on the IO thread (see `request`). They update plain state or post work as UI-thread
//! tasks; none blocks, and none holds the shell state across a CEF call.

use super::*;

mod audio;
mod context_menu;
mod display;
mod download;
mod file_dialog;
mod find;
mod jsdialog;
mod keyboard;
mod life_span;
mod load;
mod permission;
mod print;
mod request;
use audio::*;
pub(super) use context_menu::*;
use display::*;
pub(super) use download::*;
// Pop-up windows choose files as tabs do (`popup_windows`).
#[cfg(target_os = "linux")]
pub(super) use file_dialog::withdraw_file_choosers;
pub(super) use file_dialog::{Chooser, PortalDialogHandler, ask_system_chooser};
pub(super) use find::*;
use jsdialog::*;
pub(super) use keyboard::*;
pub(super) use life_span::*;
use load::*;
// Pop-up windows ask and block as tabs do (`popup_windows`).
pub(super) use permission::PromptPermissionHandler;
use print::SaveAsPdfHandler;
pub(super) use print::{default_print_settings, print_page};
pub(super) use request::TabRequestHandler;

wrap_browser_view_delegate! {
    pub(super) struct TabViewDelegate {
        tab: TabId,
    }

    impl ViewDelegate {
        // Next to no preferred width: the page area's box layout then shares nearly all of
        // its width by the flex weights, which is how split view applies its ratio
        // (`layout_pages`). Not 0x0: CEF reads an empty size as "use the default", and a
        // web view's default is its current size, which leaves no width to share.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let bound = with_shell(|s| {
                let entry = s.entries.get_mut(&self.tab)?;
                entry.browser = browser.cloned();
                Some(())
            });
            if bound.is_none() {
                eprintln!("error: browser created for unknown tab {}", self.tab);
            }
            #[cfg(target_os = "linux")]
            super::page_scripts::browser_created(self.tab);
        }

        fn delegate_for_popup_browser_view(
            &self,
            _browser_view: Option<&mut BrowserView>,
            _settings: Option<&BrowserSettings>,
            _client: Option<&mut Client>,
            is_devtools: i32,
        ) -> Option<BrowserViewDelegate> {
            if is_devtools != 0 {
                return None;
            }
            popup_delegate(self.tab)
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: i32,
        ) -> i32 {
            match popup_browser_view.filter(|_| is_devtools == 0) {
                Some(popup) => i32::from(show_popup(popup)),
                None => 0,
            }
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_client! {
    pub struct TabClient {
        // Which plugins' filter lists, request rules and style sheets apply to the tab:
        // in a private tab only those of plugins granted `tabs.private` (ADR 0062), in
        // a protected container's none (ADR 0065).
        plugins: shield::plugin_lists::Reach,
        // The tab's session, whose request context its downloads come from.
        session: Session,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(TabLifeSpanHandler::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(TabDisplayHandler::new())
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(TabFindHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(TabLoadHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(PromptPermissionHandler::new())
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(TabDialogHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(TabContextMenuHandler::new())
        }

        fn audio_handler(&self) -> Option<AudioHandler> {
            Some(AudioActivityHandler::new())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(SaveDownloadHandler::new(self.session))
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(PortalDialogHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TabRequestHandler::new(self.plugins))
        }

        fn print_handler(&self) -> Option<PrintHandler> {
            Some(SaveAsPdfHandler::new())
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            // Tabs have no UI bridge; their renderers only ask for cosmetic rules,
            // report login forms, report what pages put on the clipboard and report
            // SponsorBlock skips.
            match (browser, frame, message) {
                (Some(browser), Some(frame), Some(message)) => i32::from(
                    passwords::on_tab_message(browser, frame, message)
                        || inject::on_browser_message(browser, frame, message, self.plugins)
                        || clipboard_written(browser, frame, message)
                        || sponsorblock::on_tab_message(browser, frame, message),
                ),
                _ => 0,
            }
        }
    }
}
