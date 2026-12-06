# 0061. Upload menu for pages' file choosers

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-06

## Context

A page asks for files with `<input type=file>` or `showOpenFilePicker()`. The browser
answers through the XDG desktop portal's file chooser (ADR 0041), which starts in a
folder and shows the whole disk. What users upload most is often a file they just
downloaded, or one they have a link to (a file shared in a chat, a document in their
storage), which today means saving it first and finding it in the chooser.

Facts that constrain the design:

- CEF hands the request to `DialogHandler::on_file_dialog` with the mode, the page's
  `accept` list (MIME types and extensions, each MIME type's extensions) and a callback
  that must be answered once with paths or a cancel. The page sees only the files it
  is given.
- A file the browser fetches for the page reaches the page: if the request carried the
  user's cookies, or could reach the local network, the page would get what only the
  user can see.
- Saving and choosing a folder need the system's chooser (a place to write; the folder
  upload confirmation Chromium shows itself).
- ADR 0057 plans storage connections the upload menu can take files from.

## Decision

By default a tab's request to open files shows a menu drawn on the surface next to the
element that asked; a setting (`file_chooser`: `menu` or `system`) opens the system's
chooser at once instead. Saving, folders and pop-up windows always use the system's
chooser.

The menu offers:

- **From your computer…**: the system's chooser, with the page's filters, as before.
- **From a link…**: the browser fetches an `https` link the user types through its own
  cookie-less request context (`fetch::stream`: no cookies, HTTP authentication, cache
  or referrer), checks every redirect again (at most five), refuses hosts on this
  computer or the local network, files over 100 MB and types the page does not accept,
  and hands the page the file under the server's name. The file is written into a
  directory of its own, under the profile, or for a private tab under
  `$XDG_RUNTIME_DIR`, and removed when the tab's browser closes.
- **Your last downloads**: the four newest finished downloads of the tab's own session
  that still exist and that the page accepts; private sessions see only their own.
- **From <storage>…** (the WebDAV host or the folder's name): the user's files on the
  storage sync is connected to (ADR 0057), shown only while the sync keyring is
  unlocked. The browsable root is the folder or WebDAV collection the user connected,
  the parent of `northlight-sync/`, which is never listed or read. A folder lists its
  subfolders first, then the files the page accepts, without names starting with a
  dot, up to 500 rows. Choosing a file fetches it with the rules of "From a link" (at
  most 100 MB, a type the page accepts, written into the same private directories) and
  uploads nothing to the storage. Opening the menu asks the storage nothing; listing a
  folder sends one `PROPFIND` (WebDAV) and choosing a file one `GET`, with the sync
  connection's credentials, from a thread of the browser's that asks the vault's
  thread for the connection each time, so the app password never reaches the UI
  thread or the page. Below a connected folder no symbolic link is followed. Private
  tabs may use it: the storage is the user's own and already connected, a choice there
  sends nothing of the private session (no cookie, no page address), and the copy is
  kept in memory like a private tab's file from a link.

The menu is the default because it changes nothing for a user who wants the system's
chooser (one more click, or one setting) and saves the usual round trip through the
file system for the two common cases. A choice counts only once the menu has been on
screen for 350 ms, so a page cannot land a click it lured on a row. Where the menu
hangs from is asked of the page in an isolated world and clipped to its tab.

## Consequences

- Choosing a file takes one more click when the user wants the system's chooser.
- The browser now makes requests whose answer a page receives. Their limits are the
  claims in `docs/security/claims.md` ("Upload menu") and the threat model's "Files the
  browser hands out". A public host name resolving to a private address is not caught
  (Chromium resolves it); revisit if the browser gets a resolver hook.
- A fetched file of a normal tab is on disk under the profile until its tab closes; a
  crash leaves it until the next start.
- Revisit the default if users report that the menu is in their way more often than it
  saves them a trip through the chooser.
