//! The renderer side of saved logins: noticing login forms and filling them.
//!
//! CEF offers no isolated world, so the script runs in the page's own JavaScript world.
//! What keeps the page away from it:
//! - It is installed when the document's script context is created, before any page
//!   script runs, and takes every built-in it uses then (getters and setters of
//!   `HTMLInputElement`, `addEventListener`, `querySelectorAll`, ...): a page that later
//!   replaces them changes nothing for it. Its listeners are registered first, on the
//!   window, in the capture phase.
//! - The native function it reports through and the fill function it returns are kept
//!   in closures and in this module, never on any object the page can reach.
//! - It only reports what the page's own fields hold, which the page could read anyway,
//!   and the browser process judges every report against the frame's committed URL
//!   (`capture`). It fills only when the browser sends [`MSG_FILL`], which happens only
//!   after the user picked a login in the browser's own dropdown; never on load.
//!
//! What it cannot see: logins without a `<form>` submit, Enter or click (a script that
//! posts the fields on its own), and sign-in pages that ask for the user name and the
//! password on separate pages.

use super::capture::{MSG_BLUR, MSG_FILL, MSG_FOCUS, MSG_SUBMIT};
use super::origin::Origin;
use cef::*;
use std::cell::RefCell;
use std::collections::HashMap;
use vault::Zeroizing;

/// Most frames whose fill function is kept; beyond it the oldest record is cleared,
/// which only means those frames are not filled.
const MAX_FRAMES: usize = 256;

thread_local! {
    /// Renderer: the fill function of each frame's current document, by frame id.
    static FILLERS: RefCell<HashMap<String, V8Value>> = RefCell::new(HashMap::new());
}

/// Installs the login script in a new document; returns the fill function. See the
/// module documentation for why every built-in is taken at the start.
const INSTALL_SCRIPT: &str = r#"(function (native) {
  "use strict";
  const W = window, D = document, O = Object, FP = Function.prototype;
  const call = FP.call.bind(FP.call);
  const desc = O.getOwnPropertyDescriptor;
  const none = () => O.create(null);
  const IE = HTMLInputElement.prototype, BE = HTMLButtonElement.prototype;
  const value = desc(IE, "value"), typeOf = desc(IE, "type").get, formOf = desc(IE, "form").get;
  const autocomplete = desc(IE, "autocomplete").get, disabled = desc(IE, "disabled").get;
  const buttonType = desc(BE, "type").get, buttonForm = desc(BE, "form").get;
  const formAction = desc(HTMLFormElement.prototype, "action").get;
  const qsa = Element.prototype.querySelectorAll, dqsa = Document.prototype.querySelectorAll;
  const closest = Element.prototype.closest, rectOf = Element.prototype.getBoundingClientRect;
  const listen = EventTarget.prototype.addEventListener, dispatch = EventTarget.prototype.dispatchEvent;
  const active = desc(Document.prototype, "activeElement").get, hasFocus = Document.prototype.hasFocus;
  const length = desc(NodeList.prototype, "length").get, item = NodeList.prototype.item;
  const position = Node.prototype.compareDocumentPosition;
  const targetOf = desc(Event.prototype, "target").get;
  // `isTrusted` is unforgeable: an own property of every event that pages cannot replace.
  const trusted = (e) => e.isTrusted === true;
  const keyOf = desc(KeyboardEvent.prototype, "key").get;
  const left = desc(DOMRectReadOnly.prototype, "left").get, top = desc(DOMRectReadOnly.prototype, "top").get;
  const width = desc(DOMRectReadOnly.prototype, "width").get, height = desc(DOMRectReadOnly.prototype, "height").get;
  const includes = String.prototype.includes, lower = String.prototype.toLowerCase;
  const ratio = (desc(W, "devicePixelRatio") || none()).get;
  const frameElementOf = (desc(W, "frameElement") || none()).get;
  const parentOf = (desc(W, "parent") || none()).get;
  const InputEvent_ = W.InputEvent, Event_ = W.Event;
  const location = W.location;
  const origin = () => location.origin;
  const isInput = (el) => { try { call(typeOf, el); return true; } catch (e) { return false; } };
  const isButton = (el) => { try { call(buttonType, el); return true; } catch (e) { return false; } };
  const textLike = none(); textLike.text = 1; textLike.email = 1; textLike.tel = 1;
  const has = (text, part) => call(includes, call(lower, text || ""), part);
  const fields = (scope) => {
    const nodes = scope === D ? call(dqsa, D, "input") : call(qsa, scope, "input");
    const found = none(); found.passwords = none(); found.np = 0; found.users = none(); found.nu = 0;
    const n = call(length, nodes);
    for (let i = 0; i < n && i < 500; i++) {
      const el = call(item, nodes, i);
      if (call(disabled, el)) continue;
      const kind = call(typeOf, el);
      if (kind === "password") found.passwords[found.np++] = el;
      else if (textLike[kind] === 1) found.users[found.nu++] = el;
    }
    return found;
  };
  const scopeOf = (el) => call(formOf, el) || D;
  // Where the form sends its fields, resolved; without a form, this document.
  const actionOf = (scope) => (scope === D ? location.href : call(formAction, scope));
  const isNew = (el) => has(call(autocomplete, el), "new-password");
  const userField = (found) => {
    if (found.np === 0) return null;
    const first = found.passwords[0];
    let last = null;
    for (let i = 0; i < found.nu; i++) {
      const el = found.users[i];
      if ((call(position, el, first) & 4) === 0) continue;
      const hint = call(autocomplete, el);
      if (has(hint, "username") || has(hint, "email")) return el;
      last = el;
    }
    return last;
  };
  const kindOf = (el) => {
    const found = fields(scopeOf(el));
    if (found.np === 0) return 0;
    if (call(typeOf, el) === "password") {
      if (isNew(el) || found.np >= 2) return 3;
      return 2;
    }
    return userField(found) === el ? 1 : 0;
  };
  const report = (scope) => {
    const found = fields(scope);
    if (found.np === 0) return;
    let password = "";
    if (found.np === 1) password = call(value.get, found.passwords[0]);
    else {
      for (let i = 0; i < found.np && !password; i++) {
        if (isNew(found.passwords[i])) password = call(value.get, found.passwords[i]);
      }
      if (!password) password = call(value.get, found.passwords[found.np >= 3 ? 1 : 0]);
    }
    if (!password) return;
    const user = userField(found);
    native("submit", origin(), user ? call(value.get, user) : "", password, actionOf(scope));
  };
  const box = (el) => {
    const r = call(rectOf, el);
    let x = call(left, r), y = call(top, r);
    let w = W;
    for (let depth = 0; depth < 16; depth++) {
      let frame;
      try { frame = frameElementOf ? call(frameElementOf, w) : null; } catch (e) { return null; }
      if (!frame) break;
      const f = call(rectOf, frame);
      x += call(left, f); y += call(top, f);
      w = call(parentOf, w);
    }
    const dpr = ratio ? call(ratio, W) : 1;
    return [x * dpr, y * dpr, call(width, r) * dpr, call(height, r) * dpr, dpr];
  };
  let shown = false;
  // `left`: the document itself lost the focus (to the browser's own dropdown, another
  // view or window), rather than the field to another element of the page. The browser
  // may keep the dropdown then (a press on it, for its click); `kept` remembers that the
  // next press in the document must close it.
  let kept = false;
  const hide = (left) => { if (shown) { shown = false; kept = left; native("blur", origin(), left ? 1 : 0); } };
  call(listen, W, "submit", (e) => {
    if (!trusted(e)) return;
    const form = call(targetOf, e);
    if (form) report(form);
  }, true);
  call(listen, W, "keydown", (e) => {
    if (!trusted(e) || call(keyOf, e) !== "Enter") return;
    const el = call(targetOf, e);
    if (isInput(el) && call(typeOf, el) === "password") report(scopeOf(el));
  }, true);
  call(listen, W, "click", (e) => {
    if (!trusted(e)) return;
    const el = call(targetOf, e);
    let button = null;
    try { button = el ? call(closest, el, "button,input[type=submit]") : null; } catch (err) { return; }
    if (!button) return;
    if (isButton(button)) {
      if (call(buttonType, button) !== "submit") return;
      report(call(buttonForm, button) || D);
    } else if (isInput(button)) {
      report(scopeOf(button));
    }
  }, true);
  // The field that had the focus when the document lost it (to a card or menu of the
  // browser, another window, a frame): when the document gets the focus back, that field
  // gets a focusin without the user choosing it, which opens no dropdown. A press in the
  // document is the user choosing again.
  let away = null;
  call(listen, W, "pointerdown", (e) => {
    if (!trusted(e)) return;
    away = null;
    if (kept) { kept = false; native("blur", origin(), 0); }
  }, true);
  call(listen, W, "focusin", (e) => {
    if (!trusted(e)) return;
    const el = call(targetOf, e);
    const returning = el === away;
    away = null;
    if (returning || !isInput(el)) return;
    const kind = kindOf(el);
    if (kind === 0) { hide(false); return; }
    const b = box(el);
    if (!b) return;
    shown = true;
    kept = false;
    native("focus", origin(), kind, b[0], b[1], b[2], b[3], b[4], actionOf(scopeOf(el)));
  }, true);
  call(listen, W, "focusout", (e) => {
    const left = trusted(e) && !call(hasFocus, D);
    if (left) away = call(targetOf, e);
    hide(left);
  }, true);
  call(listen, W, "scroll", () => hide(false), true);
  call(listen, W, "pagehide", () => hide(false), true);
  return function (username, password, passwordOnly) {
    const el = call(active, D);
    if (!isInput(el)) return 0;
    const found = fields(scopeOf(el));
    if (found.np === 0) return 0;
    const init = none(); init.bubbles = true;
    const put = (field, text) => {
      call(value.set, field, text);
      call(dispatch, field, new InputEvent_("input", init));
      call(dispatch, field, new Event_("change", init));
    };
    let filled = 0;
    if (passwordOnly) {
      for (let i = found.np >= 3 ? 1 : 0; i < found.np; i++) { put(found.passwords[i], password); filled++; }
    } else {
      const user = userField(found);
      if (user && username) { put(user, username); filled++; }
      put(found.passwords[0], password); filled++;
    }
    return filled;
  };
})"#;

/// Renderer: installs the login script in the new document of `frame`, if it is a web
/// page. Runs inside `on_context_created`, before the page's own scripts.
pub fn install(frame: &Frame, context: &V8Context) {
    let url = CefString::from(&frame.url()).to_string();
    // Only documents that could hold a saved login; the browser checks again.
    if Origin::from_url(&url).is_err() {
        forget(frame);
        return;
    }
    if context.enter() != 1 {
        return;
    }
    let filler = (|| {
        let mut handler = LoginHandler::new();
        let native =
            v8_value_create_function(Some(&CefString::from("report")), Some(&mut handler))?;
        let mut value = None;
        let mut exception = None;
        let ok = context.eval(
            Some(&CefString::from(INSTALL_SCRIPT)),
            None,
            0,
            Some(&mut value),
            Some(&mut exception),
        );
        let install = value.filter(|_| ok == 1)?;
        install.execute_function(None, Some(&[Some(native)]))
    })();
    context.exit();
    let id = CefString::from(&frame.identifier()).to_string();
    FILLERS.with(|fillers| {
        let mut fillers = fillers.borrow_mut();
        match filler.filter(|f| f.is_function() == 1) {
            Some(filler) => {
                if fillers.len() >= MAX_FRAMES {
                    fillers.clear();
                }
                fillers.insert(id, filler);
            }
            None => {
                fillers.remove(&id);
            }
        }
    });
}

/// Renderer: drops the fill function of a document that goes away.
pub fn forget(frame: &Frame) {
    let id = CefString::from(&frame.identifier()).to_string();
    FILLERS.with(|fillers| {
        fillers.borrow_mut().remove(&id);
    });
}

fn string_arg(args: &[Option<V8Value>], index: usize) -> Option<String> {
    args.get(index)?
        .as_ref()
        .filter(|v| v.is_string() == 1)
        .map(|v| CefString::from(&v.string_value()).to_string())
}

fn number_arg(args: &[Option<V8Value>], index: usize) -> Option<f64> {
    let value = args.get(index)?.as_ref()?;
    if value.is_double() == 1 || value.is_int() == 1 {
        Some(value.double_value())
    } else {
        None
    }
}

/// Longest text a report carries; the browser applies the exact bounds.
const MAX_REPORT_TEXT: usize = 16 * 1024;

wrap_v8_handler! {
    struct LoginHandler {}

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> i32 {
            let Some(args) = arguments else { return 1 };
            let Some(frame) = v8_context_get_current_context().and_then(|c| c.frame()) else {
                return 1;
            };
            let Some(what) = string_arg(args, 0) else { return 1 };
            let Some(origin) = string_arg(args, 1).filter(|o| o.len() <= MAX_REPORT_TEXT) else {
                return 1;
            };
            match what.as_str() {
                "submit" => {
                    let username = string_arg(args, 2).unwrap_or_default();
                    let password = Zeroizing::new(string_arg(args, 3).unwrap_or_default());
                    let action = string_arg(args, 4).unwrap_or_default();
                    if username.len() > MAX_REPORT_TEXT
                        || password.len() > MAX_REPORT_TEXT
                        || password.is_empty()
                        || action.len() > MAX_REPORT_TEXT
                    {
                        return 1;
                    }
                    send(&frame, MSG_SUBMIT, |list| {
                        list.set_string(0, Some(&CefString::from(origin.as_str())));
                        list.set_string(1, Some(&CefString::from(username.as_str())));
                        list.set_string(2, Some(&CefString::from(password.as_str())));
                        list.set_string(3, Some(&CefString::from(action.as_str())));
                    });
                }
                "focus" => {
                    let kind = number_arg(args, 2).unwrap_or(0.0) as i32;
                    let numbers: Vec<f64> = (3..8).filter_map(|i| number_arg(args, i)).collect();
                    let action = string_arg(args, 8).unwrap_or_default();
                    if numbers.len() != 5 || action.len() > MAX_REPORT_TEXT {
                        return 1;
                    }
                    send(&frame, MSG_FOCUS, |list| {
                        list.set_string(0, Some(&CefString::from(origin.as_str())));
                        list.set_int(1, kind);
                        for (i, n) in numbers.iter().enumerate() {
                            list.set_double(2 + i, *n);
                        }
                        list.set_string(7, Some(&CefString::from(action.as_str())));
                    });
                }
                "blur" => {
                    let left = number_arg(args, 2) == Some(1.0);
                    send(&frame, MSG_BLUR, |list| {
                        list.set_string(0, Some(&CefString::from(origin.as_str())));
                        list.set_bool(1, i32::from(left));
                    });
                }
                _ => {}
            }
            1
        }
    }
}

fn send(frame: &Frame, name: &str, fill: impl FnOnce(&ListValue)) {
    let Some(mut message) = process_message_create(Some(&CefString::from(name))) else {
        eprintln!("error: cannot create the {name} message");
        return;
    };
    if let Some(args) = message.argument_list() {
        fill(&args);
    }
    frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
}

/// Renderer: fills the focused login form of `frame` from a [`MSG_FILL`] message, if the
/// frame still shows the origin the browser checked. Returns whether the message was
/// one of ours.
pub fn on_renderer_message(frame: Option<&Frame>, message: &ProcessMessage) -> bool {
    if CefString::from(&message.name()).to_string() != MSG_FILL {
        return false;
    }
    let (Some(frame), Some(args)) = (frame, message.argument_list()) else {
        return true;
    };
    let expected = Origin::from_url(&CefString::from(&args.string(0)).to_string()).ok();
    let current = Origin::from_url(&CefString::from(&frame.url()).to_string()).ok();
    if expected.is_none() || expected != current {
        return true;
    }
    let username = Zeroizing::new(CefString::from(&args.string(1)).to_string());
    let password = Zeroizing::new(CefString::from(&args.string(2)).to_string());
    let password_only = args.bool(3) == 1;
    let id = CefString::from(&frame.identifier()).to_string();
    let Some(filler) = FILLERS.with(|f| f.borrow().get(&id).cloned()) else {
        return true;
    };
    let Some(context) = frame.v8_context() else {
        return true;
    };
    if context.enter() != 1 {
        return true;
    }
    let arguments = [
        v8_value_create_string(Some(&CefString::from(username.as_str()))),
        v8_value_create_string(Some(&CefString::from(password.as_str()))),
        v8_value_create_bool(i32::from(password_only)),
    ];
    let _ = filler.execute_function(None, Some(&arguments));
    context.exit();
    true
}
