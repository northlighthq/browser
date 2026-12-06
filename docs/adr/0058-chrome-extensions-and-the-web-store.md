# 0058. Chrome extensions: no runtime, no compatibility layer yet, and a store that cannot install

Status: Proposed
Date: 2026-12-06

Supersedes 0024 (`docs/adr/0024-no-chrome-extension-runtime.md`).

Security-sensitive: changes what web pages of the Chrome Web Store can reach in
Chromium's extension system. Needs review by both maintainers before it is accepted or
merged, and references `docs/security/threat-model.md`.

## Context

The product owner reported that the browser lets the user, or seems to let the user,
install extensions from the Chrome Web Store, and asked for Chrome extension support if it
is viable, with a clear warning of low compatibility and low security. ADR 0024 had
proposed no runtime at all.

### What the store does in this browser (CEF 158, checked 2026-12-06)

Checked by driving a debug build on Xvfb with a throwaway profile against the real store
(`https://chromewebstore.google.com/detail/ublock-origin-lite/ddkjiahejlhfcafbddmgiahcphecmpfh`):

- The user agent names Chromium, not Google Chrome, so the store shows "Switch to Chrome
  to install extensions and themes".
- But Chromium gives the store's pages its private store bindings even with
  `--disable-extensions`: `window.chrome` holds `webstorePrivate`, `management` and
  `runtime`, from the document's first script on. `webstorePrivate.getExtensionStatus`
  answers `installable`, so the store enables "Add to Chrome".
- "Add to Chrome" opens Chromium's own extension install dialog over the window ("Add
  "uBlock Origin Lite"? It can: Read and change all your data on all websites"), although
  Alloy style shows no Chrome interface otherwise.
- Accepting it makes Chromium download the extension's package
  (`clients2.googleusercontent.com/crx/blobs/...`) into `<profile>/Webstore Downloads/`
  and then refuse it (`Extension error: Installation is not enabled` in Chromium's log).
  The package is deleted, nothing is installed, no error reaches the user, and the store
  shows a spinner forever.
- Only that origin gets the bindings: `--apps-gallery-url` does not move them, and pages
  of the old `https://chrome.google.com/webstore` get none.
- Without `chrome.webstorePrivate` and `chrome.management` (removed by a DevTools script
  at document start in the experiment) the store shows "Add to Chrome" as unavailable; no
  dialog can be opened.
- CEF reports a new script context (`CefRenderProcessHandler::OnContextCreated`) before
  Chromium adds `window.chrome` at all, so the bindings cannot be deleted there. A
  `window.chrome` defined there with both properties fixed to `undefined`
  (non-writable, non-configurable) keeps Chromium from adding them: it logs
  "Failed to create API on Chrome object." and adds no further store binding; the page
  keeps `chrome.loadTimes`, `chrome.csi` and `chrome.app`.

### A native extension runtime

- CEF removed its own extension API (CEF 158's headers have no `cef_extension.h` and no
  `LoadExtension`; the `cef` crate has no extension types). CEF's announcement of the
  Chrome bootstrap (cef-announce, 2024-05-03,
  <https://groups.google.com/g/cef-announce/c/s1WaovAopFo>): "The Alloy extension API is
  not supported" and "The Chrome extension API is supported with Chrome style
  browsers/windows only."
- Every view of this browser is Alloy style, and CEF allows one Chrome-style browser view
  per window (CLAUDE.md), so Chrome's extension system cannot serve the browser's tabs.
  Whether parts of it (content scripts) would run in Alloy views with the extension
  system on is UNVERIFIED and outside what CEF supports.
- Extensions on cost one blank tab two more processes and 58.6 MB more PSS
  (`results/fixed-blank-2026-11-29` against `results/fixed-blank-noext-2026-11-29`).

### A compatibility layer

The alternative is to convert an extension into a plugin at install time and run its
service worker in the JavaScript plugin host (`plugin-host-js`) with a `chrome.*` shim.
To judge it, the public packages of 20 popular extensions were read (manifests and a
scan of their scripts, never executed): uBlock Origin Lite, Dark Reader, Bitwarden,
SponsorBlock, Return YouTube Dislike, I don't care about cookies, Tampermonkey,
Grammarly, Google Translate, Honey, Privacy Badger, Video Speed Controller, 1Password,
Wappalyzer, ColorZilla, React Developer Tools, LastPass, Adblock Plus, AdBlock, Momentum.
All 20 are Manifest V3 packages (CRX3) with a service worker.

- 19 of 20 have an HTML action popup and 14 an HTML options page. Plugins draw
  component trees; HTML surfaces (`ui.html`, ADR 0032) are designed but not built.
- 19 of 20 put scripts into other sites' pages: 15 declare content scripts, 4 inject
  them at run time through `scripting` or `userScripts` (uBlock Origin Lite,
  Tampermonkey, I don't care about cookies, ColorZilla); 7 need the page's main world
  (Dark Reader, SponsorBlock, Video Speed Controller, Grammarly, 1Password, Adblock Plus,
  AdBlock). Content scripts are ADR 0035 tier 3, proposed and not built; it offers
  isolated worlds only, and scripts declared in the package only.
- 5 ship declarative network rule sets. ADR 0035 tier 2 (not built) refuses
  regular-expression substitution, redirects to extension files and response headers: of
  uBlock Origin Lite's 70,802 rules, 3,912 redirect (2,910 by transform, 1,002 to its own
  files) and 132 change response headers; Privacy Badger's 20 Google redirects are
  regular-expression substitutions.
- The service workers (with the scripts they import) need what the JavaScript host
  does not have (`docs/plugins/host-api.md`: "nothing of the web or of Node is"): 16 of
  20 use `fetch` or `XMLHttpRequest`, 10 IndexedDB, 9 `crypto.subtle`, 5 WebAssembly, 2
  WebSocket; 10 contain `eval` or `new Function`, which the host refuses; timers are at
  least 1 s (60 s while no widget is shown), at most 16; 8 workers are larger than
  1 MiB.
- Others need what plugins never get: cookies (5), `webRequest` observation (10),
  offscreen documents (9), `identity`, `nativeMessaging`, `management`, `privacy`,
  DevTools panels, the new tab page.

Counted against the platform as it is today, none of the 20 would do its job. Counted
against the platform with ADR 0035's three tiers, a main-world grant, HTML surfaces for
popups and options, and a shim for storage, messaging, tabs, i18n, `fetch` over
`net_fetch`, URL and text encoding: Return YouTube Dislike and Video Speed Controller
would probably work, Dark Reader with its cross-site style sheet fetches degraded,
SponsorBlock with a `crypto.subtle.digest` shim, I don't care about cookies only with
rules and styles registered at run time, and uBlock Origin Lite's network blocking minus its
redirect and header rules (an estimate from the manifests, not a test). Several of those
duplicate the browser's own features: the shield blocks with uBlock Origin's and
EasyList's lists and scriptlets, SponsorBlock is built in, and passwords are the
browser's. The password managers, shopping and writing assistants, Tampermonkey and the
request-observing blockers would not work at all.

## Decision

1. **No Chrome extension runtime.** `--disable-extensions` stays and `guard` keeps
   refusing `--load-extension`, as ADR 0024 decided.
2. **No compatibility layer now.** Its foundations (content scripts, declarative rules,
   HTML surfaces for popups and options) do not exist, and once they do it would run a
   handful of popular extensions, degraded. It is reconsidered when ADR 0035 tier 3 and
   HTML surfaces are implemented (see Consequences). Authors port extensions with
   `docs/plugins/porting-chrome-extensions.md`.
3. **The store cannot reach Chromium's installer.** When a web page's main world is
   created, before Chromium's bindings and any page script, the renderer runs a short
   script that, if the document's origin (`self.origin`) is the store's, defines
   `window.chrome` with `webstorePrivate` and `management` fixed to `undefined`
   (`security::web_store`). Deciding by the document's origin rather than the frame's
   address covers `about:blank` frames the store adds (checked end to end) and windows
   it opens, which inherit its origin; other pages are left unchanged. A script that fails is reported on stderr.
4. **The store's pages say so.** Each load of a page of `https://chromewebstore.google.com`
   queues a browser message next to the page (topic "Chrome extensions", placed under
   the address bar like other messages about the page): Chrome extensions cannot be
   installed, the install buttons are turned off, the browser runs plugins instead
   (Settings, Plugins), and authors can port with the porting guide. The queue keeps
   one such message while it waits.

## Consequences

- The store no longer pretends: "Add to Chrome" is shown as unavailable, Chromium's
  install dialog cannot appear, and no package is downloaded. Verified against a fixture
  served at the store's address (`--host-resolver-rules` in the end-to-end test, which
  gets the real bindings) and by hand against the real store.
- A compromised renderer of the store's site still has the bindings; Chromium's refusal
  to install (`--disable-extensions`) is then what remains, as before.
- Each load of a store page logs Chromium's "Failed to create API on Chrome object."
  (expected, like the `UnitExists` line of the systemd scope).
- If a Chromium update gives the store other bindings, renames these, or adds them
  differently (for example by replacing `window.chrome`), the button comes back; the
  end-to-end check fails in that case because the fixture records what the page got.
- A compatibility layer stays possible. Its trust model is decided when it is built;
  the constraints known now: an imported extension is not signed by a publisher the
  browser knows, so it would be pinned to its store id and its CRX3 publisher proof
  (verified as hostile input), updated only by an explicit action of the user, shown with
  every permission on the install card with hold-to-confirm, and run under the same
  capabilities and placement rules as any plugin.
- Revisit the compatibility layer when content scripts (ADR 0035 tier 3) and HTML
  surfaces (ADR 0032) are implemented, or if users ask for specific extensions that
  those would make work; revisit the native runtime only if CEF supports Chrome
  extensions in Alloy-style browsers.
