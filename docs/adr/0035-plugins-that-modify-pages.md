# 0035. Plugins that modify pages

Status: Proposed
Date: 2026-12-02

Security-sensitive: lets plugins change pages, their requests and, through content
scripts, run code in web renderers. Needs review by both maintainers before it is
accepted or merged, and references `docs/plugins/threat-model.md`.

## Context

The plugin design kept plugins out of pages: "Plugins that block, redirect or modify web
requests, or inject scripts or styles into pages (content scripts)" are out of scope
(`docs/plugins/overview.md` section 9), and page access is only what the automation API
and `page.read` offer. The product owner's decision of 2026-12-02 that plugins must be
far more capable than Chrome extensions (ADR 0034) makes page modification necessary:
it is what most extensions do (ADR 0024).

Facts in this repository:

- **Element hiding already exists** for the shield (ADR 0011): the render-process
  handler asks the browser for rules when a frame's script context is created, and
  adds them as a constructed style sheet (`document.adoptedStyleSheets`), which a
  page's `style-src` does not govern. Rule texts are untrusted: selectors are parsed by
  `adblock`'s CSS validation, and `cosmetic::rule` drops braces, comments, `;`,
  backslashes, newlines and anything that loads a resource (`url(`, `image-set(`).
- **Network checks already exist**: `shell/handlers/request.rs` checks every request of
  a tab on the IO thread in `on_before_resource_load`, without touching the shell state
  and without waiting for anything.
- **The login script does not use an isolated world.** `passwords/logins/inject.rs`
  runs in the page's own JavaScript world, installed from `on_context_created`, because
  "CEF offers no isolated world" through its renderer API; it defends itself by taking
  every built-in before page scripts run.
- **DevTools isolated worlds work in CEF 158**: `shell/passwords/site_sealing.rs`
  creates one with `Page.createIsolatedWorld` (`grantUniveralAccess: false`) in a hidden
  browser and runs the site-data codec there with `Runtime.callFunctionOn`, passing data
  only as arguments. ADR 0011 considered `Page.addScriptToEvaluateOnNewDocument` with a
  `worldName` for element hiding and rejected it there: it needs a DevTools session per
  tab and per out-of-process frame (`Target.setAutoAttach`), the Runtime domain to reach
  each context, and experimental parameters.
- ADR 0021 states that "CEF offers no isolated worlds; there is no safe way to run
  plugin script in pages". The first half is true of CEF's renderer API; through
  DevTools, isolated worlds exist (above). This record revises that fact for content
  scripts; ADR 0021 itself is unchanged.
- Agent input through DevTools is trusted input with user activation (ADR 0021);
  events a script dispatches are not (`isTrusted` is false).

Facts from the DevTools protocol definitions
(`https://github.com/ChromeDevTools/devtools-protocol`, `pdl/domains/Page.pdl` and
`pdl/js_protocol.pdl`, checked 2026-12-02):

- `Page.addScriptToEvaluateOnNewDocument` "Evaluates given script in every frame upon
  creation (before loading frame's scripts)". Its `worldName` parameter is experimental:
  "If specified, creates an isolated world with the given name and evaluates given
  script in it"; `runImmediately` (experimental) also runs it in existing contexts.
- `Page.createIsolatedWorld` takes a frame id, a `worldName`, `grantUniveralAccess` and
  a `contentSecurityPolicy` for the world.
- `Runtime.addBinding` with `executionContextName` exposes the binding only "to the
  executionContext with matching name, even for contexts created after the binding is
  added"; without a name or id it is exposed to every context of the target, the main
  world included. `executionContextId` is deprecated. `Runtime.bindingCalled` is
  experimental and reports the payload (one string) and the calling context's id.
- Whether CEF 158 honours `worldName` and `executionContextName` as documented is
  UNVERIFIED; `Page.createIsolatedWorld` is the only one of these exercised here.

Chrome's `declarativeNetRequest`
(`https://developer.chrome.com/docs/extensions/reference/api/declarativeNetRequest`)
offers `block`, `allow`, `allowAllRequests`, `upgradeScheme`, `redirect` (to a URL, an
extension resource, a transform or a regular-expression substitution) and
`modifyHeaders` on request and response headers, needs host permissions for redirects
and header changes, and does not show the extension the requests.

## Decision

Plugins may modify pages in three tiers, each a separate capability with its own site
list. None of them ever applies to the browser's own pages (new tab, settings, error
pages, the warning pages of ADR 0033), to `file:`, `data:`, `blob:`, `view-source:` or
`devtools:` documents, to the UI page and its popups, to the hidden browsers the browser
creates for itself, or to private tabs unless the plugin holds `tabs.private` (ADR
0062). Every tier is off on a site the user put on a
per-plugin "never on this site" list, and the browser's lock card lists every plugin
that modifies the current page, with "Pause on this site".

### Tier 1: styles and element hiding (`page.styles`, Medium, per site)

- The manifest lists sites (exact hosts or `*.` suffixes, as for `automation` scopes)
  and rule files: element-hiding selectors and style rules of the form
  `selector { declarations }`.
- Validated at install like the shield's cosmetic rules (ADR 0011), and more strictly:
  one selector and one declaration block per rule, declarations from an allowlist
  (colours, backgrounds without images, fonts, spacing, sizes, borders, radius,
  `display`, `visibility`, `opacity`, `filter` without `url`), and refused: `content`,
  `url(` and `image-set(` anywhere, `@import`, `@font-face`, selectors that match on
  the `value` attribute (combined with a resource load, they are a known way to read
  field values; loads are refused anyway, and hiding does not need them), and anything
  `cosmetic::rule` drops.
- Applied through the shield's path: the render-process handler asks at context
  creation and the browser answers with the plugin's rules for that frame's site, added
  as a constructed style sheet of their own per plugin. The plugin reads nothing and
  runs no code; its logic is not involved.
- Implementation (first step): the pages are named as Chrome's content scripts name
  them, not by a site list: `contributes.content_scripts` entries (`matches`,
  `exclude_matches`, `css`, `js`, `run_at`, `world`, `all_frames`) whose `css` files
  need `page.styles`. Match patterns (`package::pattern`) are a strict subset of
  Chrome's: schemes `http`, `https` or `*`, a host that is `*`, a DNS name with the
  rules of `net:` hosts or `*.` before one, and a path; no port, user name, IP address,
  local-only name, escape or non-ASCII character. `*.example.org` covers
  `example.org` too, as in Chrome. The install card lists the patterns as written, or
  "all sites" when one has the host `*`. The style sheets are checked line by line
  (`plugins::styles`): plain rules only, a property allowlist (colours, fonts and
  text, spacing, sizes, borders and radius, outlines and shadows, `display`,
  `visibility`, `opacity`, `filter`; not `background` with images, `content`,
  `position`, `z-index`, `transform`, `cursor`, `mask` or `border-image`), a function
  allowlist (colour functions, `calc`, `min`, `max`, `clamp` and `filter`'s own; not
  `url`, `image-set`, `var`, `attr` or `env`), no escape, at-rule or custom property,
  and no selector on the `value` attribute in any spelling. Rules are written again
  from the parsed form, one per line. Two departures from the design above: the
  plugins' rules join the shield's document-start rules in one constructed sheet
  rather than one per plugin, and the page's own scripts can read them (through
  `document.adoptedStyleSheets`), as they can read the shield's; neither gives the
  plugin anything. They follow only their patterns and the grant (allowing ads on a
  site leaves them on), apply to frames other than the top document only with
  `all_frames`, never in pop-up windows nor in private tabs without `tabs.private`
  (ADR 0062), and reach documents that
  start after a grant changes. Like lists and rules, content scripts need a logic
  module in this version. The per-plugin "never on this site" list and the lock
  card's list of plugins that change the page are not built yet.

### Tier 2: declarative network rules (`page.rules` Medium, `page.redirect` High)

- Rule files in the package, validated at install: conditions (host and path patterns
  without regular expressions, resource types, methods, initiator sites, the site
  list) and actions. With `page.rules`: `block`, `upgrade` (to `https`), `allow` (an
  exception to the plugin's own rules only, never to the shield's), a redirect within
  the same site, and request header changes (`remove` any header except those below;
  `set` only `accept-language`, `dnt`, `sec-gpc`, `user-agent` and plugin-named headers
  starting with `x-`). With `page.redirect`, additionally a redirect to a fixed URL on a
  host the plugin holds `net:<host>` for.
- No substitution from the request into the target: no regular-expression
  substitution, no transform that copies the query or path. A redirect that carried the
  page's address to a host of the plugin's choice would hand over browsing data
  without the plugin "seeing" it. A fixed redirect to another host still tells that
  host that the user visited a matching page, which is why it is High.
- Never changed: `cookie`, `set-cookie`, `authorization`, `proxy-authorization`,
  `origin`, `referer` (removal allowed), `host`, `sec-*` except `sec-gpc`, and every
  response header (CEF's request handler can change request headers before the load;
  changing response headers through it is UNVERIFIED, and headers such as
  `content-security-policy`, `x-frame-options`, `strict-transport-security`, CORS and
  `cross-origin-*` protect the user and are never weakened by a plugin).
- Enforced in the browser on the IO thread, in `on_before_resource_load` beside the
  shield: the rules of all enabled plugins are compiled on a worker thread into one
  matcher, swapped in atomically, and checked without any plugin round trip. The shield
  runs first; a plugin's `allow` never lifts a shield block. Navigations to the
  browser's scheme are never redirected.
- The plugin never sees traffic. It may read, with `page.rules`, the number of times
  each of its rules matched in the session, without addresses.
- Implementation (first step): rule files are `contributes.rule_resources` entries
  (`id`, `title`, `file`, `enabled`, as Chrome's `rule_resources`), in a subset of
  Chrome's `declarativeNetRequest` rule shape (`plugins::netrules`): `urlFilter`
  without regular expressions, request and initiator domains, resource types, methods,
  `domainType`; refused whole at the first problem, with Chrome-only fields
  (`regexFilter`, `transform`, `responseHeaders`, tab ids) named. The sites are
  `scopes["page.rules"].sites` (all sites allowed) and `scopes["page.redirect"].sites`
  (never all sites); listing `page.redirect` needs `page.rules`. A redirect to a host the
  plugin holds `net:` for applies across sites only on the redirect sites and with
  `page.redirect` granted, and otherwise only within the request's site. Redirect
  targets are `https` only: a redirect to `http` would take a page off TLS. Each plugin's
  rules are decided as Chrome decides one extension's (highest priority; at equal
  priority allow, block, upgrade, redirect); a block of any plugin wins, and one
  plugin's allow never lifts another's. The user switches each rule file on and off in
  the plugin's settings category; it starts as `enabled` says. Rules are matched in a
  matcher swapped in by the UI thread, without compiling. Match counts are not exposed
  yet.

### Filter lists (`shield.lists`, Medium)

- A plugin may ship filter lists (`contributes.filter_lists`: `id`, `title`, a `.txt`
  file) in Adblock syntax, which the shield's engine compiles. Every list is off until
  the user turns it on in the plugin's settings category, and applies on every site
  (the user chose to turn it on; the list reads nothing and sends nothing).
- A plugin's list may only block requests and hide elements: network rules with the
  request-type, party and `domain=` options, element hiding with plain CSS selectors,
  hosts-file lines, and their exceptions. Scriptlets (`trusted-*` or not), procedural
  and action operators, CSS injection, HTML filtering and the options that rewrite or
  lift protections (`$csp`, `$redirect`, `$removeparam`, `$header`, `$replace`,
  `$permissions`, `$urltransform`, and every option not on the list) are refused, and
  the list with them, naming the line (`plugins::blocking`). It is also compiled
  without any scriptlet permission.
- Each plugin's lists are compiled into an engine of their own on a worker thread
  (`shield::plugin_lists`), so one plugin's exception never lifts another plugin's or
  the shield's block. They apply whether the shield's own blocking is on or off (they
  have their own switches) and follow the shield's per-site exceptions.
- Lists and rules need the plugin to have logic in this version: their switches and
  grants are kept with the plugins the hosts run. Pop-up windows get neither: their
  session is their opener's, which the request handler does not know.

### Tier 3: content scripts (`page.scripts`, Critical)

- **Code**: JavaScript files from the signed package only (`.js` entries), loaded with
  the plugin's logic module and never from the network; `eval`, `new Function` and
  string timers are disabled in the world where the browser can (UNVERIFIED for an
  isolated world's CSP) and refused by `devkit check` in the source.
- **Sites**: always a list. "All sites" is never the default; it is an option the user
  chooses on the grant, and it needs the hold-to-confirm sheet with the sentence "<plugin>
  will be able to read and change everything you see on every site, including what you
  type". A site list widened by an update asks again.
- **Isolation**: each plugin's scripts run in an isolated world of their own, named per
  plugin and session with a random suffix
  (`Page.addScriptToEvaluateOnNewDocument` with `worldName`, before the page's scripts;
  for frames that exist already, `runImmediately`). The page's main world and other
  plugins' worlds share the DOM but not JavaScript objects. A browser-written prologue
  runs first in the world: it checks the frame's origin against the site list (the
  script is registered per target, so it is evaluated in every frame of that target),
  and installs the clipboard wrapping of ADR 0033 in that world too, since a world has
  its own `navigator.clipboard`.
- **Messages**: the world reaches the plugin's logic only through the browser. One
  binding per plugin (`Runtime.addBinding` with `executionContextName` set to the
  plugin's world name, so the main world cannot call it) carries strings of at most
  64 KiB, at most 50 per second per tab. The browser maps the calling context id to
  the tab, frame and committed origin from `Runtime.executionContextCreated`, drops
  messages from a context it cannot map or whose origin left the site list, and
  delivers them to the plugin as `page_message { tab, frame, origin, data }`. The plugin
  answers with `page_post { tab, frame, data }`, which the browser runs as a call of a
  fixed dispatch function in that world (`Runtime.callFunctionOn` with the message as
  argument, never as source text, as `site_sealing.rs` does).
- **DevTools sessions**: the browser attaches a flattened child session
  (`Target.attachToTarget` with `flatten`, ADR 0013) to each tab with an applicable
  content script, and to its out-of-process frames (`Target.setAutoAttach`), and
  detaches it when no plugin's scripts apply. A constant allowlist of methods, with a
  reason per entry, is the only thing those sessions send: `Page.enable`,
  `Page.addScriptToEvaluateOnNewDocument`, `Page.removeScriptToEvaluateOnNewDocument`,
  `Runtime.enable`, `Runtime.addBinding`, `Runtime.removeBinding`,
  `Runtime.callFunctionOn` on the plugin's own world contexts only, and the `Target`
  methods. A test drives every operation through a recording client, as automation's
  does.
- **What a content script can do**: what a page script of that site can do, from its
  own world: read and change the DOM, read field values, make requests the page could
  make (with the site's cookies), dispatch untrusted events. It cannot produce trusted
  input or user activation, call the browser's bindings, reach other plugins' worlds,
  read cookies marked `HttpOnly`, or reach the browser's interface.
- **Indicator**: a browser-drawn mark on the tab row and next to the address field
  while any plugin's script runs in the tab; it opens the list of those plugins with
  "Pause on this site". Not a placement; plugins cannot hide it.
- **Audit**: each tab and site where a plugin's scripts ran is counted per session
  ("ran on 14 pages of mail.example"), and the count is shown on the plugin's page.
- **Tabs**: in private tabs only for plugins holding `tabs.private` (ADR 0062); in a
  protected container (ADR 0025) only when the
  user turns it on for that container and plugin; in agent tabs as in other tabs, with
  the agent's snapshot showing the DOM the scripts changed.
- **Placement**: a plugin that lists `page.scripts` runs in a plugin host of its own,
  like plugins with a Sensitive capability. Its logic receives messages written by
  pages on every site in its list, which makes it the plugin most exposed to hostile
  input; an escape from its instance in the shared host would give every co-resident
  plugin's grants, and an escape from another instance would give its access to those
  sites. The capability catalog marks it so that `host_for` decides from the catalog,
  not from the name.
- Spike in CEF 158 (a throwaway profile on Xvfb, fixture pages on 127.0.0.1 and
  localhost): `Page.addScriptToEvaluateOnNewDocument` with `worldName` and
  `runImmediately` creates the world in the open document; `Runtime.addBinding` with
  `executionContextName` puts the binding in that world only: the main world sees
  neither the world's globals nor the binding, and calling its name there throws,
  while the world does not see the page's globals and both share the DOM.
  `Runtime.bindingCalled` carries the payload and the calling context's id, and comes
  only while `Runtime.enable` is on. An indirect `eval` works in the world under a page
  policy without `'unsafe-eval'`. The world comes back with each new document, same
  site or cross-site, and a cross-site navigation of the tab keeps the session and its
  registrations. An out-of-process frame attached through `Target.setAutoAttach` with
  `waitForDebuggerOnStart` gets its world once its session has `Page.enable`,
  `Runtime.enable` and the registration, then `Runtime.runIfWaitingForDebugger`;
  without `Page.enable` it gets none. `setAutoAttach` accepts a `filter` limited to
  frames. A page that logs an `Error` with a `stack` getter every 100 ms (a known way
  to notice a DevTools client) saw no call of the getter before or after
  `Runtime.enable`; other ways to notice the session are not ruled out (UNVERIFIED). A
  request from the world to another origin failed, most likely by CORS; the world's
  policy against requests stays UNVERIFIED. The session's memory and its effect on the
  back-forward cache were not measured (UNVERIFIED).
- Implementation (first step), deviations and limits: scripts are the `js` files of
  `contributes.content_scripts` entries, scoped by their match patterns as for tier 1
  (`page.scripts` on the card lists them; a pattern with the host `*` makes the install
  card ask with the hold-to-confirm sheet, worded as above). Each `.js` file in a
  package must be the logic module or a content script, never both. The prologue
  (`plugins::scripts`) checks the document's address against the patterns, the
  exclusions and `all_frames` with a fixed matcher that reads the patterns as data and
  agrees with the Rust matcher (a test runs it under Node), then runs each file with an
  indirect `eval` of a JSON string, so that no file can end the check; `run_at` is
  kept (`document_start` at once, `document_end` at `DOMContentLoaded`,
  `document_idle` after `load`). Documents that are not `http` or `https`
  (`about:blank`, `srcdoc`) get nothing. Scripts use `nl.post(text)` and
  `nl.onMessage(listener)`; the binding is removed from the world's global scope.
  Messages are at most 16,384 characters (at most 64 KiB of UTF-8, and within a message
  frame even escaped as JSON), 50 a second per tab; `page_post` takes a frame id from
  a `page_message`, or none for the top frame, at most 50 a second. A page's policy
  does not reach the isolated world's `eval`: under `script-src 'self'` and under
  `require-trusted-types-for 'script'` a string passed to `eval` in a world of a
  registered script ran both while the document started and after it loaded (CEF 158,
  a DevTools probe; not an end-to-end check). Not
  built yet: the clipboard wrapping of ADR 0033 (proposed), the per-session audit
  counts on the plugin's page, the mark on the tab row, and turning scripts on for a
  protected container (they never run there). When a grant is revoked or the plugin's scripts change, the
  tab's session is detached, which unregisters the worlds; code already running in a
  document keeps running until the document goes, and its messages are dropped at
  once. Logins: the dropdown names the plugins whose worlds exist in a document of the
  field's origin in the tab, and a login row then fills only when chosen a second
  time.
- Main-world scripts: entries with `world: "MAIN"` need `page.scripts.main` (Critical,
  beside `page.scripts`), which the install card lists with the entries' patterns and
  always asks for on a hold-to-confirm sheet of its own ("Let {plugin} run scripts
  inside the pages' own code?"; the risk: the pages can see these scripts and change
  what they do, and the scripts can act as the pages). The grant covers the patterns
  of the manifest; choosing sites one by one on the sheet is not built. The browser
  registers one more script without a world name in the same sessions. Probe in CEF
  158: in the page's world, `eval` and `new Function` work while the registered script
  first runs, even under `script-src 'self'` and Trusted Types, but `eval` fails with
  an `EvalError` once the page's policy is in force (at `DOMContentLoaded`). So the
  prologue (the same matcher) compiles each file as the body of a function during that
  first run, after the check, and calls it at its `run_at`; a file that closes that
  function early only runs sooner, never outside the check. The files' top-level
  declarations stay inside their functions, unlike Chrome's: they assign to `window`
  to share. The script is not run in documents that exist already (`runImmediately`
  off): there the page's own scripts ran first and could have changed `URL` or the
  string and array methods the check uses; those documents get it from their next
  load. The page's world gets no binding and no `nl`, since the page could call them
  too; as in Chrome, a main-world script reaches its plugin through the plugin's
  isolated script (`window.postMessage`). The login dropdown also names a plugin whose
  main-world patterns reach the field's origin. Each plugin's prologue runs in the
  same world, in turn: a plugin whose file runs while the document starts can change
  `URL`, the string and array methods or `eval` before the next plugin's check, which
  could then pass on a site that plugin was not granted. The first plugin controls that
  page already; one prologue per tab that captures the built-ins and decides for every
  plugin before any plugin's code is compiled would close it (not built). The grant
  later from an installed plugin's page asks with the same sheet as the card
  (`card::asks_with_hold`); plugins loaded from a folder for development are granted
  without it, as for sensitive capabilities. The honest limit is stronger here: the
  page runs in the same world, so it can watch, wrap or replace what these scripts
  define, and nothing the browser does separates them.
- Pause and indicator, as built (`plugins::pause`, `shield::plugin_lists`,
  `plugins::scripts`): "Pause on this site" keys a site as one exact host, lowercase
  and without a trailing dot, as the shield's "allow ads on this site" does, so pausing
  on `mail.example` leaves `www.example` alone; the "never on this site" list is these
  pauses, kept per plugin in `settings.json` (`plugin_paused`, local, never synced).
  A paused plugin's lists, rules and style sheets stop applying in pages whose
  top-level host is paused (a navigation's page is the one it goes to), and its
  scripts from each document's next load: the prologue carries the paused hosts as
  data and returns before any entry runs when the page's host is one of them. A frame
  reads its page's host from the last of `location.ancestorOrigins` (the frame's own
  origin is not the page's); a frame that cannot tell (none, or `"null"`, which
  Chromium reports when the embedder hides its origin) runs nothing while the plugin
  is paused anywhere. In CEF 158 a cross-site frame sees its page's origin there (an
  end-to-end check). Pausing re-registers the tab's worlds as a grant change does.
  The indicator is a mark in the address bar, drawn by the browser beside the lock
  while any plugin changes the page in the active tab (its scripts or styles apply to
  the top document, or its lists or rules acted on one of the page's requests), with
  the number of plugins when more than one; it opens the lock card, whose "Plugins on
  this page" lists each of them with what it did (scripts, styles, the page's requests
  it blocked or changed) and "Pause on this site", then the plugins paused on the
  site with "Resume". Deviations: there is no mark on the tab row; a request the
  shield's own lists block first is not counted for a plugin; hiding rules of a
  plugin's list are not counted; scripts are judged from the top document's address,
  so a plugin whose scripts run only in frames is not marked; and the login dropdown
  still names a paused plugin whose world exists in a document of the field's origin
  (its world is registered there; the prologue returns before running anything), so
  it warns more than needed.

### The honest limit

A script running on a site can read whatever that site shows, including what the user
types and the values of form fields, and can send it anywhere the page itself could:
an image or form element it adds to the page is loaded under the page's rules, not the
world's. Whether an isolated world's own CSP stops requests the script makes from that
world is UNVERIFIED, and the browser does not claim that a content script cannot send
data out. The protection is scope (a site list, never all sites by default), consent
(Critical on the install card, hold-to-confirm for all sites), the indicator, the pause
and the audit counts. The install card always shows the read-plus-network sentence for
`page.scripts`, worded for this limit: "Translator can read and change what you see on
mail.example and can send it anywhere".

In particular, a password the browser fills into a page can be read by a content script
running there, as by the page's own scripts. When the user opens the login dropdown on
a page where a plugin's script runs, the dropdown says "Translator runs on this site and
can read what is filled" and keeps working; whether fills should be refused there by
default is an open question.

### Interactions

- **Automation** (ADR 0021): content scripts give no trusted input and no navigation
  power beyond the page's own; automation keeps its own sessions and allowlist, and
  neither sees the other's sessions. A plugin that holds both can steer its agent with
  its own scripts' changes to the page; that is within its granted sites.
- **Scam prevention** (ADR 0033, as proposed; these points follow its mechanisms and
  change with them): its warnings are drawn by the browser outside the page
  and cannot be reached or imitated in their place by a content script; its clipboard
  check is installed in each plugin world as well; dialogs a content script opens count
  against the page's dialog limit; its warning pages are never modified by any tier.
- **The shield**: plugins' rules run after it and cannot lift its blocks; element hiding
  of both is additive.

## Consequences

- Most extension use cases (ad and annoyance removal, dark modes, translation,
  annotation, page tools) become possible as plugins, with the most powerful tier
  scoped, visible and audited.
- Plugin code now runs in web renderers, against a principle of the earlier design;
  only in isolated worlds, and only through DevTools sessions held by the browser.
- Content scripts rely on experimental DevTools parameters (`worldName`,
  `runImmediately`, `Runtime.bindingCalled`): every CEF bump can break them, and a test
  covers each one, as for automation. A spike checks them in CEF 158 before the work
  package starts.
- A DevTools session per tab with content scripts costs memory and may change how
  Chromium treats the page (for example its back-forward cache while a client is
  attached); both are UNVERIFIED and measured in the spike.
- Declarative rules and styles cost no plugin process and no round trip on the IO
  thread; the compiled matcher's memory is UNVERIFIED.
- `docs/plugins/overview.md` section 9 no longer lists request rules and content
  scripts as out of scope; `docs/plugins/porting-chrome-extensions.md` gains a route
  for content scripts and declarative rules.
- Revisit if CEF drops or changes `worldName` or name-scoped bindings, if CEF's renderer
  API gains isolated worlds (both content scripts and the login script would move
  there), or if measurements show the per-tab sessions break the memory goal.
