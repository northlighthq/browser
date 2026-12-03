# 0028. Bookmarks in the settings file

Status: Proposed
Date: 2026-11-30

## Context

ADR 0003 keeps browsing data for the session only: history is never written out,
because a readable history on disk is what infostealers collect. Bookmarks are pages the
user chose to keep, so they are useful only if they persist. The vault crate can seal
data, but the browser does not use it yet, so no encrypted store is available.

`settings.json` is already read at startup, validated field by field (`Settings::
sanitized`), and written through a temporary file and a rename on a worker thread.

## Decision

Bookmarks are a `bookmarks` list in `settings.json`: address, title and the site's
favicon, newest first.
They are a stopgap until an encrypted store exists.

- Only `http` and `https` addresses up to 4096 bytes without control characters are
  kept; titles lose control characters and are cut to 300 characters; at most 500
  bookmarks. Entries that break these rules, repeats and entries past the limit are
  dropped when the file is read, with a warning that does not print the address.
- The favicon is the small PNG the browser re-encodes (32 px), kept as a `data:` URL
  of at most 16 KiB; anything else is dropped when the file is read, and the bookmark
  kept without it. It is taken when the page is bookmarked and replaced when the
  bookmarked page shows a new one, so the new tab page shows the logo without the
  site being open.
- Private tabs cannot be bookmarked: that would write their pages to disk.
- The new tab page lists bookmarks only in the profile's own session, never in private
  tabs or containers.
- Bookmarks produce no events: an event would carry the address to plugins.

## Consequences

- Bookmarks survive restarts, and the browser needs no new file or format.
- They are readable on disk like the other settings, which is weaker than the session
  history's protection. Moving them to a vault-sealed store, with a migration that
  removes them from `settings.json`, is expected once the vault is used by the browser.
- Revisit when the vault gains a store for browsing data, or if bookmarks need folders
  or more fields than a flat list carries well.
