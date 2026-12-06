//! Search's skin in tabs (ADR 0068): the DevTools session that registers the skin's
//! isolated world (`navigation::search_skin`) in a tab showing DuckDuckGo's results
//! pages, and the skin's one message, that the styled page has painted.
//!
//! A search from the address bar with the "Search" engine sets the tab's session up
//! before the results page is loaded, so the skin is in place when the page's document
//! starts; the address is loaded when the registration is answered, or after
//! [`SETUP_DEADLINE_MS`] without it, when the page shows in DuckDuckGo's own look. A
//! tab that reaches a results page another way gets the skin from its next document.
//! The session is detached, which removes the world, as soon as the tab shows any other
//! page, so a tab carries the world and the session only while it shows Search's
//! results.
//!
//! The session is the tab's own (`Target.attachToTarget` with `flatten`), as plugins'
//! content scripts have (`page_scripts`), apart from the page's own session, which
//! lives as long as the page. Messages are read in a posted task, since CEF can answer
//! inside `send_dev_tools_message`. The binding exists only in the skin's world, whose
//! name and the binding's are random per session.

use super::*;
use crate::navigation::search_skin;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Longest wait for the skin's registration before the search loads without it.
const SETUP_DEADLINE_MS: i64 = 400;

/// The only methods the skin's sessions send.
const METHODS: [&str; 8] = [
    "Target.getTargetInfo",
    "Page.enable",
    "Runtime.enable",
    "Target.attachToTarget",
    "Target.detachFromTarget",
    "Runtime.addBinding",
    "Page.addScriptToEvaluateOnNewDocument",
    "Runtime.evaluate",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Target,
    Attach,
    Binding,
    /// The registration; when it is answered the waiting search loads.
    Script,
    Other(&'static str),
}

/// A tab's skin session.
struct TabSkin {
    /// The identifier of the browser it belongs to.
    browser: i32,
    /// The tab's own session, once attached.
    session: Option<String>,
    binding: String,
    world: String,
    /// The registration was answered: new documents get the skin.
    registered: bool,
    /// A search waiting for the registration.
    waiting: Option<String>,
    pending: BTreeMap<i32, Pending>,
    _observer: Registration,
}

thread_local! {
    static TABS: RefCell<BTreeMap<TabId, TabSkin>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT_ID: Cell<i32> = const { Cell::new(0) };
}

/// Called with a search the address bar is about to load in window `w`'s active tab.
/// Returns `true` when `url` is one of Search's results pages and this module loads it,
/// once the tab's skin is registered; `false` leaves the loading to the caller.
pub(super) fn prepare(w: WindowId, url: &str) -> bool {
    if !search_skin::is_results_page(url) {
        return false;
    }
    let Some((tab, browser)) = with_shell(|s| {
        let tab = s.win(w).tabs.active()?;
        let entry = s.entries.get(&tab)?;
        if entry.awaiting.is_some() {
            return None;
        }
        Some((tab, entry.browser.clone()?))
    }) else {
        return false;
    };
    let ready = TABS.with(|t| {
        t.borrow()
            .get(&tab)
            .is_some_and(|s| s.browser == browser.identifier() && s.registered)
    });
    if ready {
        load(&browser, url);
        return true;
    }
    if !start(tab, &browser, Some(url.to_string())) {
        return false;
    }
    let mut task = DeadlineTask::new(tab, browser.identifier());
    if post_delayed_task(ThreadId::UI, Some(&mut task), SETUP_DEADLINE_MS) != 1 {
        // Without the deadline a lost answer could hold the search: load it now.
        eprintln!("error: cannot schedule Search's skin deadline; the page loads in its own look");
        load_waiting(tab, &browser);
    }
    true
}

/// The main frame of `browser` now shows `url`: a results page keeps (or gets) the
/// skin, any other page ends it.
pub(super) fn address_changed(browser: &Browser, url: &str) {
    let Some(tab) = tab_of(browser) else { return };
    let has = TABS.with(|t| {
        t.borrow()
            .get(&tab)
            .is_some_and(|s| s.browser == browser.identifier())
    });
    match (search_skin::is_results_page(url), has) {
        (true, false) => {
            start(tab, browser, None);
        }
        (false, true) => stop(tab, browser),
        _ => {}
    }
}

/// A tab's browser closed: its session went with it.
pub(super) fn browser_closed(browser: i32) {
    let gone: Vec<TabSkin> = TABS.with(|t| {
        let mut tabs = t.borrow_mut();
        let ids: Vec<TabId> = tabs
            .iter()
            .filter(|(_, s)| s.browser == browser)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter().filter_map(|id| tabs.remove(&id)).collect()
    });
    // Dropped outside the borrow: dropping a registration calls CEF.
    drop(gone);
}

/// Starts the tab's session; `false` when it cannot be started.
fn start(tab: TabId, browser: &Browser, waiting: Option<String>) -> bool {
    let (Ok(world), Ok(binding)) = (random_name(), random_name()) else {
        eprintln!("warning: no randomness for Search's skin; the page keeps its own look");
        return false;
    };
    let Some(observer) = browser
        .host()
        .and_then(|h| h.add_dev_tools_message_observer(Some(&mut SkinObserver::new(tab))))
    else {
        eprintln!("warning: cannot observe a tab for Search's skin; the page keeps its own look");
        return false;
    };
    let old = TABS.with(|t| {
        t.borrow_mut().insert(
            tab,
            TabSkin {
                browser: browser.identifier(),
                session: None,
                binding: format!("b{binding}"),
                world: format!("w{world}"),
                registered: false,
                waiting,
                pending: BTreeMap::new(),
                _observer: observer,
            },
        )
    });
    drop(old);
    send(
        tab,
        browser,
        "Target.getTargetInfo",
        json!({}),
        None,
        Pending::Target,
    );
    true
}

/// Ends the tab's session, which removes the skin's world from its next documents.
fn stop(tab: TabId, browser: &Browser) {
    let old = TABS.with(|t| t.borrow_mut().remove(&tab));
    let Some(old) = old else { return };
    if let Some(session) = old.session.clone()
        && old.browser == browser.identifier()
    {
        send_unanswered(
            browser,
            "Target.detachFromTarget",
            json!({ "sessionId": session }),
        );
    }
    drop(old);
}

/// Loads the search waiting for tab `tab`'s registration, if any.
fn load_waiting(tab: TabId, browser: &Browser) {
    let url = TABS.with(|t| t.borrow_mut().get_mut(&tab).and_then(|s| s.waiting.take()));
    if let Some(url) = url {
        load(browser, &url);
    }
}

fn load(browser: &Browser, url: &str) {
    if let Some(frame) = browser.main_frame() {
        frame.load_url(Some(&CefString::from(url)));
    }
}

fn random_name() -> Result<String, String> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn next_id() -> i32 {
    NEXT_ID.with(|n| {
        let mut next = n.get();
        let id = devtools_ids::take(&devtools_ids::SEARCH_SKIN, &mut next);
        n.set(next);
        id
    })
}

fn message(id: i32, method: &str, params: Value, session: Option<&str>) -> String {
    let mut message = json!({ "id": id, "method": method, "params": params });
    if let Some(session) = session {
        message["sessionId"] = Value::from(session);
    }
    message.to_string()
}

fn send(
    tab: TabId,
    browser: &Browser,
    method: &'static str,
    params: Value,
    session: Option<&str>,
    pending: Pending,
) {
    debug_assert!(METHODS.contains(&method));
    let id = next_id();
    let recorded = TABS.with(|t| {
        t.borrow_mut()
            .get_mut(&tab)
            .map(|s| s.pending.insert(id, pending))
            .is_some()
    });
    if !recorded {
        return;
    }
    // Recorded before sending: CEF can answer before `send_dev_tools_message` returns.
    let sent = browser.host().is_some_and(|h| {
        h.send_dev_tools_message(Some(message(id, method, params, session).as_bytes())) == 1
    });
    if !sent {
        eprintln!("warning: Search's skin: DevTools refused {method}");
        if pending == Pending::Script || pending == Pending::Target || pending == Pending::Attach {
            load_waiting(tab, browser);
        }
    }
}

fn send_unanswered(browser: &Browser, method: &'static str, params: Value) {
    debug_assert!(METHODS.contains(&method));
    if let Some(host) = browser.host() {
        host.send_dev_tools_message(Some(message(next_id(), method, params, None).as_bytes()));
    }
}

/// Takes in raw DevTools message `raw` of tab `tab`'s browser.
fn take(tab: TabId, raw: &[u8]) {
    let Ok(value) = serde_json::from_slice::<Value>(raw) else {
        return;
    };
    let Some(browser) = with_shell(|s| s.entries.get(&tab).and_then(|e| e.browser.clone())) else {
        return;
    };
    let current = TABS.with(|t| t.borrow().get(&tab).map(|s| s.browser));
    if current != Some(browser.identifier()) {
        return;
    }
    if value.get("method").and_then(Value::as_str) == Some("Runtime.bindingCalled") {
        return painted(tab, &browser, &value);
    }
    let Some(id) = value["id"].as_i64().and_then(|id| i32::try_from(id).ok()) else {
        return;
    };
    let Some(pending) = TABS.with(|t| {
        t.borrow_mut()
            .get_mut(&tab)
            .and_then(|s| s.pending.remove(&id))
    }) else {
        return;
    };
    if let Some(error) = value.get("error") {
        let why = error["message"].as_str().unwrap_or("no reason given");
        eprintln!("warning: Search's skin: {pending:?} failed: {why}; the page keeps its own look");
        // A search never waits on a skin that failed.
        return load_waiting(tab, &browser);
    }
    let result = &value["result"];
    match pending {
        Pending::Target => {
            let Some(target) = result["targetInfo"]["targetId"].as_str() else {
                eprintln!("warning: Search's skin: the tab's target has no id");
                return load_waiting(tab, &browser);
            };
            let params = json!({ "targetId": target, "flatten": true });
            send(
                tab,
                &browser,
                "Target.attachToTarget",
                params,
                None,
                Pending::Attach,
            );
        }
        Pending::Attach => {
            let Some(session) = result["sessionId"].as_str().map(str::to_string) else {
                eprintln!("warning: Search's skin: no session for the tab");
                return load_waiting(tab, &browser);
            };
            let names = TABS.with(|t| {
                t.borrow_mut().get_mut(&tab).map(|s| {
                    s.session = Some(session.clone());
                    (s.world.clone(), s.binding.clone())
                })
            });
            let Some((world, binding)) = names else {
                return;
            };
            let look = with_shell(|s| look_of(s));
            // Binding calls are reported only with the Runtime domain on.
            for method in ["Page.enable", "Runtime.enable"] {
                send(
                    tab,
                    &browser,
                    method,
                    json!({}),
                    Some(&session),
                    Pending::Other(method),
                );
            }
            send(
                tab,
                &browser,
                "Runtime.addBinding",
                json!({ "name": binding, "executionContextName": world }),
                Some(&session),
                Pending::Binding,
            );
            send(
                tab,
                &browser,
                "Page.addScriptToEvaluateOnNewDocument",
                json!({
                    "source": search_skin::world_source(&look, &binding),
                    "worldName": world,
                }),
                Some(&session),
                Pending::Script,
            );
        }
        Pending::Script => {
            TABS.with(|t| {
                if let Some(s) = t.borrow_mut().get_mut(&tab) {
                    s.registered = true;
                }
            });
            load_waiting(tab, &browser);
        }
        Pending::Binding | Pending::Other(_) => {}
    }
}

/// The skin's world says its page has painted: the results are revealed in it.
fn painted(tab: TabId, browser: &Browser, value: &Value) {
    let params = &value["params"];
    let ours = TABS.with(|t| {
        t.borrow().get(&tab).and_then(|s| {
            (value["sessionId"].as_str() == s.session.as_deref()
                && params["name"].as_str() == Some(s.binding.as_str()))
            .then(|| s.session.clone())
            .flatten()
        })
    });
    let (Some(session), Some(context)) = (ours, params["executionContextId"].as_i64()) else {
        return;
    };
    send(
        tab,
        browser,
        "Runtime.evaluate",
        json!({ "expression": "globalThis.__nlSearchReveal?.()", "contextId": context }),
        Some(&session),
        Pending::Other("Runtime.evaluate"),
    );
}

/// Whether a raw message can be one of the skin's: an answer in its id range or a
/// binding call.
fn wanted(raw: &[u8]) -> bool {
    let contains = |needle: &[u8]| raw.windows(needle.len()).any(|w| w == needle);
    if contains(b"\"method\":") {
        return contains(b"\"Runtime.bindingCalled\"");
    }
    let Ok(value) = serde_json::from_slice::<Value>(raw) else {
        return false;
    };
    value["id"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .is_some_and(|id| devtools_ids::SEARCH_SKIN.contains(&id))
}

wrap_dev_tools_message_observer! {
    struct SkinObserver {
        tab: TabId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            let Some(message) = message.filter(|m| wanted(m)) else { return 0 };
            let mut task = SkinMessageTask::new(self.tab, message.to_vec());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a DevTools message of Search's skin");
            }
            // Other observers of the tab still see it.
            0
        }
    }
}

wrap_task! {
    struct SkinMessageTask {
        tab: TabId,
        raw: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            take(self.tab, &self.raw);
        }
    }
}

wrap_task! {
    struct DeadlineTask {
        tab: TabId,
        browser: i32,
    }

    impl Task {
        fn execute(&self) {
            let browser = with_shell(|s| s.entries.get(&self.tab).and_then(|e| e.browser.clone()));
            if let Some(browser) = browser.filter(|b| b.identifier() == self.browser) {
                let late = TABS.with(|t| t.borrow().get(&self.tab).is_some_and(|s| s.waiting.is_some()));
                if late {
                    eprintln!("warning: Search's skin was not ready in time; the page loads in its own look");
                    load_waiting(self.tab, &browser);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_answers_in_the_range_and_binding_calls_are_taken() {
        let first = *devtools_ids::SEARCH_SKIN.start();
        assert!(wanted(
            format!(r#"{{"id":{first},"result":{{}}}}"#).as_bytes()
        ));
        assert!(!wanted(br#"{"id":3,"result":{}}"#));
        assert!(wanted(
            br#"{"method":"Runtime.bindingCalled","params":{"name":"b","payload":"styled","executionContextId":4},"sessionId":"S"}"#
        ));
        assert!(!wanted(
            br#"{"method":"Runtime.consoleAPICalled","params":{},"sessionId":"S"}"#
        ));
    }
}
