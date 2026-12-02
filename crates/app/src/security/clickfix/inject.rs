//! The renderer side of the clipboard guard: noticing text a page puts on the clipboard.
//!
//! CEF 158 has no handler, preference or DevTools event for a page writing the clipboard:
//! the write travels from the renderer to the browser's clipboard host inside Chromium,
//! which CEF does not expose. The only place to see it is the page's own JavaScript world,
//! so this script, installed when a document's script context is created and before any
//! page script runs (like the login script), wraps the four ways a page writes text:
//! `navigator.clipboard.writeText`, `navigator.clipboard.write` with a `text/plain` item,
//! `DataTransfer.setData` in a `copy` or `cut` event, and `document.execCommand("copy")`
//! or `"cut"`, whose text is the selection.
//!
//! What this cannot do:
//! - Keep a page that knows about it from writing unseen: a frame whose document has no
//!   script context of ours yet, or a compromised renderer, can call the original
//!   functions. The guard is aimed at the mass-produced pages that copy a command after
//!   a fake check, not at a page written against this browser.
//! - Hide itself: the wrapped functions are not native code (`toString` shows it), which
//!   tells a page this browser apart.
//!
//! The text goes to the browser process, which judges it (`clickfix::judge`); the
//! renderer decides nothing. The page could read the text anyway: it wrote it.

use cef::*;

/// Renderer to browser: a page put text on the clipboard. Arguments: how (string: one of
/// [`WAYS`]) and the text (string, at most [`MAX_TEXT`] bytes of it).
pub const MSG_WRITE: &str = "clipboard.write";

/// How a page can put text on the clipboard, as the script names it.
pub const WAYS: [&str; 4] = ["write_text", "write", "set_data", "exec_copy"];

/// Longest text reported; a command that hides behind padding is longer than the Run
/// box, not than this.
pub const MAX_TEXT: usize = 16 * 1024;

/// Wraps the clipboard writers of the new document (see the module documentation).
/// Every built-in it uses is taken before the page can replace it. Text is reported
/// after it was written, so that the browser's removal comes after the write: when the
/// promise of `writeText` or `write` is fulfilled, after `execCommand` returned, and for
/// `setData` (written when the `copy` event ends) in the next task. The text is
/// converted to a string once and that string is what is written, so a page's
/// `toString` cannot show the browser other text than the clipboard gets.
const INSTALL_SCRIPT: &str = r#"(function (native) {
  "use strict";
  const W = window, O = Object, FP = Function.prototype;
  const call = FP.call.bind(FP.call), apply = FP.call.bind(FP.apply);
  const desc = O.getOwnPropertyDescriptor, define = O.defineProperty;
  const slice = String.prototype.slice, lower = String.prototype.toLowerCase;
  const toStr = String, max = __MAX__, later = W.setTimeout;
  const then = Promise.prototype.then;
  const none = O.create(null);
  const report = (how, text) => {
    if (typeof text !== "string" || text === "") return;
    try { native(how, call(slice, text, 0, max)); } catch (e) { /* the browser judges; nothing to tell the page */ }
  };
  // `around(self, args)` runs before the original and returns what runs after it with
  // the original's result, or nothing.
  const wrap = (proto, name, around) => {
    const original = proto && proto[name];
    if (typeof original !== "function") return;
    const d = desc(proto, name) || none;
    const wrapped = { [name](...args) {
      let after = null;
      try { after = around(this, args); } catch (e) { /* never break the page */ }
      const result = apply(original, this, args);
      if (typeof after === "function") { try { after(result); } catch (e) { /* never break the page */ } }
      return result;
    } }[name];
    define(proto, name, { value: wrapped, writable: d.writable !== false, enumerable: d.enumerable === true, configurable: true });
  };
  const fulfilled = (promise, run) => { try { call(then, promise, run); } catch (e) { /* not a promise */ } };
  // `navigator.clipboard` exists only in secure contexts, and Chromium adds such
  // interfaces only after the context is created (and after `on_context_created`'s
  // microtasks ran). They are wrapped by the first task after this one, and at the
  // latest by the first trusted press or key: a page may write the clipboard only within
  // a user gesture, and these listeners, registered first, run before the page's.
  let clipboardWrapped = false;
  const wrapClipboard = () => {
    const C = W.Clipboard && W.Clipboard.prototype;
    if (clipboardWrapped || !C) return;
    clipboardWrapped = true;
    wrap(C, "writeText", (self, args) => {
      const text = toStr(args[0]);
      args[0] = text;
      return (result) => fulfilled(result, () => report("write_text", text));
    });
    const CI = W.ClipboardItem && W.ClipboardItem.prototype;
    const typesOf = CI && (desc(CI, "types") || none).get, getType = CI && CI.getType;
    const blobText = W.Blob && W.Blob.prototype.text;
    const isArray = Array.isArray;
    wrap(C, "write", (self, args) => {
      const items = args[0];
      if (!isArray(items) || !typesOf || !getType || !blobText) return null;
      return (result) => fulfilled(result, () => {
        for (let i = 0; i < items.length && i < 8; i++) {
          const item = items[i];
          const types = call(typesOf, item);
          let plain = false;
          for (let j = 0; j < types.length; j++) if (types[j] === "text/plain") plain = true;
          if (!plain) continue;
          fulfilled(call(getType, item, "text/plain"), (blob) => fulfilled(call(blobText, blob), (text) => report("write", text)));
        }
      });
    });
  };
  wrapClipboard();
  const listen = W.EventTarget.prototype.addEventListener;
  for (const kind of ["pointerdown", "mousedown", "keydown", "touchstart"]) {
    call(listen, W, kind, wrapClipboard, true);
  }
  call(later, W, wrapClipboard, 0);
  const DT = W.DataTransfer && W.DataTransfer.prototype;
  wrap(DT, "setData", (self, args) => {
    const format = call(lower, toStr(args[0]));
    if (format !== "text/plain" && format !== "text") return null;
    const text = toStr(args[1]);
    args[1] = text;
    return () => call(later, W, () => report("set_data", text), 0);
  });
  const D = W.Document && W.Document.prototype;
  const selectionOf = W.getSelection, selectionText = W.Selection && W.Selection.prototype.toString;
  const activeOf = D && (desc(D, "activeElement") || none).get;
  const fieldParts = (proto) => proto && [(desc(proto, "value") || none).get, (desc(proto, "selectionStart") || none).get, (desc(proto, "selectionEnd") || none).get];
  const area = fieldParts(W.HTMLTextAreaElement && W.HTMLTextAreaElement.prototype);
  const input = fieldParts(W.HTMLInputElement && W.HTMLInputElement.prototype);
  // A text field's selection is not the document's: read it from the focused field.
  const fieldSelection = (el, parts) => {
    if (!parts || !parts[0]) return null;
    try {
      const value = call(parts[0], el), start = call(parts[1], el), end = call(parts[2], el);
      return typeof start === "number" && typeof end === "number" ? call(slice, value, start, end) : null;
    } catch (e) { return null; }
  };
  // The selection is read before the command runs: `cut` removes it.
  wrap(D, "execCommand", (self, args) => {
    const command = call(lower, toStr(args[0]));
    if (command !== "copy" && command !== "cut") return null;
    const el = activeOf ? call(activeOf, self) : null;
    let text = el ? (fieldSelection(el, area) ?? fieldSelection(el, input)) : null;
    if (text === null && selectionOf && selectionText) {
      const selection = call(selectionOf, W);
      text = selection ? call(selectionText, selection) : "";
    }
    return (result) => { if (result === true) report("exec_copy", text); };
  });
})"#;

/// Renderer: installs the clipboard guard in a new document of a tab. Runs inside
/// `on_context_created`, before the page's own scripts, for every document of a tab:
/// an `about:blank` frame too, whose functions would otherwise be unwrapped.
pub fn install(context: &V8Context) {
    if context.enter() != 1 {
        return;
    }
    let script = INSTALL_SCRIPT.replace("__MAX__", &MAX_TEXT.to_string());
    let installed = (|| {
        let mut handler = ClipboardHandler::new();
        let native =
            v8_value_create_function(Some(&CefString::from("report")), Some(&mut handler))?;
        let mut value = None;
        let mut exception = None;
        let ok = context.eval(
            Some(&CefString::from(script.as_str())),
            None,
            0,
            Some(&mut value),
            Some(&mut exception),
        );
        let install = value.filter(|_| ok == 1)?;
        install.execute_function(None, Some(&[Some(native)]))
    })();
    context.exit();
    if installed.is_none() {
        eprintln!("warning: the clipboard guard could not be installed in a page");
    }
}

fn string_arg(args: &[Option<V8Value>], index: usize) -> Option<String> {
    args.get(index)?
        .as_ref()
        .filter(|v| v.is_string() == 1)
        .map(|v| CefString::from(&v.string_value()).to_string())
}

/// `text` cut to at most [`MAX_TEXT`] bytes, on a character boundary.
pub fn bounded(text: &str) -> &str {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

wrap_v8_handler! {
    struct ClipboardHandler {}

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
            let (Some(how), Some(text)) = (string_arg(args, 0), string_arg(args, 1)) else {
                return 1;
            };
            if !WAYS.contains(&how.as_str()) || text.is_empty() {
                return 1;
            }
            let Some(mut message) = process_message_create(Some(&CefString::from(MSG_WRITE))) else {
                eprintln!("error: cannot create the {MSG_WRITE} message");
                return 1;
            };
            if let Some(list) = message.argument_list() {
                list.set_string(0, Some(&CefString::from(how.as_str())));
                // The script cuts the text; a page that calls the native function
                // directly gets it cut here.
                list.set_string(1, Some(&CefString::from(bounded(&text))));
            }
            frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_text_is_cut_on_a_character_boundary() {
        assert_eq!(bounded("short"), "short");
        let long = "é".repeat(MAX_TEXT);
        let cut = bounded(&long);
        assert_eq!(cut.len(), MAX_TEXT);
        let odd = format!("a{}", "é".repeat(MAX_TEXT));
        assert_eq!(bounded(&odd).len(), MAX_TEXT - 1);
    }
}
