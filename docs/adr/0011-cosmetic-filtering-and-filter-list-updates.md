# 0011. Cosmetic filtering through the render-process handler, and managed filter lists

Status: Proposed; its scriptlet part superseded by 0054, its engine cache by 0083
Date: 2026-11-30

## Context

Ad and tracker blocking used Brave's `adblock` crate (0.13.6, the newest release on
2026-11-30) for network requests only: EasyList and EasyPrivacy were downloaded on first
start, compiled, cached in the profile and refreshed daily. Element hiding (`##` rules),
which removes the empty frames and text ads that network blocking leaves behind, was
missing, and the lists could not be chosen.

Element hiding needs a stylesheet in every frame, early, without weakening the page. The
engine is in the browser process; renderers are sandboxed and have no engine. CEF's Alloy
style has no extension content scripts and no API for user-origin stylesheets
(`WebDocument::InsertStyleSheet`, which Brave uses). The ways considered:

- A `<style>` element added by a script in the page. Blocked by any page whose
  Content-Security-Policy restricts `style-src`, and visible in the DOM.
- DevTools `Page.addScriptToEvaluateOnNewDocument` with a `worldName` (an isolated world)
  plus `Runtime.addBinding`. Truly isolated, but it needs a DevTools session per tab and
  per out-of-process frame (`Target.setAutoAttach`), the Runtime domain enabled to reach
  each context, and it relies on experimental methods that may change with any CEF bump.
- DevTools `CSS.createStyleSheet`. Inserts an inspector `<style>` into the DOM after the
  document exists, per frame, with the DOM and CSS domains enabled; not at document start.
- The render-process handler. `OnContextCreated` runs in the renderer when a frame's
  script context is created, before the page's scripts; the renderer can send the browser
  a process message and evaluate code in the frame as the embedder.

Most cosmetic rules in EasyList are generic rules keyed by one class or id (13,204 of
13,635 generic rules in the 2026-11-29 list, counted with `grep '^##[.#]'`). The engine
returns those only for classes and ids a page actually has (`hidden_class_id_selectors`),
because injecting all of them into every frame would cost memory in every renderer.

## Decision

Cosmetic rules are requested by the renderer and applied as a constructed stylesheet;
filter lists are a fixed catalog the user enables in the settings, stored in the profile
and updated on a worker thread.

Cosmetic filtering (`crates/app/src/security/shield/cosmetic.rs`, `shield/inject.rs`):

- On `OnContextCreated` for an http(s) frame of a tab, the renderer sends the frame's URL
  to the browser (`shield.cosmetic`). The browser answers on the UI thread with rule texts
  from `url_cosmetic_resources`: site-specific rules, generic rules not keyed by a class
  or id, and `:style()` rules that are plain CSS, minus the site's `#@#` exceptions and
  without generic rules on `$generichide` sites. The renderer adds them only if the frame
  still shows a page of that site (host): pages change their URL without a new document
  (`history.replaceState`), and the rules depend on the host only. Each frame is
  filtered by its own site; frames from other sites run in their own renderers and ask
  for themselves.
- On `OnLoadEnd` the renderer evaluates a bounded script that returns the frame's classes
  and ids (at most 4,096 of each, from at most 20,000 elements) and sends them
  (`shield.classes`); the browser answers with the matching generic rules. When the
  document-start answer said filtering is off there (blocking off, site allowed, no
  engine yet), the frame is not scanned. CEF does not
  guarantee delivery of process messages, and an answer sent while a frame's new
  document is being set up was seen to be lost (for an iframe, under load), while on
  fast pages the document-start answer often arrives after load end. So the load-end
  message also asks for the document-start rules when they have not arrived, and the
  renderer adds them only once per document.
- The renderer adds rules by evaluating a function as the embedder (`CefV8Context::Eval`)
  that creates a `CSSStyleSheet`, inserts each rule with `insertRule` and appends the
  sheet to `document.adoptedStyleSheets`. Constructed stylesheets are not subject to the
  page's `style-src`; the end-to-end test checks this under `default-src 'none'`. Nothing
  is stored in the page's global scope (also checked), and the UI bridge stays reserved
  to the UI page: tab browsers handle only these messages.
- Rule texts come from downloaded lists and are untrusted. Selectors are parsed by the
  engine's CSS validation when lists are compiled (the crate's `css-validation` feature,
  which adds Servo's `cssparser` and `selectors`, MPL-2.0); `cosmetic::rule` then drops
  any selector with braces, comments, `;`, backslashes or newlines, and `:style()` blocks
  that could load a resource (`url(`, `image-set(`). The renderer inserts rules one at a
  time, and `insertRule` refuses a text that is not exactly one rule, so a selector can
  never end its rule and start another.
- The browser uses the URL the renderer names, because its own record of the frame can
  still show the previous document when the new context is created. Filter lists are
  public, so a renderer that names another URL learns nothing it could not download.
- Per-site exceptions follow the tab's top-level page and disable network blocking and
  cosmetic rules on that site. They are kept in memory for the session only: a list of
  sites is browsing data, which ADR 0003 keeps off the disk.

Filter lists (`crates/app/src/security/shield/lists.rs`, `shield/mod.rs`):

- The catalog is fixed in the code with HTTPS addresses: EasyList and EasyPrivacy (on by
  default), uBlock filters, and EasyList Germany, Liste FR, EasyList Spanish, EasyList
  Italy and EasyList Dutch (off by default). `settings.json` stores only catalog names;
  a URL is rejected, since other programs can write the profile.
- A worker thread downloads enabled lists that are missing or a day old (checked hourly,
  or on demand from the settings) with a 30-second timeout and a 16 MiB body limit,
  HTTPS only. A list is stored only if it starts with an Adblock Plus header or a `!`
  comment and has at least 100 rules, which refuses captive portals, error pages and
  truncated files. Stored copies are checked the same way when read.
- The engine compiled from the stored copies is cached as `engine.dat` with a manifest
  of the lists and a format number; a different set, format or a corrupt cache leads to a
  rebuild from the stored copies, not a download. The new engine replaces the old one
  atomically (`Arc` swap).
- A failed download keeps the previous copy and is reported in the log and next to the
  list in the settings; without any stored list the settings say nothing is blocked.
- Requests blocked per tab are counted on the IO thread and shown in the address bar,
  with the UI refreshed at most twice per second.

Not implemented, left as follow-ups:

- Classes and ids added after a frame has loaded: Brave watches them with a
  `MutationObserver`. That needs a page-world observer calling back into the renderer,
  throttled; until then such elements are matched only by site-specific and non-class
  generic rules.
- Procedural filters (`:has-text()`, `:upward()`, `:remove()`, `:xpath()`), `$removeparam`
  (`rewritten_url`) and `$csp` (`get_csp_directives`).
- Scriptlets (`##+js(...)`) and redirect resources (`$redirect=`), analysed below.
  Without resources the engine produces no scriptlet code, and `$redirect` rules block
  the request instead of answering it with a surrogate.

Scriptlets run in the page's main world with the page's privileges, on every site a rule
names. Their code comes from uBlock Origin's resource files (JavaScript, GPLv3). Loading
those from the network, as filter lists are, would let whoever controls the resource host
run code in every site the user visits, banking and mail included: a universal cross-site
scripting channel, which contradicts the goal of making theft hard. They also only work if
they run before the page's scripts, which the asynchronous request above cannot guarantee.
A safe design needs: resources shipped with the browser and reviewed (never downloaded;
the GPLv3 license of uBlock Origin's resources is a project decision); arguments from
lists passed only as data, with the engine's templating reviewed for escaping; `trusted-`
scriptlets refused; and the per-site scriptlet selection available synchronously in the
renderer at context creation, for example a compact host index shared with renderers.
Redirect resources need the same shipped resources and a resource handler that serves
them for the blocked request.

## Consequences

- Empty ad frames and text ads matched by EasyList disappear, including on pages with a
  strict Content-Security-Policy and in frames. The cost per frame is one message round
  trip at document start and one at load end, plus a constructed stylesheet with the
  rules that apply; memory and CPU impact are UNVERIFIED (not measured in `results/`).
- Rules arrive after the document starts, so an ad can be visible for the time of the
  round trip; how long that is has not been measured.
- The stylesheet has author origin. A page's own `!important` inline style on an element
  beats it, and a page can see and remove the sheet, as it can detect any cosmetic
  filtering.
- A first start without network still blocks nothing until a list downloads: no list is
  bundled with the browser. Bundling EasyList (GPLv3 or CC BY-SA 3.0) or uBlock filters
  (GPLv3) is a license decision for the maintainers.
- Per-site exceptions end with the session until an encrypted store (`vault`) exists.
- Revisit when a CEF version exposes user-origin stylesheets or isolated worlds to the
  render-process handler, or if measurements show the per-frame cost matters.
