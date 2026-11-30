# NNNN. Hybrid widgets in placements with size contracts

Status: Proposed
Date: 2026-11-30

## Context

The product owner decided that widgets are installable from websites and placeable in
many places (the top bar, the sidebar, the footer, the address bar, tab rows, group
headers, the workspace switcher, the new tab page, the settings, the site cards, context
menus, the downloads sheet, the compact sidebar, floating over the page), that each place
has a size contract and a declarative layout, that widgets can open modals and menus,
and that widgets are hybrid: declarative by default, with optional WASM logic.

Facts:

- The browser already renders validated component trees for the shield card's sections
  (`components.rs`, ADR 0012), draws menus and cards on the surface without a new
  process (ADR 0006), and has a drag framework with declared drop targets
  (`ui/src/interact.ts`).
- The earlier design (`docs/plugins.md` before this change, section 10.1) kept plugins
  out of the address bar and the downloads sheet to avoid spoofing; the product decision
  now asks for both.
- The window's layout after the title-bar change (decision record
  `top-bar-as-the-window-title-bar`): a top bar across the window acting as the title
  bar, a 248 DIP sidebar (52 compact) with a footer, the pages. On a frameless window the
  bar's empty space is the draggable region.
- The new tab page is static HTML generated in Rust and runs no script.
- Overlays are hit-tested on every pointer motion (CLAUDE.md); views are opaque.
- Most useful widgets show data from one HTTPS endpoint (weather, a status page, a feed)
  and need no logic of their own.

## Decision

A widget is a set of component trees, one per size it supports, optionally bound to a
declarative HTTPS data source that the browser fetches and binds without running plugin
code, and optionally driven by the plugin's WASM instance. The browser always draws the
last tree it holds; widgets never keep logic loaded to stay visible.

- **Placements** are a closed catalog, each with sizes from fixed classes, per-plugin
  and total limits, the capability its content needs, and anti-spoofing rules: title
  bar leading, centre and trailing (keeping at least 120 DIP draggable); sidebar top,
  between, bottom, panel and compact rail; footer; status; tab, group and workspace
  accessories; address bar leading and trailing icons (hidden while editing or when the
  lock warns) and suggestions in keyword mode only; new tab grid (rendered into the
  static page at generation); shield sections; settings section; context-menu header;
  downloads sheet; one floating widget (off by default, square corners, own overlay);
  the developer dock. The lock card, prompts, the hold-to-confirm sheet, the password
  UI, the agent indicator and the address text are never placements.
- **Data sources**: an `https` URL on a granted host with placeholders only from the
  widget's own configuration, refreshed every 5 minutes or more, only while visible by
  default, within 60 requests per hour per plugin.
- **Layout editing** happens in a layout mode with a widget library, drag and drop,
  snapping between declared sizes, and the same actions in every widget's context menu.
  Placements are stored as preferences in the install record.
- **Modals and menus** are component trees drawn on the surface with the plugin's frame,
  opened only within 2 s of a gesture on the plugin's own interface.

Details: `docs/plugins/widgets.md`, `docs/plugins/components.md`.

## Consequences

- Most widgets cost no process and no plugin code; their cost is a tree and one
  response held by the browser (UNVERIFIED until measured).
- The address bar gains plugin icons and keyword-mode suggestions. Keyword mode keeps
  typed text from plugins until the user addresses one by name; icons next to the lock
  are a spoofing risk handled by hiding them during editing and warnings, refusing
  reserved icons and limiting the leading position to one plugin the user chose.
- New tab widgets are snapshots; live updates there would need script in that page or
  another view (open question).
- A floating widget adds one persistent overlay; its pointer-latency cost is measured
  before it ships.
- Widgets cannot draw arbitrary pixels; charts, sparklines and images re-encoded by the
  browser are the limit.
- The catalog becomes part of the API promise: renaming or removing a placement is an
  `api` version change.
- Revisit if measured overlay costs rule out floating widgets, if users need live new
  tab widgets, or if the vocabulary proves too narrow for common widgets.
