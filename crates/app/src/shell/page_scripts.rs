//! Plugins' content scripts in tabs (ADR 0035, tier 3): the DevTools sessions that
//! register each plugin's isolated world, and the messages between those worlds and the
//! plugins' logic.
//!
//! A tab gets a session of its own (`Target.attachToTarget` with `flatten`) while a
//! plugin holding `page.scripts` has scripts, and only when plugins may see it: in a
//! private tab only the scripts of plugins granted `tabs.private` (ADR 0062), in a
//! protected container's tab only those of plugins granted `containers.protected` that
//! the user allowed that container (ADR 0065), and never in pop-up windows, which are
//! not tabs. Out-of-process frames attach paused and
//! get the same setup before they run; any other target that attaches is let go at once.
//! What the sessions send is `plugins::scripts::METHODS`, refused otherwise; the
//! decisions about events (which contexts are whose, which messages pass) are
//! `plugins::scripts::Tracker`'s.
//!
//! The messages carry ids from `FIRST_MESSAGE_ID` up, below the PDF viewer's range
//! (`pdf_viewer`) and far above the ids CEF gives `execute_dev_tools_method` calls and
//! DevTools' frontend uses. Answers and events are read from the raw messages in a
//! posted task: CEF can answer inside `send_dev_tools_message`, and passes a child
//! session's messages to observers only raw.
//!
//! When the scripts a tab should have change (a grant, a plugin loaded or removed), its
//! session is detached, which unregisters the worlds, and a new one is made with new
//! names. Code already running in a document keeps running until the document goes,
//! but its messages are dropped from then on.

use super::*;
use plugins::scripts::{self, Step, Tracker, WorldSpec};
use plugins::supervisor::PageMessage;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// First id of the content script sessions' DevTools messages; see the module docs.
const FIRST_MESSAGE_ID: i32 = *devtools_ids::PAGE_SCRIPTS.start();
/// The ids end below the PDF viewer's first one (`pdf_viewer`).
const LAST_MESSAGE_ID: i32 = *devtools_ids::PAGE_SCRIPTS.end();
// The range stays clear of ordinary ids and below the PDF viewer's, which starts at
// 1 << 29.
const _: () = assert!(
    FIRST_MESSAGE_ID > 1 << 20 && FIRST_MESSAGE_ID < LAST_MESSAGE_ID && LAST_MESSAGE_ID < 1 << 29
);

/// Events the tracker reads; any other message with a method is not parsed.
const EVENTS: [&str; 6] = [
    "Target.attachedToTarget",
    "Target.detachedFromTarget",
    "Runtime.executionContextCreated",
    "Runtime.executionContextDestroyed",
    "Runtime.executionContextsCleared",
    "Runtime.bindingCalled",
];

/// A tab's content script sessions.
struct TabScripts {
    /// The identifier of the browser they belong to; a tab's browser changes when it
    /// is discarded and comes back.
    browser: i32,
    tracker: Tracker,
    /// Messages on their way: what each answer is for.
    pending: BTreeMap<i32, Pending>,
    /// A dropped message was logged; once per tab session, so a page cannot fill the log.
    dropped_logged: bool,
    _observer: Registration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    /// `Target.getTargetInfo`: the tab's own target id.
    Target,
    /// `Target.attachToTarget`: the tab's own session.
    Attach,
    /// A message for a world (`page_post`); it fails when its document went away
    /// meanwhile, which is logged like a dropped message.
    Post,
    /// Any other message; a failure is logged with its method.
    Other(&'static str),
}

thread_local! {
    static TABS: RefCell<BTreeMap<TabId, TabScripts>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT_ID: Cell<i32> = const { Cell::new(FIRST_MESSAGE_ID) };
}

/// The tab of a browser that was just created: its scripts are set up in a task, once
/// the browser is bound to the tab.
pub(super) fn browser_created(tab: TabId) {
    let mut task = RefreshTask::new(Some(tab));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot schedule plugins' content scripts for a tab");
    }
}

/// The plugins' scripts or grants changed: every tab is brought in line, in a task.
pub(super) fn plugins_changed() {
    let mut task = RefreshTask::new(None);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot schedule plugins' content scripts for the tabs");
    }
}

/// A tab's browser closed: its sessions went with it.
pub(super) fn browser_closed(browser: i32) {
    let gone: Vec<TabScripts> = TABS.with(|t| {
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

/// The plugins whose scripts have a world in a document of `origin` in tab `tab`, by
/// name, for the login dropdown's warning.
pub(super) fn plugins_at(tab: TabId, origin: &str) -> Vec<String> {
    let ids: Vec<String> = TABS.with(|t| {
        t.borrow().get(&tab).map_or_else(Vec::new, |s| {
            s.tracker
                .plugins_at(origin)
                .into_iter()
                .map(str::to_string)
                .collect()
        })
    });
    ids.into_iter()
        .map(|id: String| plugin_hosts::plugin_name(&id).unwrap_or(id))
        .collect()
}

/// Delivers `data` from `plugin`'s logic to its world in frame `frame` of tab `tab` (the
/// top frame when `None`). Fails when its scripts do not run there.
pub(super) fn post(
    plugin: &str,
    tab: TabId,
    frame: Option<&str>,
    data: &str,
) -> Result<(), String> {
    let Some(browser) = with_shell(|s| s.entries.get(&tab).and_then(|e| e.browser.clone())) else {
        return Err("no such tab".to_string());
    };
    let target = TABS.with(|t| {
        let tabs = t.borrow();
        let state = tabs
            .get(&tab)
            .filter(|s| s.browser == browser.identifier())?;
        // The page target's id is its main frame's id.
        let frame = frame
            .map(str::to_string)
            .or_else(|| state.tracker.root_target())?;
        let (session, context) = state.tracker.context_of(plugin, &frame)?;
        Some((session.to_string(), context))
    });
    let Some((session, context)) = target else {
        return Err("its scripts do not run in that frame".to_string());
    };
    let (method, params) = scripts::post_message(context, data);
    send(tab, &browser, method, params, Some(&session), Pending::Post);
    Ok(())
}

/// Whether plugins' scripts may run in tab `tab`: it exists with a browser. With its
/// browser, where it lives for plugins (`Containers::plugin_scope`; a container that
/// is gone counts as protected), which decides whose scripts run there.
fn eligible(s: &Shell, tab: TabId) -> Option<(Browser, Scope)> {
    let entry = s.entries.get(&tab)?;
    if entry.discarding {
        return None;
    }
    let scope = s.containers.plugin_scope(entry.session);
    entry.browser.clone().map(|b| (b, scope))
}

/// The scripts of `all` that run in a tab of `scope`: those of the plugins it exists
/// for.
fn scripts_for(
    all: &[plugin_hosts::PluginScripts],
    scope: Scope,
) -> Vec<&plugin_hosts::PluginScripts> {
    all.iter().filter(|p| p.reach.sees(scope)).collect()
}

/// Brings tab `tab` in line with the scripts plugins have now, or every tab.
fn refresh(only: Option<TabId>) {
    let tabs: Vec<TabId> = match only {
        Some(tab) => vec![tab],
        None => {
            let mut ids: Vec<TabId> = with_shell(|s| s.entries.keys().copied().collect());
            ids.extend(TABS.with(|t| t.borrow().keys().copied().collect::<Vec<_>>()));
            ids.sort_unstable();
            ids.dedup();
            ids
        }
    };
    let wanted = plugin_hosts::script_sets();
    for tab in tabs {
        refresh_tab(tab, &wanted);
    }
}

fn refresh_tab(tab: TabId, wanted: &[plugin_hosts::PluginScripts]) {
    let eligible = with_shell(|s| eligible(s, tab));
    let wanted = match &eligible {
        Some((_, scope)) => scripts_for(wanted, *scope),
        None => Vec::new(),
    };
    let browser = eligible.map(|(browser, _)| browser);
    let same =
        TABS.with(|t| {
            t.borrow().get(&tab).is_some_and(|state| {
                browser.as_ref().map(Browser::identifier) == Some(state.browser)
                    && state.tracker.root().is_some()
                    && state.tracker.worlds().len() == wanted.len()
                    && state.tracker.worlds().iter().zip(&wanted).all(|(w, p)| {
                        w.plugin == p.plugin && w.sets == p.sets && w.paused == p.paused
                    })
            })
        });
    if same {
        return;
    }
    let old = TABS.with(|t| t.borrow_mut().remove(&tab));
    if let Some(old) = old {
        let root = old.tracker.root().map(str::to_string);
        let old_browser = old.browser;
        drop(old);
        // Detaching the tab's session unregisters its worlds and ends its frames'
        // sessions. A browser that changed took its sessions with it.
        if let (Some(root), Some(browser)) = (root, browser.as_ref())
            && browser.identifier() == old_browser
        {
            send_unanswered(
                browser,
                "Target.detachFromTarget",
                json!({ "sessionId": root }),
                None,
            );
        }
    }
    let Some(browser) = browser else { return };
    if wanted.is_empty() {
        return;
    }
    let mut worlds = Vec::new();
    for scripts in wanted {
        let random = match random_name() {
            Ok(random) => random,
            Err(e) => {
                eprintln!("error: plugins' content scripts do not run in a tab: {e}");
                return;
            }
        };
        let (world, binding) = scripts::world_names(&scripts.plugin, &random);
        worlds.push(WorldSpec {
            plugin: scripts.plugin.clone(),
            world,
            binding,
            sets: scripts.sets.clone(),
            paused: scripts.paused.clone(),
        });
    }
    let Some(host) = browser.host() else { return };
    let Some(observer) = host.add_dev_tools_message_observer(Some(&mut ScriptsObserver::new(tab)))
    else {
        return eprintln!(
            "warning: cannot watch a tab's DevTools messages; plugins' content scripts do not run in it"
        );
    };
    TABS.with(|t| {
        t.borrow_mut().insert(
            tab,
            TabScripts {
                browser: browser.identifier(),
                tracker: Tracker::new(worlds),
                pending: BTreeMap::new(),
                dropped_logged: false,
                _observer: observer,
            },
        )
    });
    send(
        tab,
        &browser,
        "Target.getTargetInfo",
        json!({}),
        None,
        Pending::Target,
    );
}

/// Letters and digits nobody can guess, for the names of a tab's worlds and bindings.
fn random_name() -> Result<String, String> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The next message id of the range.
fn next_id() -> i32 {
    NEXT_ID.with(|n| {
        let id = n.get();
        // Wraps back to the first id long before CEF's own ids could get there.
        n.set(if id >= LAST_MESSAGE_ID {
            FIRST_MESSAGE_ID
        } else {
            id + 1
        });
        id
    })
}

/// Sends `method` with `params` for tab `tab`, in `session` if given, recording what
/// its answer is for first. A method outside `scripts::METHODS` is refused.
fn send(
    tab: TabId,
    browser: &Browser,
    method: &'static str,
    params: Value,
    session: Option<&str>,
    pending: Pending,
) {
    if !scripts::allowed(method) {
        return eprintln!("error: plugins' content scripts tried {method}, which they never send");
    }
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
    let sent = browser.host().is_some_and(|h| {
        h.send_dev_tools_message(Some(message(id, method, params, session).as_bytes())) == 1
    });
    if !sent {
        eprintln!("warning: plugins' content scripts in a tab: DevTools refused {method}");
    }
}

/// Sends a message whose answer nothing waits for.
fn send_unanswered(browser: &Browser, method: &'static str, params: Value, session: Option<&str>) {
    if !scripts::allowed(method) {
        return eprintln!("error: plugins' content scripts tried {method}, which they never send");
    }
    if let Some(host) = browser.host() {
        host.send_dev_tools_message(Some(message(next_id(), method, params, session).as_bytes()));
    }
}

/// A DevTools message: id `id`, `method` with `params`, in `session` if given.
fn message(id: i32, method: &str, params: Value, session: Option<&str>) -> String {
    let mut message = json!({ "id": id, "method": method, "params": params });
    if let Some(session) = session {
        message["sessionId"] = Value::from(session);
    }
    message.to_string()
}

/// Sets up `session` of tab `tab` (the tab's own, or a frame's, which then runs).
fn setup(tab: TabId, browser: &Browser, session: &str, frame: bool) {
    let messages = TABS.with(|t| {
        t.borrow()
            .get(&tab)
            .map(|s| scripts::setup_messages(s.tracker.worlds(), frame))
    });
    for (method, params) in messages.unwrap_or_default() {
        send(
            tab,
            browser,
            method,
            params,
            Some(session),
            Pending::Other(method),
        );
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
    match value.get("method").and_then(Value::as_str) {
        Some(method) => event(tab, &browser, method, &value),
        None => answer(tab, &browser, &value),
    }
}

fn answer(tab: TabId, browser: &Browser, value: &Value) {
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
        let what = match pending {
            Pending::Target => "Target.getTargetInfo",
            Pending::Attach => "Target.attachToTarget",
            Pending::Post => return dropped(tab, "a message for a document that went away"),
            Pending::Other(method) => method,
        };
        return eprintln!("warning: plugins' content scripts in a tab: {what} failed: {why}");
    }
    let result = &value["result"];
    match pending {
        Pending::Target => {
            let Some(target) = result["targetInfo"]["targetId"].as_str() else {
                return eprintln!(
                    "warning: plugins' content scripts in a tab: its target has no id"
                );
            };
            TABS.with(|t| {
                if let Some(s) = t.borrow_mut().get_mut(&tab) {
                    s.tracker.set_root_target(target);
                }
            });
            let params = json!({ "targetId": target, "flatten": true });
            send(
                tab,
                browser,
                "Target.attachToTarget",
                params,
                None,
                Pending::Attach,
            );
        }
        Pending::Attach => {
            let Some(session) = result["sessionId"].as_str() else {
                return eprintln!("warning: plugins' content scripts in a tab: no session");
            };
            TABS.with(|t| {
                if let Some(s) = t.borrow_mut().get_mut(&tab) {
                    s.tracker.attached(session);
                }
            });
            setup(tab, browser, session, false);
        }
        Pending::Post | Pending::Other(_) => {}
    }
}

fn event(tab: TabId, browser: &Browser, method: &str, value: &Value) {
    let Some(session) = value["sessionId"].as_str() else {
        return;
    };
    let step = TABS.with(|t| {
        t.borrow_mut().get_mut(&tab).and_then(|s| {
            s.tracker
                .event(session, method, &value["params"], Instant::now())
        })
    });
    match step {
        None => {}
        Some(Step::Setup(child)) => setup(tab, browser, &child, true),
        Some(Step::Release(child)) => {
            send_unanswered(
                browser,
                "Runtime.runIfWaitingForDebugger",
                json!({}),
                Some(&child),
            );
            send_unanswered(
                browser,
                "Target.detachFromTarget",
                json!({ "sessionId": child }),
                None,
            );
        }
        Some(Step::Message {
            plugin,
            frame,
            origin,
            data,
        }) => {
            let message = match (Text::new(frame), Text::new(origin), Text::new(data)) {
                (Ok(frame), Ok(origin), Ok(data)) => PageMessage {
                    tab,
                    frame,
                    origin,
                    data,
                },
                _ => return dropped(tab, "a message whose frame or origin is too long"),
            };
            if !plugin_hosts::page_message(&plugin, message) {
                eprintln!(
                    "warning: plugin {plugin}: a message from its content scripts could not be delivered"
                );
            }
        }
        Some(Step::Dropped(why)) => dropped(tab, why),
    }
}

/// Logs the first dropped message of a tab's sessions.
fn dropped(tab: TabId, why: &str) {
    let first = TABS.with(|t| {
        t.borrow_mut()
            .get_mut(&tab)
            .is_some_and(|s| !std::mem::replace(&mut s.dropped_logged, true))
    });
    if first {
        eprintln!(
            "warning: plugins' content scripts in a tab: dropped {why} (later drops in this tab are not logged)"
        );
    }
}

/// Whether raw message `raw` may be one of the sessions': an answer in the range, or an
/// event the tracker reads. Everything else (console messages, other sessions' answers)
/// is left without parsing it.
fn wanted(raw: &[u8]) -> bool {
    let contains = |needle: &[u8]| raw.windows(needle.len()).any(|w| w == needle);
    if contains(b"\"method\":") {
        return EVENTS.iter().any(|e| contains(e.as_bytes()));
    }
    let Ok(value) = serde_json::from_slice::<Value>(raw) else {
        return false;
    };
    value["id"]
        .as_i64()
        .is_some_and(|id| (i64::from(FIRST_MESSAGE_ID)..=i64::from(LAST_MESSAGE_ID)).contains(&id))
}

wrap_task! {
    struct RefreshTask {
        tab: Option<TabId>,
    }

    impl Task {
        fn execute(&self) {
            refresh(self.tab);
        }
    }
}

wrap_dev_tools_message_observer! {
    struct ScriptsObserver {
        tab: TabId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            let Some(message) = message.filter(|m| wanted(m)) else { return 0 };
            let mut task = ScriptsMessageTask::new(self.tab, message.to_vec());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a DevTools message of plugins' content scripts");
            }
            // Other observers of the tab still see it.
            0
        }
    }
}

wrap_task! {
    struct ScriptsMessageTask {
        tab: TabId,
        raw: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            take(self.tab, &self.raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_gets_the_scripts_of_the_plugins_it_exists_for() {
        use std::collections::BTreeSet;
        let of = |plugin: &str, grants: &[Capability], allowed: &[ContainerId]| {
            plugin_hosts::PluginScripts {
                plugin: plugin.to_string(),
                sets: Vec::new(),
                paused: Vec::new(),
                reach: Reach::of(
                    &grants.iter().copied().collect(),
                    &allowed.iter().copied().collect::<BTreeSet<_>>(),
                ),
            }
        };
        let all = [
            of("open", &[], &[]),
            of("private", &[Capability::TabsPrivate], &[3]),
            of("three", &[Capability::ContainersProtected], &[3]),
            // Allowed container 3, the grant revoked.
            of("revoked", &[Capability::TabsPrivate], &[3]),
        ];
        let names = |scope| -> Vec<&str> {
            scripts_for(&all, scope)
                .iter()
                .map(|p| p.plugin.as_str())
                .collect()
        };
        assert_eq!(names(Scope::Open), ["open", "private", "three", "revoked"]);
        assert_eq!(names(Scope::Private), ["private", "revoked"]);
        assert_eq!(names(Scope::Protected(3)), ["three"]);
        assert!(names(Scope::Protected(4)).is_empty());
    }

    #[test]
    fn only_answers_in_the_range_and_tracked_events_are_parsed() {
        // 3 << 27 to (1 << 29) - 1; the id below is the copied images' last.
        assert!(wanted(br#"{"id":402653184,"result":{}}"#));
        assert!(!wanted(br#"{"id":402653183,"result":{}}"#));
        assert!(wanted(br#"{"id":536870911,"result":{}}"#));
        assert!(!wanted(br#"{"id":536870912,"result":{}}"#));
        assert!(!wanted(br#"{"id":7,"result":{}}"#));
        for event in EVENTS {
            let raw = format!(r#"{{"method":"{event}","params":{{}},"sessionId":"S"}}"#);
            assert!(wanted(raw.as_bytes()), "{event}");
        }
        assert!(!wanted(
            br#"{"method":"Runtime.consoleAPICalled","params":{},"sessionId":"S"}"#
        ));
        assert!(!wanted(b"not json"));
    }
}
