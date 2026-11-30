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

use super::cosmetic::{self, MAX_URL_LEN, MSG_CLASSES, MSG_REQUEST, MSG_RULES};
use cef::*;
use std::cell::RefCell;
use std::collections::HashMap;

/// Most frames remembered by [`STARTED`]; beyond it the record is cleared, which only
/// costs rules added twice to a frame.
const MAX_STARTED: usize = 256;

/// What a frame's document got at document start.
struct Started {
    /// The site (host) of the document; rules depend on it, not on the rest of the URL,
    /// which pages change without loading a new document (`history.replaceState`).
    site: String,
    /// Whether filtering applies there; when it does not (blocking off, the site allowed,
    /// no engine yet) the frame is not scanned for classes and ids.
    active: bool,
}

thread_local! {
    /// Renderer: frames (by identifier) whose current document received its
    /// document-start rules.
    static STARTED: RefCell<HashMap<String, Started>> = RefCell::new(HashMap::new());
}

/// Renderer: asks the browser for the rules of `frame`, whose script context was just
/// created.
pub fn request_rules(frame: &Frame) {
    let url = CefString::from(&frame.url()).to_string();
    if cosmetic::applies_to(&url) && url.len() <= MAX_URL_LEN {
        send(frame, ProcessId::BROWSER, MSG_REQUEST, |args| {
            args.set_string(0, Some(&CefString::from(url.as_str())));
        });
    }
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
    if started.is_some() && classes.is_empty() && ids.is_empty() {
        return;
    }
    send(frame, ProcessId::BROWSER, MSG_CLASSES, |args| {
        args.set_string(0, Some(&CefString::from(url.as_str())));
        args.set_list(1, string_list(&classes).as_mut());
        args.set_list(2, string_list(&ids).as_mut());
        args.set_bool(3, i32::from(started.is_none()));
    });
}

/// Renderer: adds the rules of a [`MSG_RULES`] message to its frame. Returns whether the
/// message was one of ours.
pub fn on_renderer_message(frame: Option<&Frame>, message: &ProcessMessage) -> bool {
    if CefString::from(&message.name()).to_string() != MSG_RULES {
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
        mark_started(frame, site, args.bool(4) == 1);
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
/// microseconds (hash lookups in the compiled engine).
pub fn on_browser_message(browser: &Browser, frame: &Frame, message: &ProcessMessage) -> bool {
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
    let start_rules = if with_start {
        super::cosmetic_rules(&url, &top)
    } else {
        Vec::new()
    };
    let class_rules = if name == MSG_CLASSES {
        let classes = cosmetic::tokens(strings_in(args.list(1)));
        let ids = cosmetic::tokens(strings_in(args.list(2)));
        super::class_id_rules(&url, &top, &classes, &ids)
    } else {
        Vec::new()
    };
    // Shown in the site card (`shield::page_record`), once per frame that gets them.
    super::record_cosmetic(browser.identifier(), start_rules.len() + class_rules.len());
    // An empty answer to a document-start request is still sent: it tells the renderer
    // not to ask again at load end, and whether to scan the frame at all.
    if with_start || !class_rules.is_empty() {
        send(frame, ProcessId::RENDERER, MSG_RULES, |args| {
            args.set_string(0, Some(&CefString::from(url.as_str())));
            args.set_bool(1, i32::from(with_start));
            args.set_string(2, Some(&CefString::from(start_rules.join("\n").as_str())));
            args.set_string(3, Some(&CefString::from(class_rules.join("\n").as_str())));
            args.set_bool(4, i32::from(super::filtering_active(&url, &top)));
        });
    }
    true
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
