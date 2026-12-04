# 0048. Open tabs kept between runs, sealed to the vault, and safe mode after failed starts

Status: Proposed
Date: 2026-12-04

This decision is security-sensitive: it adds a storage format for browsing data (the
addresses of the open tabs), a second use of the Passwords keyring's inbox key pair
(ADR 0027), and a record that can force safe mode. It needs review by both maintainers
before it is accepted or merged. Threat model: `docs/security/threat-model.md`.

It supersedes the part of ADR 0003 that keeps the tab session in memory only. ADR 0003
anticipated it ("when `vault` lands, history and the tab session move there; this ADR
is then superseded for those parts"). History stays in memory: nothing here writes it.

## Context

- Workspaces, groups and pinned tabs are central to how the browser is used, and all of
  them vanished at every restart and every crash (ADR 0003). Users notice.
- The open tabs' addresses are browsing history: the first thing an infostealer copies
  from a profile. A plain tab list, as Chromium's `Current Session` file is, defeats the
  browser's second goal.
- The vault exists (ADR 0008), and every keyring has an X25519 inbox key pair derived
  from its master secret (ADR 0027): the browser can seal to the public key while the
  keyring is locked, and only an unlock opens what was sealed. Keyrings are locked at
  start, so the session must be written without the secret and read only after an
  unlock.
- Protected containers already seal their own tabs to their own keyrings (ADR 0025,
  0026); private tabs must leave no trace on disk (ADR 0007).
- CEF does not let a browser be created with a navigation history: restoring a tab's
  back and forward entries would mean replaying them, which loads every page.
- Chromium refuses a second browser on the same profile only when CEF initializes
  ("Opening in existing browser session"), after `main` has run.
- A start that crashes again and again (a plugin's piece, a theme's layout) leaves the
  user with no window to turn the cause off. Safe mode (`--safe-mode`, ADR 0032) turns
  plugins' pieces and themes' layouts off, but only if the user knows the switch.

## Decision

The browser keeps its open tabs sealed with HPKE to the Passwords keyring's inbox
public key, offers them at the next start, and restores them after an unlock, asleep
except the one that was shown. A run that ends before it was stable for three minutes
counts as a failed start; three within fifteen minutes start the next run in safe mode.

### What is kept (`workspace::saved_session::capture`)

- Per tab: its workspace (by name), session (default, or a container id), address,
  title (cut to 1 024 bytes), pinned state and group; the groups' names, colours and
  collapsed state; which tab was shown; when it was saved.
- Never kept: private tabs and tabs of private groups, tabs of protected containers
  (their keyrings keep them, ADR 0025), blank tabs, addresses over 8 192 bytes, tabs
  beyond 1 000. The settings say how many were left out.
- Not kept: back and forward history, scroll positions, form contents. A restored tab
  loads its address as a new navigation.

### Format and files (`saved_session`, `saved_session::files`)

- A strict binary plaintext (magic, version, bounded counts and lengths, indexes that
  must point to what exists, zero padding to a multiple of 4 096 bytes, no trailing
  bytes), sealed with the inbox key: `magic | version | keyring id` as associated data,
  then HPKE's encapsulated key, ciphertext and tag. Only HPKE-authenticated plaintext
  is parsed, and it is parsed as hostile input: anyone who can write the profile can
  seal to the public key.
- `<profile>/session/` (0700, files 0600): `key` (the public key with its own magic and
  the keyring id), `key.next` (staged during a rotation), `current` (this run's
  session), `waiting-<n>` (sessions of earlier runs not answered yet).
- The key file is separate from ADR 0027's `.inbox` file, which holds the same key but
  is deleted when saving logins while locked is turned off.
- Writes go through a temporary file, `fsync` and a rename, on a thread of their own
  ("session"): no CEF thread touches the disk, and the vault's thread, which can wait
  minutes for a PIN or a touch, never holds a write back. The window marks the session
  changed on every state push; it is captured three seconds later and written only if
  it differs from the last one. The window's closing writes the final session while
  every tab still exists; the browser waits up to 10 s for it after the message loop.

### Never overwriting what was not answered

- At start, before CEF, the last run's `current` becomes `waiting-<n>`, or is removed
  when the setting says it is not offered. A waiting session is removed only when it
  was restored, when the user discards it, when restoring is turned off, or when more
  than eight runs left one (the oldest go, with a warning).
- "Not now" keeps the waiting sessions for the next start; the settings still offer
  them in this run. Several waiting sessions are merged when restored, newest first,
  without duplicates (same workspace, session and address).
- Rotating the Passwords keyring's keys is refused while sessions wait: they would be
  sealed to a key nobody holds any more.

### Restoring (`shell::session_restore`)

- The offer says how many runs left tabs, whether the last one did not close properly,
  and that restoring needs an unlock. "Restore" asks for the unlock, then the vault's
  thread opens each waiting file (`keys::Job::OpenSessions`); files that do not open
  are kept and named, never dropped.
- Tabs go to the workspace of the same name, else to the active one; groups are
  created again; pinned tabs join the pinned ones. A tab of a container that was
  deleted, or is protected now, is not restored and the window says how many; it is
  never moved to the default session.
- Restored tabs are discarded tabs: no browser, no renderer, until shown. Only the tab
  that was shown loads. A lone blank start tab is closed.
- The restored tabs are written as this run's session before the waiting files are
  removed.

### Without a keyring, nothing (fail closed)

- With no Passwords keyring there is no key to seal to: nothing is written, and the
  settings ("Startup") say why and that setting up saved passwords enables it.
- With a keyring whose key file is missing (never unlocked by a build that writes it),
  nothing is written until the next unlock writes the key.

### The key file cannot be authenticated while locked

- The session's thread pins the key for the run: read once at the first write, or
  given by the vault's thread at an unlock (derived from the master secret). A key
  file replaced during a run is not used.
- At every unlock the vault's thread compares the key file and the pinned key with the
  derived one; a difference raises an alert in the window ("whoever replaced it may
  have read the tabs saved since") and the real key is written back.

### Setting

`restore_session` in `settings.json`: `every_start` (default), `after_crash`, `never`.

- `every_start` is the default: the tabs are sealed, restoring always needs an unlock,
  and losing workspaces and pinned tabs at every restart was the main complaint.
- `after_crash`: a clean exit removes the session.
- `never`: nothing is written and what was kept is removed at once.

The setting is in a file other programs can write. Changing it changes only whether
sealed tabs are kept; it cannot make anything readable.

### Runs, failed starts and safe mode (`system::exits`)

- `<profile>/run-state.json` records the run in progress (start time, stable, started
  in safe mode by the switch) and recent failed starts. A run that finds a run still
  recorded knows it did not close properly (crash, SIGKILL, power loss).
- Only the process holding `run.lock` (`flock`, released by the kernel however the
  process ends) reads or writes it, so a second launch on a running profile is not
  taken for a crash; it touches nothing and CEF refuses it.
- It is written after the startup checks (a refused start is not a failed one) and
  before CEF initializes (a start CEF cannot complete is).
- A run that lasted `STABLE_AFTER` (180 s) or closed properly clears the failed starts.
  Three failed starts within `LOOP_WINDOW` (15 min) start the browser in safe mode; it
  says so on stderr and in the window, with "Start normally next time", which forgets
  the failed starts. A run started with `--safe-mode` by the user neither counts nor
  clears them.
- The decisions are pure functions with the time injected; the record is untrusted
  input (bounded, strictly parsed; an invalid one counts as none with a warning). The
  most a forged record can do is force safe mode, which only takes power away.

## Consequences

- Workspaces, groups and pinned tabs survive restarts and crashes, at the cost of one
  unlock at start for users who restore.
- A copy of the profile shows that a session exists, its size in 4 KiB buckets, when it
  was written and how many runs left one; not an address, a title or a group name
  (workspace names are in `settings.json` already, ADR 0003).
- A resident infostealer that replaces the key file while the browser is not running
  can read the tabs saved until the next unlock, which detects the replacement and
  says so. This is the same limit as ADR 0027's logins saved while locked, with more
  data at stake: every tab is written, not an occasional login. It cannot make the
  browser seal without a Passwords keyring, and it cannot read sessions sealed before
  the replacement.
- Anyone who can write the profile can plant a session that is restored once the user
  unlocks and answers "Restore": tabs that load nothing until shown, except the one
  marked shown. That is a page load the user did not choose, no more than a link.
- A process manager that ends the browser's process group (`kill -9`) at logout makes
  every such run unclean; the offer then says so though nothing went wrong.
- Chromium's own files (cache, cookies) still name visited sites; this protects only
  what the session adds.
- Revisit if CEF gains a way to create a browser with a navigation history (then back
  and forward can be kept), or if users ask to restore without an unlock (that would
  need a key available while locked, which this design rules out).
