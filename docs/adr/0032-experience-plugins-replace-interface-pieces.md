# 0032. Experience plugins: replacing interface pieces with the user's consent

Status: Proposed
Date: 2026-12-02

## Context

The product owner wants a plugin with its theme to be able to change the browser's
experience completely: every piece of the interface may be replaced, but only pieces the
plugin declares, and only after the user accepts each replacement; a piece not declared
or not accepted is never replaced. Plugins may draw what they replace with component
trees (ADR 0030) or with HTML.

Facts:

- Themes rearrange and restyle the browser's own pieces as data (ADR 0029, ADR 0031);
  plugin logic runs in sandboxed hosts (ADR 0018) and widgets render validated
  component trees drawn by the UI page (ADR 0022, ADR 0030).
- Some pieces carry the browser's trust: the address text and lock, permission and
  dialog prompts, the hold-to-confirm sheet, the password UI and the agent indicator.
  A piece that draws the origin can show any origin; a piece that answers a prompt can
  grant any permission. Which origin is shown and which answer the user gave are facts
  only the browser knows.
- ADR 0018 dropped plugin pages; an HTML surface needs a renderer process of its own
  (memory UNVERIFIED) and a channel to the plugin's logic.

## Decision

A plugin may declare `replaces` in its manifest: a list of interface pieces from a closed
catalog, each drawn by the plugin with components or HTML. The browser replaces a piece
only after the user accepted that piece by name; everything else stays the browser's.

- **Catalog of pieces**, graded like capabilities:
  - *Ordinary*: tab list or strip, groups, workspaces, sidebar panels, footer, new tab
    page, downloads sheet, menus' content and look, find bar, settings sections of the
    plugin, window controls' look, error pages' look.
  - *Trust*: the address bar (omnibox and its suggestions), the lock and site cards,
    permission and dialog prompts, the password UI, the hold-to-confirm sheet's look,
    the agent indicator's look.
- **Consent**: the install card lists every piece the plugin replaces, ordinary ones
  as a list, trust ones each with its own sentence and a hold-to-confirm. Each
  replacement can be turned off in the settings at any time; a declined piece stays the
  browser's and the plugin is told. Updates that add a piece ask again.
- **Trust pieces keep the browser's facts**: a plugin replacing a trust piece arranges
  and styles it freely, but the facts in it are browser primitives placed in its tree:
  `<Origin/>` (the page's real origin, drawn by the browser, with a minimum size and
  contrast), `<Lock/>`, `<Answer value="allow"/>` and `<Answer value="deny"/>` (a prompt's
  answer counts only from a trusted click on these), `<FillConfirm/>` for passwords, and
  the hold-to-confirm control. The plugin never receives a prompt's answer as input it
  could fake, a password, or the power to show an origin that is not the page's. Trust
  pieces can therefore be drawn with components only, never HTML, because the browser
  must draw the primitives inside them. The product owner accepted the primitives and
  the escape chord, Ctrl+Shift+L, on 2026-12-02.
- **Drawing**: components by default (no new process, styled by the plugin's theme
  through the part catalog, which extends to the plugin's own parts). HTML surfaces are a
  capability of the High grade (`ui.html`) for ordinary pieces: a renderer of their own
  with an opaque origin, no bridge to the browser, no network except through the
  plugin's grants, a strict CSP set by the browser, and a message channel to the
  plugin's logic only.
- **Frames**: replaced pieces carry no plugin frame (the user accepted them); modals,
  menus the plugin opens and notifications keep it.
- **Escape**: a reserved chord the plugin cannot bind shows the browser's own address
  bar and lock over everything and offers to turn the experience plugin off; starting
  with `--safe-mode` loads no replacement. A replacement that crashes, hangs or fails
  the run-time guard (ADR 0031) falls back to the browser's piece and says so.

### Decided while implementing

The manifest field, the consent model, safe mode and the escape chord are built
(`plugins::pieces`, `package::manifest`, `security::guard::safe_mode`,
`input::keymap::ESCAPE`). Points this decision left open were settled as follows:

- **`replaces`** is a top-level list of piece names, not a contribution: it takes
  something from the browser rather than adding to it. It needs `logic` (a replaced
  piece shows the browser's data and its actions reach the module), lists each piece
  once and at most 32. The manifest checks names through `Vocabulary::is_piece`; the
  catalog and the grades live in `plugins::pieces` (snake_case names such as
  `tab_list`, `omnibox`), and the grade is applied by the browser when it asks, never
  read from the manifest.
- **Consent** is kept in the settings as text (`replacements`, on by default, and
  `replaced_pieces`, the accepted pieces per plugin id) and read back through
  `Consent::restore`, which drops unknown or repeated pieces and hostile ids with a
  warning each and keeps at most 256 plugins. `Consent::replaced` is the only answer to
  which pieces a plugin draws: accepted, still declared, replacements on and not in
  safe mode.
- **Safe mode** (`--safe-mode`) only takes power away, so it is allowed on the real
  profile and read generously: any spelling the startup guard's parser accepts and any
  value turn it on; after a bare `--` it is positional, as for Chromium. Besides
  replacing nothing, it leaves themes' layouts out (the browser's own layout is used),
  changes no setting and prints a warning. Only the browser process reads it.
- **The escape chord** is Ctrl+Shift+L, next to Ctrl+L. Every keyboard handler of the
  browser's views (pages, the UI page, the top bar, the surface, the dock's parts, the
  DevTools frontend) matches it first, before shortcuts, a shortcut being recorded and
  pages, so pages never receive it: web applications that use it (Google Docs aligns
  text left with it) lose it. Neither plugins nor the user can bind it. It closes the
  settings and opens the browser's own lock card for the active tab from the browser's
  own address bar (a compact sidebar widens first), and the card offers to turn
  replacements off, or back on, and says when safe mode is on. Only the browser marks
  a card as the chord's: the next card the UI page asks for after it, even when that
  open is refused; if the UI page never asks, the mark stays for its next card. While no piece can be replaced the address bar is always the
  browser's; drawing it over a plugin's replaced address bar comes with the first
  replacement.
- **The new tab page** is the first piece plugins draw. The plugin declares a logic
  widget with the `newtab.page` placement (size `page`); the browser places it only for
  the one plugin whose `new_tab_page` piece is accepted (accepting it for one plugin
  takes it from any other) and writes its last tree as static HTML into a page of its
  own (`plugins::newtab`), with a policy that allows no script and a line naming the
  plugin. It is drawn with components only, never HTML: the page runs no plugin code
  and has no channel to the plugin, so it shows what the tree said when the tab
  opened. The browser's page is shown instead, with a line saying why, while the
  plugin is off or failed, has not drawn it yet (after 5 seconds: did not draw it in
  time) or drew a tree with a control or too large; a new tab never waits for a
  plugin. Widgets placed in the `newtab.grid` placement are written the same way into
  tiles of the browser's page, each naming its plugin.
- **Private tabs** (and containers) always show the browser's page, without plugin
  tiles: a plugin's tree is drawn from what the plugin knows, which may be the user's
  ordinary browsing, and showing it there would carry that into a private session and
  let a plugin mark private tabs. The plugin is not told which page a tab shows.
- **Consent in practice**: installing a package accepts every piece its install card
  listed (trust pieces after their hold). Each plugin's settings category lists the
  pieces it declares with a switch for those the browser lets plugins draw; the others
  say the browser does not let plugins draw them yet. An update accepts the pieces
  its card listed as new, keeps the user's choice for pieces declared before (a page
  turned off stays off) and forgets pieces it no longer declares.
- **Not built yet**: every piece but the new tab page, the HTML surfaces (`ui.html`),
  and telling the plugin that a piece was declined.

## Consequences

- A plugin can turn the browser into a different product, piece by piece, with the user
  knowing exactly which pieces were handed over.
- Trust pieces can look like anything but cannot lie about the origin, grant a
  permission or receive a password, because the facts stay browser primitives.
- Every piece needs a stable interface (data in, actions out) for plugins to replace
  it: the largest cost, done piece by piece, ordinary ones first.
- HTML surfaces cost a renderer each while shown (memory UNVERIFIED, measured before
  shipping) and add a channel to review; they are opt-in per plugin.
- Revisit if the primitives prove too rigid for credible designs, or if a replaced
  trust piece is shown to mislead users despite them.
