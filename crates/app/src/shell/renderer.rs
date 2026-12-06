//! The renderer process's side of the shell. The main frame of the UI page (and of the
//! divider) gets the message router's renderer half, its bridge to the browser; web
//! content gets the login script and asks for its cosmetic rules instead, and a tab's
//! main frame on YouTube gets the SponsorBlock page script (`media::skipper`).
//!
//! Which browsers are interface pages is read from `extra_info`, which the browser
//! process sets when it creates them; a page can never claim it. A tab's `extra_info`
//! may instead carry the scriptlet index (see `shield::inject`).

use super::*;

static RENDERER_ROUTER: OnceLock<Arc<RendererSideRouter>> = OnceLock::new();

/// Renderer-process record of which browsers are the UI (set from `extra_info`).
static UI_BROWSERS: Mutex<Option<HashSet<i32>>> = Mutex::new(None);

fn renderer_router() -> &'static Arc<RendererSideRouter> {
    RENDERER_ROUTER.get_or_init(|| RendererSideRouter::new(MessageRouterConfig::default()))
}

fn renderer_is_ui(browser: &Browser) -> bool {
    UI_BROWSERS
        .lock()
        .ok()
        .and_then(|set| set.as_ref().map(|s| s.contains(&browser.identifier())))
        .unwrap_or(false)
}

/// Whether `context` is the page's own JavaScript world of `frame`. CEF reports the
/// contexts of isolated worlds too, such as one created through DevTools
/// (`Page.createIsolatedWorld`, which the tab governor's lock probe and the sealing of a
/// protected container's site data use), and Blink creates such a world again for every
/// later document of the frame. The page's scripts never run there, and the login
/// script and the clipboard guard belong once in each document.
fn is_main_world(frame: &Frame, context: &V8Context) -> bool {
    frame
        .v8_context()
        .is_some_and(|main| main.is_same(Some(&mut context.clone())) == 1)
}

wrap_render_process_handler! {
    pub struct AppRenderProcessHandler;

    impl RenderProcessHandler {
        fn on_web_kit_initialized(&self) {
            // Once per renderer, after its sandbox is up (see `heap`).
            crate::system::heap::spawn_trimmer();
        }

        fn on_browser_created(&self, browser: Option<&mut Browser>, extra_info: Option<&mut DictionaryValue>) {
            // The UI page and the split view divider get the query bridge; what each may
            // ask is checked in the browser process (UiQueryHandler).
            let is_ui = extra_info.as_deref().is_some_and(|d| {
                d.bool(Some(&CefString::from(UI_BROWSER_KEY))) == 1 || d.bool(Some(&CefString::from(DIVIDER_KEY))) == 1
            });
            let Some(browser) = browser else {
                return;
            };
            if is_ui {
                if let Ok(mut set) = UI_BROWSERS.lock() {
                    set.get_or_insert_with(HashSet::new).insert(browser.identifier());
                }
            } else if let Some(extra_info) = extra_info.as_deref() {
                // Web content: the scriptlet index the browser gave the tab, if any. An
                // interface page never gets one, and never keeps one.
                inject::keep_index(browser, extra_info);
            }
        }

        fn on_browser_destroyed(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser.as_deref() {
                inject::forget_index(browser);
            }
            if let (Some(browser), Ok(mut set)) = (browser, UI_BROWSERS.lock())
                && let Some(set) = set.as_mut() {
                    set.remove(&browser.identifier());
                }
        }

        fn on_context_created(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let is_ui_main = browser.as_deref().is_some_and(renderer_is_ui)
                && frame.as_deref().is_some_and(|f| f.is_main() == 1);
            if is_ui_main {
                renderer_router().on_context_created(browser.cloned(), frame.cloned(), context.cloned());
            } else if let Some(frame) = frame
                && !browser.as_deref().is_some_and(renderer_is_ui)
                && let Some(context) = context.as_deref()
                && is_main_world(frame, context)
            {
                // Web content: the Chrome Web Store kept from Chromium's installer,
                // the login script and the clipboard guard, all before any page
                // script, then the site's scriptlets if the browser sent them ahead,
                // then ask for the cosmetic rules of the new document.
                crate::security::web_store::block_install_bindings(context);
                crate::passwords::logins::inject::install(frame, context);
                crate::security::clickfix::inject::install(context);
                let settled = browser.as_deref().is_some_and(|b| inject::run_scriptlets(b, frame, context));
                inject::request_rules(frame, settled);
                crate::media::skipper::prepare(frame, context);
            }
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(RendererLoadHandler::new())
        }

        fn on_context_released(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let is_ui_main = browser.as_deref().is_some_and(renderer_is_ui)
                && frame.as_deref().is_some_and(|f| f.is_main() == 1);
            if is_ui_main {
                renderer_router().on_context_released(browser.cloned(), frame.cloned(), context.cloned());
            } else if let Some(frame) = frame.as_deref()
                && !browser.as_deref().is_some_and(renderer_is_ui)
            {
                crate::passwords::logins::inject::forget(frame);
                if let Some(context) = context.as_deref() {
                    crate::media::skipper::forget(frame, context);
                }
            }
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            if let Some(message) = message.as_deref()
                && !browser.as_deref().is_some_and(renderer_is_ui)
                && (inject::on_renderer_message(browser.as_deref(), frame.as_deref(), message)
                    || crate::passwords::logins::inject::on_renderer_message(frame.as_deref(), message)
                    || crate::media::skipper::on_renderer_message(frame.as_deref(), message))
            {
                return 1;
            }
            i32::from(renderer_router().on_process_message_received(
                browser.cloned(),
                frame.cloned(),
                Some(source_process),
                message.cloned(),
            ))
        }
    }
}

wrap_load_handler! {
    struct RendererLoadHandler;

    impl LoadHandler {
        // Called in the renderer when a frame has loaded: its classes and ids select the
        // generic cosmetic rules that apply to it.
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            if let Some(frame) = frame
                && !browser.as_deref().is_some_and(renderer_is_ui)
            {
                inject::report_classes(frame);
            }
        }
    }
}
