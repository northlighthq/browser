# Plugins and widgets

Status: proposed design. Nothing in this document is implemented unless it says so.
Implemented: the event bus and the keymap (milestone M1, sections 9.5 and 14.4) and
the sidebar gestures with the clipboard default (part of M2, section 14.3). The
architecture decision is recorded in `docs/adr/0005-plugin-system.md`.

Numbers in this document (queue sizes, timeouts, quotas, budgets) are initial values
to be tuned by measurement, not measured results. Anything not yet verified against
CEF 158 or measured with the benchmark harness is marked UNVERIFIED.

## Contents

1. Requirements
2. Design principles
3. Terms
4. Architecture overview
5. Packages and manifest
6. Execution tiers and isolation
7. Permissions and consent
8. Plugin API
9. Event bus
10. Interface components
11. Settings and configuration
12. Storage
13. Context menus
14. Hotkeys and gestures
15. Performance budgets and memory accounting
16. Built-in features as first-party plugins
17. Distribution, signing and updates
18. Threat model addendum (proposed)
19. Roadmap
20. Risks
21. Out of scope
22. Open questions

## 1. Requirements

Plugins can:

- add interface components to the sidebar, the top bar, the new-tab page, the settings,
  context menus, popovers, status areas and, where it is safe, over the page area; and
  add widgets (cards with live information, like the built-in clock and media cards in
  `ui/src/widgets.tsx`);
- register settings categories and typed configuration, shown by the existing settings
  registry (`registerCategory` in `ui/src/settings.tsx`);
- add entries to every context menu; a later feature, custom context menus on every
  surface, builds on the same contribution model;
- receive events for practically every user action and browser event (tabs, navigation,
  workspaces, downloads, drag and drop, hotkeys, gestures), but only events they have
  enabled and are permitted to receive;
- register hotkeys and gestures, for example middle-click on empty sidebar space, which
  by default opens a new tab with the clipboard's URL if it holds a valid web address,
  or a blank tab otherwise.

Privacy, security and memory use are requirements, not afterthoughts: plugins must not
weaken Chromium's protections, must not turn the browser into a better target for
infostealers, and must not raise resident memory noticeably when idle.

## 2. Design principles

- **Plugin code never runs in the UI page.** The UI page's main frame may send every
  `Command` (`UiQueryHandler` in `shell.rs`). Plugin code runs in pages of its own, in
  separate sandboxed renderers, behind a separate bridge.
- **Data before code.** Whatever can be declared (a menu entry, a hotkey, a settings
  schema, a widget card) is declared and executed by the browser. Code runs only when
  needed and stops when idle.
- **Default deny.** A plugin receives nothing it did not declare, the user did not
  grant, and it did not subscribe to. Unknown requests fail closed, as unknown
  permission requests do in `prompts.rs`.
- **Notifications, not hooks.** Events report what happened. Plugins cannot delay,
  cancel or rewrite browser actions, so no browser thread ever waits for a plugin.
- **The browser draws the browser.** Plugins describe components; the browser renders
  them in its own style and motion, always attributed to the plugin. Plugins never draw
  in the address bar, the prompt sheet, the settings chrome or security indicators.
- **Theft is noisy.** Reads of browsing data by plugins are counted and shown; a changed
  set of installed plugins is announced at startup.
- **Fail visibly.** A plugin that crashes, hangs, exceeds a limit or fails validation is
  stopped and the user is told which plugin and why.

## 3. Terms

| Term | Meaning |
|---|---|
| Plugin | A package with a manifest and optional code, identified by a plugin ID. |
| First-party plugin | A plugin shipped inside the browser binary; trusted, not isolated. |
| Contribution | Something a plugin adds: a component in a slot, a menu entry, a command, a hotkey, a gesture binding, a settings category, an event subscription. |
| Command (plugin) | A named action a plugin offers (`<plugin-id>:<name>`), invoked by menus, hotkeys, gestures or buttons. Distinct from the browser's `Command` enum. |
| Capability | A named right (`tabs.read`, `network:api.example.org`) checked in the browser process. |
| Grant | A capability the user allowed for one plugin. |
| Event | A typed notification from the browser (`tab.created`). |
| Slot | A place in the interface that accepts plugin components. |
| Plugin host | The sandboxed, windowless browser that runs a plugin's code. |
| Surface | A browser view on the plugin's origin, placed in a slot, for content the component vocabulary cannot express. |

## 4. Architecture overview

```
 browser process (Rust, CEF UI thread owns state)
 +------------------------------------------------------------------------------+
 |  shell::run(Command) / CEF handlers --emit()--> bus (subscriptions, grants,   |
 |        ^                                         per-plugin queues, flush)   |
 |        |                                              |                      |
 |  keymap / gestures / menus (contribution registry)    | batched events       |
 |        ^                                              v                      |
 |  UiQueryHandler ("cefQuery")          PluginQueryHandler ("pluginQuery")      |
 |   accepts Command from UI main frame   accepts PluginRequest, checks grants   |
 +--------^---------------------------------------------^-----------------------+
          |                                             |
   UI page renderer                          plugin host renderers (one per running
   (sidebar, settings, renders               code plugin, origin plugin://<id>/,
    plugin component trees as data)          windowless, own request context)
                                                        |
                                             surfaces (browser views on the plugin
                                             origin, only while shown)
```

- The contribution registry (Rust) holds every plugin's declared contributions and the
  last component tree each plugin sent. The UI page receives what it must render as part
  of the state it already gets through its subscription.
- The bus delivers events to plugin hosts. It never calls into the UI page's bridge.
- Plugin hosts and surfaces never receive `cefQuery`; the UI page never receives
  `pluginQuery`.

## 5. Packages and manifest

A package is a directory (or an archive of one) with `plugin.json` at its root, optional
code and assets, and, for distributed packages, a signature (section 17).

```json
{
  "id": "org.example.tabcounter",
  "name": "Tab counter",
  "version": "1.2.0",
  "api": 1,
  "description": "Shows how many tabs each workspace has.",
  "icon": "icon.png",
  "main": "main.js",
  "capabilities": {
    "required": ["tabs.read", "workspaces.read"],
    "optional": ["network:api.example.org"]
  },
  "events": [
    { "kind": "tab.created", "wake": false },
    { "kind": "tab.closed", "wake": false },
    { "kind": "workspace.switched", "wake": true }
  ],
  "contributes": {
    "commands": [{ "id": "reset", "title": "Reset counters" }],
    "widgets": [{ "id": "counter", "slot": "sidebar.widgets", "initial": "card.json" }],
    "menus": [{ "context": "workspace", "command": "reset", "when": "always" }],
    "hotkeys": [{ "command": "reset", "suggested": "Ctrl+Alt+R" }],
    "settings": { "schema": "settings.schema.json", "version": 2, "migrations": "migrations.json" }
  }
}
```

Rules:

- The manifest is parsed in Rust with unknown fields rejected (`#[serde(deny_unknown_fields)]`,
  as `settings.rs` does), sizes capped (manifest, file count, total package size) and every
  string length-limited. Parsing is security-relevant and gets hostile-input tests
  (duplicate keys, odd casing, path traversal in file names, symlinks, oversized values).
- `id` is a reverse-DNS name, lowercase ASCII, at most 64 characters, and doubles as the
  host of the plugin's origin (`plugin://org.example.tabcounter/`).
- `api` is the plugin API version; the browser refuses versions it does not support and
  says which it supports.
- A manifest without `main` is a Tier 0 plugin: it can only contribute data and bind
  contributions to built-in commands.
- Every capability a plugin will ever use is listed; requesting an unlisted one at run
  time fails.

## 6. Execution tiers and isolation

### 6.1 Tier 0: declarative

Menu entries, hotkeys, gestures, settings categories, widget cards and new-tab tiles
described as data. Bound either to a built-in action from a fixed allowlist (for
example "open URL in new tab", "switch to workspace N", "toggle split view") or to a
plugin command. The browser evaluates `when` conditions and renders components itself.
No plugin code runs and no renderer starts.

A Tier 0 card can show static content and values derived from browser state the plugin
is granted, through a small fixed set of bindings (for example "number of tabs in the
current workspace"), never arbitrary expressions.

### 6.2 Tier 1: plugin host

A plugin with `main` runs in a plugin host:

- A windowless browser (no view, nothing painted) showing
  `plugin://<id>/index.html`, a page the browser generates that loads `main`.
  Windowless browsers need the global `Settings::windowless_rendering_enabled`; its
  effect on the other views and on memory is UNVERIFIED. Fallback: a browser view kept
  hidden as an overlay.
- `plugin` is registered in `App::on_register_custom_schemes` as a standard, secure
  scheme, served by a scheme handler (`register_scheme_handler_factory`) that returns
  only files listed in the verified package, with their hashes checked on every read.
- Own request context per plugin (`request_context_create_context`) with an empty cache
  path, so cookies, `localStorage`, IndexedDB and HTTP cache live in memory, are not
  shared with web content or other plugins, and end when the host closes. Persistent
  data goes through the storage API (section 12).
- Fixed Content-Security-Policy, set by the scheme handler as a response header:
  `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:;
  connect-src <granted hosts>`. No `'unsafe-eval'`, no `'unsafe-inline'`, no remote
  scripts. `'wasm-unsafe-eval'` only with the `wasm` capability.
- Handlers for the host browser: `on_before_browse` allows only its own origin;
  `on_before_popup` refuses every popup; downloads are refused (`can_download` returns
  0); the permission handler denies every request (camera, microphone, location,
  notifications); dialogs (`alert`, `confirm`) are suppressed and logged; DevTools only
  on throwaway profiles.
- Network: requests from the host pass `on_before_resource_load`, which allows only
  `https` to hosts the user granted (`network:<host>`), in addition to `connect-src`.
  Two independent checks, so a CSP bypass alone does not open the network.
- Bridge: a second message router with `js_query_function: "pluginQuery"`, injected by
  the renderer process only into browsers whose `extra_info` carries the plugin-host
  marker (the existing `UI_BROWSER_KEY`/`DIVIDER_KEY` pattern). The browser process maps
  `browser.identifier()` to the plugin ID it created that browser for, and accepts only
  `PluginRequest` messages (section 8). A plugin host never gets `cefQuery`, and the UI
  page never gets `pluginQuery`.

**What isolation rests on.** Chromium's renderer sandbox, and the property that a plugin
origin never shares a renderer process with the UI page, the divider or a tab. If it did,
a compromised plugin renderer could forge messages for the UI frame, whose identity the
browser process trusts. Whether CEF 158 gives a custom standard scheme its own process
under site-per-process is UNVERIFIED; it is milestone M0's first check, and an end-to-end
test keeps checking it (a plugin host's process ID differs from the UI's and every
tab's). If the property does not hold, plugin hosts are not shipped.

### 6.3 Tier 2: surfaces

For content the component vocabulary cannot express (a canvas, a video, a map), a
plugin may request a surface in a slot that allows one. The browser creates a browser
view on the plugin's origin with the same handlers and request context as the host,
places it in the slot's rectangle, and draws a frame with the plugin's name and icon
around it. A surface exists only while its slot is visible and costs a renderer while
it exists (shared with the host if CEF places same-origin browsers in one process;
UNVERIFIED). At most one surface per plugin is shown at a time in the initial version.

Surfaces over the page area need a transparent overlay browser view, which does not
exist yet (ADR 0002) and lets a plugin draw over site content, so it could imitate the
site or a browser prompt. Page overlays are therefore not part of the first versions;
see open questions.

### 6.4 Lifecycle

| State | Entered when | Cost |
|---|---|---|
| Installed, disabled | User disabled it | Manifest in memory |
| Enabled, idle | Enabled, no work | Contributions in the registry; components still shown from the last tree |
| Starting | First permitted event with `wake: true`, a command invocation, a surface becoming visible | Renderer starting |
| Running | Host page loaded and subscribed | One renderer |
| Stopping | No event, request or visible surface for 30 s | Host closed |
| Failed | Crash, hang, limit exceeded, validation error | Host closed, plugin marked with the reason |

- Events with `wake: false` are dropped while the plugin is idle; events with
  `wake: true` start it and are queued until it subscribes. Wake-ups are rate-limited
  (initially 6 per minute per plugin); beyond that, events are dropped and counted.
- A host that has not acknowledged a delivered batch within 5 s, or that keeps its
  renderer busy (no acknowledgement of a ping), is closed as hung. Three failures within
  10 minutes disable the plugin until the user re-enables it.
- Crashes are detected through `on_render_process_terminated` of the host's client and
  reported in the plugin's settings page and the status area.
- The governor never freezes plugin hosts; it stops them (their state is in storage).

## 7. Permissions and consent

### 7.1 Capabilities

Capabilities are graded by what they reveal. Grade determines how consent is asked and
what is shown in the audit view.

| Capability | Grade | Gives |
|---|---|---|
| (none needed) | - | Own contributions, own commands, own configuration and storage, events about its own contributions (its hotkeys, its menu entries, its components) |
| `browser.events` | Low | Theme, window focus, settings opened and closed, startup and shutdown, idle state, sidebar gestures |
| `notify` | Low | Show notices in the status area, attributed |
| `clipboard.write` | Low | Write text to the clipboard, only during a user gesture on its own contribution |
| `tabs.read` | Medium | Tab IDs, order, pinned, muted, audible, sleeping state, workspace and group membership. No addresses, no titles |
| `tabs.write` | Medium | Open `http`/`https` URLs in new tabs, close, move, pin, mute, activate tabs; rate-limited |
| `workspaces.read` / `workspaces.write` | Medium | Workspace and group names, icons, colours; create, rename, move |
| `network:<host>` | Medium | HTTPS requests to that exact host (no wildcards in the first versions) |
| `wasm` | Medium | WebAssembly compilation in the host |
| `tabs.origins` | High | Origin (scheme, host, port) of each tab and navigation |
| `shield.read` | High | What blocking did on the active page: requests blocked in total and per request type, and (with `tabs.origins`) the blocked hosts. Never URLs, paths or query strings |
| `tabs.urls` | High | Full address and title of each tab and navigation. Full addresses can carry session tokens |
| `history.read` | High | The session's visited pages (`history.rs`) |
| `downloads.read` | High | Download file names, sizes, states and source origins |
| `clipboard.read` | Critical | Read clipboard text, only during a user gesture on its own contribution |
| `page.read` | Critical | Read the active page's text and structure after an explicit user action (later milestone, section 19) |

Never available, by any grant: cookies, saved credentials and form data, the `vault`
and its keys, HTTP cache, other plugins' storage and grants, the keystroke stream,
DevTools, process flags and command-line switches, the profile directory, file system
paths (including the download folder), and the ability to send browser `Command`s.

The first versions give no capability that intercepts, blocks or modifies network
requests of web pages; ad and tracker blocking stays in `shield`.

### 7.2 Event permissions

Every event kind declares the capability it needs, and payload fields declare theirs.
The bus redacts per plugin: `navigation.committed` reaches a plugin with `tabs.read`
as "tab 7 navigated", with `tabs.origins` with the origin, with `tabs.urls` with the full
address and title. A plugin receives an event only if (a) it subscribed in its manifest,
(b) the user has not switched that event off for it, and (c) it holds the event's base
capability.

### 7.3 Consent

- **Installation**: one sheet lists, in plain language and grouped by grade, what the
  plugin can read, change and send where. If the plugin can read anything of grade High
  or Critical and has any `network:` capability, the sheet says so in one sentence:
  "Tab counter can read the addresses of your tabs and send them to api.example.org."
  Required capabilities are accepted or the installation is cancelled.
- **Optional capabilities** are asked the first time the plugin requests them, in the
  existing prompt sheet in the sidebar, naming the plugin (not a site). Unanswered or
  dismissed means denied.
- **Gesture-scoped grants**: when the user activates a plugin's menu entry or button, the
  plugin receives the data of that context (the link that was right-clicked, the selected
  text, the active tab's address) once, for that invocation, without a standing grant.
  Which fields it receives is declared per menu entry (section 13).
- **Event switches**: each plugin's settings page lists its subscribed events with a
  switch each, off for events of grade High and above until the user turns them on.

### 7.4 Revocation and audit

- Any grant can be revoked from the plugin's settings page; revocation takes effect on
  the next request and event (the host is restarted if it holds data it may no longer
  receive, such as an open subscription).
- The browser keeps, in memory for the session, a count per plugin and capability of
  data read (for example "read 142 tab addresses in the last hour"), shown in the
  plugin's settings page. A plugin whose reads of High-grade data exceed a threshold in
  a short window is reported in the status area. The log never contains the data itself.
- A plugin that sends requests without a grant gets `403`; repeated denials are shown on
  its settings page.

### 7.5 Admin policy

Security settings are read only from admin-owned locations. An optional policy file
(proposed: `/etc/northlight-browser/policy.json`, root-owned, not writable by the user;
the browser refuses it otherwise and says why) can disable plugins entirely, allow or
deny plugin IDs, require packages signed by given keys, and cap grades. Grants stored in
the profile are user-writable and therefore never override policy.

## 8. Plugin API

Plugins talk to the browser through `pluginQuery`, wrapped by a small SDK (TypeScript,
generated types plus a thin client). Requests are a Rust enum, separate from `Command`:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "req", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginRequest {
    /// Persistent query: the browser delivers events through it.
    Subscribe,
    Ack { batch: u64 },
    ListTabs,
    OpenTab { url: String },
    CloseTab { id: TabId },
    SetComponents { slot: SlotId, tree: ComponentTree },
    StorageGet { key: String },
    StorageSet { key: String, value: serde_json::Value },
    Notify { text: String },
    RequestCapability { capability: Capability },
    // ...
}

/// The capability a request needs; `None` means the plugin's own resources.
pub fn required_capability(request: &PluginRequest) -> Option<Capability>;
```

- `required_capability` is an exhaustive `match` (no wildcard arm), so a new request
  cannot be added without deciding its capability. A unit test iterates over one value
  of every variant.
- Requests are parsed with unknown and malformed requests rejected, as
  `commands::parse` does. Size limit per request (initially 64 KiB; component trees
  256 KiB) and a token-bucket rate limit per plugin (initially 50 requests per second,
  burst 200); excess requests fail with `429` and are counted.
- `OpenTab` accepts only `http` and `https` (the rule the address bar and the link menu
  entry already apply) and is limited to 10 tabs per minute per plugin.
- The browser process acts on requests by posting tasks to the UI thread, never inside
  the query callback: CEF calls can re-enter the browser's handlers (`shell.rs` module
  docs).
- `ts-rs` exports `PluginRequest`, `Event`, `ComponentTree` and their parts to an SDK
  bindings directory (proposed: `sdk/src/bindings/`), separate from `UI_BINDINGS`, so the
  UI page's types and the plugin API can evolve on their own schedules. The SDK's
  generated files are committed and regenerated by `cargo test`, as the UI's are.

## 9. Event bus

### 9.1 Model

Events are notifications about something that already happened. A plugin reacts by
sending requests. When the user wants a different behaviour for an action (for example
a gesture), the gesture is bound to another command (section 14); no plugin decides
synchronously what the browser does.

### 9.2 Catalog

Event kinds use `domain.action` names. The catalog is a Rust enum; the TypeScript is
generated. Initial catalog, with the base capability; fields that need a higher grade
are listed.

| Domain | Kinds | Base capability | Higher-grade fields |
|---|---|---|---|
| tab | `created`, `closed`, `activated`, `moved`, `pinned`, `muted`, `audible`, `slept`, `woke`, `discarded`, `loading`, `loaded` | `tabs.read` | origin (`tabs.origins`); address, title (`tabs.urls`) |
| navigation | `committed`, `failed`, `zoom_changed` | `tabs.read` | origin, address, error page address |
| find | `started`, `ended` | `tabs.read` | search text (`page.read`) |
| workspace | `created`, `switched`, `renamed`, `moved`, `deleted`, `styled` | `workspaces.read` | - |
| group | `created`, `renamed`, `recoloured`, `collapsed`, `dissolved`, `closed` | `workspaces.read` | - |
| split | `opened`, `closed`, `resized` | `tabs.read` | - |
| download | `started`, `progressed` (coalesced), `completed`, `canceled`, `failed` | `downloads.read` | - |
| window | `focused`, `blurred`, `theme_changed`, `compact_changed` | `browser.events` | - |
| settings | `opened`, `closed`, `changed` (which preference, never its value) | `browser.events` | - |
| gesture | `sidebar_empty_middle_click`, `sidebar_empty_double_click`, `tab_middle_click`, ... | `browser.events` | target tab address (`tabs.urls`) |
| drag | `started`, `dropped_on_contribution` | own contributions; payload by grant | tab addresses (`tabs.urls`) |
| contribution | `command_invoked`, `menu_invoked`, `hotkey_pressed`, `component_action` | own contributions | gesture-scoped context |
| plugin | `config_changed`, `capability_changed`, `events_dropped` | own | - |
| browser | `started`, `idle`, `active`, `memory_pressure` | `browser.events` | - |

Rules:

- Every browser `Command` that changes state maps to an event or is listed as silent
  with a reason. A unit test iterates over every `Command` variant and fails for a
  variant with neither, so new commands get an event decision.
- Page dialogs and permission requests do not produce events: they would reveal what
  sites ask for and add nothing a plugin should act on.
- Typed text, keystrokes outside a plugin's own hotkeys, form contents and the address
  bar's input never produce events.
- Hotkey events reach only the plugin whose binding fired.

### 9.3 Rust architecture

```
UI thread                                 UI thread (posted task)
---------                                 -----------------------
emit(kind, || payload)                    flush()
  if !SUBSCRIBED[kind] { return }           for each plugin with pending events:
  let event = payload()                       take up to 64 events
  for plugin in subscribers(kind):            serialize to one JSON array
    if let Some(e) = redact(&event, grants)   callback.success_str(batch)
      queue[plugin].push(e)  (coalesce)     if queues not empty: post flush() again
  schedule_flush_once()
```

- `emit` takes a closure, so the payload is built only when someone subscribed. The
  per-kind flag is an `AtomicBool` array indexed by event kind, so an event nobody
  receives costs one atomic load. Whether that keeps emission cost negligible on hot
  paths (tab updates while loading) is UNVERIFIED and checked in M1 by comparing the
  benchmark's idle CPU with and without a subscribed test plugin.
- Emission sites are in `shell::run` after a command has taken effect, and in CEF
  handlers that change tab state. Emission never calls into CEF and never borrows the
  shell state across a CEF call; delivery happens in a separate posted task.
- `redact` is a pure function from an event and a grant set to an optional, possibly
  reduced event. Unit tests iterate over every event kind and every grade: nothing is
  delivered without the base capability, and no field of a higher grade survives
  without its capability.
- Each plugin has a bounded queue (initially 256 events). Events with a coalescing key
  (`download.progressed` per download, `tab.loading` per tab, `split.resized`) replace
  the queued event with the same key. When the queue is full, new events are dropped and
  counted; the next delivered batch starts with `plugin.events_dropped { count }`, and
  the plugin is expected to resynchronise through list requests.
- A batch is delivered through the plugin's persistent `Subscribe` query (the pattern the
  UI page uses). The next batch for a plugin is sent only after it acknowledged the
  previous one (`Ack`), so a slow plugin fills its own queue and nothing else.
- Flushes are rate-limited (at most one per 16 ms per plugin) so bursts are batched.
- Queues are owned by the UI thread (state lives there already); no lock is needed on
  the emission path. Serialization happens in the flush task, bounded by the batch size.
  If measurement shows flushes taking noticeable UI-thread time, serialization moves to
  a worker thread and only `success_str` stays on the UI thread.

### 9.4 Delivery to first-party plugins

First-party plugins compiled into the UI page receive events through the UI page's
existing subscription (as part of `UiState` or as discrete messages), not through the
bus's plugin-host path, and are subject to the same subscription declarations, so the
manifest stays truthful. Not implemented yet: no first-party plugin in the UI page
needs events so far.

### 9.5 Implementation (M1)

- `events.rs` holds the catalog (`Event`, `EventKind`), the event capabilities and
  their grades, and `redact`. `bus.rs` holds subscriptions, the per-kind flags, the
  queues and the flush logic, with the clock passed in. `ts-rs` writes `Event`,
  `EventKind`, `Capability`, `Location` and `Setting` to `sdk/src/bindings/`.
- The catalog contains only kinds the browser emits. Of the table in 9.2, these are
  not emitted yet: `download.failed` (the browser does not tell interrupted downloads
  apart yet; the downloads sheet shows them as running),
  `gesture.tab_middle_click` (middle-click on a tab still closes it in the UI page),
  `drag.*`, `contribution.command_invoked`, `menu_invoked` and `component_action`
  (they need contributions), `plugin.config_changed` and `capability_changed` (they
  need plugin configuration), and `browser.idle`, `active` and `memory_pressure`.
  `contribution.hotkey_pressed` is emitted for confirmed plugin bindings, which only
  tests create until plugins exist.
- `find.started` is emitted once per search, not per typed letter, so the event does
  not reveal typing.
- Tabs of private sessions report their events like other tabs, so receivers can keep
  their tab lists consistent, but their events never carry a location, whatever the
  receiver's grants (`Location::of_tab`). Containers are not in the catalog: creating,
  renaming, recolouring or binding one emits nothing, and deleting one reports only
  the closing of its tabs. Layout, custom search engine and remote suggestion changes
  report `settings.changed` with their own `setting` value.
- Coalescing removes the queued event with the same key and queues the newest at the
  end, so the queue stays in the order things happened.
- A receiver whose grants shrink loses its queued events (they were redacted for the
  old grants); switching a kind off drops that kind's queued events.
- The bus lives in its own thread-local next to the shell state, so events can be
  emitted while that state is borrowed; payloads are built only for listened kinds.
  Batches are delivered from a posted UI-thread task.
- Every `Command` has an entry in `commands::announced`, a match without a catch-all
  arm: the events it emits or why it emits none. A unit test goes through one command
  of every variant.
- The only receiver today is a development one: `--log-events` (refused by `guard` on
  the real profile) subscribes to every kind with `browser.events`, `tabs.read` and
  `workspaces.read` and prints each delivered event to stderr, so it never sees an
  address, a title or a download name. The end-to-end test uses it to check emission
  and redaction.
- Not done: the benchmark comparing idle CPU and governed memory with and without a
  subscribed receiver (M1's last acceptance item). The cost of emission on hot paths
  stays UNVERIFIED.

## 10. Interface components

### 10.1 Slots

| Slot | Where | Accepts | Notes |
|---|---|---|---|
| `sidebar.widgets` | Top of the sidebar, with the built-in widgets | Cards | Order set by the user |
| `sidebar.panel` | A panel replacing the tab list while selected | Component tree or surface | One panel open at a time |
| `sidebar.toolbar` | Row of buttons in the sidebar header, the browser's only bar | Buttons (icon, tooltip, badge) | Max 2 per plugin; overflow menu |
| `sidebar.footer` | Status area at the bottom of the sidebar | Status items (icon, short text) | Next to downloads and link status |
| `newtab.tiles` | New-tab page, below the search box | Cards, tiles | The new-tab page is static HTML generated by `error_page::new_tab` and runs no script; tiles are rendered into it by the browser when the page is generated, never as plugin code. Live updates there need a design of their own |
| `settings.category` | Settings view | Data-only schema (section 11) | Rendered by `registerCategory` |
| `popover` | Anchored to the plugin's own button or menu entry | Component tree | Closed on outside click or Escape |
| `menu.*` | Context menus | Entries (section 13) | |
| `shield.sections` | The shield card (the address bar's blocking card) | Component trees (section 10.6) | After the browser's sections, in the plugin's frame; at most 2 per plugin |
| `page.overlay` | Over the page area | Not in the first versions | Open question |
| `topbar` | A bar above the page area | Not in the first versions | Open question |

The browser has no top bar: the UI view is the sidebar, and the page area is a native
surface the UI page cannot draw over (ADR 0002). A bar above the pages would be a new
view in the window layout, or an overlay browser view, with a renderer and layout cost of
its own; until that is decided, the sidebar header (`sidebar.toolbar`) takes the role.

Plugins never contribute to the address bar, the navigation buttons, the prompt sheet,
the find bar, the downloads sheet or security indicators. The one exception is
`shield.sections` (section 10.6): sections below the shield card's own, in the plugin's
frame. The card's verdict and figures, and the whole lock card (the connection, the
certificate and the site's data), stay the browser's.

### 10.2 Component vocabulary

A component tree is JSON validated in Rust against a fixed schema, then pushed to the UI
page, which renders it with its own components:

- layout: `stack` (row or column, gap from a fixed scale), `divider`;
- content: `text` (plain text only, no HTML or Markdown links), `icon` (from the
  browser's icon set or the plugin's package; PNG only, re-encoded by the browser process
  as favicons are), `image` (PNG, size-capped, re-encoded), `badge`, `progress`, `meter`,
  `sparkline` (numbers, drawn by the browser);
- input: `button`, `toggle`, `select`, `text_input` (single line, never `password`, no
  autofill), `list` with `list_item` (keyed, reorderable through the browser's drag
  framework);
- every interactive element names a plugin command; activating it sends
  `contribution.component_action` with the element's key and value.

Limits: 500 nodes, depth 12, 2,000 characters per text node, 50 updates per second per
plugin (coalesced per animation frame). Updates are keyed patches, so the UI page can
animate insertions, removals and moves like the tab list does.

### 10.3 Anti-spoofing rules

- Every plugin component appears inside a frame that shows the plugin's name and icon
  (cards, panels, popovers) or carries the plugin's icon (toolbar buttons, status items,
  menu entries). Plugins cannot remove it.
- Reserved icons (the lock, the browser's prompt and permission icons, the shield) are
  not available to plugins.
- Plugin text is rendered as text, never as HTML, and with the browser's fonts and
  sizes; plugins cannot set colours or fonts directly (section 10.4).
- Popovers are anchored to the plugin's own control and drawn with the plugin's frame;
  they cannot overlap the prompt sheet or the address bar.
- `text_input` fields carry a note "typed text goes to <plugin>" when focused.

### 10.4 Theming and motion

- Plugins choose semantic tones (`neutral`, `accent`, `positive`, `warning`, `danger`)
  and sizes from fixed scales; the UI page maps them to its tokens (`--surface`,
  `--text-2`, ... in `styles.css`), so plugin components follow the light and dark
  themes automatically.
- Motion is the browser's: entrance, exit and reordering of plugin nodes use the same
  `--spring` and `--fast` values as the rest of the interface and respect
  `prefers-reduced-motion`. Plugins can ask only for a semantic `emphasis` on a node
  (a short highlight), not for animations.
- Surfaces (Tier 2) receive the theme tokens as CSS custom properties in their page and a
  `theme_changed` event; their content's styling is the plugin's, inside the browser's
  frame.

### 10.5 Drag and drop

Plugin components can be drop targets for tabs and workspaces through the existing
framework (`target()` in `ui/src/interact.ts`), declared in the component tree
(`accepts: ["tab"]`). A drop sends `drag.dropped_on_contribution` with the tab IDs, and
addresses only with `tabs.urls`. Plugins cannot start drags carrying browser payloads;
plugin list items can be reordered within their own list.

### 10.6 Shield card sections

The shield card (ADR 0012) is drawn from sections registered at the `shield.sections`
contribution point. The browser's own sections ("This site", "Blocked hosts", "What was
blocked", "Filter lists") are registered and validated through the same model a
plugin's will be (`crates/app/src/components.rs`, `sitecard::shield_sections`), so the
model is in use before any plugin runtime exists.

A contribution:

```json
{ "point": "shield.sections", "id": "notes.blocked-summary", "title": "Saved notes",
  "order": 0, "receives": ["site.host", "shield.counts"] }
```

- `id` is the plugin id, a dot and a name: 1 to 64 characters of `a-z`, `0-9`, `_`, `-`
  and `.`. `browser.*` ids are the browser's; a plugin id may not start with `browser`.
- `title` and the frame's plugin name: plain text, 1 to 64 characters, no control,
  bidi or zero-width characters.
- `order` places the section among the plugin's own; plugin sections always follow the
  browser's, whatever their order. At most two sections per plugin.
- `receives` lists what the section is given, each field behind capabilities:

  | Field | Gives | Needs |
  |---|---|---|
  | `site.host` | the page's host (never its path or query) | `tabs.origins` |
  | `shield.counts` | requests blocked, in total and per request type | `shield.read` |
  | `shield.hosts` | the blocked hosts with their request counts | `shield.read`, `tabs.origins` |

  A field not listed is never sent. Cookies, storage, the certificate and the
  connection are never available to a section.
- The section's content is a component tree (section 10.2) validated by the browser:
  at most 500 nodes, depth 12, 2,000 characters per text, keys of the same alphabet as
  ids and unique in the tree, finite meter values within their maximum. Text with
  control, bidi or zero-width characters is refused, not cleaned. The vocabulary in use
  is `stack`, `divider`, `text`, `badge`, `meter` (a labelled bar, used for the blocked
  hosts), `list`, `toggle` and `button`.
- A switch or button sends only its key and state (`Command::SiteCardAction`); the browser
  accepts keys that the section it last drew contains. A plugin's would reach the plugin
  as `contribution.component_action`; until the plugin host exists, plugin sections are
  refused there and draw nothing.

## 11. Settings and configuration

### 11.1 Schema

A plugin's settings are declared as a typed schema, a deliberately small subset rather
than full JSON Schema:

| Type | Constraints | Rendered as (`SettingItem` kind) |
|---|---|---|
| `bool` | default | `toggle` |
| `enum` | options with labels, default | `choice` (`list` or `segmented`) |
| `integer` | min, max, step, default, unit | `range` |
| `string` | max length (at most 1,000), optional pattern, default | text field (new kind, see below) |
| `url` | `https` only, default | text field with validation |
| `hotkey` | default | hotkey recorder (section 14) |
| `list` | item type (`string`, `url`), max items | editable list (new kind) |

Each key has a label, an optional note, and a section. The schema is validated when the
package is loaded; a schema the browser cannot validate disables the plugin with a
visible error.

### 11.2 Rendering

The UI page registers one category per plugin with `registerCategory`, built from the
schema, with `order` after the built-in categories (which use multiples of 10) and the
plugin's icon and name. The `custom` item kind renders arbitrary JSX inside the
privileged page and is not available to third-party plugins. The `folder` kind exposes
file system paths and is not available either. `string` and `list` need new
`SettingItem` kinds, which built-in settings can then use too.

Each plugin's category also shows, below its own settings and outside the plugin's
control: its grants with revoke switches, its event switches, its audit counts, its
memory use (Linux) and its state (running, idle, failed with reason).

### 11.3 Validation and migrations

- Values are validated in Rust against the schema on every change and on load; the UI
  page's controls are a convenience, not the check.
- A schema change increments `version`. Migrations are declarative steps
  (`rename`, `remove`, `set_default`, `map_enum`), applied in order by a pure Rust
  function and covered by golden tests with hand-written before and after values. A
  failed migration keeps the old values, disables the plugin's settings and says why;
  values are never silently reset.
- Code migrations (a plugin function transforming values) are not part of the first
  versions; they would need the host running at load time.

## 12. Storage

- Plugin configuration (schema values) is user preference. Per ADR 0003, preferences
  that say nothing about browsing may be stored in plain text; a plugin's schema can mark
  keys as `persist: "plain"`, and the browser accepts that only for `bool`, `enum`,
  `integer` and `hotkey`, whose values cannot carry browsing data. Proposed file:
  `<profile root>/plugins/<id>/config.json`, written like `settings.json` (worker
  thread, temporary file and rename). `settings.json` itself rejects unknown fields and
  does not grow plugin keys.
- Everything else a plugin stores (`StorageSet`), and `string`, `url` and `list`
  configuration values, may contain browsing data and stays in memory for the session
  until `vault` exists. With `vault`, each plugin gets its own encrypted store, keyed
  separately so that one plugin's data cannot be read with another's key. Until then the
  plugin's settings page says that its data ends with the session.
- Quota per plugin: initially 1 MiB of storage, 64 KiB per value, 1,000 keys. Exceeding
  it fails the request with `507` and is shown on the plugin's settings page.
- Uninstalling deletes the plugin's directory and store; the install flow says so.

## 13. Context menus

Every menu, for pages and for the browser's own interface, is data: `menus.rs` holds
one table of entries, each bound to a built-in action with a stable id
(`menu_actions.rs`), and assembles a menu from the entries of its contexts whose `when`
predicate holds. Plugin entries join the same table (ADR 0006).

### 13.1 Contexts

The contexts are `menus::Context`; their names are the contribution points:

- page menus: `page` (nothing more specific under the pointer), `link`, `image`,
  `media`, `selection`, `editable`, and `developer` (throwaway profiles only). A page
  menu combines the contexts that apply, most specific first; `page` is added only
  when none of the others is. Frames have no context of their own: a menu in a frame
  is a page menu with that frame's facts.
- interface menus: `tab` (pinned tabs included; `tab.pinned` tells them apart),
  `group`, `workspace`, `switcher`, `new_tab_row`, `sidebar_empty`, `address_bar`,
  `field` (other text fields of the interface), `settings`, `setting`, `download`,
  `downloads`, `divider` (the split view divider).
- later: `widget` and `plugin_component`, once plugin widgets and components exist.

### 13.2 Contribution

```json
{ "context": "link", "command": "save-for-later", "title": "Save for later",
  "icon": "save.png", "when": "link.scheme in [https, http]",
  "receives": ["link.url"] }
```

- `when` is a small declarative predicate over context facts (scheme of the link, whether
  there is a selection, whether the tab is pinned, editable or not), evaluated by the
  browser. Menus open without a round trip to any plugin, so a slow or idle plugin never
  delays a menu. The grammar (`menus::Expr`): facts combined with `!`, `&&`, `||` and
  parentheses, `fact == value`, `fact != value` and `fact in [a, b]`, plus `true`,
  `false` and `always`. Only facts listed in `menus::FACT_KEYS` are accepted; input is
  limited to 512 bytes, 16 levels of nesting and 64 terms. Built-in entries also use
  predicates for their enabled and checked states.
- `receives` lists the context fields the plugin gets when its entry is activated
  (`link.url`, `selection.text`, `page.url`, `tab.id`, `image.url`). These are page data
  and delivered only on activation, as a gesture-scoped grant (section 7.3), and only the
  listed fields; fields not listed are never sent.
- Placement: built-in entries first, then plugin entries in a section per plugin. A plugin
  gets at most two top-level entries per context; more go into a submenu named after it.
  The user can reorder or hide any plugin entry.
- Native menu IDs: CEF reserves `MENU_ID_USER_FIRST` to `MENU_ID_USER_LAST` (26500 to
  28500) for applications. Item ids are positions in the open menu (at most 1,900
  items, then 100 submenu ids), mapped to native ids per menu and back when an item is
  chosen, so the number of plugins is not limited by the range.
- The menu is built on the UI thread from the in-memory table: for pages in
  `run_context_menu` (CEF's own model is emptied in `on_before_context_menu`), for the
  interface when the UI page reports what was right-clicked. No I/O and no plugin call
  happens there.
- Every choice, from either kind of menu, passes through `shell::choose_menu_item`;
  that is where `contribution.menu_invoked` will be emitted.
- Built-in entries are bound to actions by name from `actions.rs`, the closed list the
  keymap and the gestures use too (`Command::RunAction` runs one). A stored binding
  can only name an action from that list, never a `Command` with arguments.

### 13.3 Rendering

Every surface has a menu built from this model (ADR 0006). The same `menus::Built` is
drawn by the UI page where it fits (the expanded sidebar and the settings, with the
interface's motion and icons) and shown as a native CEF Views menu
(`Window::show_menu`) where the UI page cannot draw: pages, the split view divider and
the compact sidebar. A styled menu window over the page was tried and rejected: CEF
158's Views windows cannot be translucent, so it showed as an opaque rectangle, and it
cost a renderer. The contribution format, the `when` predicates and the `receives`
rule stay the same whichever renders the menu; plugin icons appear only in menus the
UI page draws.

## 14. Hotkeys and gestures

### 14.1 Keymap

`commands::shortcut` is a fixed `match`. It becomes a keymap: a pure, tested table from a
chord (key code plus modifiers, as CEF reports them) to an action, which is a browser
`Command`, a built-in action from the allowlist or a plugin command.

Layers, lowest to highest priority: built-in defaults, plugin suggestions, user
bindings. Rules:

- A plugin suggestion is never active until the user confirms it, on the consent sheet
  or in the keyboard settings. It never replaces a built-in default or a user binding; a
  conflicting suggestion is listed under "conflicts", where the user can assign the
  command another chord.
- Matching happens before the page sees the key, so a plugin binding could take a key
  away from every page. A reserved set therefore cannot be bound by plugins at all, even
  with confirmation:
  - chords that keep the user in control of security-relevant interface: at least
    `Ctrl+L` (focus the address bar), `Ctrl+W`, `Ctrl+T`, `Ctrl+Tab`,
    `Ctrl+Shift+Tab`, `Escape`, `F5`/`Ctrl+R`;
  - editing and clipboard chords Chromium handles in pages: `Ctrl+C`, `Ctrl+V`,
    `Ctrl+X`, `Ctrl+A`, `Ctrl+Z`, `Ctrl+Shift+Z`, `Ctrl+Y`, and Chromium's own page
    chords such as `Ctrl+F`, `Ctrl+P`, `Ctrl+S`;
  - keys without a modifier (other than function keys `F1` to `F12` not used by the
    browser), and `Shift` plus a printable key, which would capture typing;
  - any chord the operating system or input method uses.
  The reserved list is a constant with a comment per entry, and a test iterates over it.
  The user can still bind any chord to a built-in command.
- User bindings are preferences (they say nothing about browsing) and live in
  `settings.json` after a schema extension in `settings.rs`, validated on load.
- Matching happens in the keyboard handler's pre-key callback on the UI thread, by table
  lookup. Plugins receive `contribution.hotkey_pressed` for their own bindings only;
  they never receive a key stream. A key that matches nothing goes to the page as today.

### 14.2 Gestures

Gestures are recognised by the UI page in the sidebar (where it receives pointer input)
and sent to the browser as a command carrying the gesture kind and target, never raw
pointer streams. Initial gestures: middle-click on empty sidebar space, double-click on
empty sidebar space, middle-click on a tab (today it closes the tab, `ui/src/tablist.tsx`;
that becomes its default binding), wheel over the tab list with a modifier. The first
two are implemented (`Command::Gesture`, `ui/src/gestures.ts`); the other two are not
yet gestures.
Gestures over page content are not available: CEF's client handlers report key events
for windowed pages (`on_pre_key_event`) but no pointer events, and intercepting them
would need page access.

Each gesture is bound like a hotkey (same layers and conflict rules), and each emits a
`gesture.*` event to subscribed plugins with `browser.events`, whatever it is bound to.

### 14.3 Example: middle-click on empty sidebar space

1. The UI page detects a middle-click (`auxclick`, button 1) on the tab list's empty
   area (the press itself is kept from scrolling or moving the focus). It knows the
   gesture's binding from the state the browser pushes; only when the binding is
   `open_tab_from_clipboard` does it read the clipboard's text, inside that event
   handler, and it sends a gesture command with the text (at most 8 KiB, otherwise
   none).
2. The browser emits `gesture.sidebar_empty_middle_click` to receivers that subscribed.
   The event carries nothing about the clipboard, not even whether it held an address.
3. The browser runs the binding. Default: the built-in action `open_tab_from_clipboard`
   (`omnibox::clipboard_url`), which trims the text and opens it in a new tab only if
   it is one absolute `http` or `https` URL with a plain host and no credentials,
   whitespace, control or bidirectional formatting characters; anything else opens a
   blank tab with the address bar focused. Clipboard text is never logged, not in
   errors either (`commands::parse` does not repeat requests).
4. A plugin that wants a different behaviour contributes a command and suggests it as the
   gesture's binding; the user confirms the suggestion on the consent sheet or in the
   settings. The default is replaced only by the user, who can already bind the gesture
   to another built-in action or turn it off in the "Shortcuts" settings.

Which clipboard: the clipboard, not the primary selection. The product owner chose it,
which answers open question 5.

How it is read: by the UI page, with `document.execCommand("paste")` and a `paste`
listener. Findings with CEF 158 on Linux (Wayland, CEF's default there, and X11 with
`--ozone-platform=x11`):

- The Async Clipboard API is not available: the UI page is a `data:` URL, which is not
  a secure context, so `navigator.clipboard` is undefined. Giving the UI page a secure
  origin is a larger change to how it is loaded and trusted.
- `execCommand("paste")` works once the UI browser, and only it, is created with
  `BrowserSettings::javascript_access_clipboard` and `javascript_dom_paste` enabled
  (both are needed; with only the latter it returns false). Tabs keep the defaults and
  get `false` even inside a click (end-to-end test).
- Chromium hands the text over only while the page has transient user activation: a
  read about 6 s after the last input returns an empty string (end-to-end test). The
  UI page therefore cannot read the clipboard in the background, although its scripts
  are trusted anyway.
- The read returns the clipboard and not the primary selection: with different values
  in each (`wl-copy` and `wl-copy --primary`), the clipboard's came back.
- No permission prompt is involved, so the fail-closed permission handler of tabs is
  unchanged and the UI browser still has no permission handler.

A platform clipboard crate was the alternative. It would add a dependency with X11 and
Wayland back ends, read from a worker thread (reads wait for the owning application),
and on Wayland only a focused client receives the clipboard anyway. Chromium's own
clipboard code already handles both.

UNVERIFIED: Windows. Reading another application's clipboard was checked with
DevTools-driven input right after start, while the window had the focus; on Wayland
the compositor offers the clipboard only to a focused window, which a real click gives.
The end-to-end test puts its values on the clipboard from the UI page (`copy` inside a
DevTools-dispatched click) and restores the previous text afterwards.

### 14.4 Implementation (M1)

- `keymap.rs` replaces the fixed `commands::shortcut`. A unit test compares the
  default layer with the old table for every key code under every combination of the
  low modifier flags.
- Chords are stored and shown as text (`Ctrl+Shift+T`; `Plus` for the `=`/`+` key).
  User bindings live in `settings.json` as `"shortcuts": {"reload": ["Ctrl+R"]}` and
  replace that action's defaults; gesture bindings as `"gestures":
  {"sidebar_empty_middle_click": null}` (`null`: off). Both are validated when loaded:
  unknown actions or gestures, unreadable chords and conflicting chords are dropped with
  a warning each, and the rest of the file still loads.
- Deviation from 14.1: the user cannot bind every chord either. A chord is matched
  before any text field sees it, also in the browser's own fields, so a user binding
  needs Ctrl or Alt, or a function key; otherwise one binding could make typing
  impossible everywhere, including in the settings needed to undo it.
- `open_tab_from_clipboard` can be bound to gestures but not to keys: a hotkey is
  handled in the browser process, where no page has the user activation Chromium
  requires for the clipboard.
- Recording a shortcut happens in the browser process: while the settings wait for one
  (`Command::RecordShortcut`), the next key pressed in the UI page is taken as the new
  chord instead of running a shortcut, so even a chord that is already bound can be
  recorded and reported as a conflict. Escape cancels.
- Plugin suggestions, confirmation, the reserved set and the conflict list are in the
  keymap and covered by unit tests; nothing creates suggestions until plugin manifests
  are loaded.

## 15. Performance budgets and memory accounting

### 15.1 Targets

These are targets for the design, not measurements:

- No enabled plugin running: no additional process, and no measurable change in governed
  memory or idle CPU compared with no plugins installed. Verified with
  `tools/bench/memory.mjs` on the mixed tab sets, with and without a set of installed but
  idle plugins.
- Each running plugin host: one renderer. Its cost is UNVERIFIED; M0 measures a minimal
  host (empty page plus the SDK) and one that holds 1,000 events of state, and the
  budgets below are set from that run, stored in `results/`.
- Event emission with no subscribers: one atomic load per emission site (section 9.3).
- Menus, hotkeys and gestures: no plugin round trip on the UI thread, by construction.

### 15.2 Lazy loading and idle unloading

- Tier 0 plugins never start a renderer.
- Code plugins start on demand (section 6.4) and stop after 30 s without work.
- Components stay visible while the plugin is stopped, from the last tree held in the
  registry, so a widget does not keep its plugin running.
- A plugin can declare a periodic refresh (minimum 15 minutes), which wakes it on a timer;
  wake-ups are rate-limited and shown on its settings page.

### 15.3 Accounting and limits (Linux)

- Plugin host renderers are launched like tab renderers; `scope::renderer_launching`
  already moves every new renderer into its own cgroup (ADR 0001). The plugin host's
  renderer is identified with the same client-ID mapping used for tabs (frame identifiers
  start with the renderer client ID), and its cgroup is moved under
  `<scope>/plugins/<id>`.
- Per-plugin memory is read from that cgroup and shown on the plugin's settings page.
- Each plugin cgroup gets `memory.high` (throttle) at its budget and `memory.max` at twice
  the budget; the values come from M0's measurements. A host killed at `memory.max` is
  reported as "stopped: exceeded its memory limit".
- The governor counts plugin memory inside the browser's budget. Over budget, it stops
  idle-eligible plugin hosts (least recently used first, never one whose surface is
  visible) before discarding background tabs.
- Other platforms: no per-plugin accounting or limits. The plugin settings page says
  "memory limits for plugins are not supported on {os}", as the project does for every
  platform-specific feature, never a silent no-op; plugins still run, with the idle unloading above.

### 15.4 CPU

- Hosts that stop acknowledging batches or pings are closed (section 6.4).
- On Linux the plugin cgroups can get a `cpu.max` quota (initially 20 % of one core
  per plugin); effect on responsiveness is UNVERIFIED.

## 16. Built-in features as first-party plugins

First-party plugins use the same manifest, contribution registry, permission
declarations and event subscriptions, but are compiled into the browser (Tier 0 data in
Rust, components in the UI page) and are trusted. They prove the API's shape without
paying a renderer each. A test plugin in the end-to-end fixtures runs as an isolated
Tier 1 plugin to exercise the host path.

Candidates:

| Feature | Today | As first-party plugin |
|---|---|---|
| Clock, media and theme cards | `ui/src/widgets.tsx` | `sidebar.widgets` cards with Tier 0 bindings |
| Context menus | `menus.rs` entries bound to `menu_actions.rs` | built-in contributions in the same table |
| Middle-click on empty sidebar space | not implemented | gesture binding to `open_tab_from_clipboard` |
| New-tab page search box and tiles | `error_page.rs` | `newtab.tiles` contribution |
| Keyboard shortcuts | `commands::shortcut` | built-in keymap layer |
| Appearance, search, downloads, privacy settings categories | `settings.tsx` | stay built-in; they use `custom` and `folder` items that third-party plugins cannot |

Not plugins: the tab governor, the startup guard, ad blocking (`shield`), permission
prompts, downloads saving, the address bar, profile and settings storage. They are
security- or memory-critical and need privileges no plugin capability gives.

Which first-party features should instead run isolated, to exercise Tier 1 in daily use
at the cost of a renderer each, is an open question.

## 17. Distribution, signing and updates

- **Development**: `--load-plugin=<dir>` loads an unpacked plugin. `guard` refuses it on
  the real profile, as it refuses `--load-extension`; it works only with a throwaway
  `--user-data-dir`.
- **Installation**: only through the browser's install flow (a file chosen by the user,
  then the consent sheet). A package dropped into the profile directory is not loaded.
- **Package integrity**: the install records the package's file hashes and the granted
  capabilities. Packages are checked against those hashes when loaded and on every file
  read by the scheme handler; a mismatch disables the plugin with a visible error.
- **Signing**: distributed packages carry an Ed25519 signature over the manifest and the
  file hashes. A plugin's identity is bound to its signing key at installation; updates
  must be signed by the same key, and a key change is a new installation with new
  consent. The signature library is a dependency decision (dependency policy and an ADR).
- **Updates**: off by default. A plugin can declare an HTTPS update URL; the browser
  checks it at most daily, verifies the signature, and asks again if the update requests
  new capabilities. No remote code is loaded outside this flow; plugin pages cannot load
  remote scripts (CSP).
- **Tamper detection**: if the set of installed plugins, their hashes or their grants
  change outside the install flow, the browser disables the affected plugins and says so
  at startup. Without a key the user's account cannot read, same-user malware could
  rewrite the install records consistently; with `vault`, the records are sealed with a
  `vault`-held key so that rewriting them is detected. Until `vault` exists, third-party
  installation on the real profile stays off.
- **Store**: none planned in the first versions (open question).

## 18. Threat model addendum (proposed)

`docs/security/threat-model.md` does not exist yet. When it is written, it should include
this section; until then this is the plugin system's threat model.

### 18.1 Assets

Browsing data (addresses, titles, history, downloads), page content, clipboard, cookies
and credentials (held by Chromium and, later, `vault`), the privileged UI bridge, the
user's trust in the browser's interface, memory and CPU.

### 18.2 Adversaries

1. A malicious plugin author, or a legitimate plugin turned malicious by an update or a
   stolen signing key.
2. A web page attacking a plugin (data a plugin fetches or displays, messages to surfaces).
3. A compromised plugin renderer (renderer exploit through plugin code or fetched data).
4. Same-user malware (infostealer) trying to use the plugin system for persistence or
   exfiltration.
5. Out of scope, as for the whole browser: root or admin malware.

### 18.3 Threats and mitigations

The tests named here do not exist yet; they are the tests the roadmap (section 19)
adds.

| Threat | Mitigation | Planned test |
|---|---|---|
| Plugin issues browser `Command`s | No `cefQuery` in plugin pages; separate router; `PluginRequest` only; capability check per request | e2e: plugin cannot call `cefQuery`; `cefQuery`-shaped messages from a plugin are refused |
| Plugin code runs in or shares a process with the UI page | Separate browser and origin; process placement checked | e2e: host PID differs from UI, divider and tab PIDs |
| Plugin reads browsing data without consent | Grades, consent sheet, event redaction, default-off High-grade events | unit: `redact` over every event kind and grade; unit: `required_capability` over every request |
| Plugin exfiltrates what it reads | No network without `network:<host>`; CSP plus request handler; consent sentence for read+network | e2e: fetch to an ungranted host fails; to a granted host succeeds |
| Plugin loads remote code | CSP `script-src 'self'`; scheme handler serves only hashed package files | e2e: remote script and `eval` blocked; modified file refused |
| Plugin spoofs browser interface or prompts | Declarative components rendered by the browser; attribution frame; reserved icons and slots; no page overlays | unit: component validation rejects reserved icons and oversized trees; e2e: plugin components carry the frame |
| Plugin phishes credentials in its components | No password fields; "typed text goes to plugin" note; attribution | unit: schema rejects password inputs |
| Plugin acts as a keylogger | Only its own hotkey events; no key stream; typed text in browser UI never emitted | unit: keymap delivers to the binding's owner only |
| Plugin abuses clipboard | Read only with Critical grant during a gesture on its own contribution | unit and e2e |
| Plugin denies service (memory, CPU, events, tabs) | cgroup limits (Linux), watchdog, rate limits, bounded queues, tab-opening limits | unit: queue overflow and rate limits; e2e: hung plugin closed |
| Page attacks a plugin through data | Plugins render through components (text only); CSP in hosts and surfaces; no `unsafe-inline` | e2e: injected markup in plugin data renders as text |
| Same-user malware drops or modifies a plugin | No loading from the profile without the install flow; hash checks; startup notice; sealed records with `vault` | e2e: package changed on disk is disabled with a notice |
| Stolen signing key pushes a malicious update | Updates off by default; new capabilities need new consent; admin policy can pin signers | unit: update with new capabilities requires consent |
| Plugin weakens Chromium protections | No capability touches switches, sandbox, site isolation or DevTools; `guard` unchanged | review; `guard` tests |

### 18.4 Residual risks

- A plugin granted `tabs.urls` and a network host can send every address the user visits
  to that host. The consent sheet says so; the browser cannot tell legitimate from
  malicious use.
- Same-user malware can modify plugin packages and records before `vault` exists, and
  can always modify the browser binary itself; defending against that is out of scope.
- The isolation of plugin hosts depends on CEF's process placement for custom schemes
  (UNVERIFIED until M0).

## 19. Roadmap

Each milestone ends with its tests passing, formatting, lints and the end-to-end test
clean, and the docs, ADRs and `CHANGELOG.md` updated for user-visible changes.

### M0. Spikes and measurements

Questions that decide whether the design holds, answered on a throwaway branch.

- Custom `plugin://` scheme: does a page on it get its own renderer, separate from the
  UI page, the divider and tabs, under CEF 158's site-per-process?
- Windowless browser versus hidden overlay browser view for hosts; effect of
  `windowless_rendering_enabled` on the other views.
- A second message router with another function name, injected only into marked browsers.
- Memory of a minimal plugin host and of one with state, with `tools/bench/memory.mjs`.
- Clipboard (and primary selection) reading from the browser process. Answered in
  section 14.3: the UI page reads the clipboard during the gesture.

Acceptance: a written answer to each question in this document (replacing the UNVERIFIED
marks), and a run in `results/` for the memory question.

### M1. Event bus and keymap core (no plugin code)

Implemented (sections 9.5 and 14.4), except the benchmark.

- `events.rs`: the `Event` enum with `ts-rs` export to the SDK bindings; `redact`.
- `bus.rs`: subscriptions, per-kind flags, per-plugin bounded queues with coalescing and
  overflow notice, flush scheduling. Pure logic with an injected clock.
- `keymap.rs`: replaces `commands::shortcut` with the same default bindings, layers,
  reserved set and conflict listing.

Acceptance and tests:
- unit: every default shortcut maps to the same command as before (iterating over the
  previous table);
- unit: a plugin suggestion is inactive until confirmed and never displaces a built-in
  or user binding; reserved chords, unmodified printable keys and `Shift` plus a
  printable key refuse plugin bindings (iterating over the reserved list);
- unit: `redact` over every event kind and grade; queue overflow produces exactly one
  `events_dropped` with the right count; coalescing keeps the last event per key;
- unit: every `Command` variant maps to an event or a documented silent entry;
- benchmark: idle CPU and governed memory unchanged with the bus compiled in and no
  subscribers (run stored in `results/`).

### M2. Contribution registry and declarative contributions

Implemented so far: gestures from the UI page and the middle-click default, with the
end-to-end checks listed below for them (section 14.3).

- Contribution registry in Rust; gestures from the UI page; the middle-click default.
  Menus as data for pages and the interface, `when` predicates and per-menu native ids
  already exist (`menus.rs`, ADR 0006): plugin entries join that table, with the
  per-plugin limit and submenu overflow of section 13.2.
- First-party plugins: widgets, new-tab tiles.
- Settings categories built from schemas (no third-party code yet), new `string` and
  `list` item kinds.

Acceptance and tests:
- unit: per-plugin limit and submenu overflow in menus (the predicate parser, assembly
  order and native id mapping are tested in `menus.rs`);
- unit: schema validation and migrations (golden tests with hand-written values);
- e2e (`tools/e2e/smoke.mjs`): middle-click on empty sidebar space opens a blank tab, and
  a tab with the URL when the clipboard holds an `https` URL; a `javascript:` or `file:`
  clipboard value opens a blank tab; built-in menu entries still work.

### M3. Isolated plugin host (development only)

- `plugin://` scheme and handler, package loading from a directory, `--load-plugin`
  refused by `guard` on the real profile, plugin host client and handlers, `pluginQuery`
  router, `PluginRequest` with `required_capability`, rate and size limits, lifecycle and
  watchdog. A fixture plugin in `tools/e2e/`.

Acceptance and tests:
- unit: manifest parsing with hostile input (path traversal, symlinks, duplicate keys,
  odd casing, oversized values); `required_capability` over every request variant;
- unit (`guard`): `--load-plugin` refused on the real profile, in every spelling the guard
  already tests for switches;
- e2e: `typeof cefQuery` is `undefined` in the plugin host; requests without grants get
  `403`; the host's PID differs from the UI, divider and tab PIDs; navigation away from
  the plugin origin, popups and downloads are refused; remote script and `eval` are
  blocked; a fetch to an ungranted host fails; a hung plugin is closed and reported; a
  crashed plugin is reported; the browser still exits cleanly.

### M4. Permissions, consent and event delivery

- Consent sheet, optional capability prompts, gesture-scoped grants, event switches,
  revocation, audit counts, admin policy file.
- Event delivery to hosts with acknowledgements; lazy start on `wake` events, idle stop.

Acceptance and tests:
- unit: consent text lists every capability of the manifest and the read-plus-network
  sentence when it applies; policy file refused when not root-owned or writable by others;
- e2e: the fixture plugin receives `tab.created` only after the grant and only with the
  fields of its grade; revoking stops delivery; a plugin with `wake: false` receives
  nothing while idle; idle hosts stop after the timeout and start again on a `wake` event.

### M5. Interface components and surfaces

- Component vocabulary, validation and rendering in the UI page; slots; attribution
  frames; theming and motion; drop targets; popovers; Tier 2 surfaces in
  `sidebar.panel`.

Acceptance and tests:
- unit: component validation (node and depth limits, reserved icons, no password inputs,
  text-only content), patch application;
- e2e: plugin card renders with its frame, follows the theme, stays visible after the host
  stops; markup in plugin text renders as text; a surface exists only while its panel is
  open and is closed with it; the UI page's CSP is unchanged (no `'unsafe-inline'`).

### M6. Memory accounting and governor integration (Linux)

- Plugin cgroups under the scope, per-plugin memory display, `memory.high` and
  `memory.max`, governor stopping plugin hosts before discarding tabs.

Acceptance and tests:
- unit (governor): with plugin facts present, idle plugin hosts are stopped before
  background tabs are discarded; visible surfaces are never stopped;
- e2e (`tools/e2e/governor.mjs`): a plugin allocating past its limit is stopped and
  reported, and tabs are unaffected;
- benchmark: governed memory with 0, 3 and 10 installed plugins, idle and running, stored
  in `results/`; the budgets in section 15 updated from it.

### M7. Persistent storage and configuration (needs `vault`)

- Per-plugin encrypted stores, quotas, `config.json` for plain preference keys.

Acceptance and tests:
- unit: plain persistence refused for `string`, `url` and `list` keys; quotas enforced;
- integration: a plugin's store is unreadable without the `vault` key and with another
  plugin's key; uninstalling removes the files.

### M8. Packaging, signing, installation and updates

- Package format, Ed25519 signatures, install flow on the real profile, update checks,
  tamper detection, admin signer pinning. Needs decisions on the open questions in
  section 22 and an ADR for the signature dependency.

Acceptance and tests:
- unit: signature verification with hostile input (truncated, wrong key, reordered
  hashes); update with new capabilities requires consent; key change is refused as an
  update;
- e2e: a package modified after installation is disabled with a notice at startup; a
  package copied into the profile without installation is not loaded.

### Later

- Page access (`page.read`) for the active tab after an explicit user action, through an
  isolated world created with the DevTools protocol (`Page.createIsolatedWorld`), which is
  experimental: code using it checks the result and fails visibly, and a test covers it
  so that a CEF bump catches changes.
- Page overlays, if the open question is settled.

## 20. Risks

| Risk | Effect | Mitigation |
|---|---|---|
| CEF puts plugin origins in the UI's or a tab's renderer | Isolation broken | M0 check; no Tier 1 until it holds; e2e keeps checking |
| A plugin host costs too much memory | Memory goal missed with common plugin sets | Tier 0 first; idle stop; budgets from M0; governor stops hosts |
| Windowless rendering affects the other views | Regressions in drawing or memory | M0 check; hidden view fallback |
| Event emission on hot paths costs UI-thread time | Jank while pages load | Subscriber flags; coalescing; batched flush; benchmark in M1 |
| The API becomes a compatibility burden | Slower changes for two maintainers | `api` version; small surface; first-party plugins exercise it before third parties |
| Declarative components are too limited | Plugins ask for surfaces everywhere, costing renderers | Extend the vocabulary from real plugin needs; surfaces limited per plugin |
| Spoofing through allowed text and icons | Users trust plugin UI as browser UI | Attribution frames; reserved icons and slots; review of the vocabulary |
| Experimental DevTools methods change in a CEF bump | Page access breaks | Later milestone only; a test covers each method so a bump catches it |
| Same-user tampering before `vault` | Persistent malicious plugin | Third-party installation off on the real profile until `vault` |
| Clipboard reading needs a new dependency | Dependency review | Settled without one: the UI page reads it (section 14.3) |

## 21. Out of scope

- Chrome extensions and WebExtensions APIs; `--disable-extensions` stays.
- Native code plugins (shared libraries) and plugins running in the browser process.
- Plugins that block, redirect or modify web requests, or inject scripts or styles into
  pages (content scripts).
- Access to cookies, credentials, form data, `vault`, HTTP cache, DevTools, process flags
  or the file system.
- Remote code loading outside the signed update flow.
- A plugin store, plugin sync between devices, and payments.
- Gestures over page content.
- Defending against root or admin malware, and preventing same-user malware from modifying
  the browser's files (detection only, section 17).

## 22. Open questions

These need a human decision before the milestones that depend on them:

1. Distribution: is there a store or a curated list, who runs it, and who reviews plugins?
   (M8)
2. Signing authority: plugin-author keys only, or also a project key that marks reviewed
   plugins? How are project keys held? (M8)
3. Do third-party code plugins (Tier 1) ship before `vault` exists, on throwaway profiles
   only, or not at all? (M3, M4)
4. Licence of the plugin SDK and of the manifest format specification.
5. Answered: middle-click on empty sidebar space reads the clipboard, not the primary
   selection (section 14.3).
6. Dogfooding: should some first-party features run as isolated Tier 1 plugins in daily
   use, at a renderer each, to keep the host path exercised? (M3)
7. Page overlays: allowed at all, and if so with which limits (no input, attribution,
   only over the plugin's own surface)? (later)
8. Product name and plugin ID namespace: `plugin://` origins and the policy file path use
   the working name `northlight-browser`.
9. Should the reserved hotkey set be configurable by admin policy?
10. Top bar: should the window gain a bar above the page area that plugins can
    contribute to, at the cost of a new view (and, as an overlay browser view, a
    renderer)? (later)
