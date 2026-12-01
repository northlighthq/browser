# 0026. Sealed site data of protected containers (level "everything")

Status: Proposed
Date: 2026-12-01

This decision is security-sensitive: it decides what a protected container keeps of its
sites' storage, in which form it reaches the disk, how renderer-produced data enters the
browser process, and what an infostealer gets. It needs review by both maintainers
before it is accepted or merged. It extends
`docs/adr/0025-protected-container-encryption-levels.md`, which left level "everything"
unbuilt, and replaces that ADR's sketch of the level (a profile directory on tmpfs, which
CEF refuses and the amendment of 2026-12-01 ruled out). The project-wide threat model
(`docs/security/threat-model.md`) does not exist yet.

## Context

ADR 0025 built level "cookies": a memory-only request context (empty `cache_path`), and
the cookies and tab list sealed under the container's keyring. Other site data was kept
in memory and lost at every lock. A spike (`docs/spikes/site-data-sealing.md`, runs in
`results/site-data-spike-2026-12-01/`) measured what it takes to keep it:

- In a memory-only context of CEF 158, local storage, sessionStorage, IndexedDB (a
  64 MiB Blob included), Cache Storage, the origin private file system (OPFS), service
  worker registrations and the HTTP cache all stayed in memory: no marker and no host
  name in any file of the profile, `/tmp`, `$XDG_RUNTIME_DIR`, `/dev/shm` or `~/.cache`,
  live or after exit, and `strace -f` saw no write under any storage directory
  (`disk-memory.json`, `disk-memory-strace.json`). The same fixture in an on-disk
  context wrote every marker (`disk-default.json`).
- No DevTools command lists the origins a context stores data for, and every storage
  domain but `Storage` needs a live frame of the origin. `IndexedDB.requestData` returns
  remote objects and cannot read a Blob.
- Web APIs in an isolated world (`Page.createIsolatedWorld`) of a document of the origin
  read and write all of local storage, IndexedDB (schema, versions, indexes, key
  generators, every structured-clone type tested), Cache Storage and OPFS. Five origins
  round-tripped with identical fingerprints, except: non-extractable `CryptoKey`s
  (cannot be exported by any API), opaque cache entries (dropped on purpose), cache
  entries' `type` and `url`, OPFS timestamps, service worker registrations and
  sessionStorage.
- The document can be one the browser serves itself: navigating to
  `<origin>/__nl_<kind>_<random>` with DevTools' Fetch domain answering the request
  (empty HTML, `Content-Security-Policy: default-src 'none'`, `no-store`, a nonce).
  Nothing reached the network. A site's service worker answered the navigation itself
  unless `Network.setBypassServiceWorker(true)` was set; the nonce check detected it.
- Same-origin pages see the writes (`storage` events, `BroadcastChannel`), so restore
  must finish before any page of the container exists.
- Timings over a DevTools WebSocket: 5 origins × ~600 KB (3.5 MB) exported in
  0.28-0.40 s; 93.5 MB took 3.7 s to export and 2.6 s to restore. Locking has a 5 s
  deadline (ADR 0025).
- After the context is released the storage service still held local storage and
  sessionStorage values for at least 43 s; renderer, storage and network services are
  dumpable (ADR 0008's amendment); unencrypted swap, a hibernation image or a core dump
  can carry any of these pages to disk.
- CEF creates a Views browser only when its view joins a window; windowless rendering
  needs `CefSettings.windowless_rendering_enabled` for the whole browser, which CEF
  documents as possibly slowing every browser down.

## Decision

Level `everything` keeps the memory-only context of level `cookies`, and additionally
exports the local storage, IndexedDB, Cache Storage and OPFS of every origin the
container used when it locks or the browser exits, seals them under the container's
keyring in a file of their own, and puts them back when it is unlocked, before any of
its tabs gets a browser.

### What is sealed, and where

- **File.** `<root>/sealed/<keyring id>.container-<id>.sitedata`, written like the
  state file (temporary file, sync, rename; 0600 in a 0700 directory), sealed whole
  under the context `container site data v1|container-<id>`. The format
  (`container_site_data/mod.rs`) is versioned, strictly parsed, sorted by origin with each
  origin once, padded to 4 KiB, and holds each origin's checked export as JSON. The vault
  binds the blob to the keyring, the context to the container and to this kind of file
  (a state file passed off as site data, or the reverse, is refused; tested).
- **Separate from cookies and tabs.** A lock that runs out of time, or a container that
  stores too much, loses only the site data of that lock; its cookies and tabs are handed
  to the vault's thread first and sealed before the keyring locks.
- **Size limit.** 64 MiB of plaintext (`MAX_PLAINTEXT_LEN`). At the spike's rate that is
  about 2.5 s of export (an estimate, not a measurement), leaving room in the 5 s
  deadline for parsing and sealing. Each origin's codec gets the bytes that are left and
  answers `{"tooLarge": true}` instead of a larger result, so a site storing gigabytes
  never sends them to the browser process.
- **Rotation.** Rotating the keyring re-seals the site-data files with the logins and
  state files in the same two-phase rekey (tested).

### Origins

No API lists them, so the browser records them itself: the origin of every address a
main frame of the container commits (`on_address_change`, the browser's committed URL,
never a renderer's claim), and the origins whose data was put back at unlock. Only
origins site data can be kept for take part: `https`, and `http` on loopback hosts, as
for saved logins (`logins::origin`); hosts in the ASCII form Chromium commits. At most
1000 origins; more are counted and the window says how many were left out.

### Export and restore through a hidden browser

- **The hidden browser** is a CEF Views browser view of the container's own context,
  attached to the window's page area and never made visible, like a tab's view before it
  is shown. It is not a tab: it is not in the tab list, the governor, session saving,
  per-tab memory reporting or plugin events. Its client opens no popup, allows only the
  navigation it was sent (and the blank page it starts on), and keeps console messages
  out of the log. Observed with CEF 158: the browser of a hidden view exists when
  `add_child_view` returns, and DevTools can answer a message inside
  `send_dev_tools_message`, before it returns. Rejected: windowless rendering (a setting
  for the whole browser); a native top-level browser (a window of its own, on screen on
  Wayland).
- **Each origin.** Before the first navigation the hidden browser's DevTools get
  `Page.enable`, lifecycle events, `Network.enable`, `Network.setBypassServiceWorker`
  and `Fetch.enable` for every request. The browser navigates it to
  `<origin>/__nl_<kind>_<128-bit random>`, answers that one request with the internal
  document (`Fetch.fulfillRequest`) and fails any other. Once the document loaded, the
  frame's URL and security origin are checked, an isolated world is created, and the
  nonce, origin and script count of the document are checked from it. Only then is the
  codec (`container_site_data/codec.js`) called with `Runtime.callFunctionOn`: the
  origin and the data are arguments, never source text.
- **Export** runs after the container's tabs closed at a lock (the browsers that close
  are awaited), at exit with its pages still open. The codec's result is copied on the UI
  thread and parsed on a thread of its own.
- **Restore** runs after the cookies are set and before the tabs open: the cookie gate of
  level `cookies` gets a further phase, and tabs opened meanwhile (an accepted offer
  included) wait. A restore that fails or takes more than 30 s opens the tabs without
  the site data and says so.

### The trust boundary

The export is produced by a renderer, so it is treated as hostile:

- It is parsed strictly in Rust (`parse_export`): exact fields and types, an allowlist
  of tags with their arity for the value encoding, ids that must come in order and
  references that must point back, base64 that must be base64, private-file paths
  without empty, `.` or `..` names, a nesting limit (100) below `serde_json`'s own, and
  the size limit. Anything else refuses the whole export. Strings JSON cannot hold
  (lone surrogates) travel as UTF-16 bytes.
- Each export is labelled with the origin of the document the browser created; the
  export carries no origin, and the codec refuses to run in a document of another
  origin. Restore passes each document only its own origin's data.
- The codec calls no constructor named by the data: views and errors come from fixed
  allowlists in both the codec and the parser.
- Nothing of the data is logged: errors name the field, never the value; addresses are
  not logged.

### Deadlines and failures

- An export starts no new origin once it is within 1 s of the lock's (or exit's) 5 s
  deadline, and gives up if its total passes 64 MiB (`next_step`, tested). The sealed
  plaintext must reach the vault's thread before the deadline; a later one is dropped.
- **Nothing partial is ever sealed, and nothing is ever written unsealed.** When an
  export gives up (deadline, size, a page whose export fails to parse, DevTools failing)
  its site data for that lock is lost, the window says so, and **the previous sealed
  file stays**. Kept on purpose: it is the last complete state, which the user can still
  use, and it is the same rule as for cookies (a late snapshot never replaces the last
  one). The cost: the next unlock brings back older site data, which can resurrect data
  a site deleted since, or roll back a site's local database behind its server. The
  notice says that the earlier site data comes back. Deleting it instead would lose
  every origin because one was slow or large.
- **Never overwrite what was not read.** If the site-data file cannot be opened or put
  back at unlock, the tabs open without it, the window says why, and nothing is exported
  over it until a later unlock put it back.

### Changing the level

Only "cookies" to "everything" is offered on an existing container: both are
memory-only, so nothing on disk changes form. It applies from the next lock: origins are
recorded for every protected container, so the site data of the current session is
exported then. If a site-data file from before is found when the level changes while
the container is open, it is left for the next unlock and nothing is exported over it.
Moving a level-`passwords` container's on-disk data into the sealed store, and going
back from "everything" to "cookies", are not part of this decision.

### Not kept (shown in the settings before the level is chosen)

Storage of third-party frames (partitioned storage); non-extractable `CryptoKey`s;
service worker registrations and opaque cached responses; sessionStorage, back/forward
history and form state; the HTTP cache, site permissions and storage buckets other than
the default one; data over the size limit or too slow to save, and changes since the
last lock or exit after a crash. While it is unlocked, and for some time after a lock,
the data is in the memory of the browser, the storage service and the network service,
readable by a program running as the user, and can reach disk through unencrypted swap,
hibernation or a core dump.

## Consequences

- At level "everything", a copy of the profile holds nothing readable about the
  container's sites' storage: the end-to-end test writes all four storage types on two
  loopback origins, locks, finds neither marker nor host name anywhere in the profile,
  unlocks and checks that every page that runs afterwards sees all of it; the same after
  an exit and a restart.
- Locking takes longer: one navigation and one codec run per origin (54-105 ms each in
  the spike), and a container that used many sites can hit the deadline and keep older
  site data. There are no periodic snapshots of site data: a crash loses what changed
  since the last lock or exit.
- The size of the sealed file tells roughly how much the container stores (4 KiB
  buckets hide nothing at MB scale).
- Chromium converts every DevTools message between JSON and its binary form on the UI
  thread, so a large export or restore stalls the UI for a moment (not measured).
- The internal document's path is not a secret; a site's service worker can list it
  while it is open. Nothing depends on it staying secret: the worker cannot answer the
  navigation (bypass), cannot reach the isolated world, and the document has no script.
- UNVERIFIED: https origins (the spike and the end-to-end test use loopback `http`);
  whether Chromium opens a connection to an https origin (preconnect, DNS) when the
  internal navigation starts (for its loopback origins the end-to-end test sees no
  connection opened while locking); IndexedDB Blobs paged to disk under memory
  pressure; storage buckets; a sync access handle open during export; how long a lock
  takes with many origins (not measured with the benchmark protocol).
- Revisit if CEF gains an API to enumerate or copy a context's storage, if Chromium
  starts writing a memory-only context's storage to disk, or if the deadline proves too
  short in use.
