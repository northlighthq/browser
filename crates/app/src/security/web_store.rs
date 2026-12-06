//! The Chrome Web Store in a browser that runs no Chrome extensions (ADR 0059).
//!
//! The browser turns Chromium's extension system off (`--disable-extensions`,
//! `system::tuning`), yet Chromium 158 still gives the store's pages the private
//! bindings it installs extensions through, `chrome.webstorePrivate` and
//! `chrome.management`, from the first script of the document on. With them the store
//! offers "Add to Chrome", which opens Chromium's own install dialog over the window
//! and, once accepted, downloads the extension's package before Chromium refuses it
//! ("Installation is not enabled"); the page then waits forever. Nothing is installed,
//! but the browser looks as if it installs Chrome extensions.
//!
//! So when a document's main world is created, before Chromium adds its bindings and
//! before any page script runs, the browser gives the store's documents a
//! `window.chrome` whose `webstorePrivate` and `management` are fixed to `undefined`
//! (non-writable, non-configurable). Chromium then fails to add those two bindings (it
//! logs "Failed to create API on Chrome object." and adds none after the first it could
//! not), the store shows its button as unavailable and cannot open the dialog, and the
//! browser tells the user on the store's pages that extensions are not supported. The
//! same script then keeps the store's install buttons disabled itself and says why on
//! hover ([`BUTTON_GUARD`]), whatever the store's own scripts make of the missing
//! bindings.
//! Deleting the bindings is not possible at that point: CEF reports the new context
//! before Chromium adds `window.chrome` at all.
//!
//! The script runs in every web page's main world and decides by the document's origin
//! (`self.origin`), not by the frame's address, so that an `about:blank` frame or window
//! the store opens, which inherits the store's origin and its bindings, is covered too.
//! Other pages are left as they are: no `window.chrome` is added to them.
//!
//! What this cannot do: a compromised renderer of the store's site can still call
//! Chromium's installer; Chromium's own refusal to install (`--disable-extensions`) is
//! then what stops an install.

use cef::*;

/// The origin Chromium gives the store's bindings to (checked in CEF 158: the old
/// `https://chrome.google.com/webstore` pages get none).
pub const STORE_ORIGIN: &str = "https://chromewebstore.google.com";

/// The properties of `window.chrome` fixed to `undefined` on the store's documents,
/// each the store's way into Chromium's extension installer.
pub const INSTALL_BINDINGS: [&str; 2] = [
    // `beginInstallWithManifest3` opens Chromium's install dialog and, when accepted,
    // downloads the package; `getExtensionStatus` answers "installable".
    "webstorePrivate",
    // Lists, enables and uninstalls extensions; the store uses it to show the state of
    // what is installed.
    "management",
];

/// What the notice says on the store's pages.
pub const NOTICE: &str = "Chrome extensions cannot be installed in this browser, so the Chrome Web Store's install buttons are turned off. The browser runs plugins instead (Settings, Plugins); extension authors can port theirs with the porting guide, docs/plugins/porting-chrome-extensions.md.";

/// What the store's install buttons say on hover and to assistive technology.
pub const BUTTON_TOOLTIP: &str = "Chrome extensions aren't supported in this browser";

/// Keeps the store's install buttons off and explains why, whatever the store's own
/// scripts decide about them. Without the bindings the store already shows "Add to
/// Chrome" disabled (checked 2026-12-06), but that is the store's choice and can
/// change; this guard does not depend on it, and the bindings, not the guard, are what
/// keeps Chromium's installer out of reach.
///
/// It runs in the same evaluation as the bindings' removal, before any page script, so
/// its capture listeners on `window` come before every listener the store registers,
/// its functions live in a closure the page's global scope cannot reach, and the
/// built-ins that decide and stop events are taken before any page script could
/// replace them (marking a button uses the page's DOM methods as they are). A button counts as an install button when its text mentions
/// "Chrome" (the store translates the rest: "Add to Chrome", "Añadir a Chrome",
/// "Chrome に追加") and it has no `aria-label`: the store's "Install Chrome" banner
/// button, which only links to Chrome's download page and stays as it is, carries the
/// banner's text as its `aria-label`. Such a button is disabled, gets the tooltip and an
/// accessible description, takes the pointer (Material buttons turn `pointer-events`
/// off when disabled, which would hide the tooltip), and pointer, click and Enter or
/// Space events aimed at it stop at `window`. A `MutationObserver` on the document
/// (whose root element does not exist yet at this point) marks buttons as they appear
/// and again whenever the store changes them; it writes only what differs, so its own
/// changes end the round.
const BUTTON_GUARD: &str = r#"(function (tooltip) {
  "use strict";
  const doc = document;
  // What decides and stops events is taken now, before any page script can replace it.
  const { apply } = Reflect;
  const Button = HTMLButtonElement;
  const hasAttribute = Element.prototype.hasAttribute;
  const text = Object.getOwnPropertyDescriptor(Node.prototype, "textContent").get;
  const includes = String.prototype.includes;
  const path = Event.prototype.composedPath;
  const stopImmediate = Event.prototype.stopImmediatePropagation;
  const preventDefault = Event.prototype.preventDefault;
  const later = queueMicrotask;
  const listen = EventTarget.prototype.addEventListener;
  const isInstall = (node) => node instanceof Button
    && !apply(hasAttribute, node, ["aria-label"])
    && apply(includes, String(apply(text, node, [])), ["Chrome"]);
  const mark = (button) => {
    if (!button.disabled) button.disabled = true;
    if (button.getAttribute("aria-disabled") !== "true") button.setAttribute("aria-disabled", "true");
    if (button.title !== tooltip) button.title = tooltip;
    if (button.getAttribute("aria-description") !== tooltip) button.setAttribute("aria-description", tooltip);
    for (const [name, value] of [["pointer-events", "auto"], ["cursor", "not-allowed"]]) {
      if (button.style.getPropertyValue(name) !== value || button.style.getPropertyPriority(name) !== "important") {
        button.style.setProperty(name, value, "important");
      }
    }
  };
  let pending = false;
  const scan = () => {
    pending = false;
    for (const button of doc.getElementsByTagName("button")) {
      if (isInstall(button)) mark(button);
    }
  };
  new MutationObserver(() => {
    if (!pending) {
      pending = true;
      later(scan);
    }
  }).observe(doc, {
    childList: true,
    subtree: true,
    characterData: true,
    attributes: true,
    attributeFilter: ["disabled", "aria-label", "aria-disabled", "aria-description", "title", "style"],
  });
  const stop = (event) => {
    if (event.type.startsWith("key") && event.key !== "Enter" && event.key !== " ") return;
    if (apply(path, event, []).some(isInstall)) {
      apply(stopImmediate, event, []);
      apply(preventDefault, event, []);
    }
  };
  for (const type of ["click", "auxclick", "dblclick", "pointerdown", "pointerup", "mousedown", "mouseup", "touchstart", "touchend", "keydown", "keyup"]) {
    apply(listen, self, [type, stop, true]);
  }
})"#;

/// Whether `url` is a page of the store: its origin is exactly [`STORE_ORIGIN`]. Scheme
/// and host compare without case; another port, user information or a longer host
/// (`chromewebstore.google.com.example`) is another origin.
pub fn is_store(url: &str) -> bool {
    let Some(prefix) = url.get(..STORE_ORIGIN.len()) else {
        return false;
    };
    prefix.eq_ignore_ascii_case(STORE_ORIGIN)
        && url[STORE_ORIGIN.len()..]
            .chars()
            .next()
            .is_none_or(|c| matches!(c, '/' | '?' | '#'))
}

/// The script that keeps [`INSTALL_BINDINGS`] from the store's documents (see the module
/// documentation) and then installs [`BUTTON_GUARD`]. It answers `"store"` where it did
/// both, `"unguarded"` where the guard failed after the bindings were fixed, and
/// `"other"` on other origins.
fn block_script() -> String {
    let names = INSTALL_BINDINGS
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    // A JSON string is a valid JavaScript string literal.
    let tooltip = serde_json::Value::from(BUTTON_TOOLTIP).to_string();
    format!(
        r#"(function () {{
  "use strict";
  if (self.origin !== "{STORE_ORIGIN}") return "other";
  const O = Object;
  const own = O.getOwnPropertyDescriptor(self, "chrome");
  let chrome = own && typeof own.value === "object" && own.value !== null ? own.value : null;
  if (chrome === null) {{
    chrome = {{}};
    O.defineProperty(self, "chrome", {{ value: chrome, writable: true, enumerable: true, configurable: true }});
  }}
  for (const name of [{names}]) {{
    O.defineProperty(chrome, name, {{ value: undefined, writable: false, enumerable: false, configurable: false }});
  }}
  try {{
    ({BUTTON_GUARD})({tooltip});
  }} catch (_) {{
    return "unguarded";
  }}
  return "store";
}})()"#
    )
}

/// Keeps [`INSTALL_BINDINGS`] from `context` if it is a document of the store's origin.
/// `context` is a web page's main world as it is created, before Chromium's bindings
/// and the page's scripts. Prints a warning if the script could not run; the store's
/// document then gets the bindings, and Chromium's own refusal to install is what
/// remains.
pub fn block_install_bindings(context: &V8Context) {
    if context.enter() != 1 {
        eprintln!(
            "warning: could not enter a page's script context to keep the Chrome Web Store from Chromium's installer"
        );
        return;
    }
    let mut value = None;
    let mut exception = None;
    let ok = context.eval(
        Some(&CefString::from(block_script().as_str())),
        None,
        0,
        Some(&mut value),
        Some(&mut exception),
    );
    let answer = value
        .filter(|v| ok == 1 && v.is_string() == 1)
        .map(|v| CefString::from(&v.string_value()).to_string());
    context.exit();
    match answer.as_deref() {
        Some("store" | "other") => {}
        Some("unguarded") => eprintln!(
            "warning: the Chrome Web Store's install buttons got no tooltip or click guard on a page; its install bindings were kept out"
        ),
        _ => eprintln!(
            "warning: could not keep a page from the Chrome Web Store's install bindings; if it is the store, its install button stays enabled"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_of_the_store_origin_are_the_store() {
        for url in [
            "https://chromewebstore.google.com",
            "https://chromewebstore.google.com/",
            "https://chromewebstore.google.com/detail/ublock-origin-lite/ddkjiahejlhfcafbddmgiahcphecmpfh",
            "https://chromewebstore.google.com?hl=en",
            "https://chromewebstore.google.com#top",
            "HTTPS://ChromeWebStore.Google.COM/category/extensions",
        ] {
            assert!(is_store(url), "{url}");
        }
    }

    #[test]
    fn other_origins_are_not_the_store() {
        for url in [
            "",
            "https://",
            "https://chromewebstore.google.co",
            "http://chromewebstore.google.com/",
            "https://chromewebstore.google.com.example/",
            "https://chromewebstore.google.com:8443/",
            "https://chromewebstore.google.com@example.org/",
            "https://chromewebstore.google.com./",
            "https://evil-chromewebstore.google.com/",
            "https://www.chromewebstore.google.com/",
            "https://chrome.google.com/webstore/detail/x",
            "https://example.org/?https://chromewebstore.google.com/",
            "about:blank",
            "data:text/html,https://chromewebstore.google.com/",
            "view-source:https://chromewebstore.google.com/",
        ] {
            assert!(!is_store(url), "{url}");
        }
    }

    #[test]
    fn a_multibyte_character_where_the_origin_ends_is_not_the_store() {
        // The cut at the origin's length falls inside the character: no panic, no match.
        assert!(!is_store("https://chromewebstore.google.coé/"));
        assert!(!is_store("https://chromewebstore.google.comé/"));
    }
}
