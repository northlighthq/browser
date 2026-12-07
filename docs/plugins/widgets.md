# Plugins: widgets and placements

Status: proposed design. Decision record: `docs/adr/0022-widget-runtime-and-placements.md`.
Layout of the window as defined by `docs/adr/0015-top-bar-as-the-window-title-bar.md`:
a top bar across the whole window acting as its title bar (navigation at the left, the
address field in the middle when the address bar is at the top, window buttons at the
right on a frameless window), the sidebar below it (248 DIP wide, 52 DIP
compact) with a footer (profile button, workspace switcher, downloads), and the pages.

## 1. Hybrid widgets

A widget is a contribution with:

- one declarative layout per size it supports (component trees, [components](components.md));
- optionally a declarative **data source**: an HTTPS endpoint the browser fetches and
  binds into the layout (section 5), with no code;
- optionally **logic**: the plugin's WASM instance renders and updates the trees itself
  (`widget_render`, `widget_patch`) and handles its controls.

| Kind | Runs | Cost while shown | Example |
|---|---|---|---|
| Static | Nothing | The tree in the browser | A link grid |
| Data-bound | The browser's network worker on the refresh schedule | The tree and the last response (at most 256 KiB) | Weather, a feed's latest items, a status page |
| Logic | The plugin's instance while it works; unloaded when idle, the last tree stays | Plus the instance while loaded | A timer with controls, a todo list, an agent's status |

The browser always renders a widget from the last tree it holds, so a widget never
keeps its plugin loaded to stay visible.

### 1.1 Widget file

Referenced from the manifest's `contributes.widgets`:

```json
{
  "id": "now",
  "title": "Weather now",
  "placements": {
    "sidebar.top":       { "sizes": ["s", "m"] },
    "titlebar.trailing": { "sizes": ["chip"] },
    "newtab.grid":       { "sizes": ["1x1", "2x1"] }
  },
  "default_placement": { "placement": "sidebar.top", "size": "s" },
  "layouts": { "s": { "...": "tree" }, "m": {}, "chip": {}, "1x1": {}, "2x1": {} },
  "data": "current",
  "config": "widgets/now.schema.json",
  "logic": false,
  "multiple": true,
  "pause_when_hidden": true
}
```

| Field | Rules |
|---|---|
| `id` | `[a-z0-9_-]`, 1 to 32 characters, unique in the plugin |
| `title` | Plain text, 1 to 48 characters; shown in the frame and the widget library |
| `placements` | Keys from the catalog (section 3); `sizes` from that placement's contract |
| `default_placement` | Optional; offered (pre-checked, can be unchecked) on the install card. Without it the widget is only added by the user |
| `layouts` | One tree per declared size, each validated against the placement's node allowance |
| `data` | Optional id of a data source of the plugin |
| `config` | Optional path to a schema (the settings schema types) for per-copy configuration |
| `logic` | `true` if the plugin's instance renders it; needs `logic` in the manifest |
| `multiple` | Whether the user may place several copies (each with its own configuration) |
| `pause_when_hidden` | Data refreshes and `widget` deliveries (`shown`, `hidden`) follow visibility |

### 1.2 Writing widgets in JSX

Widgets can be written as JSX function components (ADR 0030). `devkit build` compiles a
widget that uses only literals, bindings (`data.*`, `config.*`), `<For>`, `<Show>` and
actions named by string into the layouts of section 1.1, so it stays static or
data-bound. A widget that uses state, effects or handlers becomes logic, run by the
JavaScript engine in the plugin host, and renders through `widget_render` and
`widget_patch` like a WASM plugin.

```tsx
import { Badge, Button, For, Show, Stack, Text, format, widget } from "@uqlock/widgets";

interface Weather { temp: number; alert: string | null; forecast: { day: string; max: number }[] }

export const now = widget<Weather>(
  {
    id: "now",
    title: "Weather now",
    placements: { "sidebar.top": { sizes: ["s", "m"] } },
    data: "current",
  },
  ({ data, size }) => (
    <Stack gap="small">
      <Text tone="accent">{format(data.temp, "decimal:0")} °C</Text>
      <Show when={size === "m"}>
        <For each={data.forecast} max={3}>{(d) => <Text>{d.day}: {d.max}</Text>}</For>
      </Show>
      <Show when={data.alert}><Badge tone="warning">{data.alert}</Badge></Show>
      <Button action="refresh">Refresh</Button>
    </Stack>
  ));
```

The static half is implemented in the JavaScript SDK (`sdk/js/` in uqlock/devkit,
package name provisional, taken from its `package.json`); the example is its fixture
`test/fixtures/weather.tsx`, whose expected widget file is `test/fixtures/now.json`.

- **Build**: `node sdk/js/bin/build.mjs --out <dir> <widget.tsx>...` bundles each file
  with esbuild, runs each exported `widget()` once per size its placements declare
  (`size` is a plain string, so layouts may differ by size), and writes `<dir>/<id>.json`
  with `layouts` and `logic: false`; the other fields are copied from `widget()` as
  written. With `--logic <module>` it also bundles the plugin's logic (the module that
  calls `logic()`, which must not be one of the widget files: it needs the plugin host
  to load) into `<dir>/logic.js` and writes each logic widget's file (`logic: true`, no
  layouts). Exit status 0 when every widget compiled, 1 on errors (nothing is written),
  2 when the only problem is a logic widget and `--logic` was not given.
- **Components** carry the vocabulary's field names (`max_px`, `chart`, ...); the main
  text of `Text`, `Badge`, `Button` and `Link` is their children. `number` is the
  component `Num`, so that it does not hide JavaScript's `Number`. Defaults where a prop
  is left out: stacks are columns with the small gap, spacers medium, texts neutral body
  text, badges, icons and buttons neutral, bars, meters and sparklines accent, a toggle's
  note empty, a text input's placeholder empty.
- **Bindings**: `data` and `config` are proxies; `data.forecast[0].max` becomes
  `{"bind": "/data/forecast/0/max"}`, and the item of `<For>` binds under `/item`.
  `format(binding, "decimal:0")` formats a binding in text. `<Show when>` takes a
  binding (`exists`), `eq`, `ne`, `lt`, `gt`, or a plain boolean, which is decided at
  build time; `fallback` becomes `else`. `<Switch>` with `<Match>` becomes nested
  `when` nodes. A fixed list is repeated with `.map()` at build time, a bound one with
  `<For each max>`. Binding `data` without a `data` source, or `config` without a
  `config` schema, is an error.
- **Keys and actions**: rows and controls take the JSX `key`; a button's key defaults to
  its `action`. A static button needs an `action`; a `Toggle`, `Select` or `TextInput`
  does nothing without logic and is an error in a static widget.
- **Build errors**, each with file, line and column: `style`, `className`, HTML
  elements, unknown components or props, functions as props, arithmetic, comparisons,
  string building, iteration or method calls on a binding, the item of an outer `<For>`
  inside an inner one, several root elements, duplicate keys. Most are type errors too:
  the component types derive from the Rust types (`crates/plugins/bindings/`), and a
  binding is typed so that `+`, `>`, `===` and `.map` do not type-check. `===` on a
  binding (always `false` at build time) is seen only by the type checker, so a plugin
  should type-check its widgets (`tsc`) before building them. `&&`, `||`, `?:` or `if`
  on a binding are seen by neither: a binding is an object, so they always take the
  truthy side. Use `<Show>`.
- **Logic widgets**: a hook (`useState`, `useEffect`, `useData`, `useConfig`,
  `useStorage`, `useInterval`) or an event handler (`onPress` on `Button`, `onChange` on
  `Toggle`, `Select` and `TextInput`, `onSubmit` on `TextInput`) makes it a logic
  widget: without `--logic` the build reports "logic widget, which needs the plugin's
  logic: pass --logic <module>" with the place it was found; packing logic is
  `devkit build`'s (J4). `examples/plugins/demo-counter` in uqlock/devkit is a plugin
  built this way.
- **Logic runtime** (`sdk/js/src/logic.ts`): a plugin's module exports
  `const { start, handle } = logic([widget, ...])`, the exports of the JavaScript ABI
  ([host-api](host-api.md), section 1.1); `bundleLogic` in `bin/build.mjs` bundles it
  into one module of source text. The runtime renders every placed copy in
  `start.widgets` with hooks of its own, sends its first tree with `widget_render` and
  later ones as keyed patches ([components](components.md), section 1.2, a proposal),
  and renders again, once per promise job, after state, data (`data` deliveries with a
  2xx status) or configuration (`config_changed`) changed; a `resized` copy renders at
  its new size, a `removed` one runs its effects' cleanups. Its trees use the same
  components, defaults and checks as the static build, from plain values instead of
  bindings: `<For>`, bindings and `<Show>` with anything but a boolean are refused
  (repeat with `.map()`); `Toggle` (`note` empty and `enabled` true by default),
  `Select` and `TextInput` are allowed. Every control and row needs a JSX `key` of the
  protocol's grammar (1 to 64 of `a-z 0-9 _ . -`), checked before sending, because a
  key from the order of rendering would send a click that was in flight to another
  control. A tree with a problem, or hooks called in another order than in the copy's
  last render, throws, which traps the invocation with the message in the log.
- **Hooks**: `useState` (a value; setting an equal one renders nothing; the setter
  also takes a function of the current value, which several handlers before the next
  render need, such as those of one batch of events), `useEffect`
  (after the tree was sent; again when a dependency changed, compared with
  `Object.is`), `useData(source)` (the last 2xx body), `useConfig()`,
  `useInterval(callback, ms)` (a browser timer of at least 1,000 ms, cleared while the
  copy is hidden: `shown` and `hidden` arrive only for widgets with
  `pause_when_hidden`; the browser refuses less than 60 s while none of the plugin's
  widgets is visible, host-api section 3.1), `useStorage(key)` (reads the key once
  with `storage_get`, returns `undefined` until the answer arrives and when nothing is
  stored, renders again with the stored value, and its setter renders at once and
  stores the value; a failed read or write is logged as a warning).
  `useEvent(kind, handler)` runs `handler` for each event of that kind (each delivered
  batch is acknowledged after its handlers ran); `useGrants()` is the plugin's granted
  capabilities, and a `grants_changed` delivery renders every copy again; `useMenu()`
  returns a function that opens a menu at one of the copy's controls
  (`menu(anchor, entries, use)`, each entry with an optional `onChoose`, run once for
  the choice). In a logic widget, `data` and `config` of the render function are the
  plain values (their types are still the static build's bindings).
- **Actions**: a `component_action` calls the handler of the control with its key in
  the named copy (a copy must be named when several are placed): `press` calls
  `onPress`, `toggle` and `select` call `onChange`, and `text` calls `onChange` then
  `onSubmit` with the same text, since the protocol has one value for both. Each handler
  gets the use (`{ gesture }`) as its last argument, which `openModal` and a menu need
  within 2 s. A handler's rejected promise is logged as an error.
- **Requests**: `request(PluginRequest)` and the wrappers `net.fetch`, `notify`,
  `storage.get` (`undefined` for a missing key), `storage.set`, `storage.delete`,
  `storage.list`, `storage.usage`, `getConfig()` and `tabs.open` return promises that
  the `reply`
  settles; they reject with a `RequestError` carrying the protocol's code, 403 when the
  capability is not granted (the browser decides; the SDK does not check grants itself)
  and 400, 413 or 429 when the host refused to send it. `log(level, text)` writes the
  plugin's log. `openModal(key, render, { use, size, onClose })` opens a modal whose
  tree `render` returns (controls with handlers, like a widget's), `updateModal` and
  `closeModal` change and close it, and `onClose` gets the reason it closed.
- **Limits** (nodes, depth, text length, pointers, keys) are the browser's validator's:
  the SDK leaves them to `plugins::layout::validate`, which `cargo test -p plugins` runs
  on the SDK's expected widget files and `devkit check` will run on a plugin's output.

## 2. Size classes

All sizes in DIP. Content is laid out by the browser inside the size; trees never set
pixel sizes.

| Class | Size | Used by |
|---|---|---|
| `icon` | 28 x 28 hit area, 16 or 20 px glyph, badge of at most 3 characters | Title bar, footer, compact sidebar, address bar, tab rows, group headers, switcher |
| `chip` | 28 high, 48 to 200 wide (content decides within the range) | Title bar, address bar trailing |
| `row` | full width x 32 | Sidebar between sections, downloads sheet, menu header, status |
| `s` | full width x 56 | Sidebar placements, settings section |
| `m` | full width x 112 | Sidebar placements, settings section |
| `l` | full width x 224 | Sidebar top and bottom, settings section |
| `panel` | the sidebar's area below the top bar and above the footer | Sidebar panel |
| `1x1`, `2x1`, `2x2` | grid cells of 160 x 120 with 12 gaps | New tab page |
| `page` | the whole new tab page, with a line naming the plugin | A replaced new tab page |
| `float-s`, `float-m` | 240 x 120, 320 x 240 | Floating over the page |

"Full width" is the sidebar's 248 less its padding (232 at the time of writing) or the
settings view's content width.

## 3. Placement catalog

Each placement lists what it accepts, its limits, what the plugin needs and the rules
that keep it from imitating the browser. "Per plugin" and "total" limits count placed
copies; beyond the total, items go into an overflow menu the browser draws.

### 3.1 Top bar (title bar)

| Placement | Where | Sizes | Limits | Rules |
|---|---|---|---|---|
| `titlebar.leading` | After home, back, forward and reload | `icon`, `chip` | 1 per plugin, 3 total | |
| `titlebar.center` | Beside the address field when it is in the top bar, otherwise the middle of the bar | `chip`, or one item up to 480 x 28 | 1 visible | Never overlaps the address field; hidden while the field is being edited |
| `titlebar.trailing` | Before the window buttons | `icon`, `chip` | 2 per plugin, 6 total | |

Rules for the whole bar: plugin items are not part of the draggable region, so they
together take at most 40 % of the bar's free width and leave at least 120 DIP of empty,
draggable space (overflow goes to a "more" button); window buttons and navigation
buttons never move for a plugin.

### 3.2 Sidebar and footer

| Placement | Where | Sizes | Limits | Rules |
|---|---|---|---|---|
| `sidebar.top` | Below the sidebar's header (and the address field when it is in the sidebar), above pinned tabs | `s`, `m`, `l` | 3 per plugin, 8 total | Collapsible by the user to its frame header |
| `sidebar.between` | Between pinned tabs and the tab list | `row`, `s` | 1 per plugin, 3 total | |
| `sidebar.bottom` | Above the footer | `row`, `s`, `m`, `l` | 3 per plugin, 8 total | |
| `sidebar.panel` | Replaces the tab list while selected; opened from the plugin's `icon` in the footer, title bar or compact sidebar | `panel` | 1 per plugin; one panel open | Header with the plugin's name and a close button |
| `sidebar.compact` | The compact sidebar's rail | `icon` | 2 per plugin, 6 total | A click opens the widget's `sidebar.panel` or a modal, or runs its command |
| `footer` | The footer row, after the browser's buttons | `icon` | 2 per plugin, 4 total | The profile, workspace and downloads buttons keep their places |
| `status` | The status line above the footer | `row` (icon and up to 64 characters) | 1 per plugin, shown one at a time, rotating every 8 s | Never while the browser shows link status or a download notice |

### 3.3 Tabs, groups and workspaces

| Placement | Where | Sizes | Limits | Needs | Rules |
|---|---|---|---|---|---|
| `tab.accessory` | At the end of each tab row | `icon` | 1 per plugin, 2 per row | `tabs.read` | Content per tab (`instance_key` = tab id); hidden while the row shows its close button or is being dragged; never on private tabs |
| `group.header` | In each group header | `icon` | 1 per plugin, 2 per header | `workspaces.read` | Per group |
| `workspace.switcher` | Per workspace in the switcher, and one item after the last workspace | `icon` | 1 per plugin, 2 per workspace | `workspaces.read` | |

### 3.4 Address bar

| Placement | Where | Sizes | Limits | Needs | Rules |
|---|---|---|---|---|---|
| `omnibox.leading` | Between the site button (lock) and the text | `icon`, no badge text | 1 in total, chosen by the user | - | Hidden while the field is focused and while the site button shows a warning; reserved icons refused; tooltip "From <plugin>" |
| `omnibox.trailing` | Before the browser's zoom and shield icons, which keep their positions | `icon`, `chip` | 2 in total | - | Same rules as leading |
| `omnibox.suggestions` | Rows in the suggestion list: in place of the browser's own rows in keyword or prefix mode, below the browser's first row for live input | rows: title (80 characters), detail (120), ordered by the rows' `score`; each row shows its `icon` when it names a PNG of the plugin's package (decoded and re-encoded by the browser, at most 64 px), otherwise the plugin's mark (its manifest's `icon`, at most 256 px, re-encoded the same way) | 6 rows; live: 2 per plugin, 3 in all | `omnibox.keyword`; live: `omnibox.suggest` | Only in keyword or prefix mode: the user typed the plugin's keyword (`contributes.omnibox`, any case) and a space, or the input starts with its prefix character (no space needed, ADR 0075); the field then shows the plugin's name as a chip, each row carries it, and only text after the keyword or prefix goes to the plugin (`omnibox_input`, mode `keyword` or `prefix`). Outside these modes and in private tabs no input reaches any plugin. Enter chooses the first row, never the typed text. Choosing a row runs the plugin's command with the row's key and an empty context, or opens the row's `https` URL Live input ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)): plain input goes whole to the plugins holding `omnibox.suggest`, never from private tabs or protected containers, never with credentials or the shown address; their rows go in a region right below the browser's first row when they answer within 150 ms, at the end of the list until 2 s, and are dropped after that; Enter with no row selected opens or searches the typed text, never a plugin's row |

The lock card and the shield card's verdict and figures are never contribution points;
the shield card's sections are ([components](components.md), section 5).

### 3.5 Pages, menus and sheets

| Placement | Where | Sizes | Limits | Needs | Rules |
|---|---|---|---|---|---|
| `newtab.grid` | A widget on the new tab page's board (ADR 0071), placed from its edit bar or the widget library; `1x1` takes 3 by 2 of the board's cells, `2x1` 6 by 2 and `2x2` 6 by 4 | `1x1`, `2x1`, `2x2` | 4 per plugin, 12 total | - | Shown in a sandboxed frame without scripts (`sandbox="allow-top-navigation-by-user-activation"`, links open in the tab on a click): the browser renders the widget's last tree into it when the page asks for its state, from a subset of nodes (stacks, grids of at most 4 columns, text, badge, icon, meter, progress, sparkline and a chart's first series as inline SVG, lists, and `link`, https only, its host shown; an image is a placeholder). A layout with a control is refused when the widget file is read, and a logic tree with one is not shown. No live updates while the page is shown. Each tile names its plugin. Never in private tabs or containers |
| `newtab.page` | The whole new tab page, in place of the browser's | `page` | 1 per plugin, 1 total | the `new_tab_page` piece accepted (ADR 0032) | Never offered in the widget library: the browser places the copy of the one plugin whose `new_tab_page` piece the user accepted. Written as the grid's tiles are, into a page of its own whose policy allows no script (`default-src 'none'`); a line names the plugin. The browser's page is shown instead, with a line saying why, while the plugin is off or failed, has not drawn its page (and after 5 s says it did not), or drew a tree that cannot be shown. Never in private tabs or containers |
| `shield.sections` | The shield card | component trees | 2 per plugin | per field ([components](components.md), section 5) | Implemented contribution point |
| `settings.section` | Top of the plugin's own settings category | `s`, `m`, `l` | 2 per plugin | - | Only in its own category |
| `menu.header` | Above the entries of the context menus the widget declares (`page`, `link`, `tab`, `sidebar`, `profile`, ...) | `row` | 1 per menu, chosen by the user | - | Rendered from the last tree; opening a menu never waits for a plugin |
| `downloads.sheet` | A section at the bottom of the downloads sheet, and an accessory per download row | `row`, `icon` per row | 1 section per plugin, 1 accessory per row | `downloads.read` for per-row content | |
| `page.floating` | Over the page area, anchored to a corner or edge the user picks | `float-s`, `float-m` | 1 visible in total; off until the user turns it on per widget | - | See section 3.6 |
| `dock.panel` | A tab in the developer dock (ADR 0013) | `panel` | 1 per plugin | - | Throwaway profiles only, like the dock |

### 3.6 Floating widgets

A floating widget needs a view over the pages that stays on screen. The surface is
used transiently for menus and cards, so a floating widget gets an overlay of its own
holding a second popup of the UI page (like the top bar, ADR 0009: no new process).
Two costs are known: overlays are hit-tested on every pointer motion (CLAUDE.md,
"Overlay views are hit-tested on every pointer motion"), and a view is opaque, so its
rounded corners need snapshots of the page under it, which change as the page scrolls.
Both are UNVERIFIED for a persistent overlay; the widget work package measures pointer
latency with one floating widget shown, with the method ADR 0006 used. Rules:

- at most one floating widget visible, off by default, turned on per widget by the user;
- square corners and the plugin's frame, so no page snapshot is needed;
- hidden while a page is fullscreen, while any browser sheet or card is shown, and
  while the pointer drags a tab;
- never over the top bar, the sidebar or the address field;
- pointer input inside it goes to the widget; elsewhere to the page as usual.

### 3.7 Never available

The lock card, the permission prompt sheet, the hold-to-confirm sheet, the password
dropdown and save card, the agent indicator, the find bar, error pages, the window
buttons, the navigation buttons and the address text itself.

## 4. Placing, moving, resizing and removing

- **Install**: the install card lists each widget's `default_placement` as a checked
  line ("Add Weather now to the sidebar"), which the user can uncheck.
- **Layout mode**: "Edit layout" in the profile menu, or "Edit layout" on any widget's
  context menu, outlines every placement in the window and opens the widget library
  (a sheet listing every installed widget with the placements it accepts). The user
  drags widgets from the library into placements, between placements and within one,
  using the interface's drag framework (`ui/src/app/interact.ts`, declared drop targets
  with dwell). Placements that do not accept the dragged widget are dimmed. Escape or
  Done leaves the mode.
- **Resizing**: a handle on a selected widget snaps between the sizes the widget
  declares for that placement; a size it does not declare is never offered.
- **Keyboard and menus**: every widget's context menu (context `widget`) has Move to
  (placements that accept it), Size, Configure, Remove and About <plugin>, so layout
  changes never need a drag.
- **Storage**: placements are a preference: `placements` in the plugin's install
  record (widget id, a random `instance_key` per copy, placement, order, size,
  configuration values that are `persist: "plain"`, [storage-and-network](storage-and-network.md)).
  Parsed strictly on load; entries for unknown widgets or placements are dropped with a
  warning.
- **Limits**: a placement that is full refuses the drop with the reason shown.

### 4.1 As implemented

`app::shell::plugin_widgets` and the UI page's `ui/src/plugins/`, with the checks in
`plugins::widgets`:

- Drawn placements: `sidebar.top`, `sidebar.compact`, `sidebar.bottom`, `footer`,
  `status`, `titlebar.leading` and `titlebar.trailing` (the title bar's only while the
  top bar is shown), and `newtab.grid` and `newtab.page` on the new tab page, written
  when a tab opens it (`plugins::newtab`, `error_page::new_tab`). The others in the catalog are accepted in widget files but never
  offered; the title bar's width cap and draggable-space rule are not enforced yet.
- "Arrange widgets" in the profile menu (shown while a loaded plugin has widgets) opens
  the layout mode: the widget library in the sidebar lists every loaded plugin's
  widgets with a place button per placement, and each placed copy shows a size select,
  a place select and Remove. There is no drag and drop and no `widget` context menu yet.
- Placements are stored in `settings.json` as `plugin_widgets` (plugin, widget,
  instance key, placement, size), checked again with `widgets::restore` when the plugin
  loads; entries of plugins that are not loaded are kept as they are. An unpacked plugin
  with nothing stored gets each widget's `default_placement`. The install record and the
  install card's placement lines are not implemented.
- A logic widget's copy shows "Loading…" until its plugin draws it; placing a copy loads
  the plugin. When the plugin is unloaded after 30 s idle, the last tree stays; the next
  load starts the logic anew, so a plugin keeps across unloads only what it stored
  (`useStorage`).
- A placed copy counts as visible: while a plugin has one, the browser accepts its
  timers down to 1 s (60 s otherwise, host-api section 3.1). Whether the sidebar or the
  top bar is on screen is not taken into account.
- Not implemented: data sources (bindings to `data` show a dash), per-copy
  configuration (`config` is empty), the local time zone (times are UTC), package
  images and icons (a placeholder), clickable links, collapsing `sidebar.top` copies.

## 5. Data sources

A data source lets a widget show live data without code.

```json
{
  "id": "current",
  "url": "https://api.example.org/v1/weather?city={config.city}&units={config.units}",
  "every_min": 15,
  "when": "visible",
  "accept": "json",
  "max_bytes": 65536
}
```

| Field | Rules |
|---|---|
| `url` | `https`; the host must be one of the plugin's `net:` capabilities. Placeholders only `{config.<key>}` of the copy's configuration, percent-encoded; never browsing data, never a header or body |
| `every_min` | 5 to 1,440 |
| `when` | `visible` (default): refresh only while a copy is visible, and once when it becomes visible if the data is older than `every_min`; `always`: on schedule (counts double against the budget) |
| `accept` | `json` or `text` |
| `max_bytes` | At most 256 KiB |

- Fetched on the browser's network worker under the networking rules
  ([storage-and-network](storage-and-network.md), section 2), with jitter of up to 10 %.
  JSON is parsed on the worker with a depth limit of 32; the result is kept in memory
  (last value per source and configuration) and bound into the layout.
- Errors back off exponentially up to 1 hour and show a small "out of date" mark with
  the time of the last success.
- Logic widgets may use a data source too; each refresh then arrives as a `data`
  delivery, which can wake the plugin (counted as a wake-up).
- Budget per plugin: at most 8 sources and 60 requests per hour over all of them;
  beyond that refreshes are deferred and the plugins page says so.

## 6. Per-widget configuration

- A widget's `config` schema uses the settings schema types
  ([events-and-contributions](events-and-contributions.md), section 4), with the same
  validation in Rust and the same rule for plain persistence.
- "Configure" on the widget's menu opens a card drawn by the browser from the schema,
  titled with the widget's title and the plugin's frame. Values are per placed copy.
- A change refreshes the copy's data source at once and reaches a logic widget as a
  `component_action` with the key `config`.

## 7. Budgets (targets, labelled as such)

| Item | Target |
|---|---|
| Tree size | 500 nodes, depth 12, 2,000 characters per text (enforced) |
| Updates | 50 per second per plugin, coalesced per animation frame (enforced) |
| Images | 256 KiB before decoding, 512 px, re-encoded (enforced) |
| Data | 256 KiB per source response, last value only (enforced) |
| Browser-side memory per declarative widget | Small against a tab; UNVERIFIED, measured with 0, 10 and 30 placed widgets |
| Refresh wake-ups | None while no copy is visible for `when: visible` sources |
| Logic | As in [process-model](process-model.md), section 6 |

## 8. Installable from websites

A widget is a plugin package, with or without logic, and installs through the same link,
dialog and card ([packages](packages.md), section 4). A package with widgets and no
`logic` never starts the plugin host.

## 9. Tests

- unit: widget files with unknown placements, sizes a placement does not allow, layouts
  missing for a declared size, nodes a placement does not allow (controls in
  `newtab.grid`), duplicate ids;
- unit: placement limits per plugin and total, overflow order, the title bar's width
  cap and minimum draggable space;
- unit: data-source URL templates: placeholders other than `config.*`, encoding of
  `/`, `?`, `#`, `%` and non-ASCII values, hosts not granted, `every_min` bounds,
  budget accounting with an injected clock, back-off;
- unit: the new tab renderer escapes every text and builds inline SVG only from
  numbers; done in `plugins::newtab` (`newtab/tests.rs`: escaping, classes only from
  enums, https links only, controls refused, the size cap, the fallback reasons with an
  injected wait) and `error_page`'s tests (no script on either page, the plugin named);
  e2e in `tools/e2e/checks/newtab.mjs` (the page only once accepted and never in
  private tabs, a grid tile, the fallback when the plugin fails);
- done: the placement checks in `plugins::widgets` (`widgets/tests.rs`: catalog sizes,
  limits per plugin and in total, undrawn placements, `multiple`, restoring stored
  placements), the e2e checks in `tools/e2e/checks/widgets.mjs` (a placed copy renders
  in its frame in the sidebar's top slot and is removed with its frame), and
  `crates/plugins/tests/widget_plugins.rs` (the end-to-end fixture and the demo load);
- e2e: a data-bound widget shows the fixture server's value, refreshes only while
  visible, and makes no request when hidden; dragging a widget between placements and
  resizing it persists across a restart; keyword mode sends only the text after the
  keyword, and typing without the keyword sends nothing (fixture plugin records every
  delivery); a plugin item in the title bar leaves the draggable space.
