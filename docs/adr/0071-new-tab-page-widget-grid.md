# 0071. The new tab page as a widget grid

Status: Proposed
Date: 2026-12-06

## Context

The new tab page is written by the browser (`navigation/error_page.rs`, `new_tab`) as
one static HTML document and loaded as a `data:` URL: a clock, a search form that
submits to the engine's template, the bookmarks and pinned tabs, the plugins' tiles
placed in `newtab.grid` and the session's counts, over a photo the browser answers at
`https://new-tab.invalid/cabin.jpg`. Its two scripts are allowed by hash; its styles
need `style-src 'unsafe-inline'` and write colours as literals. Users want to arrange
it: choose what it shows, where, and over what.

Facts that constrain the design:

- **The page's address costs memory per tab.** With the photo inlined, each new tab's
  `data:` URL was about 450 KB, and ten new tabs held about 205 MiB more than with the
  photo served by the browser, most of it in the browser process
  (`results/ntp-before-*`, `results/ntp-after-*`). An editor written into the page's
  address would bring that back.
- **A `data:` document has an opaque origin**: no `localStorage`, and every `fetch` is
  cross-origin, so the response needs `Access-Control-Allow-Origin`, and a request with
  a JSON body is preflighted (`OPTIONS`).
- **Only the browser answers `new-tab.invalid`** (`.invalid` never resolves, RFC 2606),
  and today only to a main frame that shows a `data:` document, which web content
  cannot open (Chromium refuses renderer-initiated top-level `data:` navigations) and
  the address bar refuses (`omnibox`). Any other request for it fails like one for an
  unknown host, so pages cannot tell this browser apart by it (`security.mjs`).
- **Workspace ids last one session**; `SavedWorkspace` is kept by position and has no
  id. Workspaces do not sync (`syncing::records`).
- **`settings.json` holds preferences**, not what the user writes or browses, and
  refuses unknown fields, so a new field raises the profile generation (ADR 0066).
- **Plugins' widgets reach the page already** through the `newtab.grid` placement: the
  browser writes a placed copy's last tree as HTML (`plugins::newtab::render`), with
  the size the user chose from the plugin's size classes (`Placed`).
- **Another change will route address-bar searches differently** ("Search": the
  engine's own results page with the browser's skin). The new tab page's search must
  follow it without being changed.

## Decision

The new tab page becomes a grid of widgets the user arranges in an edit mode on the
page itself. The page's document stays a `data:` URL but is only a shell; the page's
code, its look and its data come from the browser at `https://new-tab.invalid/`, and
everything the page changes goes back there as requests the browser checks as
hostile input.

- **The shell.** The `data:` document holds a Content-Security-Policy, a random
  per-run token, and references to `landing.js`, `landing.css` and `look.css` at
  `https://new-tab.invalid/`. The policy allows scripts and styles from that origin
  only (`script-src https://new-tab.invalid/landing.js`, no `'unsafe-inline'`),
  connections to it, images from it and `data:`, frames from `about:` (the plugins'
  tiles) and no form submission. Positions on the grid are set through CSSOM custom
  properties, which the policy allows. The address stays a few hundred bytes.
- **The code** is a SolidJS page built by a second Vite build in `crates/app/ui`
  (`src/landing/`, `vite.landing.config.ts`) into `dist/landing/`, embedded in the
  executable and served from memory, like the photo. Its style files obey the UI's
  colour rule: every colour is a token, and the tokens are the theme's, served as
  `look.css` from the resolved look (`ui::theme::properties`).
- **Who may ask.** Static files (code, styles, look, photo) are answered to the main
  frame of a tab that shows a `data:` document and to that page's `srcdoc` frames, so
  the plugins' tile frames get their style. Everything else (the page's data, its changes, search, actions) needs
  the main frame of a tab the browser loaded as its new tab page, the run's token, and
  the profile's own session; a private tab or a container gets only the quiet page
  (below). Request bodies are at most 64 KiB, JSON with unknown fields refused, sent as
  `text/plain` so that no preflight is needed.
- **The layout model** (`crates/app/src/landing/`, pure): a board is a 12-column grid
  of at most 24 rows and 24 widgets, each with a kind, a cell rectangle within its
  kind's size limits, plus the board's background, density and alignment. Moving or
  resizing a widget pushes the widgets it overlaps down, in order, and is refused if
  that would push one past the last row. The browser applies every change itself and
  answers with the board; the page shows a preview while dragging and animates to the
  answer. A loaded board is repaired the same way (sizes clamped, overlaps pushed
  down, unknown widgets dropped alone).
- **Widgets**: search, favourites (bookmarks, then the workspace's pinned tabs),
  recent and recently closed tabs, workspaces, clock and date, notes, a to-do list,
  the session's counts, and plugins' widgets placed in `newtab.grid`. No built-in
  widget makes a network request. Live widgets (weather, news, calendars) exist only as
  plugins, each with its own network grant, off until the user installs and grants it.
- **Plugins' widgets** keep their placement, grants and rendering: the browser writes
  the copy's tree as HTML, and the page shows it in a sandboxed `srcdoc` frame without
  scripts, so a mistake in that HTML cannot reach the page's token or its requests.
  The copy's size stays in its `Placed` record (one of the plugin's size classes); the
  board keeps only its cell. Removing it from the board removes the copy. A copy placed
  from the widget library is added to the shared board where there is room.
- **Search** sends the typed text to the browser, which runs it through the address
  bar's own path (`omnibox::resolve` with the default engine, keywords and custom
  engines) and loads the result in the tab that asked. Whatever changes how the address
  bar searches changes the widget too. Suggestions keep using the existing endpoint
  (`suggestions::answer_new_tab`).
- **Per workspace.** Every workspace shows the shared board unless it has its own; a
  workspace's own board is kept on its `SavedWorkspace`, so it follows reordering and
  goes with the workspace. The shared board, the motion choice and the format version
  are in `settings.json` under `landing`; the profile generation goes up.
- **Presets** (minimal, focus, dashboard) replace the board's widgets, keeping the
  board's notes and to-do list when the preset has them. A profile without `landing`
  gets the board that matches the old page: clock, search, favourites, the counts and
  the plugins' copies in `newtab.grid`.
- **Backgrounds**: the theme's own ground; gradients written from the theme's tokens;
  three animated ones, drawn with CSS that changes only `transform` and `opacity` of
  layers drawn once, paused while the page is hidden, never shown moving when the
  system asks for reduced motion, and by default only on mains power; the bundled
  photo; or a local image.
- **A local image** is chosen with the system's file chooser (the UI page's
  `run_file_dialog`, which goes through the portal helper, ADR 0064). The browser reads
  at most 16 MiB, only from a regular file (checked on the opened descriptor), checks
  the magic bytes of PNG, JPEG or WebP and the dimensions in the header (each side 1 to
  10 000 pixels, at most 36 megapixels), never decodes it, and keeps a copy under
  `<profile>/landing/` named by its SHA-256. Only the sandboxed renderer decodes it,
  from `https://new-tab.invalid/landing/bg/<name>` (with the token), with the type the
  browser found and `nosniff`. Blur and dim are CSS on the page. Copies no
  board uses are deleted.
- **Notes and to-dos** are kept in `<profile>/landing-notes.json` (mode 0600, written
  atomically), by widget id, never in `settings.json`, never synced and not in sync's
  records. They are plain text on disk like any editor's file, not sealed to the vault:
  sealing would hide them whenever the keyrings are locked, which is most new tabs. The
  page and `docs/privacy.md` say so.
- **Private tabs and containers** show the quiet page: the clock and search over the
  workspace's background (a local image is replaced by the theme's gradient), no
  favourites, tabs, workspaces, notes, to-dos or plugins, and no edit mode.

## Consequences

- New tabs cost a little more in their renderer (the page's code is parsed in each),
  and nothing more in the browser process: the address stays small.
- Chromium isolates sandboxed frames from their page (`IsolateSandboxedIframes`): the
  plugins' tile frames are out-of-process frames, so a new tab page that shows plugin
  tiles has a second renderer. A board without plugin widgets has none. Revisit if
  that renderer shows up in the memory benchmark.
- The page can now change the profile. Every endpoint is a new input of the browser,
  which needs its own hostile tests, and the token in the shell must never reach web
  content.
- The new tab page's markup changes; the end-to-end checks that read it change with it.
- A plugin's new tab page (ADR 0032, `plugin_new_tab`) is unchanged and still needs
  `style-src 'unsafe-inline'`.
- Notes are readable by programs that read the profile. Revisit if users keep secrets
  in them, by sealing them to the vault with a locked state on the page.
- Battery state comes from the page's Battery Status API where Chromium offers it;
  without it, "only on mains power" animates. Revisit with a browser-side reading of
  the power supply if that proves common.
- Revisit the token model if another kind of browser page ever needs these endpoints.
