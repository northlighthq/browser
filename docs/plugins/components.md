# Plugins: interface components, modals and menus

Status: the vocabulary's first nodes and the shield card's contribution point are
implemented (`crates/plugins/src/components.rs`, `crates/app/src/security/sitecard.rs`,
`ui/src/sitecard/`). The full widget vocabulary with bindings, `each` and `when` is
validated (`crates/plugins/src/layout.rs`, section 1.1) but not yet rendered by the UI
page; the rest is proposed design. Sections 1 to 5 keep the text of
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
| `icon` | `name` (browser icon set) or `asset` (package PNG), `tone` | Reserved icons refused (section 2); `name` is one of `layout::IconName` |
| `image` | `asset` or `data` (from a data source, PNG or JPEG), `fit`, `max_px` | Decoded and re-encoded by the browser process, at most 512 px and 256 KiB before decoding |
| `progress` | `value`, `max`, `label` | |
| `sparkline` | `values` (at most 200 finite numbers), `tone` | Drawn by the browser |
| `chart` | `chart` (`bar`, `line`), `series` (1 to 4 of `label`, `tone`, `values`, 200 points each), `labels` | No canvas or script; drawn by the UI page. The field is `chart` because `kind` names the node |
| `grid` | `columns` (1 to 4), `children` | For the new tab grid and wide placements |
| `spacer` | `size` from the gap scale | |
| `link` | `url` (`https`), `label` | Opens a new tab after a click; the host is shown beside the label; never `javascript:`, `data:` or other schemes. `url` is a literal for now (a bound one could only be checked when rendered) |
| `number`, `time` | `value`, `format` (`integer`, `decimal:2`, `percent`, `bytes`, `relative`, `clock`, `date`) | Formatted by the browser in the interface's locale |
| `select` | `key`, `options` (at most 50), `value` | |
| `text_input` | `key`, `placeholder`, `max` (at most 1,000) | Single line; never a password field, no autofill; the "typed text goes to <plugin>" note (section 2) |
| `when` | `test` (`{"bind": <pointer>, "op": "exists" \| "eq" \| "ne" \| "lt" \| "gt", "value"?: <literal>}`), `then`, `else`? (trees) | Compiled from `<Show>` in static JSX widgets (ADR 0030); the untaken branch is not rendered and counts toward the node limit |
| `each` | `each` (pointer to a list), `max`? (1 to 100, default 100), `item` (tree) | Compiled from `<For>`; stands for its copies among its parent's children |
| `list_item` | `key`, `children` | A row of a `list` in widget layouts (the shield card's lists keep their `{key, children}` rows) |

Data binding (for declarative widgets with data sources, [widgets](widgets.md),
section 5): any text, number, value or list field may be `{"bind": "<JSON pointer>",
"format": ...}` instead of a literal, and a `list` may be `{"each": "<pointer>",
"item": <tree>}` (at most 100 items). Bindings are resolved by the browser against the
last data the source returned; a missing value renders as an em dash, never as the
pointer.

### 1.1 Widget layouts as implemented

`plugins::layout` validates widget layouts (`WidgetNode`, exported to
`crates/plugins/bindings/` for the JavaScript SDK). It is a type of its own: the shield
card keeps `components::Node`, so its renderer and bindings are unchanged until the UI
page renders widgets (U2). Choices the design above left open:

- **Pointers** are JSON pointers (RFC 6901, `~0` and `~1` only) whose first token names
  the root: `/data/...` (the data source's last response), `/config/...` (the placed
  copy's configuration) or `/item/...` (the element of the innermost `each`, refused
  outside one). At most 256 bytes and 16 tokens, the root included; no control, bidi or
  zero-width characters.
- **Text** fields take a literal, one binding, or an array of up to 32 literals and
  bindings joined in order (`["Max ", {"bind": "/item/max"}, " °C"]`); the literal parts
  share the 2,000-character limit.
- **Formats** (`integer`, `decimal:0` to `decimal:6`, `percent`, `bytes`, `relative`,
  `clock`, `date`) only where a value is written as text: in text bindings, and as the
  `format` of `number` (number formats) and `time` (time formats, values in milliseconds
  since the Unix epoch). A binding in a numeric, boolean or list field takes none.
- **Which fields bind**: texts and labels; `value` and `max` of `progress` and `meter`;
  `value` of `number`, `time` and `select`; `on` and `enabled` of `toggle`;
  `values` of `sparkline` and chart series; chart `labels`; `data` of `image`. Never
  keys, tones, sizes, `url`, `asset`, `action`, `placeholder`, select options or meter
  `tags`.
- **`each`** is a node of its own, allowed only among the children of `stack`, `grid`,
  `list_item` and the rows of `list` (where its item must be a `list_item`), never as
  the root or a branch of `when`. Its item counts once toward the node limit; the
  browser keeps the rendered tree within 500 nodes when it repeats items. Controls
  (`button`, `toggle`, `select`, `text_input`) inside an `each` are refused, since
  their keys would repeat once per item. A `list_item` key inside `each` gets `.<index>`
  appended once per enclosing `each` when rendered, so it may be at most 61 characters
  (58 inside two).
- **`when`**: `exists` holds when the value is present and not `null` (an empty string
  or `false` exists); `eq` compares with a string, finite number or boolean; `ne` holds
  when the value is missing or differs; `lt` and `gt` compare numbers with a finite
  number. `when` and `each` count as a node and a level each.
- **Numbers** are finite; bars (`progress`, `meter`) with literal values need
  `0 <= value <= max` and `max > 0`.
- **Icons**: the browser icons plugins may name are `layout::IconName`; the lock, the
  insecure mark, the shields, the site button, the key, the security key and TPM chips
  and the private-tab icon are reserved (`layout::RESERVED_ICONS`). An `asset` (and an
  image's) is a package PNG path under the package's own path rules.
- **Buttons** may carry an `action`: a plugin command id (`[a-z0-9_-]`, 1 to 32), run
  when the widget has no logic. Whether a button may name a built-in action (for
  example refreshing the widget's data source) is open.
- **Strictness**: unknown fields are refused anywhere in a layout (so `style`, `class`,
  `html` or `type: "password"` never pass); the whole layout must serialize within
  192 KiB. Refusals name the place as a JSON pointer into the layout
  (`/children/2/then`).

Limits: 500 nodes, depth 12, 2,000 characters per text node, 192 KiB serialized (so a
tree fits in one protocol message, [ipc](ipc.md), section 2), 50 updates per second per
plugin (coalesced per animation frame). Updates are keyed patches, so the UI page can
animate insertions, removals and moves like the tab list does.

### 1.2 Keyed patches (proposal)

Proposed by the JavaScript SDK's logic runtime (`sdk/js/src/patch.ts` in uqlock/devkit)
and applied by the browser (`plugins::patch`); the format still awaits both maintainers'
review. A `widget_patch` carries a JSON array of JSON Patch operations (RFC 6902), applied in
order to the last tree of that widget copy:

- Only `add`, `remove`, `replace` and `move`; paths are JSON pointers into the tree
  (`/children/3/items/0`), `""` for the whole tree.
- Nodes of the same `kind` are compared field by field; a node whose `kind` changed is
  replaced whole.
- A list whose elements all carry distinct `key`s (the rows of a `list`) is compared by
  key: removed rows first (highest index first), then each row in its new order is
  added or moved to its index (`move` with `from`), then patched where it changed. Every
  other list is compared by position.
- The SDK sends `widget_render` for a copy's first tree, after a render or patch the
  browser refused, and whenever the patch would be longer than the tree; nothing when
  the tree did not change.

The browser applies a patch to a copy of its last tree (`plugins::patch`: the four
operations, `-` only to append, no move into a node's own descendant, at most 4,096
operations), validates the result as a whole tree (section 1.1) and refuses the update
(400) if an operation does not apply or the result is invalid; the last tree stays and
the plugin, which is told, sends the next tree whole. A refusal's message never quotes
the plugin's text. Tested: `plugins::patch` and `supervisor::tests::widgets` (section 7),
the SDK's round trips through an applier written from RFC 6902
(`sdk/js/test/logic.test.mjs` in uqlock/devkit), and the counter fixture in the JavaScript host
(`crates/host/tests/js.rs`, `widget_*`).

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

### 6.3 As implemented

`app::shell::plugin_widgets` draws modals and menus; the supervisor
(`plugins::supervisor::widgets`) checks every request first: the gesture token
(single use, 2 s, the plugin's own, minted only for controls the copy or modal last
drew), the tree, one modal on screen (409 for another plugin's, a plugin's own is
replaced and reported `replaced`) and a menu anchor that is a shown control. Not done
yet:

- a modal is always centred, never anchored to its control;
- a modal closes as section 6.1 says (and when the focus leaves it, a navigation of the
  shown page moves the pages under it, or the plugin crashes or is unloaded), and when
  anything else takes the surface (a menu, a site card, the password dropdown or save
  card, the address field's suggestions); the prompt sheet and the hold-to-confirm
  sheet are drawn in the sidebar and do not close it;
- the frame's mark is a neutral square, not the plugin's icon; menu items' `icon` is
  ignored;
- the menu opens in the sidebar's menu context, whatever placement the control is in.

## 7. Tests

- unit (`components`, `layout`): node and depth limits, reserved icons, no password
  inputs, text-only content, `link` schemes, binding pointers (syntax, depth at most 16,
  length at most 256), `each` limits, finite numbers, `when` operators (done in
  `layout`); patch application (done in `patch`: the operations, refused paths and
  moves, atomic failure, messages without the plugin's control or bidi characters);
  resolution of bindings into the tree the page draws (done in `resolve`: escaping of
  bound text, formats, `each`, `when`, the node limit after expansion);
- unit (`supervisor::tests::widgets`, done): a valid tree or patch is drawn; a refused
  patch keeps the last tree and the plugin is told (bidi text, unknown kind, duplicate
  key, bad path, a failing operation); a refusal never echoes the plugin's text; more
  than 50 updates a second are refused; a gesture token works once, within 2 s, for
  its own plugin and only for a shown control; a second plugin's modal is refused with
  409 and a plugin's own is replaced; a dismissed modal is reported and later updates
  get 404; a crash closes the modal; a menu anchor must be a shown control and its
  choice is delivered once; modal sizes clamped (done in `app::ui::surface`);
- e2e (`tools/e2e/checks/widgets.mjs`, done): a plugin widget renders with its frame
  and the "development" badge; markup in plugin text renders as text; the frame follows
  the theme; a click's patch is drawn; a refused patch keeps the last tree and its text
  is neither drawn nor logged; a focused text field names the plugin; a modal opens only
  after a click on the plugin's control, framed inside the window, and closes on Escape
  and on a tab switch with `modal_closed`; a plugin menu is headed by the plugin's name
  and its choice reaches the plugin; the UI page's CSP is unchanged (the existing CSP
  check).
