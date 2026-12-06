# 0031. Theme layouts and part styles

Status: Proposed
Date: 2026-12-02

## Context

Themes set validated design tokens (ADR 0029). The product owner asked for more: a theme
may rearrange the whole window, reading the user's layout settings and interpreting them
its own way (for example, tabs in a horizontal strip when the address bar is at the
top), and may change how each piece looks, not only its colours.

Facts:

- The window is a set of CEF views placed by `shell/layout.rs` (233 lines) with fixed
  arrangements: the sidebar (the UI page, left or right, 248 or 52 DIP), an optional
  top bar (a popup of the UI page, ADR 0009, ADR 0015), the pages, the split view and
  the DevTools dock. `BoxLayout` resizes children and never clips them (CLAUDE.md).
- The layout settings today are `address_bar` (`sidebar`, `top`), `sidebar_side`,
  `compact` and `dock_side` (`settings.rs`).
- Only one tab list exists, vertical. A horizontal tab strip does not exist.
- The UI page's Content-Security-Policy forbids injected style sheets and inline style
  attributes; raw CSS from a theme could hide or imitate the lock, the prompts or the
  plugin frame (ADR 0029).
- Widgets are written in JSX compiled at build time to validated trees (ADR 0030), so the
  authoring tool and the compile step exist.

## Decision

A theme may include a **layout** and **part styles**, both data compiled from JSX or
written as JSON, validated in Rust, and interpreted by the browser. Neither is CSS.

- **Layout**: a tree of regions (`Window`, `TopBar`, `Sidebar`, `Row`, `Column`,
  `Page`, `Dock`) holding pieces the browser draws: `TabList`, `TabStrip`, `Omnibox`,
  `NavButtons`, `Workspaces`, `Footer`, `Downloads`, `Placement id=...` (widgets), and
  `Spacer`. The layout reads the user's settings through bindings (`settings.address_bar`,
  `settings.sidebar_side`, `settings.compact`, `settings.dock_side`, the window width
  class) and branches with `Show` and `Switch`, so one theme answers every setting.
  Sizes are bounded per region (sidebar 52 to 400 DIP, top bar 32 to 64 DIP).
  `shell/layout.rs` becomes the interpreter of the validated tree for the views, and the
  UI page renders the pieces each view holds.
- **Invariants, checked when the layout loads; a layout that breaks one is refused as a
  whole**: exactly one `Omnibox`, with the lock, in every combination of settings; one
  `Page` of at least 400 by 300 DIP; exactly one tab list or strip; the window's
  draggable space (ADR 0015); the dock and the split view keep working. The prompt
  sheet, the hold-to-confirm sheet, the site cards, menus and the password UI stay on the
  surface above any layout. Validation evaluates the layout for every combination of the
  settings it reads.
- **Part styles, as fine as the browser can keep safe**: a theme may carry a style
  sheet written in CSS syntax that the browser parses in Rust, checks against
  allowlists and serialises again itself (the theme's text never reaches the page; the
  result is applied with the CSSOM, and the CSP is unchanged).
  - Selectors: only the catalog of parts and sub-parts the UI exposes (`tab`,
    `tab::favicon`, `tab::title`, `tab::close`, `tab-strip`, `tab-list`,
    `group-header`, `omnibox`, `omnibox::field`, `nav-button`, `sidebar`, `topbar`,
    `footer`, `workspace`, `menu`, `menu-item`, `card`, `sheet`, `scrollbar`, ...), their
    states (`:hover`, `:active`, `:selected`, `:pressed`, `:focus`, `:pinned`,
    `:audible`, `:loading`, `:frozen`, `:private`, `:compact`), and descendant
    combinations within the part tree. No type, class, id, attribute or universal
    selectors, and no `:has`.
  - Properties: colours (literals or tokens), gradients, backgrounds (colours,
    gradients, and images from the package, re-encoded PNG), borders per side, radius
    per corner, padding and margins, sizes within each part's bounds, gap and
    alignment, fonts (installed families, size, weight, style, letter spacing, line
    height, text transform), shadows, backdrop blur, small transforms (scale 0.9 to
    1.1, translate up to 4 DIP) for hover and press effects, transitions, and keyframe
    animations of these properties (at most 2 s, finite iterations, disabled with
    reduced motion).
  - Refused: `display`, `position`, `visibility`, `z-index`, `clip-path`, `mask`,
    `content`, `url()` outside the package, `@import`, `@font-face`, `@media` other than
    the browser's own variants, custom properties not in the token catalog, opacity
    below 0.6 on any part, and any property not in a part's allowlist.
  - The lock, the shield, the prompt and hold-to-confirm sheets, the site cards'
    verdicts, the password UI, the plugin frame and the plugin input note are not parts:
    no selector reaches them.
  - Contrast rules apply to each part and state with its resolved background.
  - **Run-time guard**: after applying a theme, the UI page measures the mandatory
    pieces (the omnibox and its lock, the page area, the tab list or strip, the window
    controls): visible size, computed opacity, contrast of their text. If one fails,
    the browser reverts to the previous theme and names the rule, since a static check
    cannot foresee every combination of properties.
- **A theme never runs code or reaches the network**: it is data (tokens, layout, style
  sheet, package images). Anything live (fetching a wallpaper, changing colours with the
  time of day or the page, reacting to events) is a plugin's job. A plugin may
  contribute themes in its package, and a plugin with logic may apply its own themes or
  set token overrides at run time through a request (`theme_apply`, capability
  `theme.apply`, grade Low), validated and guarded like any theme and rate-limited.
  Images a plugin fetches reach a theme only re-encoded by the browser. A package that
  contributes only themes still needs no capability and never loads in a plugin host.
- **Variants**: pieces may offer variants the browser implements (for example `tab`:
  `row`, `pill`, `card`, `underline`), chosen by the theme, so shapes that need markup
  changes come from the browser, not from the theme.
- **Settings**: the user can keep a theme's colours without its layout, or its layout
  without its part styles. An installed theme's layout applies only after the user
  accepts it.
- **Order of work**: first express today's fixed arrangements as built-in layouts with
  the interpreter (no visible change), then the part catalog and styles, then new pieces
  (the horizontal tab strip) and variants.

### Decided while implementing

The layout part is built (`crates/theme/src/layout.rs`, `docs/themes.md`). Points this
decision left open were settled as follows:

- **Form**: nodes tagged by `kind` in snake case; `Show` and `Switch` compile to nested
  `when` nodes with a test `{bind, op, value}`, `op` being `eq` or `ne`. Bindings are
  JSON pointers: `/settings/address_bar`, `/settings/sidebar_side`,
  `/settings/compact`, `/settings/dock_side` and `/window/width`. A layout is at most
  16 levels deep and 256 nodes, both branches of every `when` counted.
- **Width classes**: `narrow` below 960 DIP, `regular` 960 to 1599, `wide` from 1600.
  Every width class is part of the check whether the layout reads the width or not,
  because the page's minimum depends on it.
- **Page minimum**: 400 by 300 DIP in a reference window per class (720, 960 and 1600
  DIP wide, 540 high), after the regions beside and above it and 16 DIP of margins per
  axis.
- **Required regions**: exactly one top bar (the window's title bar, ADR 0015) holding
  at least one `Spacer` (its draggable space); exactly one sidebar, where the prompt and
  download sheets rise; exactly one `Dock`. The split view is part of `Page`.
- **What the views can draw**: until the interpreter grows, a layout must be one of the
  arrangements the views draw today (the top bar above the sidebar and the page area in
  either order; the dock right of or below the page), with the pieces in the order the
  UI page draws them. Anything else is refused rather than drawn differently. `TabStrip`
  is not accepted until it exists (L4).
- **Placements**: only region-level ones are accepted: `titlebar.*` in the top bar,
  `sidebar.*`, `footer` and `status` in the sidebar.
- **Interpreter**: the browser turns the layout in use into an arrangement for the
  settings and width class now (the regions' sizes and sides, and what each region
  holds); `shell/layout.rs` applies it to the views that exist, and the UI page reads it
  from its state and draws only the pieces placed. The regions with views (top bar,
  sidebar, page, dock) are required, so none is ever left empty. The width class is
  recomputed when the window's bounds change, and the window is laid out again only
  when the arrangement changed.
- **Which layout is used**: the chosen theme's when it is a built-in theme, otherwise
  the browser's own. An installed theme's layout is not used until accepting it
  exists (with theme packages).
- **`theme_apply`**: the request carries one theme id and switches to it as if the
  user chose it in the gallery (the user's overrides stay, and a theme they do not fit
  is refused with 400). The id must be the plugin's own (`<plugin id>` or under it, the
  rule its theme files follow), checked before the gallery is looked at, so asking for
  a built-in or another plugin's theme is 403 whether or not it exists; an own id that
  is not in the gallery is 404. At most 10 per minute. The choice is saved like the
  user's and stays after the grant is revoked; revoking stops further changes. Token
  overrides set at run time are not available yet. Unpacked plugins
  (`--load-plugin`) put their themes in the gallery as installed ones do.

## Consequences

- Themes can change the window's structure and the pieces' look in detail, with CSS
  syntax but not CSS's reach: they cannot select, hide or imitate the browser's security
  surfaces, and the run-time guard catches combinations the static checks miss.
- Parsing CSS is parsing hostile input: the parser is a dependency decision (Servo's
  `cssparser` is the likely candidate, MPL-2.0 like `adblock`), fuzzed, and its output is
  never passed through unchanged.
- The part catalog, the regions and the pieces become public API: a refactor of the UI
  must keep them, or bump the theme `schema`. Every piece must work in every
  orientation and size the catalog allows, which is the largest cost.
- `layout.rs` grows from fixed arrangements into an interpreter; layout bugs can hide
  the page or the omnibox, which the invariants and an end-to-end check per built-in
  layout guard against.
- Designers who need a property outside the whitelist must ask for it; revisit if the
  same requests repeat (add the property) or if the whitelist proves too narrow for
  credible designs.
