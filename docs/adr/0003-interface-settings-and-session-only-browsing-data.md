# 0003. Interface settings on disk, browsing data in memory only

Status: Proposed
Date: 2026-11-29

## Context

The interface now has preferences (light theme, compact sidebar) and browsing data of its
own (visited pages for address-bar suggestions, pinned tabs, workspaces). Something has to
decide what is written to the profile.

One of the browser's two goals is resistance to automated infostealers, whose first
targets are readable browsing data and credentials in the profile directory. A plain
history or tab list on disk is exactly what they collect. The encrypted store meant for
such data (`vault`) does not exist yet.

## Decision

Only preferences that say nothing about what the user browses are stored on disk, as JSON
in `<profile root>/settings.json` (`settings.rs`); browsing data stays in memory for the
session until it can be kept in an encrypted store.

- `settings.json` holds the theme (`light`, `follow_system`), `compact`, the default
  search engine (a built-in engine's name or the id of a custom engine, never a URL),
  the custom search engines (name, https search and suggestion URL templates, keyword),
  whether remote suggestions are on, `ad_blocking`, `filter_lists` (names from a fixed
  catalog, never URLs; see ADR 0011), `download_dir`, `memory_budget_mb`, the layout
  (`address_bar`, `sidebar_side`; see ADR 0009), the user's `shortcuts` and `gestures`
  (action names and chords, never commands), the workspaces' names, icons, colours and
  default container, but not their tabs, and the containers (`containers`: id, name,
  colour, keyring id) with the ids of deleted containers whose data is still to be
  removed (`deleted_containers`; see ADR 0007). Unknown fields are
  rejected, so the file cannot silently grow into a store for something else, and
  values are validated on load (absolute download folder, budget floor, workspace name
  length and count, search URL templates as described in `search.rs`). An invalid
  custom engine is dropped with a warning; a default that points at a missing engine
  falls back to the built-in default with a warning.
- Custom search engines mean that a program able to write `settings.json` can send the
  user's searches, and remote suggestions if they are on, to a server of its choosing.
  Templates must be https and printable ASCII, and the settings page shows the host each
  engine sends searches to, but nothing stops a local program from adding an engine and
  making it the default. That is the cost of user-defined engines; a program with that
  access can already read the profile.
- Workspace names are written in plain text, so an infostealer that reads the profile
  learns them. The maintainers accepted this so that workspaces survive restarts; tab
  lists and groups stay in memory. It is read in `main` before CEF
  starts and written from a worker thread through a temporary file and a rename.
- A missing file means first run. A corrupt or unreadable file is reported as a warning
  and the defaults are used; the browser does not stop.
- History (`history.rs`), pinned tabs, workspaces, the closed-tab list and the sites
  where ads are allowed live in memory and end with the session.

## Consequences

- Theme and sidebar mode survive restarts; pinned tabs, workspaces and suggestions do
  not, which users will notice. That is the cost until `vault` exists.
- When `vault` lands, history and the tab session move there; this ADR is then
  superseded for those parts.
- Revisit if a preference turns out to reveal browsing (for example a per-site zoom
  list): it then belongs in the encrypted store, not in `settings.json`.
