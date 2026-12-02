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
- **Part styles**: the UI exposes a closed catalog of named parts (`tab`, `tab-strip`,
  `tab-list`, `group-header`, `omnibox`, `nav-button`, `sidebar`, `topbar`, `footer`,
  `workspace`, `menu`, `menu-item`, `card`, `sheet`, ...) with states (`hover`,
  `active`, `selected`, `pressed`, `focus`). A theme sets, per part and state, typed
  properties from a whitelist: height, padding, gap, radius, border (width and colour
  token), background and text (colour tokens or theme colours), shadow strength, font
  size and weight within bounds, icon and label visibility where the part allows it,
  alignment, and the transition (the browser's curves, bounded duration). The browser
  serialises the result into rules on its own part classes with the CSSOM, as it does
  for tokens; the CSP is unchanged.
- **Refused in part styles**: `display`, `position`, `visibility`, `opacity` below a
  floor, `transform`, `z-index`, `clip-path`, `filter`, `content`, `url()`, selectors,
  and any property not in the part's whitelist. The lock, the shield, the prompt and
  hold-to-confirm sheets, the plugin frame and the plugin input note accept no part
  styles. Contrast rules apply to each part and state with the resolved background.
- **Variants**: pieces may offer variants the browser implements (for example `tab`:
  `row`, `pill`, `card`, `underline`), chosen by the theme, so shapes that need markup
  changes come from the browser, not from the theme.
- **Settings**: the user can keep a theme's colours without its layout, or its layout
  without its part styles. An installed theme's layout applies only after the user
  accepts it.
- **Order of work**: first express today's fixed arrangements as built-in layouts with
  the interpreter (no visible change), then the part catalog and styles, then new pieces
  (the horizontal tab strip) and variants.

## Consequences

- Themes can change the window's structure and the pieces' look without CSS and without
  the ability to hide or imitate the browser's security surfaces.
- The part catalog, the regions and the pieces become public API: a refactor of the UI
  must keep them, or bump the theme `schema`. Every piece must work in every
  orientation and size the catalog allows, which is the largest cost.
- `layout.rs` grows from fixed arrangements into an interpreter; layout bugs can hide
  the page or the omnibox, which the invariants and an end-to-end check per built-in
  layout guard against.
- Designers who need a property outside the whitelist must ask for it; revisit if the
  same requests repeat (add the property) or if the whitelist proves too narrow for
  credible designs.
