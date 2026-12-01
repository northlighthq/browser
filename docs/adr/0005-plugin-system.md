# 0005. Plugin system: isolated plugin hosts, declared capabilities, typed event bus

Status: Superseded by 0018 (`docs/adr/0018-wasm-plugin-host.md`)
Date: 2026-11-29

## Context

The browser is to gain a plugin and widget system: plugins contribute interface (sidebar,
top bar, new-tab page, settings, context menus, popovers, status areas, widgets), their
own settings, context-menu entries, hotkeys and gestures, and react to browser events.
The full design is in `docs/plugins.md`; this record captures the three decisions that
are expensive to reverse: where plugin code runs, how it is authorized, and how events
reach it.

Facts that constrain the choice:

- The UI page holds the privileged bridge. `UiQueryHandler` (`shell/`) accepts every
  `Command` from the main frame of the UI browser, including closing tabs, navigating
  and changing settings. Any code running in that page can do the same. The header of
  `ui/src/widgets.tsx` already states that user widgets must never run there.
- A restricted bridge already exists: the split view divider is a separate browser
  view whose queries are checked in the browser process and limited to one command,
  `DragSplit`; everything else gets `403` (ADR 0002, `UiQueryHandler`).
- CEF's message router takes the name of the injected JavaScript function as
  configuration (`MessageRouterConfig::js_query_function` in the pinned `cef` crate), so
  a second router can give another kind of page a differently named function, and
  the renderer side injects it only into browsers marked through `extra_info` (as
  `renderer_is_ui` does for the UI page and the divider).
- Chromium's extension system is switched off: `tuning.rs` adds `--disable-extensions`
  and `--disable-component-extensions-with-background-pages`: with extensions on, one
  blank tab took two more processes and 58.6 MB more PSS
  (`results/fixed-blank-2026-11-29` against `results/fixed-blank-noext-2026-11-29`).
  `guard` refuses `--load-extension` on the real profile. Reusing WebExtensions would
  undo both.
- The pinned `cef` crate exposes what isolated plugin pages need: custom schemes
  (`App::on_register_custom_schemes`, `register_scheme_handler_factory`), separate
  request contexts (`request_context_create_context`) and windowless browsers
  (`browser_host_create_browser_sync`; windowless rendering needs the global
  `Settings::windowless_rendering_enabled`).
- Every extra renderer costs memory, and low resident memory is one of the browser's
  two goals. The cost of a renderer showing a small local page has not been measured
  in this browser: `results/fixed-blank-noext-2026-11-29` lists four renderers
  (95.6 MB PSS together) without saying which page each one hosted, and ADR 0002 marks
  the UI renderer's memory UNVERIFIED.
- Browsing data must not be written to disk in plain text (ADR 0003), and security
  settings are read only from admin-owned locations, never from the user-writable
  profile.
- Browser state lives on the CEF UI thread and CEF calls can re-enter handlers, so
  state changes are posted as tasks (`shell/mod.rs` module docs). Nothing may block the UI
  or IO thread.
- Extension systems are a known channel for persistence and data theft, which is
  what the browser's security strategy targets.

Options considered for running plugin code:

1. In the UI page (as JavaScript modules or iframes of it). No extra renderer, but a
   plugin, or a renderer exploit through it, would hold the full bridge. Rejected.
2. Chromium extensions (Manifest V3). Mature APIs, but disabled for measured memory
   and attack-surface reasons, and they grant page access in ways this project would
   have to audit rather than design. How much of their interface (action buttons,
   popups, permission dialogs) CEF's Alloy style provides is UNVERIFIED. Rejected.
3. Native code (shared libraries loaded by the browser process). Full process
   privileges, no sandbox. Rejected.
4. WebAssembly in the browser process (an embedded runtime). Isolation from the
   process depends on the runtime, adds a large dependency, and the browser process
   is the most privileged one. Rejected.
5. Web pages of their own, one per plugin, in separate sandboxed renderers, talking to
   the browser through a capability-checked bridge. Costs a renderer per running
   plugin; keeps Chromium's sandbox and site isolation as the boundary. Chosen, with
   tiers that avoid running plugin code at all where data suffices.

## Decision

Plugins are packages with a manifest. What they declare as data is executed by the
browser; what needs code runs in a sandboxed plugin host page of its own, never in the
UI page and never as a Chromium extension. Every plugin request and every event
delivery is checked in the browser process against capabilities the user granted.

**Execution tiers.**

- Tier 0, declarative: menu entries, hotkeys, gestures, settings schemas, widget cards
  and new-tab tiles described as data and bound to built-in commands or to a plugin's
  own commands. The browser renders and evaluates them; no plugin code runs and no
  renderer is started.
- Tier 1, plugin host: a plugin with code gets one windowless browser on its own
  origin `plugin://<plugin-id>/`, served by a scheme handler from its verified package,
  in its own request context (in memory, no cookies or storage shared with web
  content or other plugins), with a fixed Content-Security-Policy (no remote scripts,
  `connect-src` limited to hosts the user granted). It is started on the first
  permitted event or command and closed after a period without work, as Chromium does
  with idle service workers. Its interface stays visible while it is closed, because
  the browser keeps the last component tree it sent.
- Tier 2, surfaces: a plugin that needs its own pixels (canvas, video) gets a browser
  view on its origin, placed by the browser inside a slot and framed with the plugin's
  name. It exists only while shown.

**Bridge.** Plugin pages get a function with another name than `cefQuery` from a
second message router, injected only into browsers marked as plugin hosts. The browser
process maps the calling browser's identifier to a plugin, never trusting an identity
the page reports, and accepts only `PluginRequest` messages, a type separate from
`Command`. One pure function maps each request to the capability it needs; requests
without a grant fail with `403` and are counted. Plugins cannot send `Command`s; the
divider's allowlist is the precedent.

**Permissions.** A plugin's manifest declares the capabilities it may ask for and the
events it wants. The user grants capabilities at installation or on first use, can
revoke each one, and sees which plugin read which kind of data. Capabilities are
graded by what they reveal; full addresses, page content and clipboard reads are the
highest grade, and any reading capability combined with network access is shown as
the ability to send that data away. Cookies, saved credentials, the `vault`,
other plugins' data and process flags are never exposed. Admin policy (allow, deny,
required signers) is read only from an admin-owned location.

**Event bus.** Events are a Rust enum (`ts-rs` generates the TypeScript for the plugin
SDK, separate from the UI page's bindings). They are notifications, delivered after
the fact; plugins cannot delay or cancel browser actions. Where users want a different
behaviour, a gesture or hotkey is bound to another command. Emission checks a
per-kind subscriber flag first, so an event nobody receives costs a lookup; delivered
events are redacted to the plugin's grants, queued per plugin in bounded queues with
coalescing and an explicit dropped-events notice, and flushed in batches from posted
UI-thread tasks through each plugin's persistent query.

**First-party features.** Built-in widgets, menu entries and gestures are expressed
through the same manifest and contribution registry. They are compiled into the
browser and trusted, so they do not pay for a plugin host each.

**Platform scope.** Plugin hosts run wherever CEF runs. Per-plugin memory accounting
and limits use the delegated cgroups of ADR 0001 and exist on Linux only.

## Consequences

- Plugin code is separated from the browser by Chromium's renderer sandbox and from
  the UI page by a process boundary and a separate bridge. This holds only if a plugin
  origin never shares a renderer with the UI page or a tab; that is UNVERIFIED for a
  custom scheme in CEF 158 and is the first thing to test (a plugin host's process ID
  must differ from the UI's and every tab's).
- Each running code plugin costs a renderer. The amount is UNVERIFIED; it is measured
  with `tools/bench/memory.mjs` before any budget is published. Tier 0 and idle
  unloading keep the number of running hosts low, at the price of start-up latency on
  the first event after an idle period.
- Plugins cannot veto or rewrite navigations, requests or user actions. This rules out
  request-blocking plugins (ad blocking stays in `shield`) and keeps the UI and IO
  threads free of plugin round trips.
- `commands::shortcut` becomes a table with user overrides and a reserved set;
  context menus become data assembled from contributions, the basis for custom menus
  on every surface.
- Plugin storage that may hold browsing data stays in memory until `vault` exists;
  third-party installation on the real profile waits for signing and tamper detection.
  Until then code plugins load only on throwaway profiles, through a switch `guard`
  refuses on the real profile.
- Windowless plugin hosts require enabling windowless rendering globally; its effect on
  the other views and on memory is UNVERIFIED. A hidden browser view is the fallback.
- The API surface (events, requests, components) becomes a compatibility promise to
  plugin authors and grows the review load for two maintainers.
- Security-sensitive: adds a process kind, a bridge, a custom scheme and a permission
  system. Both maintainers review before merge, and the threat model must cover
  plugins once `docs/security/threat-model.md` exists.
- Revisit if a plugin host costs so much memory that common plugin sets break the
  memory goal, if CEF cannot keep plugin origins out of the UI and tab renderers, or if
  CEF gains an isolated-world or extension mechanism that gives the same guarantees
  at lower cost.
