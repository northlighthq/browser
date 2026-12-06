//! The Chrome Web Store in a browser that runs no Chrome extensions (ADR 0058).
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
//! browser tells the user on the store's pages that extensions are not supported.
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

/// The notice to show on a page of the store, given the one shown now: [`NOTICE`] after
/// a notice that is still there (a warning at start must not be lost), and nothing new
/// when it already says it (the store loaded again).
pub fn notice_after(shown: Option<&str>) -> String {
    match shown {
        Some(shown) if shown.contains(NOTICE) => shown.to_string(),
        Some(shown) if !shown.is_empty() => format!("{shown} {NOTICE}"),
        _ => NOTICE.to_string(),
    }
}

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
/// documentation). It answers `"store"` where it fixed them and `"other"` elsewhere.
fn block_script() -> String {
    let names = INSTALL_BINDINGS
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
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
    if !matches!(answer.as_deref(), Some("store" | "other")) {
        eprintln!(
            "warning: could not keep a page from the Chrome Web Store's install bindings; if it is the store, its install button stays enabled"
        );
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
    fn the_notice_follows_one_still_shown_and_is_not_repeated() {
        assert_eq!(notice_after(None), NOTICE);
        assert_eq!(notice_after(Some("")), NOTICE);
        let after_start = notice_after(Some("This libcef lets pages lock the keyboard."));
        assert_eq!(
            after_start,
            format!("This libcef lets pages lock the keyboard. {NOTICE}")
        );
        assert_eq!(notice_after(Some(&after_start)), after_start);
    }

    #[test]
    fn a_multibyte_character_where_the_origin_ends_is_not_the_store() {
        // The cut at the origin's length falls inside the character: no panic, no match.
        assert!(!is_store("https://chromewebstore.google.coé/"));
        assert!(!is_store("https://chromewebstore.google.comé/"));
    }
}
