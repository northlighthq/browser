# 0068. Bookmark folders, the manager and read later

Status: Proposed (security-sensitive: hostile input in import and sync, page copies on
disk; needs review by both maintainers)
Date: 2026-12-06

## Context

ADR 0028 keeps bookmarks as a flat list in `settings.json` (address, title, favicon;
newest first; at most 500), toggled from a tab's ribbon and listed on the new tab page.
It named folders and more fields as the reason to revisit it. Users moving from another
browser need folders, a manager, and import and export of the Netscape bookmark file
that every browser writes (`docs/chromium-feature-gaps.md`, row 14).

Facts that constrain the design:

- **Sync** (ADR 0057, `docs/sync.md`) already syncs bookmarks as records of
  `sync::Kind::Bookmark` keyed by the address, with the fields `u` (its stamp is when
  the bookmark was added), `title` and `favicon`, merged field by field (the later
  stamp wins) with tombstones kept for ever. A device only writes the fields that differ
  from what it last applied (`Round::record_local`, `Round::confirm`), so a record or a
  field a device cannot represent is never deleted or cleared by it. Builds before this
  one read only `u`, `title` and `favicon` and drop a record without `u`
  (`syncing::records::apply`). A change file with a kind a build does not know is
  skipped and counted (`sync::payload`), so a new kind would be lost on older devices
  rather than break them; a new field or id within the bookmark kind is ignored by them.
- **Workspaces** are kept by name, icon and colour (`SavedWorkspace`); their numeric ids
  are given at each start, and they do not sync (`syncing::records`).
- **Strict parsers:** `settings.json` refuses unknown fields, so every new field raises
  the profile format generation (ADR 0066).
- **Sessions:** private tabs and protected containers already cannot bookmark
  (`shell::dispatch::tab::toggle_bookmark` refuses whatever `records_history` refuses);
  the new tab page lists bookmarks only in the default session, because it is a web
  page and its renderer would otherwise receive the list.
- **Page copies:** "Save page" already takes a page as one MHTML file through
  DevTools `Page.captureSnapshot` (`navigation::saved_page`, `shell::page_save`).
- **Plugins** have no bookmark capability and no bookmark event
  (`docs/plugins/porting-chrome-extensions.md`: "No bookmark API yet"); ADR 0028 says
  bookmarks produce no events, because an event would carry the address to plugins.

## Decision

Bookmarks gain folders, smart folders, colours, icons, tags, notes, favourites and a
workspace, still in `settings.json` and still one per address; a read-later list keeps
offline copies in the profile. The pure rules live in `navigation::bookmarks`; the
interface is a sidebar section, a manager in the settings view and a quick-add card.

### Data model

- **Bookmark** (identity: its address, as before): `url`, `title`, `favicon`, and new:
  `folder` (a folder's id, or none for the top level), `order` (a position key, below),
  `colour` (one of the eight swatches of groups and workspaces, `spaces::Color`, or
  none), `icon` (a name from a fixed list of the browser's icons, or none for the
  site's favicon), `tags` (at most 16, each 1 to 32 characters, trimmed and lowercased,
  no control characters, no comma), `note` (at most 2000 characters), `favourite`
  (shown as a tile at the top of the sidebar section), `workspace` (a workspace's name,
  or none for every workspace) and `added` (milliseconds since the epoch; 0 for
  bookmarks from before this change).
- **Folder**: `id` (`f` and 16 lowercase hexadecimal digits, random), `name` (1 to 100
  characters), `parent`, `order`, `colour`, `icon`, `workspace`, `collapsed` (this
  device's state, not synced), and `rule` for a **smart folder**: a tag, a site, or
  both. A smart folder holds nothing; it lists the bookmarks that carry the tag and
  whose host is the site or ends in `.` and the site. It cannot be a parent.
- **Limits:** 2000 bookmarks (from 500: an imported file from another browser is often
  larger; the settings file stays a few MiB because favicons are small re-encoded PNGs
  of at most 16 KiB), 500 folders, folders nested at most 8 deep.
- **One per address.** A second bookmark of an address is refused, and import counts
  it as already bookmarked. "Find duplicates" in the manager therefore finds addresses
  that differ only in ways that rarely matter: scheme (`http`/`https`), a leading
  `www.`, a trailing `/`, the fragment, and tracking parameters
  (`security::privacy`'s list).
- **Order** is a position key per item: a string of base-36 digits compared as text;
  an item placed between two others gets a key between theirs, so a move changes only
  the moved item's fields. Ties (two devices choosing the same key) are broken by the
  identity. A key longer than 32 digits makes the siblings get fresh keys.
- **Moves** check, in pure functions with tests: the target folder exists, is not a
  smart folder, is not the moved folder or one inside it (no cycle), and the depth stays
  within the limit.
- **Workspace** is kept by name because names are what persist and sync: renaming a
  workspace renames it in bookmarks and folders, deleting one makes its bookmarks and
  folders global. The sidebar section shows what belongs to the shown workspace and
  what is global; the manager shows everything with a filter.

### Storage and the generation

The fields above and the read-later list (below) are added to `settings.json` in one
change, which raises the profile format generation once (ADR 0066; the formats golden
follows). An older profile's bookmarks migrate when the file is read: every field
missing is its default, and order keys are given in the list's order, so the top level
looks as before. `Settings::sanitized` checks every field like the existing ones
(addresses, titles, favicons; icon names against the list; tags and notes cleaned;
folder ids against their grammar; a folder whose parent is missing goes to the top
level, a bookmark in a missing or smart folder too; cycles and depth repaired as after
a sync), with a warning that names no address.

ADR 0028's reason for the plain file still holds: the vault has no store for browsing
data yet. Moving bookmarks into a sealed store remains its own decision.

### Sync

- Records stay of kind `Bookmark`, so builds before this one keep syncing the flat
  list. A bookmark's key stays its address, with the new fields `folder`, `order`,
  `colour`, `icon`, `tags`, `note`, `fav` and `ws`. A folder is a record with the id
  `folder:` and its id (never an address, so it cannot meet a bookmark's key) and the
  fields `f` (its stamp is the creation), `name`, `parent`, `order`, `colour`, `icon`,
  `ws` and `rule`. Older builds drop folder records and ignore the new fields; as they
  never applied them, they never delete or clear them.
- `collapsed`, `added` and the read-later list do not sync: they are this device's.
- Values from another device are hostile input: they go through the same checks as the
  settings file.
- **Merge rules** beyond the field-by-field merge, applied after it by one pure function
  (`bookmarks::repair`), so every device reaches the same tree from the same records:
  - a bookmark or folder whose folder is gone (deleted on another device while it was
    moved in) goes to the top level, keeping its order key;
  - a cycle (folder A moved into B on one device, B into A on another) is broken by
    moving the folder of the cycle with the smallest id to the top level;
  - a folder nested deeper than the limit goes to the top level with its contents;
  - a deleted record stays deleted when another device edits it at the same time
    (tombstone rules of ADR 0057): an edit writes fields, never the identity field, so
    the record stays without it and is dropped. Deleting a folder deletes its contents.
- Workspace names sync. On a device without a workspace of that name the bookmark
  shows in every workspace there, and keeps the name (this device writes nothing back),
  so it returns to its workspace where one has the name.

### Import and export

- **Export** writes the Netscape bookmark file (`<!DOCTYPE NETSCAPE-Bookmark-file-1>`)
  with folders, `ADD_DATE`, `TAGS` and the favicon as `ICON`; text and attributes are
  escaped (`&`, `<`, `>`, `"`, `'`). Smart folders, colours, icons, notes and
  workspaces are this browser's and are not written. The file goes to the download
  folder.
- **Import** reads such a file with a hand-written tokenizer (no HTML parser: the file
  is never rendered and nothing in it runs). It is hostile input, with limits: at most
  8 MiB, 2000 bookmarks and 500 folders read (the rest counted, not read), folders
  deeper than 8 joined into the eighth, names and titles cut like titles, entities
  limited to `&amp;` `&lt;` `&gt;` `&quot;` `&#39;` `&apos;` `&nbsp;` and numeric
  references to valid characters (decoded once, never again), attributes read only from
  `<A>` and `<H3>` (`HREF`, `ADD_DATE`, `TAGS`, `ICON`), only `http` and `https`
  addresses kept (`javascript:`, `data:`, `place:` and every other scheme refused and
  counted), favicons kept only if `valid_favicon` accepts them. Everything lands in a
  new folder "Imported" with the date, so an import never mixes into the user's tree;
  an address already bookmarked is counted and not changed. Hand-written golden
  fixtures and malicious files are tested.

### Read later

- A list in `settings.json` (`read_later`): address, title, when added, read or not,
  and the name of its offline copy. At most 200 items.
- Adding a page takes its MHTML snapshot (`Page.captureSnapshot`, the code "Save page"
  uses) and writes it on a worker thread to `<profile>/read-later/<16 hex>.mhtml`, mode
  0600, at most 25 MiB a copy and 300 MiB in all; past either the item is kept without a
  copy and the notice says why. Removing an item deletes its copy. A copy opens in a new
  tab of the default session from its file; MHTML opens without running the page's
  scripts. Opening an item marks it read.
- **Private tabs:** never saved, and not asked: a copy is the page's contents on disk,
  the one thing a private tab promises not to leave, and asking invites a click that
  breaks it. **Protected containers:** refused too, like bookmarks: a copy outside the
  seal would undo the container's protection, and sealed copies need a store the vault
  does not have yet. Unprotected containers and the default session may save copies:
  their history and cookies are already on disk in the clear. Recorded in
  `docs/security/threat-model.md` and `docs/security/claims.md`.
- Copies are not in backups (`backup::format::ROOT_DIRS` does not list them) and do
  not sync; a list restored from a backup shows its items without copies, which still
  open the live page.

### Interface

- **Sidebar section** above the tab list: favourite tiles, then the folder tree with
  the guide lines of the settings sidebar's tree; each row shows its colour and icon.
  Tabs dragged onto a folder are bookmarked into it; a bookmark dragged onto the tab
  list opens there; rows reorder by drag; a folder opens as a tab group named after it;
  folders remember whether they are collapsed. The section itself collapses.
- **Manager**: a "Bookmarks" category of the settings view drawn by the UI page, not an
  internal web page. An internal page would be a renderer with a privileged bridge to
  the browser (the bridge's isolation is tested end to end, and a second privileged
  page doubles what it must hold), and costs a renderer process; the settings view
  already has the window's room, its registry, drag and drop (`interact.ts`) and the
  UI's state. It has folders, drag and drop, multi-select, search over titles,
  addresses, tags and notes, tags, notes, sort (manual, name, address, date added),
  duplicates, import and export.
- **Ctrl+D** opens a quick-add card on the surface: the page is bookmarked at once, and
  the card edits its name, folder, tags, note, colour and icon, or removes it. It
  replaces the toggle; the shortcut table says so. Ctrl+Shift+O opens the manager.
- **Address bar:** bookmarks whose title, address or tags match rank first. The
  suggestions are drawn by the UI page, not by a web page, so this holds in every
  session.
- **Motion:** folders expand and collapse, drops land, the card rises, read-later items
  change state with the browser's springs; all of it is off with reduced motion.

### Plugins

Bookmarks still produce no events and plugins get no bookmark capability. Should one be
added, it follows ADR 0062 and 0065 (private tabs and protected containers never
appear, which holds already since neither can bookmark), carries folders and colours as
fields of the same events, redacts addresses as tab events do, and never exposes notes
without a grant of their own.

## Consequences

- Bookmarks get the structure users expect, sync between builds old and new, and move
  in and out of other browsers.
- The settings file grows with bookmarks and stays readable on disk; read-later copies
  are page contents in the clear in the profile, which an infostealer running as the
  user can read. Both are said in the threat model; private tabs and protected
  containers never add to them.
- One raise of the generation ends downgrades to builds before it.
- The settings view gains a category that is not a setting; if the manager outgrows it,
  a window-wide view of its own is the next step, not an internal page.
- Revisit when the vault gains a store for browsing data (bookmarks and copies move
  there), when one bookmark per address proves too narrow, or when plugins need
  bookmarks.
