# Plugins: WASM host API

Status: proposed design. Types: crate `ipc` (`PluginRequest`, `Response`, `Delivery`,
`Start`); guest bindings: crate `sdk`. Capabilities: [permissions](permissions.md). This
specification is licensed MIT or Apache-2.0 at the user's choice, like `ipc` and `sdk`.

## 1. ABI

A plugin's logic is one core WebAssembly module (no component model, no WASI). The ABI
is deliberately small: everything except clocks, randomness and logging is a message.

Exports the module must provide:

| Export | Signature | Called |
|---|---|---|
| `memory` | linear memory | |
| `nl_alloc` | `(len: i32) -> i32` | By the host, to get a buffer in guest memory for a message; 0 means failure (the invocation traps as `memory`) |
| `nl_start` | `(ptr: i32, len: i32) -> i32` | Once after instantiation, with a JSON `Start` |
| `nl_handle` | `(ptr: i32, len: i32, data_ptr: i32, data_len: i32) -> i32` | Once per delivery, with a JSON `Delivery` and, when the delivery announces an attachment (a response body, a screenshot), its bytes in a second buffer from `nl_alloc` (`0, 0` otherwise); a non-zero result is logged as a guest error |

Imports the host provides, module name `nl`:

| Import | Signature | Does |
|---|---|---|
| `nl_send` | `(ptr: i32, len: i32, data_ptr: i32, data_len: i32) -> i32` | Queues a JSON `{"call": u32, "request": PluginRequest}` with optional bytes (a request body; `0, 0` for none). Returns 0, or an error code at once: 400 (does not parse), 413 (message over 256 KiB or bytes over the request's limit), 429 (32 calls outstanding). Never blocks; the answer arrives later as a `reply` delivery |
| `nl_log` | `(level: i32, ptr: i32, len: i32)` | Log line (UTF-8, cut at 2,000 characters) |
| `nl_monotonic_ms` | `() -> i64` | Monotonic milliseconds since the instance started |
| `nl_wall_ms` | `() -> i64` | Wall-clock milliseconds since the Unix epoch, rounded to 1 s (enough for a clock widget, coarse for timing attacks) |
| `nl_random` | `(ptr: i32, len: i32)` | Fills with random bytes from the operating system, at most 256 per call |

The `nl_` prefix and module name follow the product's working name and are fixed per
`api` version, not renamed with the product.

Rules:

- The host reads guest memory only within `memory`'s bounds and copies messages out
  before acting; a pointer or length outside the memory traps the invocation.
- The host parses and size-checks every guest message itself (with the `ipc` decoder)
  before forwarding it, and answers 400 or 413 to the guest; a malformed guest message
  therefore never reaches the browser as a protocol violation, which would kill the
  host for every plugin.
- Every invocation runs to completion within its fuel. No import blocks, so an
  instance never holds a worker while waiting for the browser.
- `memory.grow` past the instance's memory limit traps as `memory`; it does not return
  -1. `nl_random` asked for more than 256 bytes traps as `other`. A non-zero result of
  `nl_start` fails the load (`load_failed` with `trap`), and the requests it made are
  dropped with the instance.
- The SDK hides the ABI: requests are `async` functions, and a small executor in the
  guest polls its futures on every delivery (`reply`, `events`, `timer`, ...).
- Non-Rust authors implement the four exports and the JSON messages; the `ipc` crate
  exports a JSON Schema of every message for them (developer-experience, section 2).
- A JavaScript engine compiled to this ABI was built in the plugin runtime spike
  (`spikes/plugin-runtime/guests/qjs`: QuickJS-ng through `rquickjs`, 1.2 MB of
  WebAssembly). It needs nothing beyond the imports above except one: `rquickjs`'s
  shim for `wasm32-unknown-unknown` imports `env.__rquickjs_host_now_us` for its
  clock, which the rule above refuses. An engine shipped with the browser takes its
  clock from `nl_monotonic_ms` instead. Two engine facilities must stay out of reach
  of package contents:
  - QuickJS loads bytecode without checking it, so only bytecode the host compiled
    itself may be loaded;
  - a snapshot of an initialised engine (Wizer) fixes the engine's hash and
    `Math.random` seeds, which would then be the same in every instance.

### 1.1 JavaScript

A JavaScript plugin's logic is one ES module of source text, run by the JavaScript host
(`plugin-host-js`, [process-model](process-model.md), section 4) in QuickJS-ng. It is
the same ABI with JavaScript values in place of pointers:

| The module exports | Called |
|---|---|
| `start(start: string)` | Once after the module is evaluated, with the JSON `Start` |
| `handle(delivery: string, data?: Uint8Array)` | Once per delivery, with the JSON `Delivery` and, when the delivery announces an attachment, its bytes |

| The global `nl` has | Does |
|---|---|
| `nl.send(json: string, body?: Uint8Array): number` | `nl_send` |
| `nl.log(level: number, text: string)` | `nl_log` |
| `nl.monotonicMs(): number` | `nl_monotonic_ms` |
| `nl.wallMs(): number` | `nl_wall_ms` |
| `nl.random(n: number): Uint8Array` | `nl_random`; `n` outside 0 to 256 throws a `RangeError` |

Rules beyond section 1:

- Both exports must be functions, or the load fails as `invalid_module`. What they
  return is ignored; an exception that escapes them is a trap (`other`, its name and
  message logged as an error line).
- Promise jobs queued by an invocation run before it ends, under its deadline, so
  `async` code works as long as it settles within the invocation; a promise waiting
  for a reply settles in the invocation that handles the `reply` delivery.
- The module imports nothing: static imports fail the load as `missing_import`,
  `import()` rejects. `eval`, `Function` and the constructors of async and generator
  functions throw. The language and its standard objects are there (with `Date` in the
  host's time zone, `Math.random`, typed arrays, `Proxy`, `Map`, regular expressions,
  JSON, promises); nothing of the web or of Node is (no `setTimeout`, `fetch`,
  `console`, `WeakRef`, `performance`). `Atomics.wait` throws.
- Packages carry source, never QuickJS bytecode (the host refuses it).
- The JavaScript SDK's `logic()` provides both exports for logic widgets and turns
  requests into promises ([widgets](widgets.md), section 1.2).

## 2. Start

`Start` tells an instance what it may do, so plugins can adapt without probing:
`api`, `granted` (capability names), `config` (its settings values), `widgets` (placed
copies: widget id, instance key, placement, size class), `theme` (`light`, `dark`),
`reduced_motion`, `locale` (BCP 47 tag of the interface), `reason` (what woke it).
It carries no plugin id, path, user name or browsing data.

## 3. Requests and the capabilities they need

Each request is one variant of `PluginRequest`. The capability column is what
`plugins::broker::required_capability` returns; "own" means the plugin's own resources,
no grant needed. Limits are initial values.

### 3.1 Own resources

| Request | Capability | Limits and rules |
|---|---|---|
| `ack { batch }` | own | Acknowledges an event batch |
| `events_set { kinds }` | own | Turns declared event kinds on or off at run time; undeclared kinds are refused |
| `widget_render { widget, instance_key?, tree }` | own | Full component tree for a widget (all copies, or one); validated as in [components](components.md); 50 updates per second per plugin, coalesced per frame |
| `widget_patch { widget, instance_key?, patch }` | own | Keyed patch of the last tree |
| `widget_badge { widget, instance_key?, text?, tone }` | own | Up to 3 characters, for compact placements |
| `modal_open { modal, tree, size, gesture }` | own | Needs the `gesture` token of a `command` or `component_action` delivery less than 2 s old; one modal per plugin at a time ([components](components.md), section 6) |
| `modal_update { modal, tree }`, `modal_close { modal }` | own | Only its own open modal |
| `menu_open { anchor, items, gesture }` | own | A popup menu anchored to the plugin's own control, during a gesture ([components](components.md), section 6) |
| `storage_get/set/delete/list/usage` | own | [storage-and-network](storage-and-network.md); 423 while the store is locked |
| `config_get` | own | Its configuration values (also in `Start`) |
| `timer_set { timer, after_ms, every_ms? }`, `timer_clear { timer }` | own | At most 16 timers per plugin. Timers belong to the plugin, not to its instance: one that fires while the plugin is unloaded wakes it. Minimum 1 s while one of the plugin's widgets is visible and 60 s otherwise (and 1 s during an agent session); a shorter timer is refused with 400, and a repeating one set while a widget was visible fires at most once a minute after it is hidden |
| `capability_request { capability, gesture }` | own | Asks for an optional capability declared in the manifest, during a gesture; sensitive ones open the hold-to-confirm sheet |
| `settings_open` | own | Opens the plugin's settings category, during a gesture |

### 3.2 Browser state

| Request | Capability | Limits and rules |
|---|---|---|
| `notify { text, actions? }` | `notify` | Status-area notice with the plugin's icon; at most 1 per 10 s per plugin |
| `tabs_list { workspace? }`, `tab_get { tab }` | `tabs.read` | Fields beyond ids and state need `tabs.origins` or `tabs.urls` (redacted like events) |
| `tab_open { url, workspace?, background }` | `tabs.write` | `http` and `https` only, checked like the address bar; 10 per minute; opens in the default session, never in a private session or a container |
| `tab_close`, `tab_activate`, `tab_move`, `tab_pin`, `tab_mute` | `tabs.write` | 60 per minute; on private tabs only with `tabs.private` ([ADR 0062](../adr/0062-private-tabs-and-plugins.md)) |
| `workspaces_list`, `groups_list` | `workspaces.read` | A group named after the site of one of its tabs (the name a group formed by a link gets) is listed as "Group" without `tabs.origins` or `tabs.urls` |
| `workspace_create/rename/style`, `group_create/rename/recolour` | `workspaces.write` | 30 per minute |
| `downloads_list` | `downloads.read` | This session's downloads, oldest first, at most the newest 100 (`downloads`: `{download, name, state, received, total, origin}`; `state` is `running`, `paused`, `interrupted`, `completed` or `canceled`; `total` is negative without a size; `origin` is `null` for a page or print the browser saved itself and for an address that is not `http(s)`). File names and origins only, never paths or addresses; downloads, saved pages and prints from private tabs, from protected containers' tabs the plugin was not allowed ([ADR 0065](../adr/0065-protected-containers-and-plugins.md)), or from a page the browser could not place, are never listed, and no `download.*` event names them |
| `history_query { text?, limit }` | `history.read` | The session's history (`history.rs`), at most 100 rows per call |
| `shield_page { tab }` | `shield.read` | Counts per request type; hosts also need `tabs.origins` |
| `clipboard_write { text, gesture }` | `clipboard.write` | During a gesture on the plugin's own control; at most 64 KiB |
| `theme_apply { theme }` | `theme.apply` | One of the plugin's own themes by id (403 for any other, 404 when not in the gallery); refused with 400 when the user's overrides do not fit it; at most 10 per minute ([ADR 0031](../adr/0031-theme-layouts-and-part-styles.md)) |
| `page_snapshot { tab, gesture }` | `page.read` | The structured snapshot of [automation](automation.md), section 4, once per gesture on that tab (a command from the page's menu or a widget control while the tab is active), without an automation grant |
| `omnibox_suggestions { input, rows }` | `omnibox.keyword` or `omnibox.suggest` | Answer to the `omnibox_input` delivery numbered `input`; at most 6 rows (`{title, detail?, icon?, score?, key? \| url?}`), attributed to the plugin and ordered by `score` (0 to 100, 50 when absent; rows of equal score keep the plugin's order). In keyword and prefix mode they replace the list. For live input ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)) the browser's own first row, the one Enter acts on, stays first; the plugin's best two rows go in one region right below it, at most three plugin rows in all, when the answer comes within 150 ms of its input, and at the end of the list when it comes later, so that no row under the pointer or the selection moves; only the first answer to each input counts. An answer to older input, or later than 2 s for live input, is dropped. `icon` names the browser's icon set or a PNG in the package. A package PNG is shown: when the plugin loads, the browser takes the PNGs of its package (or unpacked directory) that a row could name, at most 32 KiB each before decoding and 32 in all, keeps those of at most 64 pixels a side by their header, and decodes and re-encodes them in the browser process; no image travels in a message. A row naming a PNG the package lacks or that was left out shows the plugin's mark, logged once per plugin and path; so does a row naming no icon or the browser's icon set, which rows do not draw yet. The mark is the manifest's `icon`, taken within the package's own limit for it (256 KiB) and kept when its header says at most 256 pixels a side, decoded and re-encoded the same way and drawn at the row's icon size; a plugin whose icon cannot be shown gets a generic plugin symbol. A row's `key` names one of the plugin's commands, delivered with an empty context when chosen; a `url` must be `https` and opens in the active tab. At most 20 a second |
| `page_post { tab, frame?, data }` | `page.scripts` | Text (at most 16,384 characters) to the plugin's content scripts in a tab: in the frame a `page_message` named, or the top frame; their `nl.onMessage` listeners get it; 404 when its scripts do not run there; private tabs only with `tabs.private`; at most 50 a second ([ADR 0035](../adr/0035-plugins-that-modify-pages.md)) |

Clipboard reads are not a request: a widget control declared with
`"clipboard": "read"` makes the UI page read the clipboard inside the click handler
(Chromium hands it over only then, [events-and-contributions](events-and-contributions.md),
section 3.3) and send the text with the `component_action`, only when the plugin holds
`clipboard.read`.

### 3.3 Network

| Request | Capability | Limits and rules |
|---|---|---|
| `net_fetch { url, method, headers, body, stream }` | `net:<host>` for the URL's host | [storage-and-network](storage-and-network.md), section 2: HTTPS only, no cookies, redirects re-checked, sizes and rates bounded. With `stream`, the body arrives as `net_chunk` deliveries (for server-sent events and LLM streaming) |
| `net_cancel { call }` | own | Aborts a fetch it started |

### 3.4 Sensitive capabilities

Granted only after the hold-to-confirm sheet ([permissions](permissions.md), section 4).

| Request family | Capability | Document |
|---|---|---|
| `automation_*` (sessions, navigation, snapshots, input, screenshots, downloads, file chooser) | `automation` with a site scope | [automation](automation.md) |
| `credentials_*` (pick, fill, list handles, forget) | `credentials.fill` | [passwords](passwords.md) |

### 3.5 System, page and service requests (proposed)

Request families added by ADRs 0034 to 0036; each names the resource it acts on, and
the broker checks the grant for that resource.

| Request family | Capability | Document |
|---|---|---|
| `files_*` (pick, list, read, write, watch, usage) | `files.pick`, `files.read` (watching included), `files.write` | ADR 0034 |
| `program_run`, `program_cancel` | `program:<id>` | ADR 0034 |
| `lan_*` (discover, fetch, websocket, stream) | `net:lan` | ADR 0034 |
| `device_*` (choose, open, read, write, close) | `device.*` | ADR 0034 |
| `desktop_*`, `system_*` | `desktop.*`, `system.*` | ADR 0034 |
| `capture_*`, `input_*` | `capture.*`, `input.*` | ADR 0034 |
| `dbus_call`, `dbus_subscribe` | `dbus:<id>` | ADR 0034 |
| `credentials_entries`, `credentials_secret` (answers to the browser's deliveries) | `credentials.provide` | ADR 0034 |
| `page_rule_counts` | `page.rules` | ADR 0035 |
| `service_call`, `service_reply`, `service_chunk` | own, with link consent | ADR 0036 |

Files and devices reach the plugin as bytes and attachments; no descriptor ever does.

### 3.6 Never available

No request reads or writes cookies, the HTTP cache, other plugins' storage or grants,
the vault, keys or passwords in plain text, DevTools protocol messages, process flags,
command-line switches, the profile directory or any absolute file system path, or
sends a browser `Command`. There is no request that evaluates script in a page; content
scripts are declared in the package and run in the plugin's own world (ADR 0035).

## 4. Deliveries

As listed in [ipc](ipc.md), section 4.3, including `net_chunk { call, seq, data, done }` for
streamed fetches, `omnibox_input { input, text, mode }` for address-bar input (`mode` is
`keyword` or `prefix`, the text after the plugin's keyword or prefix, or `live`, the whole
input for a plugin holding `omnibox.suggest`, ADR 0075) and
`page_message { tab, frame, origin, data }` for what a content script sent. Every
delivery that results from a user's action on the plugin's own interface carries a
`gesture` token (random, valid 2 s, single use for requests that need one).

## 5. Tests

- unit: `required_capability` over one value of every `PluginRequest` variant (the
  table above is generated from it in the docs check, so it cannot drift);
- unit: each request's validation with hostile input: schemes other than `https` and
  `http` for `tab_open`, credentials and control characters in URLs, oversized strings,
  unknown widget ids, another plugin's modal id, expired and reused gesture tokens;
- integration (`host` with a test module): out-of-bounds pointers trap; a module
  importing an unknown function fails with its name; `nl_send` returns 429 at 33
  outstanding calls; fuel exhaustion traps and is reported with the delivery kind.
