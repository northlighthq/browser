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

- `settings.json` holds `light` and `compact`. Unknown fields are rejected, so the file
  cannot silently grow into a store for something else. It is read in `main` before CEF
  starts and written from a worker thread through a temporary file and a rename.
- A missing file means first run. A corrupt or unreadable file is reported as a warning
  and the defaults are used; the browser does not stop.
- History (`history.rs`), pinned tabs, workspaces and the closed-tab list live in memory
  and end with the session.

## Consequences

- Theme and sidebar mode survive restarts; pinned tabs, workspaces and suggestions do
  not, which users will notice. That is the cost until `vault` exists.
- When `vault` lands, history and the tab session move there; this ADR is then
  superseded for those parts.
- Revisit if a preference turns out to reveal browsing (for example a per-site zoom
  list): it then belongs in the encrypted store, not in `settings.json`.
