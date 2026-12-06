//! Content scripts (ADR 0035, tier 3): the checks on a plugin's scripts and the source
//! the browser registers in each plugin's isolated world.
//!
//! A plugin's scripts reach pages only through a DevTools session the browser holds
//! (`Page.addScriptToEvaluateOnNewDocument` with a world name of the plugin's). That
//! registration runs in every document of the tab and of its out-of-process frames,
//! whatever its address, so the browser writes the source that runs first: a fixed
//! prologue that checks the document's address against the scripts' match patterns,
//! then runs the plugin's code with an indirect `eval` of strings carried as JSON data.
//! Plugin code is never concatenated into the prologue, where it could close the check
//! and run outside it. The patterns travel as their parts, and one fixed matcher reads
//! them; a test runs it under Node against [`MatchPattern::matches`] so the two agree.
//! The same check leaves out every document of a page whose top-level host the user
//! paused the plugin on (`crate::pause`): a frame reads its page's host from
//! `location.ancestorOrigins`, and a frame that cannot tell it runs nothing while the
//! plugin is paused anywhere.
//!
//! The prologue also takes the binding the browser added to the world (its only way to
//! the plugin's logic) out of the global scope and hands it on as `nl.post`, and gives
//! `nl.onMessage` for what the logic sends back with `page_post`, which the browser
//! delivers by calling [`DISPATCH`] in the world with the message as its argument.
//!
//! The rest is the decisions about a tab's sessions, kept here without I/O so that they
//! are tested with recorded events: the messages that set a session up
//! ([`setup_messages`], only [`METHODS`]), and the [`Tracker`], which maps contexts of the
//! plugins' worlds to their frames and origins and decides which messages pass.

use crate::rate::Window;
use package::manifest::{RunAt, World};
use package::pattern::MatchPattern;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Largest script file of a content script entry. Not documented; generous for
/// bundled page tools, small enough to keep every tab's registration cheap.
pub const MAX_SCRIPT_BYTES: usize = 1024 * 1024;

/// Most messages a tab's content scripts may send in a second, all plugins together
/// (ADR 0035, "Messages"); the browser drops the rest.
pub const MESSAGES_PER_SECOND: usize = 50;

/// The function `page_post` calls in a plugin's world (`Runtime.callFunctionOn`), with
/// the message as its one argument, never as source text.
pub const DISPATCH: &str = "function (message) { globalThis.__nlDispatch(message); }";

/// A content script entry with scripts, read and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptSet {
    pub matches: Vec<MatchPattern>,
    pub exclude_matches: Vec<MatchPattern>,
    /// Whether frames inside the page run it too, not only the top document.
    pub all_frames: bool,
    pub run_at: RunAt,
    pub world: World,
    /// Its `.js` files, in order.
    pub sources: Arc<[Arc<str>]>,
}

impl ScriptSet {
    /// Whether it runs in a top-level document at `url`: a pattern of `matches` names
    /// it and none of `exclude_matches` does.
    pub fn runs_in_top(&self, url: &str) -> bool {
        self.matches.iter().any(|p| p.matches(url))
            && !self.exclude_matches.iter().any(|p| p.matches(url))
    }

    /// Whether a document of origin `origin` can be one it runs in: a pattern of
    /// `matches` names its scheme and host. Messages from a document of any other
    /// origin are dropped.
    pub fn reaches_origin(&self, origin: &str) -> bool {
        self.matches.iter().any(|p| p.matches_origin(origin))
    }
}

/// Checks a content script file and returns its text: UTF-8, at most
/// [`MAX_SCRIPT_BYTES`]. What the code does is the user's consent to judge (the install
/// card names where it runs); the browser only keeps it inside its world.
pub fn check_script(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err(format!("is larger than {} KiB", MAX_SCRIPT_BYTES / 1024));
    }
    String::from_utf8(bytes.to_vec()).map_err(|e| format!("is not UTF-8: {e}"))
}

/// The source registered in a plugin's world: the prologue with `sets` (the plugin's
/// entries for this world) and `paused` (the hosts where the user paused the plugin)
/// as data, and `binding` as the name of the world's binding.
pub fn world_source(sets: &[&ScriptSet], binding: &str, paused: &[String]) -> String {
    fill(ISOLATED, sets, json!(binding), paused)
}

/// The source registered in the page's own world for a plugin's `world: "MAIN"`
/// entries: the same check, then each file compiled as the body of a function while
/// the registered script first runs, and called at its timing. The page's
/// Content-Security-Policy refuses `eval` in its own world once the document runs,
/// but not during that first run (ADR 0035, "Main-world scripts"), and a file that
/// closes the function early only runs sooner, still behind the check. The page's
/// world gets no binding and no `nl`: the page could call them as well as the plugin.
pub fn main_world_source(sets: &[&ScriptSet], paused: &[String]) -> String {
    fill(MAIN, sets, Value::Null, paused)
}

/// `template` with the matcher, and the entries of `sets` and the `paused` hosts as
/// data.
fn fill(template: &str, sets: &[&ScriptSet], binding: Value, paused: &[String]) -> String {
    let parts = |patterns: &[MatchPattern]| -> Value {
        patterns
            .iter()
            .map(|p| {
                let parts = p.parts();
                json!([parts.scheme, parts.host_rule, parts.host, parts.path])
            })
            .collect()
    };
    let entries: Vec<Value> = sets
        .iter()
        .map(|set| {
            json!({
                "m": parts(&set.matches),
                "x": parts(&set.exclude_matches),
                "f": set.all_frames,
                "r": match set.run_at {
                    RunAt::DocumentStart => "document_start",
                    RunAt::DocumentEnd => "document_end",
                    RunAt::DocumentIdle => "document_idle",
                },
                "c": set.sources.iter().map(|s| s.as_ref()).collect::<Vec<&str>>(),
            })
        })
        .collect();
    let data = json!({ "b": binding, "e": entries, "p": paused });
    // The matcher goes in first: the data holds plugin code, which may contain the
    // placeholders' names.
    template
        .replacen("__MATCHER__", MATCHER, 1)
        .replacen("__DATA__", &data.to_string(), 1)
}

/// The check both prologues share; it returns from the prologue unless an entry runs
/// here, and leaves `chosen` (those entries) and `at` (runs a function at an entry's
/// timing). The matcher mirrors `MatchPattern::matches`: scheme `http` or `https`, the
/// host without a trailing dot, the path with the query, `*` matching any run.
/// Documents of other schemes (`about:blank`, `srcdoc`, `data:`) never match. In a page
/// whose top-level host is one of `data.p` nothing runs; a frame takes that host from
/// the last of `location.ancestorOrigins`, and runs nothing while `data.p` is not empty
/// if it has none or it is opaque (`"null"`, which Chromium reports for a frame whose
/// embedder hides its origin).
const MATCHER: &str = r#"  let url;
  try { url = new URL(location.href); } catch (_) { return; }
  const scheme = url.protocol.slice(0, -1);
  if (scheme !== "http" && scheme !== "https") return;
  let host = url.hostname.toLowerCase();
  if (host.endsWith(".")) host = host.slice(0, -1);
  const path = url.pathname + url.search;
  const glob = (p, t) => {
    let pi = 0, ti = 0, sp = -1, st = 0;
    while (ti < t.length) {
      if (pi < p.length && p[pi] === "*") { sp = pi; st = ti; pi++; }
      else if (pi < p.length && p[pi] === t[ti]) { pi++; ti++; }
      else if (sp >= 0) { pi = sp + 1; st++; ti = st; }
      else return false;
    }
    while (pi < p.length && p[pi] === "*") pi++;
    return pi === p.length;
  };
  const matches = ([s, rule, h, p]) =>
    (s === "*" || s === scheme) &&
    (rule === "any" || host === h || (rule === "under" && host.endsWith("." + h))) &&
    glob(p, path);
  const top = window === window.top;
  if (data.p.length > 0) {
    let page = host;
    if (!top) {
      const ancestors = location.ancestorOrigins;
      const last = ancestors && ancestors.length > 0 ? ancestors[ancestors.length - 1] : "null";
      try { page = new URL(last).hostname.toLowerCase(); } catch (_) { return; }
      if (page.endsWith(".")) page = page.slice(0, -1);
    }
    if (page === "" || data.p.includes(page)) return;
  }
  const chosen = data.e.filter((e) => (top || e.f) && e.m.some(matches) && !e.x.some(matches));
  if (chosen.length === 0) return;
  const at = (timing, go) => {
    if (timing === "document_start") go();
    else if (timing === "document_end") {
      if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", go, { once: true });
      else go();
    } else {
      const idle = () => setTimeout(go, 0);
      if (document.readyState === "complete") idle();
      else addEventListener("load", idle, { once: true });
    }
  };
"#;

/// The prologue of a plugin's isolated world; `__DATA__` is replaced by a JSON object,
/// which is a JavaScript expression, and `__MATCHER__` by [`MATCHER`].
const ISOLATED: &str = r#"(() => {
  "use strict";
  const data = __DATA__;
  const send = globalThis[data.b];
  try { delete globalThis[data.b]; } catch (_) {}
  if (typeof send !== "function") return;
__MATCHER__  const listeners = [];
  const nl = Object.freeze({
    post(message) { send(String(message)); },
    onMessage(listener) { if (typeof listener === "function") listeners.push(listener); },
  });
  Object.defineProperty(globalThis, "nl", { value: nl });
  Object.defineProperty(globalThis, "__nlDispatch", {
    value: (message) => {
      for (const listener of listeners) {
        try { listener(message); } catch (error) { console.error(error); }
      }
    },
  });
  const run = (code) => { try { (0, eval)(code); } catch (error) { console.error(error); } };
  for (const e of chosen) at(e.r, () => e.c.forEach(run));
})();
"#;

/// The prologue of a plugin's scripts in the page's own world, filled like
/// [`ISOLATED`]. Each file is compiled now, while `eval` is allowed, as a function
/// body: a newline before the closing brace keeps a last line comment from hiding it.
const MAIN: &str = r#"(() => {
  "use strict";
  const data = __DATA__;
__MATCHER__  const compile = (code) => {
    try { return (0, eval)("(function () {\n" + code + "\n})"); }
    catch (error) { console.error(error); return null; }
  };
  const call = (f) => {
    if (typeof f !== "function") return;
    try { f.call(globalThis); } catch (error) { console.error(error); }
  };
  for (const e of chosen) {
    const compiled = e.c.map(compile);
    at(e.r, () => compiled.forEach(call));
  }
})();
"#;

/// The names of a plugin's world and binding in one tab's session: the plugin's id
/// with anything but letters and digits as `_`, and `random` (letters and digits the
/// caller drew), so that pages cannot guess them and two sessions never share them.
pub fn world_names(plugin: &str, random: &str) -> (String, String) {
    let id: String = plugin
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    (format!("nl_{id}_{random}"), format!("__nl_{random}"))
}

/// One plugin's world in a tab: its names there, the entries it runs and the hosts
/// where the user paused the plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSpec {
    pub plugin: String,
    pub world: String,
    pub binding: String,
    pub sets: Vec<ScriptSet>,
    pub paused: Vec<String>,
}

/// A document's context of a plugin's world, as DevTools reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub plugin: String,
    /// The DevTools id of the frame it belongs to.
    pub frame: String,
    /// The frame's committed origin.
    pub origin: String,
}

/// What the browser does about a DevTools event of a tab's content script sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// An out-of-process frame attached, paused: set its session up like the tab's,
    /// then let it run.
    Setup(String),
    /// A target that is not a frame (a worker) attached, paused: let it run and
    /// detach, so that no session keeps it alive or slows it down.
    Release(String),
    /// A message for a plugin's logic.
    Message {
        plugin: String,
        frame: String,
        origin: String,
        data: String,
    },
    /// A message that was dropped, and why.
    Dropped(&'static str),
}

/// The DevTools sessions the browser holds in one tab for content scripts, the
/// contexts of the plugins' worlds in them, and the rate of the tab's messages. Pure:
/// the caller sends what it decides and feeds it every event of its sessions.
#[derive(Debug)]
pub struct Tracker {
    worlds: Vec<WorldSpec>,
    root: Option<String>,
    root_target: Option<String>,
    sessions: BTreeSet<String>,
    contexts: BTreeMap<(String, i64), Context>,
    rate: Window,
}

impl Tracker {
    pub fn new(worlds: Vec<WorldSpec>) -> Self {
        Self {
            worlds,
            root: None,
            root_target: None,
            sessions: BTreeSet::new(),
            contexts: BTreeMap::new(),
            rate: Window::new(MESSAGES_PER_SECOND, Duration::from_secs(1)),
        }
    }

    pub fn worlds(&self) -> &[WorldSpec] {
        &self.worlds
    }

    /// The session attached to the tab's own target.
    pub fn root(&self) -> Option<&str> {
        self.root.as_deref()
    }

    /// The tab's own target, whose id is also its main frame's.
    pub fn root_target(&self) -> Option<String> {
        self.root_target.clone()
    }

    pub fn set_root_target(&mut self, target: &str) {
        self.root_target = Some(target.to_string());
    }

    /// The tab's own session is attached as `session`.
    pub fn attached(&mut self, session: &str) {
        self.root = Some(session.to_string());
        self.sessions.insert(session.to_string());
    }

    /// Takes in DevTools event `method` with `params` from `session` at `now`. Events
    /// of sessions that are not the tab's content script sessions are ignored.
    pub fn event(
        &mut self,
        session: &str,
        method: &str,
        params: &Value,
        now: Instant,
    ) -> Option<Step> {
        if !self.sessions.contains(session) {
            return None;
        }
        let text = |v: &Value| v.as_str().map(str::to_string);
        match method {
            "Target.attachedToTarget" => {
                let child = text(&params["sessionId"])?;
                if params["targetInfo"]["type"] == "iframe" {
                    self.sessions.insert(child.clone());
                    Some(Step::Setup(child))
                } else {
                    Some(Step::Release(child))
                }
            }
            "Target.detachedFromTarget" => {
                let child = text(&params["sessionId"])?;
                self.forget(&child);
                None
            }
            "Runtime.executionContextCreated" => {
                let context = &params["context"];
                let id = context["id"].as_i64()?;
                let name = context["name"].as_str()?;
                let world = self.worlds.iter().find(|w| w.world == name)?;
                let frame = text(&context["auxData"]["frameId"])?;
                let origin = text(&context["origin"])?;
                self.contexts.insert(
                    (session.to_string(), id),
                    Context {
                        plugin: world.plugin.clone(),
                        frame,
                        origin,
                    },
                );
                None
            }
            "Runtime.executionContextDestroyed" => {
                let id = params["executionContextId"].as_i64()?;
                self.contexts.remove(&(session.to_string(), id));
                None
            }
            "Runtime.executionContextsCleared" => {
                self.contexts.retain(|(s, _), _| s != session);
                None
            }
            "Runtime.bindingCalled" => Some(self.message(session, params, now)),
            _ => None,
        }
    }

    fn message(&mut self, session: &str, params: &Value, now: Instant) -> Step {
        let Some(id) = params["executionContextId"].as_i64() else {
            return Step::Dropped("a binding call without its context");
        };
        let Some(context) = self.contexts.get(&(session.to_string(), id)) else {
            return Step::Dropped("a binding call from a context of no plugin's world");
        };
        let Some(world) = self.worlds.iter().find(|w| w.plugin == context.plugin) else {
            return Step::Dropped("a binding call from a plugin no longer in the tab");
        };
        if params["name"] != world.binding.as_str() {
            return Step::Dropped("a binding call by another name than its world's");
        }
        if !world
            .sets
            .iter()
            .any(|s| s.world == World::Isolated && s.reaches_origin(&context.origin))
        {
            return Step::Dropped("a message from a document outside its scripts' patterns");
        }
        let Some(data) = params["payload"].as_str() else {
            return Step::Dropped("a binding call without text");
        };
        if data.chars().nth(ipc::limits::MAX_PAGE_MESSAGE).is_some() {
            return Step::Dropped("a message longer than 16,384 characters");
        }
        if !self.rate.take(now) {
            return Step::Dropped("more than 50 messages a second from one tab");
        }
        Step::Message {
            plugin: context.plugin.clone(),
            frame: context.frame.clone(),
            origin: context.origin.clone(),
            data: data.to_string(),
        }
    }

    /// Drops session `session` and its contexts; dropping the tab's own session ends
    /// them all, since its frames' sessions end with it.
    pub fn forget(&mut self, session: &str) {
        if self.root.as_deref() == Some(session) {
            self.root = None;
            self.sessions.clear();
            self.contexts.clear();
            return;
        }
        self.sessions.remove(session);
        self.contexts.retain(|(s, _), _| s != session);
    }

    /// The session and context of `plugin`'s world in frame `frame`, the newest when
    /// the frame has had several documents, to deliver a `page_post` to.
    pub fn context_of(&self, plugin: &str, frame: &str) -> Option<(&str, i64)> {
        self.contexts
            .iter()
            .filter(|(_, c)| c.plugin == plugin && c.frame == frame)
            .max_by_key(|((_, id), _)| *id)
            .map(|((session, id), _)| (session.as_str(), *id))
    }

    /// The plugins whose worlds exist in a document of origin `origin` in the tab, and
    /// those with scripts for the page's own world whose patterns reach the origin
    /// (the browser does not follow those scripts' contexts, which are the page's).
    pub fn plugins_at(&self, origin: &str) -> BTreeSet<&str> {
        let main = self.worlds.iter().filter(|w| {
            w.sets
                .iter()
                .any(|s| s.world == World::Main && s.reaches_origin(origin))
        });
        self.contexts
            .values()
            .filter(|c| c.origin == origin)
            .map(|c| c.plugin.as_str())
            .chain(main.map(|w| w.plugin.as_str()))
            .collect()
    }
}

/// The only DevTools methods the browser sends in, or to make, content script
/// sessions (ADR 0035, "DevTools sessions"), each with why.
pub const METHODS: [(&str, &str); 10] = [
    ("Target.getTargetInfo", "the tab's own target, to attach to"),
    ("Target.attachToTarget", "the tab's own session"),
    (
        "Target.setAutoAttach",
        "sessions for out-of-process frames, paused until set up",
    ),
    (
        "Target.detachFromTarget",
        "ends a session: the tab's, or a worker's at once",
    ),
    (
        "Page.enable",
        "the frame's documents get the registered scripts",
    ),
    (
        "Page.addScriptToEvaluateOnNewDocument",
        "registers a plugin's world",
    ),
    ("Runtime.enable", "contexts and binding calls are reported"),
    (
        "Runtime.addBinding",
        "the world's one way to the plugin's logic",
    ),
    (
        "Runtime.runIfWaitingForDebugger",
        "lets a paused frame or worker run",
    ),
    (
        "Runtime.callFunctionOn",
        "delivers a page_post to the plugin's own world",
    ),
];

/// Whether `method` is one of [`METHODS`].
pub fn allowed(method: &str) -> bool {
    METHODS.iter().any(|(m, _)| *m == method)
}

/// What sets up a session in the tab (or, with `frame`, in one of its out-of-process
/// frames, which waits paused until the last message): the domains, each plugin's
/// binding before its world, so that a script that sends at once finds it, then
/// sessions for frames inside, limited to frames.
pub fn setup_messages(worlds: &[WorldSpec], frame: bool) -> Vec<(&'static str, Value)> {
    let mut out = vec![("Page.enable", json!({})), ("Runtime.enable", json!({}))];
    for world in worlds {
        let (isolated, main): (Vec<&ScriptSet>, Vec<&ScriptSet>) =
            world.sets.iter().partition(|s| s.world == World::Isolated);
        if !isolated.is_empty() {
            out.push((
                "Runtime.addBinding",
                json!({ "name": world.binding, "executionContextName": world.world }),
            ));
            out.push((
                "Page.addScriptToEvaluateOnNewDocument",
                json!({
                    "source": world_source(&isolated, &world.binding, &world.paused),
                    "worldName": world.world,
                    "runImmediately": true,
                }),
            ));
        }
        // Not run in documents that exist already: there the page's scripts ran first
        // and could have changed what the prologue's check relies on (`URL`, string
        // and array methods). Such documents get them from their next load.
        if !main.is_empty() {
            out.push((
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": main_world_source(&main, &world.paused) }),
            ));
        }
    }
    out.push((
        "Target.setAutoAttach",
        json!({
            "autoAttach": true,
            "waitForDebuggerOnStart": true,
            "flatten": true,
            "filter": [{ "type": "iframe", "exclude": false }, { "exclude": true }],
        }),
    ));
    if frame {
        out.push(("Runtime.runIfWaitingForDebugger", json!({})));
    }
    out
}

/// The message that delivers `data` to the world context `context`.
pub fn post_message(context: i64, data: &str) -> (&'static str, Value) {
    (
        "Runtime.callFunctionOn",
        json!({
            "functionDeclaration": DISPATCH,
            "executionContextId": context,
            "arguments": [{ "value": data }],
            "returnByValue": true,
        }),
    )
}

#[cfg(test)]
mod tests;
