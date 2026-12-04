//! The bridge between the UI page and the browser: the page's queries arrive through CEF's
//! message router as commands (see `commands`), and the browser answers with state and
//! messages on the page's persistent subscription.
//!
//! Only the main frame of the UI browser may send commands; the split view's divider may
//! send one (`DragSplit`). Commands never run inside the router's callback: each is posted
//! as its own UI-thread task (see `dispatch`).

use super::*;

mod browser;
pub(super) use browser::*;

pub(super) const UI_HTML: &str = include_str!("../../../ui/dist/index.html");

/// Key in the browser's `extra_info` that marks the UI browser for the renderer process.
pub(super) const UI_BROWSER_KEY: &str = "browser_ui";

static BROWSER_ROUTER: OnceLock<Arc<BrowserSideRouter>> = OnceLock::new();

pub(super) fn browser_router() -> &'static Arc<BrowserSideRouter> {
    BROWSER_ROUTER.get_or_init(|| {
        let router = BrowserSideRouter::new(MessageRouterConfig::default());
        router.add_handler(Arc::new(UiQueryHandler), true);
        router
    })
}

pub(super) fn data_url(html: &str) -> String {
    let encoded = CefString::from(&base64_encode(Some(html.as_bytes()))).to_string();
    format!("data:text/html;charset=utf-8;base64,{encoded}")
}

pub(super) fn focus_address_bar() {
    let (view, subscriber) = with_shell(|s| {
        let top_bar = s.top_bar.clone().filter(|_| omnibox_in_top_bar(s));
        (top_bar.or_else(|| s.ui_view.clone()), s.subscriber.clone())
    });
    if let Some(view) = view {
        View::from(&view).request_focus();
    }
    if let Some(subscriber) = subscriber {
        send(&subscriber, r#"{"type":"focus-address-bar"}"#);
    }
}

/// Sends a message to the UI page, after the state if a push of it is pending: the
/// message may refer to what that state brings (a menu's items, a card's site).
pub(super) fn send(subscriber: &Arc<Mutex<dyn BrowserSideCallback>>, json: &str) {
    send_pending_state();
    deliver(subscriber, json);
}

/// Sends a message to the UI page as it is.
pub(super) fn deliver(subscriber: &Arc<Mutex<dyn BrowserSideCallback>>, json: &str) {
    match subscriber.lock() {
        Ok(callback) => callback.success_str(json),
        Err(_) => eprintln!("error: UI subscription lock is poisoned"),
    }
}

pub(super) fn is_ui_browser(browser: &Browser) -> bool {
    with_shell(|s| {
        s.ui_browser
            .as_ref()
            .is_some_and(|b| b.identifier() == browser.identifier())
    })
}

struct UiQueryHandler;

impl BrowserSideHandler for UiQueryHandler {
    fn on_query_str(
        &self,
        browser: Option<Browser>,
        frame: Option<Frame>,
        _query_id: i64,
        request: &str,
        persistent: bool,
        callback: Arc<Mutex<dyn BrowserSideCallback>>,
    ) -> bool {
        // Only the main frame of the UI browser may drive the browser; the split view
        // divider may only move the split.
        let main_frame = frame.as_ref().is_some_and(|f| f.is_main() == 1);
        let divider = main_frame
            && browser.as_ref().is_some_and(|b| {
                with_shell(|s| {
                    s.divider_browser
                        .as_ref()
                        .is_some_and(|d| d.is_same(Some(&mut b.clone())) == 1)
                })
            });
        if divider {
            return match commands::parse(request) {
                Ok(command @ Command::DragSplit { .. }) => {
                    post(command);
                    if let Ok(cb) = callback.lock() {
                        cb.success_str("ok");
                    }
                    true
                }
                _ => {
                    if let Ok(cb) = callback.lock() {
                        cb.failure(403, "not allowed");
                    }
                    true
                }
            };
        }
        let trusted = browser.as_ref().is_some_and(is_ui_browser) && main_frame;
        let fail = |code: i32, message: &str| match callback.lock() {
            Ok(cb) => cb.failure(code, message),
            Err(_) => eprintln!("error: UI query callback lock is poisoned"),
        };
        if !trusted {
            fail(403, "not allowed");
            return true;
        }
        match commands::parse(request) {
            Ok(Command::Subscribe) if persistent => {
                with_shell(|s| s.subscriber = Some(callback.clone()));
                restart_pushes();
                push_state();
                send_status();
                // The UI page is ready: open the top bar if the settings put it there.
                ensure_top_bar();
                ensure_surface();
                plugin_widgets::send_all_trees();
                #[cfg(target_os = "linux")]
                plugin_install::push();
                #[cfg(target_os = "linux")]
                importer::push();
            }
            Ok(Command::Subscribe) => fail(400, "subscribe must be a persistent query"),
            Ok(command) => match refusal(&command) {
                Some(reason) => fail(400, &reason),
                None => {
                    post(command);
                    match callback.lock() {
                        Ok(cb) => cb.success_str("ok"),
                        Err(_) => eprintln!("error: UI query callback lock is poisoned"),
                    }
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                fail(400, &e);
            }
        }
        true
    }

    fn on_query_canceled(&self, _browser: Option<Browser>, _frame: Option<Frame>, _query_id: i64) {
        with_shell(|s| s.subscriber = None);
    }
}

/// Why a command from the UI is refused before it runs, so the UI can show it: saving
/// a search engine, and the theme commands whose refusals the settings page shows next
/// to what the user changed (a rule the theme editor's value breaks, a theme the
/// user's overrides do not fit, an export name), and a Chromium option the catalog does
/// not hold or refuses. `run` checks them again against the
/// state as it is by then.
pub(super) fn refusal(command: &Command) -> Option<String> {
    match command {
        Command::SetThemeOverride {
            light,
            token,
            value,
        } => return overridden(*light, token, value.as_deref()).err(),
        Command::ChooseTheme { id } => return theme_refusal(id),
        Command::SetChromiumOption { id, .. } => return chromium_option(id).err(),
        Command::ExportTheme { name } => {
            return with_shell(|s| {
                looks::export(&s.themes, &s.theme, &s.theme_overrides, name).err()
            });
        }
        _ => {}
    }
    let Command::SaveSearchEngine {
        id,
        name,
        search_url,
        suggest_url,
        keyword,
    } = command
    else {
        return None;
    };
    with_shell(|s| {
        search::saved(
            &s.custom_engines,
            *id,
            name.clone(),
            search_url.clone(),
            suggest_url.clone(),
            keyword.clone(),
        )
        .err()
    })
}

/// Text for the UI page to put on the clipboard (CEF has no clipboard API).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiCopy<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"copy\""))]
    kind: &'static str,
    text: &'a str,
}

/// Sends a message to the UI page.
pub(super) fn send_to_ui(message: &impl Serialize) {
    let (subscriber, json) = match with_shell(|s| s.subscriber.clone()) {
        Some(subscriber) => match serde_json::to_string(message) {
            Ok(json) => (subscriber, json),
            Err(e) => return eprintln!("error: cannot serialize a UI message: {e}"),
        },
        None => return eprintln!("error: the UI page is not listening"),
    };
    send(&subscriber, &json);
}

pub(super) fn copy_text(text: &str) {
    send_to_ui(&UiCopy { kind: "copy", text });
}
