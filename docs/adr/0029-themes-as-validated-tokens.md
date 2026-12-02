# 0029. Themes as validated design tokens in signed packages

Status: Proposed
Date: 2026-12-02

## Context

The product owner asked for a theming system covering the whole interface, with themes
that others can publish, and decided (2026-12-02): a theme sets design tokens only, never
CSS; it reaches every surface the browser draws; and themes are distributed as signed
packages from the start, through the same install flow as plugins (ADR 0019, ADR 0020).

Facts:

- The interface's look today is a light or dark choice (optionally following the
  system), an accent from six choices, a density, a corner style and the glass toggle
  (`settings.rs`, `ui/src/styles/appearance.css`, `applyLook` in `ui/src/app/store.ts`).
- Most colours of the UI page are tokens in `ui/src/styles/tokens.css`, but about a
  hundred colour literals remain in other style files (`omnibox.css`, `passwords.css`,
  `containers.css`, `controls.css`, ...).
- Several colours are drawn outside the UI page's style sheets: the window background
  (`WINDOW_BACKGROUND`, `LIGHT_BACKGROUND` in `shell/window.rs`), the corner masks
  (`ui/corners.rs`), the veil's image of the panels' boxes, the error and new tab pages
  generated in Rust (`navigation/error_page.rs`), colours in `input/menus.rs` and
  `workspace/spaces.rs`, and DevTools' appearance (`ui/devtools-theme.css`, 85 colour
  values, ADR 0013). If any of them does not follow a theme switch, the window shows the
  old colour for a frame or more.
- The UI page's Content-Security-Policy allows its scripts and styles by hash and forbids
  `'unsafe-inline'`, inline `style` attributes and remote resources (CLAUDE.md). A theme
  that carried CSS would need that policy relaxed or a CSS sanitiser.
- The browser's warnings rely on colour and placement: the lock and shield verdicts
  (`--bad`, `--warn`, `--good`), the prompt sheet, the hold-to-confirm sheet, the plugin
  attribution frame and the "typed text goes to" note (components, section 2). A theme
  must not be able to make them unreadable or swap their meaning.
- Plugin components choose semantic tones, never colours (components, section 3), so
  they follow any theme without change.

## Decision

A theme is a data file of typed design tokens, validated in Rust and resolved by the
browser into values the browser itself serialises; no theme text ever reaches a style
sheet. Themes ship in signed packages and apply to every surface the browser draws.

- **Format** (`theme.json`, `schema: 1`): an `id`, a `name`, and one or both variants
  `dark` and `light`, each a map of tokens. A missing variant uses the built-in one.
  Unknown tokens and unknown `schema` values are refused, and so are unknown or
  repeated fields, a variant written as `null` and files over 64 KiB. The `id` is a
  reverse-DNS name with the rules of plugin package ids; `builtin.` is reserved for the
  themes that ship with the browser. The `name` follows the rules of package names
  (plain text, 1 to 48 characters, NFC).
- **Where the code lives**: the catalog, the parser and the rules are a crate of their
  own, `theme` (no I/O, no CEF, MIT OR Apache-2.0), so the browser, the `package`
  checks of theme packages and `devkit` run the same code. The browser's side
  (`ui::theme` in `app`) holds the user's overrides, the settings migration and the
  serialisation of a look into custom properties.
- **Tokens** (the catalog is a Rust type, exported to the UI page through `ts-rs`):
  - colours: `ground`, `surface`, `fill`, `fill-hover`, `fill-active`, `hairline`,
    `text`, `text-2` to `text-4`, `text-off`, `focus`, `accent`, `good`, `warn`, `bad`,
    `bar`, and the eight workspace and group tints; written `#rrggbb` or `#rrggbbaa`
    only (no names, functions or variables); `ground` and `surface` opaque;
  - shape: a radius scale (`radius-s`, `radius-m`, `radius-l`, each 0 to 24 DIP). A
    radius a look leaves unset keeps each element's own radius: the interface uses
    more radii than three, and the built-in theme sets none;
  - density: `compact`, `regular` or `spacious` (today's setting);
  - glass: blur (0 to 40 DIP) and surface opacity (0.6 to 1); a blur of 0 turns the
    glass off, and floating surfaces are drawn opaque in `surface`;
  - shadow strength (0 to 1);
  - motion: the spring curve (a cubic Bézier, x in 0 to 1, y in -0.5 to 1.5);
    `prefers-reduced-motion` still wins. A duration scale is not part of schema 1:
    durations are written per element in the style files, and a token that changes
    only some of them would promise more than it does;
  - font: `system-ui`, `sans-serif`, `serif`, or an installed family name (1 to 64
    characters of letters, digits, spaces and `-`), falling back to `system-ui`. Font
    files are not part of a theme: fonts are parsed by the renderer, and shipping them is
    a separate decision.
- **Validation refuses, never adjusts**: every value is parsed into its type; text
  tokens must reach a minimum contrast against `ground` and `surface` (4.5:1 for `text`
  and `text-2`, 3:1 for `text-3` and `text-4`), `accent`, `good`, `warn`, `bad` and
  `bar` 3:1 against `surface`; `bad`, `warn` and `good` must stay within red, amber and
  green hue ranges so their meaning cannot be swapped. A refused theme is not applied
  and the interface names the variant, the token and the rule. In detail:
  - contrast is WCAG 2.2's; a colour with alpha is measured as it shows, composited
    over the background it is measured against;
  - `text-off` colours only disabled controls, which WCAG 1.4.3 exempts; it must still
    reach 1.5:1 (the built-in theme's is 2.9:1 in the dark variant and 2.1:1 in the
    light one, below 3:1);
  - `ground` and `surface` are opaque, and keep their variant's polarity (relative
    luminance at most 0.18 in `dark`, at least 0.4 in `light`): hover and pressed
    states are white overlays in the dark variant and black ones in the light one;
  - hues are measured over `surface`: `bad` 345° to 20°, `warn` 25° to 55°, `good`
    85° to 170°, each with HSL saturation of at least 30 %;
  - the rules run on the resolved variant (built-in, theme, overrides). An override
    that breaks one is refused when it is set; overrides read from the settings that
    break one over the chosen theme are left out with a warning.
- **Fixed surfaces**: the prompt sheet, the hold-to-confirm sheet, the lock and shield
  verdicts, the plugin attribution frame and the plugin input note use the theme's
  neutral tokens (which passed the contrast rules) but keep the browser's own danger and
  warning colours, icons and layout.
- **Layers**: the built-in theme, then the selected theme, then the user's overrides.
  Today's appearance settings (accent, density, corners, glass) become overrides on top
  of the theme, and the settings gain per-token overrides from a theme editor. There is
  one system, not two. The light or dark choice and following the system stay settings
  of their own: they choose which variant of the theme is shown, and are not tokens.
  Settings written before themes are migrated when read: each accent swatch becomes
  an `accent` override with the swatch's colour in each variant, compact and spacious
  a `density` override, square corners `radius-s` 4, `radius-m` 4 and `radius-l` 6,
  round corners `radius-m` 14 and `radius-l` 22, and glass off `glass-blur` 0. The
  light variant's orange swatch is darker than before (`#cf7a26` for `#d9822b`, 2.93:1
  against white) so that every swatch passes the accent rule over every built-in
  theme.
- **Delivery**: the browser resolves the effective tokens and pushes them in `UiState`;
  the UI page sets them as custom properties with the CSSOM (`style.setProperty`) on
  every document `applyLook` already handles (the window's page, the top bar popup, the
  surface, the dock). The Content-Security-Policy is unchanged. The browser process uses
  the same resolved values for the window background, the corner masks, the veil, the
  menus' colours, the error and new tab pages and DevTools' theme sheet, so a switch
  changes every surface in the same frame. Colour tokens cross-fade on a switch with the
  browser's motion values.
- **Web pages are not themed**: a theme never changes the content of sites (no forced
  dark mode); only the browser's own pages follow it.
- **Distribution**: a theme package is a signed package (packages, sections 2 and 3)
  whose manifest contributes `themes` and nothing that needs a capability or logic (plugins may also contribute themes, ADR 0031). Its
  install card says that it changes how the browser looks and cannot run code or read
  anything. Theme packages never load in a plugin host, so they can install before the
  host exists, once signing, the install link and install records are in place
  (implementation plan D2, D3).
- **Editor**: Settings, Appearance shows installed themes with live previews; "Customize"
  edits overrides with the contrast rules checked as the user types; "Export" writes a
  `theme.json` that `devkit pack` and `devkit sign` turn into a package. In detail:
  - a preview is drawn from the look choosing the theme would give, the user's
    overrides included; a theme they do not fit is shown with the rule they break;
  - the accent swatches gain "the theme's own" (no override); a control changes only
    its own tokens, a choice equal to the theme's value removes the override, and a
    control whose tokens hold editor values shows no choice;
  - the editor edits the variant shown; a refused value is checked before the command
    runs, so the refusal reaches the field it came from, and is not applied or saved;
  - the export writes each variant as it shows, as its difference from the default
    theme, and reads the file back with the import checks before writing it; its id is
    the placeholder `local.<name>`, to be replaced before packing. It is written to the
    download folder under a free name, never over a file.
- **Keeping it whole**: after the colour literals move into tokens, the UI build fails
  when a style file outside `tokens.css` and `appearance.css` contains a colour literal.
  The split view's divider (`divider.html`) is a page of its own with two greys of its
  own; it is outside the check and does not follow a theme.

## Consequences

- Every surface follows one set of values; adding a colour to the interface means adding
  a token, which is slower to write but keeps themes complete.
- Themes cannot restyle layout or add decoration beyond the tokens; designers who want
  that are refused by design. Revisit if published themes keep asking for the same
  missing token (add the token) or for structural changes (a new decision, not CSS).
- The contrast and hue rules exclude some low-contrast designs; that is intended.
- The token catalog is a storage format and a public API: tokens can be added in a
  `schema` revision, never renamed or removed within one.
- Theme packages exercise signing, install links and install records with no code
  execution, which makes them the first package kind worth shipping.
- Work: a refactor moving the colour literals into tokens (no visual change), the
  `ui::theme` type and its validation, the Rust consumers listed in the context, the
  editor, and the `themes` contribution in `package`.
