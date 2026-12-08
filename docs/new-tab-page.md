# The new tab page

What a new tab shows, how it is edited and what it keeps. The design and its reasons are
in `docs/adr/0071-new-tab-page-widget-grid.md`; this document describes the behaviour.

## The board

A new tab shows a board of widgets on a 12-column grid of at most 24 rows, over a
background. The browser keeps the board in `settings.json` (`landing`, a versioned
format); the page asks the browser for it when it opens and when it is shown again.

Built-in widgets:

| Widget | What it shows | Sizes (columns x rows) |
|---|---|---|
| Clock | The time and the date, from the computer's clock | 2x1 to 12x4 |
| Search | A search box that searches exactly as the address bar does (default engine, keywords, custom engines); suggestions only under the address bar's rules | 4x1 to 12x1 |
| Favourites | Bookmarks, then the workspace's pinned tabs, side by side when the widget is wide enough for both | 2x2 to 12x8 |
| Recent tabs | The workspace's other tabs, most recent first, and recently closed tabs to reopen | 3x3 to 12x10 |
| Workspaces | Every workspace, to switch to | 3x2 to 12x6 |
| Notes | A note | 2x2 to 12x10 |
| To-do list | A list of to-dos | 3x3 to 12x10 |
| Shield and sleep | Blocked requests and sleeping tabs | 3x1 to 12x2 |
| Plugin widget | A plugin's widget for `newtab.grid`, in a frame naming its plugin | the sizes the plugin offers (1x1 is 3x2, 2x1 is 6x2, 2x2 is 6x4) |

Each built-in widget except notes and to-do lists appears at most once on a board. A
board holds at most 24 widgets.

## Editing

**Customize** (bottom right of the page, or Settings › Appearance › New tab page)
enters edit mode. Then:

- drag a widget to move it, or its corner to resize it; the other widgets move down out
  of its way, and an outline shows where it will land;
- with the keyboard, Tab reaches each widget; the arrow keys move it a cell, Shift with
  the arrow keys resizes it, Delete removes it, Escape leaves edit mode;
- the edit bar adds widgets (plugins' widgets for the grid included), applies a preset,
  and chooses the background, density, alignment and when animated backgrounds move.

The browser applies every change and refuses one that would push a widget past the last
row or outside its size limits; the page then says why and nothing changes. Widgets
glide to their places; under reduced motion they move at once.

Presets: **Classic** (clock, search, favourites, counts), **Minimal** (clock and
search), **Focus** (search, clock, a to-do list and notes) and **Dashboard** (every
built-in widget). A preset keeps the board's notes, to-do lists and plugins' widgets.

## Per workspace

A workspace uses the shared board until **A page of its own** is turned on in the edit
bar; it then starts from a copy of the shared board, notes included. Turning it off
deletes the workspace's board and its notes.

## Backgrounds

- **Theme**: the theme's ground colour.
- **Gradient**: Dawn, Dusk or Mist, mixed from the theme's colours.
- **Animated**: Drift, Tide or Glow: three soft lights that move slowly. Only
  `transform` and `opacity` change, so the compositor moves them without repainting.
  They stand still while the tab is hidden, when the system asks for reduced motion,
  when the setting says Never, and by default while the computer runs on battery (as
  far as the page can tell; Chromium may offer no battery reading, and they then move).
- **Photo**: the bundled photo (Lukas Neasi, CC0).
- **Your image**: a PNG, JPEG or WebP file chosen with the system's file chooser, with
  blur (0 to 40 px) and dim (0 to 80 %). The browser reads at most 16 MiB from a
  regular file, checks its format and its size from the header (each side 1 to 10 000
  pixels, at most 36 megapixels) without decoding it, and keeps a copy in
  `<profile>/landing/`. Only the sandboxed renderer decodes it. Copies no board uses are
  deleted.

Nothing is fetched from the internet for a background.

## What is kept, and where

| What | Where | Encrypted | Synced |
|---|---|---|---|
| The boards (shared and per workspace), when backgrounds move | `settings.json` | No | No |
| Notes and to-do lists | `landing-notes.json` (mode 0600) | No | No |
| Background images | `landing/<sha256>.<ext>` | No | No |

## Private tabs and containers

A private tab or a container shows a quiet page: the clock and search over the
background of its workspace's board (a gradient in place of the user's image). It shows no bookmarks, tabs, workspaces,
notes, counts or plugins' widgets, and cannot be edited.

## Plugins

A plugin's widget for `newtab.grid` is placed from the edit bar's **Add widget** or from
the widget library. The browser writes its HTML from the widget's last tree, as before
(`plugins::newtab::render`), and the page shows it in a frame without scripts that names
its plugin. Chromium runs sandboxed frames in a renderer of their own, so a page that
shows plugin widgets costs one more renderer than a page without them. Live widgets (weather, feeds, calendars) exist only as plugins the user
installs and grants network access to; the browser has none of its own.

A plugin whose `new_tab_page` piece the user accepted still replaces the whole page
(`docs/plugins/widgets.md`).

## How the page talks to the browser

The page is a small `data:` document. Its code and style come from
`https://new-tab.invalid/landing.js` and `landing.css`, the theme from `look.css`, its
favicon (Nyzuri's mark) from `icon.png`, its data and changes from
`https://new-tab.invalid/landing/…`. The browser answers these
addresses itself, only to its own new tab pages (`.invalid` never resolves, so a web
page's request for them fails like one for an unknown host), and the calls that read or
change the user's things need a token only the browser's pages hold. The page's
policy allows nothing else.
