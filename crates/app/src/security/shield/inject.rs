//! The CEF side of cosmetic filtering: the messages between a renderer and the browser,
//! and running the stylesheet code in a frame.
//!
//! The renderer asks when a frame's script context is created (document start) and again
//! with the frame's classes and ids when it has loaded; the browser answers with rule
//! texts, which the renderer adds as a constructed stylesheet. Nothing is added to the
//! page's global scope: the scripts are evaluated by the embedder, their functions are
//! not stored anywhere the page can reach, and the only data that crosses is the rule
//! text. Pages cannot send these messages; only the renderer's own code does.
//!
//! CEF does not guarantee delivery of process messages: an answer sent while a frame's new
//! document is still being set up can be lost. So the load-end message asks again for
//! the document-start rules when the frame has not received them.
//!
//! Scriptlets must run before the page's own scripts, so they cannot wait for an answer
//! at document start. The browser sends them ahead instead ([`MSG_SCRIPTLETS`]) when a
//! frame is about to navigate to a page of its own site, whose renderer stays the same.
//! The renderer keeps the last script per browser and site and runs it in the main world
//! as each document of that site starts. A renderer gets only the scripts of the site it
//! shows or is navigating to (renderers are locked to one site), computed from public
//! filter lists and the user's choices for that site and page, never another site's.
//!
//! A document in a renderer of its own (a navigation to another site, a new tab, a frame
//! of another site inside a page) cannot get them ahead: CEF connects a frame created in
//! a new renderer only when its document commits, and delivers what was sent to it
//! before then only after the document's script context exists (measured with CEF 158;
//! see `docs/adr/0054-*`). What CEF does hand every renderer of a browser before its
//! documents is the browser's `extra_info`, fixed when the browser is created. A tab or
//! pop-up browser therefore carries the scriptlet index (`scriptlets::index`): the same
//! for every tab, built from public lists and verified code only. When nothing was sent
//! ahead for a document's site, the renderer finds the document's scriptlets in the
//! index and runs them at once, before any page script.
//!
//! The index cannot follow the user's later choices, so a renderer uses it only while
//! its gate (`shield::scriptlet_gate`) is the newest the renderer knows: the browser
//! sends every renderer of its tabs the new gate when it changes ([`MSG_GATE`]), and
//! gives each new renderer process the current one on its command line
//! ([`GATE_SWITCH`]), since a tab's new renderer gets the tab's old `extra_info`.
//! Browsers created while blocking is off or any site exception exists get no index.
//! A document with neither ahead-sent scriptlets nor a usable index gets them from the
//! document-start request instead, and they run late, when the answer arrives.

use super::cosmetic::{
    self, MAX_URL_LEN, MSG_CLASSES, MSG_GATE, MSG_REQUEST, MSG_RULES, MSG_SCRIPTLETS,
};
use super::scriptlets::index;
use cef::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

/// Key of the compressed scriptlet index in a tab's `extra_info` (a binary value).
const INDEX_KEY: &str = "shield_scriptlet_index";
/// Key of the gate the index was handed out under (an integer).
const GATE_KEY: &str = "shield_scriptlet_gate";
/// Switch the browser adds to every renderer process's command line: the scriptlet
/// gate when the process was launched.
pub const GATE_SWITCH: &str = "shield-scriptlet-gate";

/// Most frames remembered by [`STARTED`]; beyond it the record is cleared, which only
/// costs rules added twice to a frame.
const MAX_STARTED: usize = 256;

/// Most scriptlet scripts a renderer keeps (one per browser and site); beyond it they
/// are cleared, which only costs the next document a late start.
const MAX_SCRIPTLET_SITES: usize = 32;

/// What a frame's document got at document start.
struct Started {
    /// The site (host) of the document; rules depend on it, not on the rest of the URL,
    /// which pages change without loading a new document (`history.replaceState`).
    site: String,
    /// Whether filtering applies there; when it does not (blocking off, the site allowed,
    /// no engine yet) the frame is not scanned for classes and ids.
    active: bool,
}

/// A scriptlet index's compressed bytes and the gate it was handed out under.
type KeptIndex = (Rc<[u8]>, u32);

thread_local! {
    /// Renderer: frames (by identifier) whose current document received its
    /// document-start rules.
    static STARTED: RefCell<HashMap<String, Started>> = RefCell::new(HashMap::new());
    /// Renderer: the scriptlet script for the next documents of a site in a browser, as
    /// the browser last sent it (empty: none applies).
    static SCRIPTLETS: RefCell<HashMap<(i32, String), String>> = RefCell::new(HashMap::new());
    /// Renderer: frames (by identifier) whose current document's scriptlets are settled
    /// (run, or known to be none), with that document's site.
    static SCRIPTLETS_RAN: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// Renderer: the scriptlet index each browser was created with, and its gate.
    /// Browsers with the same index share one copy of its compressed bytes.
    static INDEXES: RefCell<HashMap<i32, KeptIndex>> = RefCell::new(HashMap::new());
    /// Renderer: the newest scriptlet gate the browser has sent (see [`known_gate`]).
    static SENT_GATE: Cell<u32> = const { Cell::new(0) };
}

/// Renderer: the gate on this process's command line ([`GATE_SWITCH`]); 0 without one.
fn launch_gate() -> u32 {
    static LAUNCH: OnceLock<u32> = OnceLock::new();
    *LAUNCH.get_or_init(|| {
        command_line_get_global()
            .map(|c| {
                CefString::from(&c.switch_value(Some(&CefString::from(GATE_SWITCH)))).to_string()
            })
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    })
}

/// Renderer: the newest scriptlet gate this process knows of: from its command line,
/// a [`MSG_GATE`] message, or an index a browser was created with.
fn known_gate() -> u32 {
    launch_gate().max(SENT_GATE.with(Cell::get))
}

fn note_gate(gate: u32) {
    SENT_GATE.with(|g| g.set(g.get().max(gate)));
}

/// Renderer: keeps the scriptlet index `browser` was created with, if its `extra_info`
/// holds one. Only for browsers of web content (the caller checks).
pub fn keep_index(browser: &Browser, extra_info: &DictionaryValue) {
    let Some(binary) = extra_info.binary(Some(&CefString::from(INDEX_KEY))) else {
        return;
    };
    let gate = extra_info.int(Some(&CefString::from(GATE_KEY)));
    let size = binary.size();
    let Ok(gate) = u32::try_from(gate) else {
        return eprintln!("warning: a scriptlet index came with the gate {gate}; not used");
    };
    if size == 0 || size > index::MAX_COMPRESSED {
        return eprintln!("warning: a scriptlet index of {size} bytes is not used");
    }
    let mut bytes = vec![0; size];
    if binary.data(Some(&mut bytes), 0) != size {
        return eprintln!("warning: cannot read the scriptlet index; it is not used");
    }
    note_gate(gate);
    INDEXES.with(|indexes| {
        let mut indexes = indexes.borrow_mut();
        let shared = indexes
            .values()
            .find(|(kept, _)| **kept == *bytes)
            .map(|(kept, _)| kept.clone())
            .unwrap_or_else(|| bytes.into());
        indexes.insert(browser.identifier(), (shared, gate));
    });
}

/// Renderer: forgets the index of a browser that is gone from this process.
pub fn forget_index(browser: &Browser) {
    INDEXES.with(|i| i.borrow_mut().remove(&browser.identifier()));
}

/// Renderer: the scriptlets for a document at `url` from the index `browser` was created
/// with, if it has one under the newest gate; `None` otherwise.
fn index_script(browser: &Browser, url: &str) -> Option<String> {
    let (bytes, gate) = INDEXES.with(|i| i.borrow().get(&browser.identifier()).cloned())?;
    if gate != known_gate() {
        return None;
    }
    match index::decode(&bytes) {
        Ok(engine) => Some(index::script(&engine, url)),
        Err(e) => {
            eprintln!("warning: {e}; scriptlets run late");
            None
        }
    }
}

/// Renderer: asks the browser for the rules of `frame`, whose script context was just
/// created, and for its scriptlets if they were not sent ahead (`scriptlets_settled`).
pub fn request_rules(frame: &Frame, scriptlets_settled: bool) {
    let url = CefString::from(&frame.url()).to_string();
    if cosmetic::applies_to(&url) && url.len() <= MAX_URL_LEN {
        send(frame, ProcessId::BROWSER, MSG_REQUEST, |args| {
            args.set_string(0, Some(&CefString::from(url.as_str())));
            args.set_bool(1, i32::from(!scriptlets_settled));
        });
    }
}

/// Renderer: runs the scriptlets the browser sent ahead for the site of `frame`'s new
/// document in `browser`, or else those the browser's scriptlet index gives, in
/// `context` (the document's main world, just created, before any page script). Returns
/// whether they were settled: run, known to be none, or not applicable (not a web page);
/// `false` when nothing was sent ahead and no index may be used, and the document-start
/// request then asks for them.
pub fn run_scriptlets(browser: &Browser, frame: &Frame, context: &V8Context) -> bool {
    let id = CefString::from(&frame.identifier()).to_string();
    SCRIPTLETS_RAN.with(|r| r.borrow_mut().remove(&id));
    let url = CefString::from(&frame.url()).to_string();
    if !cosmetic::applies_to(&url) || url.len() > MAX_URL_LEN {
        return true;
    }
    let Some(site) = super::site(&url) else {
        return true;
    };
    let script = SCRIPTLETS.with(|s| {
        s.borrow()
            .get(&(browser.identifier(), site.clone()))
            .cloned()
    });
    // What the browser sent ahead was computed with this tab's top-level page and the
    // user's choices for it; the index, which knows neither, only stands in for it.
    let Some(script) = script.or_else(|| index_script(browser, &url)) else {
        return false;
    };
    if !script.is_empty() && context.enter() == 1 {
        // Each scriptlet catches its own errors; a page can make one fail, never reach
        // its functions, which are all local to the script.
        eval(context, &script);
        context.exit();
    }
    mark_scriptlets_ran(&id, site);
    true
}

fn mark_scriptlets_ran(id: &str, site: String) {
    SCRIPTLETS_RAN.with(|r| {
        let mut ran = r.borrow_mut();
        if ran.len() >= MAX_STARTED {
            ran.clear();
        }
        ran.insert(id.to_string(), site);
    });
}

fn keep_scriptlets(browser: i32, site: String, script: String) {
    SCRIPTLETS.with(|s| {
        let mut scripts = s.borrow_mut();
        if scripts.len() >= MAX_SCRIPTLET_SITES {
            scripts.clear();
        }
        scripts.insert((browser, site), script);
    });
}

/// Renderer: sends the classes and ids of `frame`, which has finished loading, so the
/// browser can answer with the generic rules keyed by them (and with the document-start
/// rules, if those have not arrived yet).
pub fn report_classes(frame: &Frame) {
    let url = CefString::from(&frame.url()).to_string();
    if !cosmetic::applies_to(&url) || url.len() > MAX_URL_LEN {
        return;
    }
    let started = started(frame, &url);
    if started == Some(false) {
        return;
    }
    let (classes, ids) = in_context(frame, |context| {
        let value = eval(context, cosmetic::COLLECT_SCRIPT)?;
        Some((strings_at(&value, 0), strings_at(&value, 1)))
    })
    .flatten()
    .unwrap_or_default();
    // The answer that carries late scriptlets can be lost like the rules' (see the
    // module docs): a document whose scriptlets are not settled asks again.
    let id = CefString::from(&frame.identifier()).to_string();
    let scriptlets_settled = super::site(&url)
        .is_some_and(|site| SCRIPTLETS_RAN.with(|r| r.borrow().get(&id) == Some(&site)));
    if started.is_some() && scriptlets_settled && classes.is_empty() && ids.is_empty() {
        return;
    }
    send(frame, ProcessId::BROWSER, MSG_CLASSES, |args| {
        args.set_string(0, Some(&CefString::from(url.as_str())));
        args.set_list(1, string_list(&classes).as_mut());
        args.set_list(2, string_list(&ids).as_mut());
        args.set_bool(3, i32::from(started.is_none()));
        args.set_bool(4, i32::from(!scriptlets_settled));
    });
}

/// Renderer: keeps the scriptlets of a [`MSG_SCRIPTLETS`] message, and adds the rules of
/// a [`MSG_RULES`] message to its frame. Returns whether the message was one of ours.
pub fn on_renderer_message(
    browser: Option<&Browser>,
    frame: Option<&Frame>,
    message: &ProcessMessage,
) -> bool {
    let name = CefString::from(&message.name()).to_string();
    if name == MSG_GATE {
        if let Some(args) = message.argument_list()
            && let Ok(gate) = u32::try_from(args.int(0))
        {
            note_gate(gate);
        }
        return true;
    }
    if name == MSG_SCRIPTLETS {
        if let (Some(browser), Some(args)) = (browser, message.argument_list()) {
            let url = CefString::from(&args.string(0)).to_string();
            if let Some(site) = super::site(&url) {
                let script = CefString::from(&args.string(1)).to_string();
                keep_scriptlets(browser.identifier(), site, script);
            }
        }
        return true;
    }
    if name != MSG_RULES {
        return false;
    }
    let (Some(frame), Some(args)) = (frame, message.argument_list()) else {
        return true;
    };
    let url = CefString::from(&args.string(0)).to_string();
    // A late answer must not reach a document of another site the frame has navigated
    // to since. Within a site, rules do not depend on the path.
    let Some(site) = super::site(&url) else {
        return true;
    };
    if super::site(&CefString::from(&frame.url()).to_string()).as_deref() != Some(site.as_str()) {
        return true;
    }
    let mut rules = String::new();
    // Document-start rules can come twice (at document start and, if that answer had
    // not arrived by load end, with the class rules); they are added once.
    if args.bool(1) == 1 && started(frame, &url).is_none() {
        rules.push_str(&CefString::from(&args.string(2)).to_string());
        mark_started(frame, site.clone(), args.bool(4) == 1);
    }
    // Scriptlets the document-start request asked for: kept for the site's next
    // documents, and run now (late) unless this document already settled its own.
    if args.size() > 5 {
        let script = CefString::from(&args.string(5)).to_string();
        let id = CefString::from(&frame.identifier()).to_string();
        let settled = SCRIPTLETS_RAN.with(|r| r.borrow().get(&id) == Some(&site));
        if let Some(browser) = browser {
            keep_scriptlets(browser.identifier(), site.clone(), script.clone());
        }
        if !settled {
            if !script.is_empty() {
                in_context(frame, |context| eval(context, &script));
            }
            mark_scriptlets_ran(&id, site.clone());
        }
    }
    let class_rules = CefString::from(&args.string(3)).to_string();
    if !class_rules.is_empty() {
        if !rules.is_empty() {
            rules.push('\n');
        }
        rules.push_str(&class_rules);
    }
    if rules.is_empty() {
        return true;
    }
    in_context(frame, |context| {
        // The page may have replaced the functions the script uses; then its own
        // elements stay visible, and nothing else is affected.
        let inject = eval(context, cosmetic::INJECT_SCRIPT)?;
        let text = v8_value_create_string(Some(&CefString::from(rules.as_str())));
        inject.execute_function(None, Some(&[text]))
    });
    true
}

/// Whether filtering is active in the frame's document, if its document-start rules
/// arrived; `None` if they have not.
fn started(frame: &Frame, url: &str) -> Option<bool> {
    let id = CefString::from(&frame.identifier()).to_string();
    let site = super::site(url)?;
    STARTED.with(|s| {
        s.borrow()
            .get(&id)
            .filter(|started| started.site == site)
            .map(|started| started.active)
    })
}

fn mark_started(frame: &Frame, site: String, active: bool) {
    let id = CefString::from(&frame.identifier()).to_string();
    STARTED.with(|s| {
        let mut started = s.borrow_mut();
        if started.len() >= MAX_STARTED {
            started.clear();
        }
        started.insert(id, Started { site, active });
    });
}

/// Browser: answers a renderer's request for rules ([`MSG_REQUEST`], [`MSG_CLASSES`]).
/// Returns whether the message was one of ours. Runs on the UI thread; a lookup takes
/// microseconds (hash lookups in the compiled engine). `plugins` says which plugins'
/// lists and style sheets apply to the browser.
pub fn on_browser_message(
    browser: &Browser,
    frame: &Frame,
    message: &ProcessMessage,
    plugins: super::plugin_lists::Reach,
) -> bool {
    let name = CefString::from(&message.name()).to_string();
    if name != MSG_REQUEST && name != MSG_CLASSES {
        return false;
    }
    let Some(args) = message.argument_list() else {
        return true;
    };
    // The renderer names its document: the browser's record of the frame may still show
    // the previous one when the new document's context is created. Filter lists are
    // public, so naming another address only gets a renderer rules it could read anyway.
    let url = CefString::from(&args.string(0)).to_string();
    if url.len() > MAX_URL_LEN || !cosmetic::applies_to(&url) {
        return true;
    }
    // Per-site exceptions follow the tab's top-level page; for the main frame that is the
    // document asking.
    let top = if frame.is_main() == 1 {
        url.clone()
    } else {
        browser
            .main_frame()
            .map(|f| CefString::from(&f.url()).to_string())
            .unwrap_or_default()
    };
    let with_start = name == MSG_REQUEST || args.bool(3) == 1;
    // Unlike rule texts, scriptlets go only to the site the browser itself shows in the
    // frame, so a renderer cannot ask for another site's (and learn whether the user
    // allowed that site). Where the browser's record is still the previous document's,
    // they are left out, and the load-end message asks again.
    let asked =
        (name == MSG_REQUEST && args.bool(1) == 1) || (name == MSG_CLASSES && args.bool(4) == 1);
    let with_scriptlets = asked
        && super::site(&url).is_some_and(|site| {
            super::site(&CefString::from(&frame.url()).to_string()).as_deref()
                == Some(site.as_str())
        });
    let start_rules = if with_start {
        super::cosmetic_rules(&url, &top, plugins)
    } else {
        Vec::new()
    };
    let class_rules = if name == MSG_CLASSES {
        let classes = cosmetic::tokens(strings_in(args.list(1)));
        let ids = cosmetic::tokens(strings_in(args.list(2)));
        super::class_id_rules(&url, &top, &classes, &ids, plugins)
    } else {
        Vec::new()
    };
    // Shown in the site card (`shield::page_record`), once per frame that gets them.
    super::record_cosmetic(browser.identifier(), start_rules.len() + class_rules.len());
    // Plugins' style sheets ride with the document-start rules (they are not the
    // shield's, so they are not counted above).
    let mut start_text = start_rules.join("\n");
    if with_start {
        let styles = super::plugin_lists::style_rules(&url, &top, frame.is_main() == 1, plugins);
        if !styles.is_empty() {
            if !start_text.is_empty() {
                start_text.push('\n');
            }
            start_text.push_str(&styles.join("\n"));
        }
    }
    // An empty answer to a document-start request is still sent: it tells the renderer
    // not to ask again at load end, and whether to scan the frame at all.
    if with_start || asked || !class_rules.is_empty() {
        send(frame, ProcessId::RENDERER, MSG_RULES, |args| {
            args.set_string(0, Some(&CefString::from(url.as_str())));
            args.set_bool(1, i32::from(with_start));
            args.set_string(2, Some(&CefString::from(start_text.as_str())));
            args.set_string(3, Some(&CefString::from(class_rules.join("\n").as_str())));
            args.set_bool(4, i32::from(super::filtering_active(&url, &top, plugins)));
            if with_scriptlets {
                args.set_string(
                    5,
                    Some(&CefString::from(
                        super::scriptlet_script(&url, &top).as_str(),
                    )),
                );
            }
        });
    }
    true
}

/// Browser: a frame of a tab is about to navigate to `url` (`OnBeforeBrowse`, redirects
/// included). Sends the scriptlets for `url` ahead to the frame if its renderer is the
/// one that will show the new document and may know `url`: its document (or, for a
/// blank subframe, its parent's) is of the same site. A document in a renderer of its
/// own gets its scriptlets late, from the document-start request (see the module docs).
pub fn before_browse(browser: &Browser, frame: &Frame, url: &str) {
    // A frame showing another site's page is in that site's renderer: it must not learn
    // where the frame goes (a redirect's target included), and does not need the
    // scripts. A blank document lives in the renderer of the frame that made it, which
    // for a subframe is its parent; a blank main frame may be a page's pop-up.
    let current = CefString::from(&frame.url()).to_string();
    let host_page = if super::site(&current).is_some() {
        Some(current)
    } else if frame.is_main() != 1 {
        frame
            .parent()
            .map(|p| CefString::from(&p.url()).to_string())
            .filter(|u| super::site(u).is_some())
    } else {
        None
    };
    if host_page.is_some_and(|page| super::same_site(&page, url)) {
        push_scriptlets(browser, frame, url);
    }
}

/// Browser: sends `frame` the scriptlets for a document at `url` in it (empty when none
/// applies, which also replaces what its renderer kept from before).
fn push_scriptlets(browser: &Browser, frame: &Frame, url: &str) {
    if url.len() > MAX_URL_LEN || !cosmetic::applies_to(url) {
        return;
    }
    // Per-site exceptions follow the tab's top-level page: for the main frame that is
    // the page being navigated to.
    let top = if frame.is_main() == 1 {
        url.to_string()
    } else {
        browser
            .main_frame()
            .map(|f| CefString::from(&f.url()).to_string())
            .unwrap_or_default()
    };
    let script = super::scriptlet_script(url, &top);
    send(frame, ProcessId::RENDERER, MSG_SCRIPTLETS, |args| {
        args.set_string(0, Some(&CefString::from(url)));
        args.set_string(1, Some(&CefString::from(script.as_str())));
    });
}

/// Browser: the `extra_info` of a new tab or pop-up browser: the scriptlet index and its
/// gate, or `None` when no index may be handed out (see `shield::scriptlet_index`).
pub fn extra_info() -> Option<DictionaryValue> {
    let (bytes, gate) = super::scriptlet_index()?;
    // The gate travels as a CEF integer; past its range no index is handed out.
    let gate = i32::try_from(gate).ok()?;
    let Some(dictionary) = dictionary_value_create() else {
        eprintln!("error: cannot create the scriptlet index's dictionary");
        return None;
    };
    let Some(mut binary) = binary_value_create(Some(&bytes)) else {
        eprintln!("error: cannot copy the scriptlet index");
        return None;
    };
    let stored = dictionary.set_binary(Some(&CefString::from(INDEX_KEY)), Some(&mut binary)) == 1
        && dictionary.set_int(Some(&CefString::from(GATE_KEY)), gate) == 1;
    if !stored {
        eprintln!("error: cannot store the scriptlet index in a new tab's extra_info");
        return None;
    }
    Some(dictionary)
}

/// Browser: adds the current scriptlet gate to a new renderer process's command line.
pub fn add_gate_switch(command_line: &CommandLine) {
    command_line.append_switch_with_value(
        Some(&CefString::from(GATE_SWITCH)),
        Some(&CefString::from(
            super::scriptlet_gate().to_string().as_str(),
        )),
    );
}

/// Browser: sends `gate` to every frame of `browsers`, so each of their renderers stops
/// using an index of an older gate.
pub fn send_gate(browsers: &[Browser], gate: u32) {
    let Ok(gate) = i32::try_from(gate) else {
        return;
    };
    for browser in browsers {
        let mut ids = CefStringList::new();
        browser.frame_identifiers(Some(&mut ids));
        for id in ids {
            if let Some(frame) = browser.frame_by_identifier(Some(&CefString::from(id.as_str()))) {
                send(&frame, ProcessId::RENDERER, MSG_GATE, |args| {
                    args.set_int(0, gate);
                });
            }
        }
    }
}

fn send(frame: &Frame, target: ProcessId, name: &str, fill: impl FnOnce(&ListValue)) {
    let Some(mut message) = process_message_create(Some(&CefString::from(name))) else {
        eprintln!("error: cannot create the {name} message");
        return;
    };
    if let Some(args) = message.argument_list() {
        fill(&args);
    }
    frame.send_process_message(target, Some(&mut message));
}

/// Runs `f` inside the frame's script context.
fn in_context<R>(frame: &Frame, f: impl FnOnce(&V8Context) -> R) -> Option<R> {
    let context = frame.v8_context()?;
    if context.enter() != 1 {
        return None;
    }
    let result = f(&context);
    context.exit();
    Some(result)
}

fn eval(context: &V8Context, code: &str) -> Option<V8Value> {
    let mut value = None;
    let mut exception = None;
    let ok = context.eval(
        Some(&CefString::from(code)),
        None,
        0,
        Some(&mut value),
        Some(&mut exception),
    );
    value.filter(|_| ok == 1)
}

/// The strings in the array at `index` of the array `value`, bounded like the browser
/// bounds them. Anything else (the page may have changed what the script returns) is
/// skipped.
fn strings_at(value: &V8Value, index: i32) -> Vec<String> {
    let Some(array) = (value.is_array() == 1)
        .then(|| value.value_byindex(index))
        .flatten()
        .filter(|a| a.is_array() == 1)
    else {
        return Vec::new();
    };
    let len = array.array_length().clamp(0, cosmetic::MAX_TOKENS as i32);
    (0..len)
        .filter_map(|i| array.value_byindex(i))
        .filter(|v| v.is_string() == 1)
        .map(|v| CefString::from(&v.string_value()).to_string())
        .collect()
}

fn string_list(values: &[String]) -> Option<ListValue> {
    let list = list_value_create()?;
    for (i, value) in values.iter().enumerate() {
        list.set_string(i, Some(&CefString::from(value.as_str())));
    }
    Some(list)
}

fn strings_in(list: Option<ListValue>) -> Vec<String> {
    let Some(list) = list else {
        return Vec::new();
    };
    (0..list.size().min(cosmetic::MAX_TOKENS))
        .map(|i| CefString::from(&list.string(i)).to_string())
        .collect()
}
