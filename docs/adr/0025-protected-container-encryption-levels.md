# 0025. Encryption levels for protected containers

Status: Proposed
Date: 2026-12-01

This decision is security-sensitive: it decides what a protected container keeps on
disk, in which form, and what an infostealer gets. It needs review by both maintainers
before it is accepted or merged. It builds on `docs/adr/0007-session-isolation.md`
(sessions, container directories) and `docs/adr/0008-vault.md` (keyrings, sealing).
The project-wide threat model (`docs/security/threat-model.md`) does not exist yet.

## Context

A protected container is a container with a vault keyring of its own: its tabs open
only while that keyring is unlocked. Until now that was a gate and nothing more. Its
browsing data was not encrypted, and it was not on disk either, because CEF silently
kept every container in memory (the C1 fault, see ADR 0007's amendment of 2026-12-01).
Fixing that fault for plain containers would write a protected container's cookies and
storage to disk in plain form. The product owner decided (2026-12-01):

- A protected container's data must be kept encrypted on disk.
- Locking closes its tabs and keeps the tab list sealed: which tabs exist must not be
  knowable until it is unlocked again, and unlocking offers to bring them back. The
  same happens when the browser exits while the container is unlocked.
- Each keyring locks on its own; "Lock everything" locks all of them.
- An existing plain container can become protected by moving its data into the sealed
  store, with an honest warning that deleted plaintext can stay recoverable.
- Protection comes in levels, chosen when the container is made:
  1. "Passwords & keychain": only its saved logins are sealed;
  2. "Cookies": cookies and the tab session are sealed; other site data is kept in
     memory and lost when the container locks or the browser closes;
  3. "Everything" (the intended default): nothing of the container's profile is ever on
     disk in plain form.

Facts that constrain the design:

- CEF writes a context's profile itself (SQLite for cookies, LevelDB for local storage
  and IndexedDB, the disk cache, service worker scripts). Cookie values are encrypted
  with Chromium's `OSCrypt`, which on Linux uses the desktop's Secret Service, readable
  by any process of the user while the session is unlocked, or a fixed key. There is no
  hook to give it our key.
- `cef_request_context_settings_t.cache_path` must be `root_cache_path` or a direct
  child of it. Observed with CEF 158.0.6: CEF resolves symbolic links before that
  check. A `<root>/container-5` link to a 0700 directory under `$XDG_RUNTIME_DIR`
  (tmpfs) is refused: `context.cc:160` "The cache_path directory
  (/run/user/1000/…/c5) is not a child of the root_cache_path directory", then "The
  cache_path is invalid. Defaulting to in-memory storage." The browser's own check
  (`session::cache_path_matches`) caught the fallback and closed the tab with a notice.
- `CefCookieManager::VisitAllCookies` returns every cookie of a context, HttpOnly and
  session cookies included, with name, value, domain, path, flags, SameSite, priority
  and times. `cef_cookie_t` has no partition key, so partitioned (CHIPS) cookies cannot
  be told apart or restored into their partition. Whether `VisitAllCookies` returns
  them at all is UNVERIFIED.
- `CefCookieManager::SetCookie` takes a URL and a cookie; an empty domain makes a
  host-only cookie, and Chromium refuses `__Host-` cookies that name a domain.
- CEF offers no way to restore a page's back/forward history.
- Renderer, GPU and utility processes (the network service among them) stay dumpable
  (ADR 0008's amendment): a program running as the user can read their memory, cookies
  of an unlocked container included.

## Decision

A protected container records its level in `settings.json` (`protection`, only with a
`keyring`). The level decides the context's `cache_path` and what is sealed under the
container's keyring:

| Level | Context | Sealed under the keyring | Lost when it locks or the browser exits |
|---|---|---|---|
| `passwords` | `<root>/container-<id>`, on disk in plain form like a plain container | saved logins, the tab session | nothing |
| `cookies` | memory only (empty `cache_path`) | saved logins, cookies, the tab session | local storage, IndexedDB, cache, service workers, permissions |
| `everything` | not built yet (see below) | everything | nothing |

A protected container defined before levels existed has no `protection` field and is
read as `cookies`: it was memory-only, and no level may start writing its data to disk
in plain form without the user choosing that.

### Level `cookies`: sealed cookies and tab session

- **State file.** `<root>/sealed/<keyring id>.container-<id>.state`, written like the
  saved-logins files (temporary file, sync, rename; mode 0600 in a 0700 directory, an
  owner-only access list on Windows). The plaintext (`container_state.rs`) is a
  versioned, strictly parsed record of the cookies and the tabs (address, title,
  pinned, group name and colour, which tab was active), padded to 4 KiB buckets, and
  sealed whole with the vault under the context `container state v1|container-<id>`.
  The vault binds the blob to the keyring; the context binds it to the container, so a
  file copied from another container or keyring is refused (tested). Rotating the
  keyring re-seals it with the saved logins in the same two-phase rekey.
- **Unlock.** When the container's keyring is unlocked, the vault's thread opens the
  state file. The memory-only context is created, its cookies are set with
  `SetCookie` (host-only cookies with an empty domain, `__Host-` cookies without one,
  the URL's scheme from `secure`) and only when every call has answered do tabs of the
  container get browsers. A cookie CEF refuses is counted and reported. Then the window
  offers to bring back the tabs that were open.
- **Never overwrite what was not read.** Snapshots of a container are taken only after
  its state was loaded (or found absent) and every cookie was set. If the file cannot
  be opened (damaged, moved from elsewhere, unreadable), the container does not open,
  the window says why, and the file is left as it is.
- **Snapshots.** The browser reads every cookie of the context (`VisitAllCookies`) and
  the container's tabs on the UI thread and hands them to the vault's thread, which
  seals and writes them. A snapshot is taken when the container locks, when the
  browser exits (the window waits for it before it closes, and `main` waits up to
  10 s for the vault's thread to finish writing after the message loop ends), and
  every 2 minutes while it is unlocked when anything changed. A crash loses at most
  the changes since the last snapshot.
- **Not kept**: local storage, IndexedDB, the Cache API and HTTP cache, service
  workers, site permissions, and each tab's back/forward history. The settings say so
  for this level. Partitioned cookies may come back unpartitioned or not at all
  (UNVERIFIED, see Context).

### Level `everything`: not built

The intended mechanism was a profile directory on tmpfs reached through a link at
`<root>/container-<id>`, unpacked from a sealed archive on unlock and packed again on
lock and exit. CEF refuses the link (see Context), so the level is not offered until
one of these is decided:

- a mount namespace of the browser's own (unprivileged user namespaces, which
  Chromium's sandbox needs anyway) with a tmpfs mounted at `<root>/container-<id>`
  before CEF starts; this changes the process model and needs its own ADR;
- the whole `root_cache_path` on tmpfs, with the default profile packed and sealed
  like a container; this makes every profile depend on the vault.

Either way the directory is readable by any process of the user while the container is
unlocked; a private mount namespace for the browser process would also close that
(processes that are not dumpable deny `/proc/<pid>/root` to other processes of the
user). Packing needs a consistent copy: the container's browsers closed and its
context destroyed, which CEF does not report; on exit, after `CefShutdown`. Periodic
snapshots are only possible if they can be made consistent; otherwise a crash rolls
back to the last lock or exit. The HTTP cache would be capped or turned off for this
level to bound memory.

### Locking (decisions D2 and D3)

- Locking a protected container's keyring (either level) takes its snapshot, closes
  the container's tabs at once without asking the pages (a `beforeunload` prompt must
  not keep a locked container on screen), releases its context once its cookies were
  read, and then locks the keyring; the vault's thread seals before it locks. If only
  the container's tabs were open, a blank tab of the default session stays, so locking
  never closes the window. A lock while the container's state is still being read or
  its cookies set seals nothing (it would overwrite the saved state) and closes the
  tabs all the same.
- A protected container's pages are never recorded in the address bar's suggestions
  or the reopen-closed-tab list, also while it is unlocked: those lists carry no
  session, so they could not be purged at lock. What its sites were allowed is
  forgotten when it locks.
- Unlocking a protected container's keyring, from a tab or from the settings, opens
  its context at once, so its state is read and its tabs are offered again. Tabs
  offered and not brought back are sealed again with the open ones, so a declined or
  ignored offer is made again at the next unlock.
- Each keyring locks on its own (Settings › Containers, `lock_keyring`); "Lock
  everything" (profile menu, the `lock_everything` shortcut action, unbound by
  default, and Settings › Passwords & keys "Lock now") and auto-lock lock all of them,
  each container through the same sequence. Navigating in a protected container's tab
  counts as use for auto-lock, so a container is not closed in the middle of work.
- The window waits at most 5 s for the snapshots it takes before it closes, and a
  lock waits at most 5 s for its snapshots before it locks the keyrings anyway: a
  cookie visit that never ends must not keep the window open or a keyring unlocked.
  Either says that the latest state was not sealed. Auto-lock says in the window why a
  protected container's tabs closed.

### Protecting an existing container (decision D4)

"Protect…" on a plain container creates its keyring and, at the user's choice, either
moves its data into the chosen level or starts clean. Moving reads the cookies of its
on-disk context, seals them, closes its tabs, records the container as protected and
records its plaintext directory for removal at the next start (CEF may still hold the
files open until then). The warning says that a deleted file can remain readable on a
copy-on-write filesystem such as btrfs, in snapshots and backups, and on SSDs, and that
starting clean avoids moving anything. Saved logins of the container move from the
Passwords keyring to the container's keyring when both are unlocked; otherwise the
change is refused with that explanation.

### Rejected

- **An encrypted FUSE filesystem (gocryptfs) mounted at unlock.** Same exposure while
  unlocked (the mounted files are readable by every process of the user), a new
  external program and the FUSE device as dependencies, and the link problem above
  still applies to where it is mounted.
- **fscrypt.** Needs administrator setup of the filesystem, and btrfs does not
  support it; the owner's machine uses btrfs.
- **Letting Chromium encrypt (`OSCrypt`).** Its key is in the Secret Service or fixed;
  nothing to bind to our keyring.

## Consequences

- At level `cookies`, a copy of the profile holds nothing readable about the
  container: no cookie, no address, no tab title (the end-to-end test searches the
  profile for a test cookie value and address after exit). It keeps
  sessions with sites logged in across restarts, but sites lose local storage, which
  some sign-ins depend on.
- While the container is unlocked its cookies are in the memory of the browser and the
  network service, readable by a program running as the user. Swap on disk may hold
  them unencrypted. A crash loses up to 2 minutes.
- Level `passwords` is a plain container whose logins and tab session are sealed; the
  UI must not suggest more. It has no end-to-end test yet.
- Known gaps: downloads made in a protected container stay listed in the downloads
  panel after it locks (download entries carry no session); plugins receive a
  protected container's addresses in tab and navigation events while it is unlocked
  (only private tabs are hidden from them); locking closes pages without asking, so
  unsaved form input is lost; if one tab of an accepted offer cannot be opened, the
  rest of that offer is dropped; back/forward history is not restored.
- Revisit when level `everything` gets a mechanism, if CEF gains a partition key in
  `cef_cookie_t`, or if a hook to encrypt Chromium's profile files appears.

## Amendment 2026-12-01: a private mount namespace does not provide level `everything`

A spike ran the browser process in a user namespace of its own (identity uid and gid
map, `setgroups` denied) with a private mount namespace and a 0700 tmpfs at
`<root>/container-<id>`, entered after `CefExecuteProcess` and before CEF started any
process. CEF 158 accepted the directory, the container's files stayed off the disk,
Chromium's sandbox started as before (renderers: seccomp-bpf, `no_new_privs`, their
own PID and network namespaces) and the end-to-end tests passed.

It is rejected:

- **No isolation.** Every process CEF starts runs inside a user namespace owned by the
  user, who holds every capability there. A program of the user reaches the tmpfs
  through the GPU process, the network service or the zygote (`/proc/<pid>/root`, or
  entering the namespaces with `nsenter`).
- **Weaker protection.** The same program can read the memory of those processes
  despite Yama's `ptrace_scope` 1, and the browser process's memory in the seconds
  between entering the namespace and becoming non-dumpable.
- **Not "never on disk".** Removing or renaming the mountpoint from outside the
  namespace makes CEF's next files land on disk in plain form.
- **TPM elevation breaks.** pkexec, kdesu and sudo cannot run inside a user namespace
  (set-user-ID is ignored), and the TPM access diagnosis reads unmapped groups as
  65534.

Level `everything` stays unbuilt. The remaining candidate is the whole
`root_cache_path` on a tmpfs (`$XDG_RUNTIME_DIR`) with every profile packed at exit
and lock; it provides "nothing on disk" without isolation and needs its own spike.
