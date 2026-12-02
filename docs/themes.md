# Themes

A theme sets the colours, shape, glass, shadows, motion curve and font of everything the
browser draws itself: the sidebar and top bar, menus, cards and sheets, the settings, the
new tab and error pages, the window's edges and DevTools in the dock. It never changes
web pages. The decision and its reasons are in
[ADR 0029](adr/0029-themes-as-validated-tokens.md); this document describes what is
built.

## Choosing and changing a theme

Settings › Appearance shows the installed themes: Default (the browser's look before
themes), Fjord, Ember and Moss. Each card is drawn in its theme's colours for the
variant shown, with your changes applied, so a card shows what choosing it gives. A
theme your changes do not fit (a changed colour that breaks a rule over it) is dimmed,
and choosing it says which rule.

"Light or dark" chooses the variant; it is not part of a theme.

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
(`crates/theme/src/builtin.rs`).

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

## Where the code is

- `crates/theme`: the token catalog, the `theme.json` parser, the rules and the
  built-in themes (`themes/*.json`); no I/O.
- `crates/app/src/ui/theme.rs`: the overrides, the appearance controls, the settings
  migration, the editor's rows, the export, and a look as custom properties and as
  DevTools' design tokens.
- `crates/app/ui/src/settings/themes.tsx`: the gallery, the swatches and the editor.
