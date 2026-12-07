# Themes

A theme sets the colours, shape, glass, shadows, motion curve and font of everything the
browser draws itself: the sidebar and top bar, menus, cards and sheets, the settings, the
new tab and error pages, the window's edges and DevTools in the dock. It never changes
web pages. The decision and its reasons are in
[ADR 0029](adr/0029-themes-as-validated-tokens.md); this document describes what is
built.

The new tab page takes the theme's tokens from the browser (`look.css`) and mixes its
gradients and animated backgrounds from the theme's ground, surface, accent and tints
(`ui/src/styles/landing-tokens.css`; see [the new tab page](new-tab-page.md)).

## Choosing and changing a theme

Settings › Appearance › Themes shows the installed themes: Default (the browser's look before
themes), Fjord, Ember, Moss and High contrast. Each card is drawn in its theme's colours for the
variant shown, with your changes applied, so a card shows what choosing it gives. A
theme your changes do not fit (a changed colour that breaks a rule over it) is dimmed,
and choosing it says which rule.

"Light or dark" chooses the variant; it is not part of a theme.

While the system asks for more contrast (`prefers-contrast: more`) or forces its
colours (`forced-colors: active`), the browser draws with High contrast in place of the
chosen theme, without your overrides, which could take contrast away again. The chosen
theme stays chosen and comes back when the system stops asking. "High contrast when the
system asks" turns this off. High contrast goes beyond the rules: body text reaches 7:1
against both grounds, and white text on its accent 4.5:1 (a test in
`crates/theme/src/builtin.rs` of uqlock/commons checks both).

The accent colour, density, corners and glass controls are overrides of the theme:

| Control | Choice | Override |
|---|---|---|
| Accent colour | the theme's own (marked with a dot) | none |
| | a swatch | `accent`, the swatch's colour in each variant |
| Density | the theme's density | none |
| | another one | `density` |
| Corners | Normal | none: the theme's radii |
| | Square | `radius-s` 4, `radius-m` 4, `radius-l` 6 |
| | Round | `radius-m` 14, `radius-l` 22 |
| Glass | on | none (over a theme without glass: `glass-blur` 18) |
| | off | `glass-blur` 0 |

A control changes only its own tokens. When the overrides hold values no choice gives
(set in the editor), the control shows no choice selected.

"Customize" lists every token of the variant shown with its value. Colours, numbers and
the curve apply as soon as the text is a whole value; a font applies on Enter or when
the field is left. A value that breaks a rule is not applied: it stays in the field with
the reason, which names the variant, the token and the rule. The token named can be
another than the one edited: a darker `surface` can leave `text-3` without enough
contrast. "Reset" on a row removes that override, "Reset all changes" removes all of
them in both variants.

Settings written before themes existed (`accent`, `density`, `corners`, `glass`) are
turned into the same overrides when the browser starts; blue, their default, becomes no
override, so a theme chosen later shows its own accent.

## Exporting

"Export" writes the chosen theme with your changes as `<name>.theme.json` in the
download folder, next to a file of that name if one exists, never over it. Each variant
is written as it shows on screen (overrides that break a rule over the theme are left
out, as they are on screen), as its difference from the Default theme. The file is read
back with the same checks as any other theme before it is written, so a name the rules
refuse is refused when exporting.

The exported theme's id is `local.` followed by the name in lowercase ASCII letters,
digits and `-` (`My Dusk` becomes `local.my-dusk`). It is a placeholder for a file on
your machine: before a theme is published, give it an id under a domain you own
(`org.example.dusk`). Installing theme packages is not available yet.

## `theme.json`

```json
{
  "schema": 1,
  "id": "org.example.dusk",
  "name": "Dusk",
  "dark": { "ground": "#16161d", "surface": "#202029", "accent": "#7f8cff" },
  "light": { "accent": "#4b55c9" }
}
```

- `schema` is 1. A file of another schema is refused as such.
- `id`: 3 to 128 bytes, two or more labels of lowercase ASCII letters, digits and `-`,
  no label starting or ending with `-`. `builtin.` is reserved for the browser's themes.
- `name`: 1 to 48 characters in NFC, without control, formatting or invisible
  characters.
- `dark` and `light`: one or both; a variant left out is the Default theme's. A variant
  written as `null` is refused.
- Unknown or repeated fields and tokens are refused, and so is a file over 64 KiB.

### Tokens

Every token a variant leaves out is the Default theme's value
(`crates/theme/src/builtin.rs` in uqlock/commons).

| Token | Value |
|---|---|
| `ground` | The window behind the sidebar and around the pages. Opaque. |
| `surface` | Raised panels: menus, cards, sheets. Opaque. |
| `fill`, `fill-hover`, `fill-active` | Controls at rest, under the pointer and pressed. |
| `hairline` | Separators and outlines. |
| `text`, `text-2`, `text-3`, `text-4` | Text from the most to the least prominent. |
| `text-off` | Text of disabled controls only. |
| `focus` | The focus outline. |
| `accent` | Selections, switches and highlights. |
| `good`, `warn`, `bad` | Success, warnings and errors. |
| `bar` | Progress bars. |
| `tint-blue` to `tint-gray` | The eight workspace and group colours. |
| `radius-s`, `radius-m`, `radius-l` | 0 to 24 (DIP). Unset: each element keeps its own radius. |
| `density` | `compact`, `regular` or `spacious`. |
| `glass-blur` | 0 to 40 (DIP); 0 turns the glass off and floating surfaces are opaque. |
| `glass-opacity` | 0.6 to 1: how opaque the glass is. |
| `shadow` | 0 to 1: the strength of every shadow. |
| `motion-curve` | `[x1, y1, x2, y2]`, a cubic Bézier: x in 0 to 1, y in -0.5 to 1.5. Reduced motion still wins. |
| `font` | `system-ui`, `sans-serif`, `serif`, or an installed family: 1 to 64 letters, digits, spaces and `-`. A family that is not installed falls back to `system-ui`. |

Colours are written `#rrggbb` or `#rrggbbaa` and nothing else.

### Rules

A theme is checked on each variant as it resolves over the Default theme, and the
user's overrides on the theme as it resolves with them. A look that breaks a rule is
refused, never adjusted.

- Contrast (WCAG 2.2; a colour with alpha is measured as it shows over the background):
  `text` and `text-2` at least 4.5:1 against `ground` and `surface`; `text-3` and
  `text-4` 3:1; `text-off` 1.5:1; `accent`, `good`, `warn`, `bad` and `bar` 3:1 against
  `surface`.
- `ground` and `surface` are opaque and keep their variant's polarity: relative
  luminance at most 0.18 in `dark`, at least 0.4 in `light`.
- Hues, measured over `surface`: `bad` 345° to 20°, `warn` 25° to 55°, `good` 85° to
  170°, each with an HSL saturation of at least 30 %.

A refusal reads like `light: text-2 has a contrast of 2.10:1 against ground, below the
4.5:1 required`.

Text on the accent (link hints, drag badges) is not a token: the browser writes it
white where white has 4.5:1 against the accent, black otherwise, so every accent gets
readable text (`Look::on_accent` in uqlock/commons `crates/theme/src/resolve.rs`).

## Layouts

A theme may also arrange the window: `layout` in `theme.json` is a tree of regions
holding the pieces the browser draws, chosen per layout setting
([ADR 0031](adr/0031-theme-layouts-and-part-styles.md)). A theme without a layout, the
Default theme included, uses the browser's own (`crates/theme/layouts/default.json` in
uqlock/commons), which arranges the window as it was before layouts existed. No built-in
theme has a layout of its own yet, and an installed theme's layout will apply only once
you accept it, so today the window always has the browser's own layout.

The window follows the layout as the settings change and as the window's width moves
from one class to another. Pieces the layout does not place are not drawn.

```json
"layout": { "kind": "window", "children": [
  { "kind": "top_bar", "height": 40, "children": [
    { "kind": "nav_buttons" }, { "kind": "spacer" }, { "kind": "omnibox" }, { "kind": "spacer" } ] },
  { "kind": "row", "children": [
    { "kind": "sidebar", "width": 248, "children": [ { "kind": "tab_list" }, { "kind": "footer" } ] },
    { "kind": "row", "children": [ { "kind": "page" }, { "kind": "dock" } ] } ] } ] }
```

### Nodes

| Kind | Fields | What it is |
|---|---|---|
| `window` | `children` | The whole window; the root, and only the root. |
| `top_bar` | `height` (32 to 64), `children` | The bar across the top, the window's title bar. |
| `sidebar` | `width` (52 to 400), `children` | The sidebar beside the pages. |
| `row`, `column` | `children` | Regions side by side, or one above the other. |
| `page` | | The page area (one page, or two in split view). |
| `dock` | | The developer tools' dock, on profiles that have it. |
| `omnibox` | | The address field with its lock. |
| `tab_list` | | The pinned tabs and the tab list. |
| `nav_buttons` | | Home, back, forward and reload. |
| `footer`, `workspaces`, `downloads` | | The profile button, the workspace switcher and the downloads button, in the footer row. |
| `spacer` | | Empty space; in the top bar it moves the window. |
| `placement` | `id` | Where the widgets of a placement go: `titlebar.leading`, `titlebar.center`, `titlebar.trailing` in the top bar; `sidebar.top`, `sidebar.between`, `sidebar.bottom`, `sidebar.panel`, `sidebar.compact`, `footer`, `status` in the sidebar. Widgets are not drawn yet. |
| `when` | `test`, `then`, `else` (optional) | `then` when the test holds, otherwise `else` or nothing. |

Sizes are in DIP. A test is `{"bind": ..., "op": "eq" | "ne", "value": ...}` on one of:

| Binding | Values |
|---|---|
| `/settings/address_bar` | `"sidebar"`, `"top"` |
| `/settings/sidebar_side` | `"left"`, `"right"` |
| `/settings/compact` | `true`, `false` |
| `/settings/dock_side` | `"right"`, `"bottom"` |
| `/window/width` | `"narrow"` (below 960 DIP), `"regular"` (960 to 1599), `"wide"` (1600 and wider) |

Unknown, repeated and `null` fields are refused, and so is a node written as an array;
a layout is at most 16 levels deep and 256 nodes (both branches of every `when`
counted).

### Rules

A layout is checked for every combination of the settings it reads and every width
class, and refused whole if one combination breaks a rule. The refusal names the
combination: `layout with address_bar "sidebar": has no omnibox: the address field with
its lock must always be shown`.

- Exactly one `omnibox`, `tab_list`, `page`, `top_bar`, `sidebar` (where prompts and
  permission requests rise) and `dock`; `nav_buttons`, `footer`, `workspaces`,
  `downloads` and each placement at most once.
- The top bar keeps at least one `spacer`: its empty space moves the window.
- The page keeps at least 400 by 300 DIP in a window as narrow as its width class
  allows (720 DIP stands for a narrow window) and 540 DIP high, counting 16 DIP of
  margins on each axis.
- Pieces stand only in the top bar or the sidebar; regions never inside them.
- What the browser can draw today: the window is the top bar above a row of the
  sidebar and the page area, in either order; the page area is a `row` (the dock on
  the right) or a `column` (the dock below) of the `page` and then the `dock`. The top
  bar holds `nav_buttons` first, the `omnibox`, spacers and its placements; the
  sidebar holds a selection of `omnibox`, `tab_list`, `footer`, `workspaces` and
  `downloads` in that order, with its placements anywhere. A layout the browser could
  not draw as written is refused rather than drawn differently.

### In JSX

The JavaScript SDK compiles a layout written in JSX into the same tree:

```tsx
import { eq, layout, Dock, Footer, NavButtons, Omnibox, Page, Row, Show, Sidebar,
  Spacer, TabList, TopBar, Window } from "@uqlock/widgets/layout";

export const dusk = layout("dusk", ({ settings, window }) => (
  <Window>
    <TopBar height={40}>
      <NavButtons /><Spacer /><Omnibox /><Spacer />
    </TopBar>
    <Row>
      <Show when={eq(window.width, "narrow")} fallback={<Sidebar width={320}><TabList /><Footer /></Sidebar>}>
        <Sidebar width={200}><TabList /></Sidebar>
      </Show>
      <Row><Page /><Dock /></Row>
    </Row>
  </Window>
));
```

`node bin/build.mjs --out <dir> dusk.tsx` writes `dusk.layout.json`, the value of
`layout`. `<Show>` and `<Switch>` test the settings with `eq` and `ne`;
`<Show when={settings.compact}>` tests the compact sidebar for being on. Anything else
(HTML, a widget's components, unknown props, a size that is not a whole number, a test
of something else or of a value the setting never has, a hook) is a build error at the
place it is written. The rules above are the browser's to check, when the theme loads.

## Where the code is

- `crates/theme` (uqlock/commons): the token catalog, the `theme.json` parser, the rules and the
  built-in themes (`themes/*.json`); layouts and their checks (`src/layout.rs`) and the
  browser's own layout (`layouts/default.json`); no I/O.
- `sdk/js/src/layout.ts` (uqlock/devkit): the JSX layout components;
  `sdk/js/src/compile.ts` compiles them.
- `crates/app/src/ui/theme.rs`: the overrides, the appearance controls, the settings
  migration, the editor's rows, the export, and a look as custom properties and as
  DevTools' design tokens.
- `crates/app/ui/src/settings/themes.tsx`: the gallery, the swatches and the editor.
