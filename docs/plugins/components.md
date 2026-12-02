# Plugins: interface components, modals and menus

Status: the vocabulary's first nodes and the shield card's contribution point are
implemented (`crates/plugins/src/components.rs`, `crates/app/src/security/sitecard.rs`,
`ui/src/sitecard/`); the rest is proposed design. Sections 1 to 5 keep the text of
the earlier design (`docs/plugins.md`, sections 10.2 to 10.6). Placements (the earlier
"slots") are in [widgets](widgets.md).

## 1. Component vocabulary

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
- every interactive element carries a key; activating it sends a `component_action`
  delivery with the element's key and value to the plugin, or runs the plugin command
  or built-in action the element names when the widget has no logic.

Implemented (`components.rs`, used by the shield card's sections): `stack`, `divider`,
`text`, `badge`, `meter`, `list`, `toggle`, `button`. Proposed additions, each needed by
a placement or a data-bound widget:

| Node | Fields | Notes |
|---|---|---|
| `icon` | `name` (browser icon set) or `asset` (package PNG), `tone` | Reserved icons refused (section 2) |
| `image` | `asset` or `data` (from a data source, PNG or JPEG), `fit`, `max_px` | Decoded and re-encoded by the browser process, at most 512 px and 256 KiB before decoding |
| `progress` | `value`, `max`, `label` | |
| `sparkline` | `values` (at most 200 finite numbers), `tone` | Drawn by the browser |
| `chart` | `kind` (`bar`, `line`), `series` (at most 4, 200 points each), `labels` | No canvas or script; drawn by the UI page |
| `grid` | `columns` (1 to 4), `children` | For the new tab grid and wide placements |
| `spacer` | `size` from the gap scale | |
| `link` | `url` (`https`), `label` | Opens a new tab after a click; the host is shown beside the label; never `javascript:`, `data:` or other schemes |
| `number`, `time` | `value`, `format` (`integer`, `decimal:2`, `percent`, `bytes`, `relative`, `clock`, `date`) | Formatted by the browser in the interface's locale |
| `select` | `key`, `options` (at most 50), `value` | |
| `text_input` | `key`, `placeholder`, `max` (at most 1,000) | Single line; never a password field, no autofill; the "typed text goes to <plugin>" note (section 2) |
| `when` | `test` (`{"bind": <pointer>, "op": "exists" \| "eq" \| "ne" \| "lt" \| "gt", "value"?: <literal>}`), `then`, `else`? (trees) | Compiled from `<Show>` in static JSX widgets (ADR 0030); the untaken branch is not rendered and counts toward the node limit |

Data binding (for declarative widgets with data sources, [widgets](widgets.md),
section 5): any text, number, value or list field may be `{"bind": "<JSON pointer>",
"format": ...}` instead of a literal, and a `list` may be `{"each": "<pointer>",
"item": <tree>}` (at most 100 items). Bindings are resolved by the browser against the
last data the source returned; a missing value renders as an em dash, never as the
pointer.

Limits: 500 nodes, depth 12, 2,000 characters per text node, 192 KiB serialized (so a
tree fits in one protocol message, [ipc](ipc.md), section 2), 50 updates per second per
plugin (coalesced per animation frame). Updates are keyed patches, so the UI page can
animate insertions, removals and moves like the tab list does.

## 2. Anti-spoofing rules

- Every plugin component appears inside a frame that shows the plugin's name and icon
  (cards, panels, popovers) or carries the plugin's icon (toolbar buttons, status items,
  menu entries). Plugins cannot remove it.
- Reserved icons (the lock, the browser's prompt and permission icons, the shield) are
  not available to plugins.
- Plugin text is rendered as text, never as HTML, and with the browser's fonts and
  sizes; plugins cannot set colours or fonts directly (section 3).
- Modals and menus are drawn with the plugin's frame and anchored as section 6 says;
  they cannot overlap the prompt sheet, the hold-to-confirm sheet, the password dropdown
  or the address field while one of those is shown.
- `text_input` fields carry a note "typed text goes to <plugin>" when focused.

## 3. Theming and motion

- Plugins choose semantic tones (`neutral`, `accent`, `positive`, `warning`, `danger`)
  and sizes from fixed scales; the UI page maps them to its tokens (`--surface`,
  `--text-2`, ... in `styles/tokens.css`), so plugin components follow the light and dark
  themes automatically.
- Motion is the browser's: entrance, exit and reordering of plugin nodes use the same
  `--spring` and `--fast` values as the rest of the interface and respect
  `prefers-reduced-motion`. Plugins can ask only for a semantic `emphasis` on a node
  (a short highlight), not for animations.

## 4. Drag and drop

Plugin components can be drop targets for tabs and workspaces through the existing
framework (`target()` in `ui/src/app/interact.ts`), declared in the component tree
(`accepts: ["tab"]`). A drop sends a `component_action` delivery with the tab IDs, and
addresses only with `tabs.urls`. Plugins cannot start drags carrying browser payloads;
plugin list items can be reordered within their own list.

## 5. Shield card sections

The shield card (ADR 0012) is drawn from sections registered at the `shield.sections`
contribution point. The browser's own sections ("This site", "Blocked hosts", "What was
blocked", "Filter lists") are registered and validated through the same model a
plugin's will be (`crates/plugins/src/components.rs`, `sitecard::shield_sections`), so the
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
- The section's content is a component tree (section 1) validated by the browser:
  at most 500 nodes, depth 12, 2,000 characters per text, keys of the same alphabet as
  ids and unique in the tree, finite meter values within their maximum. Text with
  control, bidi or zero-width characters is refused, not cleaned. The vocabulary in use
  is `stack`, `divider`, `text`, `badge`, `meter` (a labelled bar, used for the blocked
  hosts), `list`, `toggle` and `button`.
- A switch or button sends only its key and state (`Command::SiteCardAction`); the browser
  accepts keys that the section it last drew contains. A plugin's would reach the plugin
  as a `component_action` delivery ([ipc](ipc.md), section 4.3); until the plugin host
  exists, plugin sections are refused there and draw nothing.

## 6. Modals and menus

Plugins open modals and menus through requests ([host-api](host-api.md), section 3.1);
the browser draws them with the UI page on the surface over the window, like the
browser's own menus and cards (ADR 0006, ADR 0012). No plugin pixels and no new view or
process are involved.

### 6.1 Modals

- A modal is a component tree in a card with the plugin's frame (name and icon in the
  header, a close button the plugin cannot remove), centred over the window or anchored
  to the control that opened it.
- Sizes: `small` (320 x up to 240 DIP), `medium` (480 x up to 480), `large` (720 x up to
  640), clamped to the window less 48 DIP on each side; content scrolls inside.
- Opening needs a fresh gesture on the plugin's own interface (the `gesture` token of a
  `command` or `component_action` delivery, at most 2 s old). Plugins cannot open a
  modal on their own: no modal appears because a page loaded or a timer fired.
  Exception: an agent session may open one modal per session step to ask the user a
  question ([automation](automation.md), section 8), framed as "Agent asks".
- One modal per plugin at a time, and only one plugin modal on screen; a second request
  replaces the plugin's own modal or fails with 409 if another plugin's is shown.
- A modal closes on Escape, its close button, a click outside it, a tab switch or
  window resize (as the site cards do), or `modal_close`. The plugin receives
  `modal_closed` with the reason.
- Controls in a modal send `component_action` like widgets. `text_input` in a modal
  carries the "typed text goes to <plugin>" note.
- Modals never cover the hold-to-confirm sheet, the prompt sheet or the password
  dropdown: those take precedence and close a plugin modal.

### 6.2 Menus

- `menu_open` shows a popup menu anchored to one of the plugin's own controls (by
  widget instance and key), during a gesture. Items: `{ key, title, icon?, checked?,
  disabled?, submenu? }`, at most 50 items and one submenu level; titles are plain text
  of at most 64 characters.
- The menu is built into a `menus::Built` and drawn exactly like the browser's menus
  (placement by `surface.rs`, same motion, keyboard navigation). A choice sends
  `component_action` with the item's key.
- Context-menu entries (`menus.rs` contexts) remain declarative contributions
  ([events-and-contributions](events-and-contributions.md), section 2): opening a
  context menu never waits for a plugin.
- The context-menu header placement (`menu.header`, [widgets](widgets.md)) shows a
  small widget above a context menu's entries; it is rendered from the widget's last
  tree, never fetched when the menu opens.

## 7. Tests

- unit (`components`): node and depth limits, reserved icons, no password inputs,
  text-only content, `link` schemes, binding pointers (syntax, depth at most 16, length
  at most 256), `each` limits, finite numbers, patch application on keyed trees;
- unit: modal sizes clamped; gesture token expired, reused or from another plugin
  refused; a second plugin's modal refused with 409;
- e2e: a plugin widget renders with its frame and follows the theme; markup in plugin
  text renders as text; a modal opens only after a click on the plugin's control and
  closes on Escape with `modal_closed`; a plugin menu's choice reaches the plugin; the
  UI page's CSP is unchanged (no `'unsafe-inline'`).
