# Plugins: events, menus, hotkeys, gestures and settings

Status: sections 1.5, 2 (menus as data), 3.3 and 3.4 describe what is implemented
("M1" and "M2" there are milestones of the earlier roadmap); the
rest is proposed design. These sections keep the text and findings of the earlier
single-file design (`docs/plugins.md`, sections 9, 11, 13 and 14), updated where the
WASM plugin host replaces plugin pages: events, commands and component actions now reach
a plugin as deliveries over the plugin host protocol ([ipc](ipc.md), section 4.3)
instead of through a `pluginQuery` subscription, with the same batching and
acknowledgement rules.

## 1. Event bus


### 1.1 Model

Events are notifications about something that already happened. A plugin reacts by
sending requests. When the user wants a different behaviour for an action (for example
a gesture), the gesture is bound to another command (section 3); no plugin decides
synchronously what the browser does.

### 1.2 Catalog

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
| download | `started`, `progressed` (coalesced), `completed`, `canceled`, `failed`; never for downloads, saved pages or prints from private tabs, nor from protected containers' tabs the plugin was not allowed | `downloads.read` | - |
| window | `focused`, `blurred`, `theme_changed`, `compact_changed` | `browser.events` | - |
| settings | `opened`, `closed`, `changed` (which preference, never its value) | `browser.events` | - |
| gesture | `sidebar_empty_middle_click`, `sidebar_empty_double_click`, `tab_middle_click`, ... | `browser.events` | target tab address (`tabs.urls`) |
| drag | `started` | `tabs.read` | tab addresses (`tabs.urls`) |
| contribution | `hotkey_pressed` (implemented; see below) | own contributions | - |
| plugin | `events_dropped` | own | - |
| browser | `started`, `idle`, `active`, `memory_pressure` | `browser.events` | - |

`tab.created` names the `opener` when the tab is a link opened from another tab, after
the browser placed it by the "Links opened from a tab" setting (`spaces::link_landing`),
and, when either tab is private, only to plugins holding `tabs.private`. Where links open is that one decision: a plugin
that wants another place moves the tab afterwards (`tab_move`, `group_create`, under
`tabs.write`); no plugin is asked while the tab is being created, which would hold up
the browser's UI thread.

**One channel per notification.** The bus carries what happened in the browser, to
every receiver that subscribed and holds the capability. What concerns only one plugin's
own contributions, requests or sessions reaches that plugin as a direct delivery over
the plugin host protocol ([ipc](ipc.md), section 4.3), never through the bus:

| Notification | Delivery |
|---|---|
| A command, menu entry, hotkey or gesture bound to the plugin ran | `command` (with the declared context fields) |
| A control in its widget, modal or menu was used; a tab or workspace was dropped on its widget | `component_action` |
| Its widget copy was placed, removed, resized, shown or hidden | `widget` |
| Its modal closed | `modal_closed` |
| The user typed after its keyword or prefix, or typed anything when it holds `omnibox.suggest` | `omnibox_input` |
| Its agent session changed (stopped, tab parked or resumed, user takeover, download finished, file chooser, page dialog) | `automation` |
| Its configuration or grants changed | `config_changed`, `grants_changed` |

The earlier catalog listed these as `contribution.*`, `plugin.config_changed`,
`plugin.capability_changed` and `drag.dropped_on_contribution` events; they move to
deliveries. A plugin's confirmed hotkey reaches it as a `command` delivery with an
empty context (section 3.1); `contribution.hotkey_pressed` is still emitted, and only
the development receiver (`--log-events`) and tests receive it.
`plugin.events_dropped` stays on the bus because it describes the bus's own queue.

Rules:

- Every browser `Command` that changes state maps to an event or is listed as silent
  with a reason. A unit test iterates over every `Command` variant and fails for a
  variant with neither, so new commands get an event decision.
- Page dialogs and permission requests do not produce events: they would reveal what
  sites ask for and add nothing a plugin should act on.
- Typed text, keystrokes outside a plugin's own hotkeys, form contents and the address
  bar's input never produce events.
- Hotkey events reach only the plugin whose binding fired.

### 1.3 Rust architecture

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
- Emission sites are in the command handlers (`shell::dispatch`) after a command has
  taken effect, and in CEF handlers that change tab state. Emission never calls into
  CEF and never borrows the shell state across a CEF call; delivery happens in a
  separate posted task.
- `redact` is a pure function from an event and a grant set to an optional, possibly
  reduced event. Unit tests iterate over every event kind and every grade: nothing is
  delivered without the base capability, and no field of a higher grade survives
  without its capability.
- Each plugin has a bounded queue (initially 256 events). Events with a coalescing key
  (`download.progressed` per download, `tab.loading` per tab, `split.resized`) replace
  the queued event with the same key. When the queue is full, new events are dropped and
  counted; the next delivered batch starts with `plugin.events_dropped { count }`, and
  the plugin is expected to resynchronise through list requests.
- A batch is delivered to a plugin as an `events` delivery over the plugin host protocol
  ([ipc](ipc.md), section 4.3). The next batch for a plugin is sent only after it
  acknowledged the previous one (the guest's `ack` request), so a slow plugin fills its
  own queue and nothing else. (The earlier design delivered batches through a persistent
  `Subscribe` query of a plugin page, the pattern the UI page uses.)
- Flushes are rate-limited (at most one per 16 ms per plugin) so bursts are batched.
- Queues are owned by the UI thread (state lives there already); no lock is needed on
  the emission path. Serialization happens in the flush task, bounded by the batch size.
  If measurement shows flushes taking noticeable UI-thread time, serialization moves to
  a worker thread and only `success_str` stays on the UI thread.

### 1.4 Delivery to first-party plugins

First-party plugins compiled into the UI page receive events through the UI page's
existing subscription (as part of `UiState` or as discrete messages), not through the
bus's plugin-host path, and are subject to the same subscription declarations, so the
manifest stays truthful. Not implemented yet: no first-party plugin in the UI page
needs events so far.

### 1.5 Implementation (M1)

- In the crate `plugins`, `events.rs` holds the catalog (`Event`, `EventKind`) and
  `redact`; `capabilities.rs` holds the capabilities that events and shield card
  sections need, and their grades. `bus.rs` holds subscriptions, the per-kind flags, the
  queues and the flush logic, with the clock passed in. `ts-rs` writes `Event`,
  `EventKind`, `Location` and `Setting` to `crates/ipc/bindings/` in uqlock/commons, and
  `Capability` to `crates/plugins/bindings/`.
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
- Private tabs and private groups do not exist for plugins that do not hold
  `tabs.private` ([ADR 0062](../adr/0062-private-tabs-and-plugins.md)): no event about
  one is delivered to them, not even its id (`events::view`, decided for every
  kind). A plugin holding `tabs.private` gets these events whole, redacted by its other
  grants as any event, and nothing more once the grant is revoked. Protected
  containers' tabs, and every download, saved page or print from them, do not exist
  for a plugin, whatever it holds, unless it holds `containers.protected` and the
  user allowed it that container ([ADR 0065](../adr/0065-protected-containers-and-plugins.md));
  turning the container off or revoking the grant drops what was queued about it.
  Private tabs' downloads reach none. A move
  just before a hidden tab names the first tab after it the plugin sees (or the
  end of the list); a split with a hidden half reports nothing; a hidden opener is
  left out. A plugin's view of the active tab therefore stays on the last tab it knew
  while a hidden tab is shown. Where each tab, group and download lives (open, private
  or a protected container) is recorded when the shell first sees it, beside the bus;
  an id the record lacks counts as hidden.
  Containers are not in the catalog: creating,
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
  subscribed receiver (M1's last acceptance item in the earlier roadmap; now work package
  B1 of the [implementation plan](implementation-plan.md)). The cost of emission on hot paths
  stays UNVERIFIED.

## 2. Context menus


Every menu, for pages and for the browser's own interface, is data: `menus.rs` holds
one table of entries, each bound to a built-in action with a stable id
(`menu_actions.rs`), and assembles a menu from the entries of its contexts whose `when`
predicate holds. Plugin entries join the same table (ADR 0006).

### 2.1 Contexts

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

### 2.2 Contribution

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
  and delivered only on activation, as a gesture-scoped grant ([permissions](permissions.md), section 5), and only the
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
- Every choice, from either kind of menu, passes through `shell::menu::choose_menu_item`;
  a plugin entry runs `MenuAction::PluginCommand`, which sends the plugin a `command`
  delivery with a fresh gesture token.
- Built-in entries are bound to actions by name from `actions.rs`, the closed list the
  keymap and the gestures use too (`Command::RunAction` runs one). A stored binding
  can only name an action from that list, never a `Command` with arguments.

### 2.2.1 Implementation

- `menus::build` takes the running plugins' entries in `MenuData::plugins`
  (`shell::plugin_hosts::menu_entries`, from each manifest, predicates parsed once when
  the plugin is added). Each plugin's entries for the menu's contexts whose `when` holds
  form one section after every built-in entry, plugins in id order; with more than
  `menus::PLUGIN_TOP_LEVEL` (two) entries, all of them move into a submenu named after
  the plugin. Titles are shown as the manifest wrote them, never filled in with facts.
- The fields come from what the menu was opened for and only what it implies
  (`menus::command_context`): a page menu offers the right-clicked link's address,
  the full selected text (cut to the protocol's 16 KiB), the page's address, its tab
  and, for an image, the image's address; a tab's menu offers the tab and its address;
  other menus offer nothing. Addresses are given only when they are `http` or `https`
  and fit the protocol's limit; nothing is cut from an address. An entry gets only the
  offered fields it lists in `receives`.
- Private tabs: their page menus and tab menus show only the entries of plugins
  holding `tabs.private`, and choosing another plugin's entry for a private tab is
  refused again where the command is sent. Protected containers' tabs show only the
  entries of plugins holding `containers.protected` that the user allowed that
  container (ADR 0065).
- The install card lists every entry with what it receives ("Save for later (gets the
  link's address when you choose it)"); that line is the consent for the fields. No
  capability is needed: the data is gesture-scoped (permissions, section 5).
- Entries need the plugin's logic: a declarative plugin's entries are not shown. An
  installed plugin turned off or disabled shows none.
- Entries are declarative only; open question 18 (entries created at run time) stays
  open. Plugin icons are not shown in menus yet, and the user cannot reorder or hide
  plugin entries yet.
- The SDK's `onCommand(command, handler)` runs a handler with the context and the
  gesture token.
- Tests: `menus` unit tests (sections, the submenu, predicates, no entries without
  plugin data, `receives` and hostile addresses), the card's per-entry text, the
  supervisor passing the context unchanged; e2e `tools/e2e/checks/plugin-capabilities.mjs`
  with the fixture `tools/e2e/fixtures/capabilities-plugin`.

### 2.3 Rendering

Every surface has a menu built from this model (ADR 0006). The same `menus::Built` is
drawn by the UI page where it fits (the expanded sidebar and the settings, with the
interface's motion and icons) and shown as a native CEF Views menu
(`Window::show_menu`) where the UI page cannot draw: pages, the split view divider and
the compact sidebar. A styled menu window over the page was tried and rejected: CEF
158's Views windows cannot be translucent, so it showed as an opaque rectangle, and it
cost a renderer. The contribution format, the `when` predicates and the `receives`
rule stay the same whichever renders the menu; plugin icons appear only in menus the
UI page draws.

## 3. Hotkeys and gestures


### 3.1 Keymap

`commands::shortcut` is a fixed `match`. It becomes a keymap: a pure, tested table from a
chord (key code plus modifiers, as CEF reports them) to an action, which is a browser
`Command`, a built-in action from the allowlist or a plugin command.

Layers, lowest to highest priority: built-in defaults, plugin suggestions, user
bindings. Rules:

- A plugin suggestion is never active until the user confirms it. Implemented: each
  loaded plugin's `contributes.hotkeys` are suggestions in the keymap
  (`shell::plugin_hotkeys`), listed under "Shortcuts it suggests" in the plugin's
  settings category, where a switch turns each on. The answer is kept in
  `settings.json` (`plugin_hotkeys`) with the chord it was given for, so a plugin that
  suggests another chord later binds nothing until asked again; stopping a plugin
  withdraws its suggestions. A pressed hotkey runs the plugin's command as a `command`
  delivery with an empty context, and never while a private tab is shown unless the
  plugin holds `tabs.private`, nor while a protected container's tab is shown unless
  the user allowed the plugin that container (the key then goes to the page). A suggestion never replaces a built-in default or a user binding;
  one whose chord is reserved or taken shows why and cannot be turned on. Not
  implemented: asking on the consent sheet, and assigning the command another chord.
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
  lookup. Plugins receive a `command` delivery for their own bindings only; they never
  receive a key stream. A key that matches nothing goes to the page as today.

### 3.2 Gestures

Gestures are recognised by the UI page in the sidebar (where it receives pointer input)
and sent to the browser as a command carrying the gesture kind and target, never raw
pointer streams. Initial gestures: middle-click on empty sidebar space, double-click on
empty sidebar space, middle-click on a tab (today it closes the tab, `ui/src/sidebar/tablist/state.ts`;
that becomes its default binding), wheel over the tab list with a modifier. The first
two are implemented (`Command::Gesture`, `ui/src/app/gestures.ts`); the other two are not
yet gestures.
Gestures over page content are not available: CEF's client handlers report key events
for windowed pages (`on_pre_key_event`) but no pointer events, and intercepting them
would need page access.

Each gesture is bound like a hotkey (same layers and conflict rules), and each emits a
`gesture.*` event to subscribed plugins with `browser.events`, whatever it is bound to.

### 3.3 Example: middle-click on empty sidebar space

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
which answered the earlier open question 5.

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

### 3.4 Implementation (M1)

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

## 4. Settings and configuration


### 4.1 Schema

A plugin's settings are declared as a typed schema, a deliberately small subset rather
than full JSON Schema:

| Type | Constraints | Rendered as (`SettingItem` kind) |
|---|---|---|
| `bool` | default | `toggle` |
| `enum` | options with labels, default | `choice` (`list` or `segmented`) |
| `integer` | min, max, step, default, unit | `range` |
| `string` | max length (at most 1,000), optional pattern, default | text field (new kind, see below) |
| `url` | `https` only, default | text field with validation |
| `hotkey` | default | hotkey recorder (section 3) |
| `list` | item type (`string`, `url`), max items | editable list (new kind) |

Each key has a label, an optional note, and a section (a heading on its page). The
schema is validated when the package is loaded; a schema the browser cannot validate
disables the plugin with a visible error.

A plugin with many settings spreads them over pages grouped under categories:

```json
{
  "categories": [
    { "title": "Forecast", "pages": [{ "id": "place", "title": "Place" },
                                     { "id": "units", "title": "Units" }] },
    { "title": "Alerts", "pages": [{ "id": "rules", "title": "Rules" }] }
  ],
  "settings": [
    { "key": "city", "type": "string", "label": "City", "page": "place" },
    { "key": "units", "type": "enum", "label": "Units", "page": "units",
      "options": [{ "value": "metric", "label": "Metric" }] },
    { "key": "alerts", "type": "bool", "label": "Alerts", "page": "rules" }
  ]
}
```

- `categories` is optional. Without it no setting names a page and the settings form
  one page, as in schemas written before categories existed.
- With it: 1 to 8 categories, each with a title (1 to 64 characters, unique) and 1 to 8
  pages, at most 16 pages in all. A page has an `id` (1 to 32 of `a-z`, `0-9` and `_`,
  unique in the schema) and a title (1 to 64 characters). Every setting names the
  `page` it is on, and every page has at least one setting.
- Refused, like any other schema error: an empty or `null` list, unknown fields,
  control characters in a title, a setting on a page no category declares or on none.

### 4.2 Rendering

The settings' sidebar lists the browser's own settings first, as sections that open
into pages, then a divider, then one entry per plugin, built from its schema. A plugin
without categories has one page: its settings, then the browser's area. A plugin with
categories has an entry that opens like a section: an "Overview" page with its state,
any problem and the browser's area, then each category as a heading over its pages. In
the UI page a plugin's pages are `plugin:<id>` (its first page) and
`plugin:<id>:<page>`, and an item is `<page>/<key>`. The `custom` item kind renders arbitrary JSX inside the
privileged page and is not available to third-party plugins. The `folder` kind exposes
file system paths and is not available either. `string` and `list` need new
`SettingItem` kinds, which built-in settings can then use too.

A plugin may also place declarative widgets at the top of its first page (placement
`settings.section`, [widgets](widgets.md)), for status a schema cannot show.

Each plugin's first page also shows, below its own settings and outside the plugin's
control: its grants with revoke switches, its event switches, its audit counts, its
memory use (Linux) and its state (running, idle, failed with reason).

### 4.3 Validation and migrations

- Values are validated in Rust against the schema on every change and on load; the UI
  page's controls are a convenience, not the check.
- A schema change increments `version`. Migrations are declarative steps
  (`rename`, `remove`, `set_default`, `map_enum`), applied in order by a pure Rust
  function and covered by golden tests with hand-written before and after values. A
  failed migration keeps the old values, disables the plugin's settings and says why;
  values are never silently reset.
- Code migrations (a plugin function transforming values) are not part of the first
  versions; they would need the host running at load time.

### 4.4 Implementation

- `plugins::settings` parses the schema file the manifest names
  (`contributes.settings.schema`, with its `version`) and checks values; its module
  documentation shows the format. Limits: 64 settings, 64 KiB of schema, strings of at
  most 1,000 characters, 100 list items, 32 options; unknown fields and explicit nulls
  are refused, and so is a default outside its own setting's bounds.
- `persist: "plain"` is allowed only for `bool`, `enum`, `integer` and `hotkey`.
  `config.json` keeps `{"version", "values"}`: every value for a plugin whose store is
  `local`, only the plain ones otherwise (the others wait for sealed stores).
- Migrations are a list of `{ "from": n, "steps": [...] }`; the steps of every version
  from the kept one up to the schema's are applied in order, then the result is
  validated. A failure, or kept values of a newer version, leaves `config.json` as it
  is, runs the plugin with the defaults and shows why in its category, where its
  settings cannot be changed until the cause is fixed.
- A `url` setting, or a `list` of `url` items, marked `grants_host: true` names hosts
  for `net:user`: it needs `net:user` in the manifest and has no default. Each host it
  names is listed in the plugin's category with Allow and Refuse; only allowed hosts
  are added to the plugin's grants, and a host no longer named loses its answer.
- The UI page builds the category (`settings/plugins.tsx`) from the state the browser
  pushes; `string` and `list` are new `SettingItem` kinds. The browser's area shows the
  state, the store's mode, the grants with switches, the event switches and the hosts.
  Audit counts and memory use are not shown yet.
