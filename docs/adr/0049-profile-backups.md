# 0049. Profile snapshots and encrypted backups

Status: Proposed
Date: 2026-12-04

## Context

The profile keeps the user's state in a few small files the browser writes itself:
`settings.json` (preferences, workspaces, containers, bookmarks, search engines, theme
overrides; ADR 0028), `site-permissions.json` (ADR 0038), the installed plugins' records
and marketplaces (`plugins/installed.json`, `plugins/marketplaces.json`), each plugin's
kept settings and store (`plugins/<id>/config.json`, `plugins/<id>/store.json`), the
vault's keyrings (`vault/*.keyring`, ADR 0008) and the sealed files under them (saved
logins in `passwords/`, protected containers' tabs, cookies and site data in `sealed/`,
the plugin-set seal and grants in `plugins/`). None of it can be rebuilt. Everything
else in the profile is Chromium's (caches, cookies of plain containers, its own
preferences) or rebuildable (filter lists).

What can go wrong today:

- A file damaged on disk, edited by another program, or written wrong by a bad version
  fails its check at start. For `settings.json` the browser starts with the defaults and
  the next change overwrites the damaged file: every workspace, container and bookmark
  is gone without a copy.
- A lost or replaced machine loses everything: there is no way to move a profile except
  copying the directory, which carries Chromium's files and only works on the same
  build.

An audit of the writers found every state file written atomically (a temporary file,
`fsync`, `rename`, and for the private stores a directory `fsync`): `settings::save`,
`permissions`, `installed`, the plugins' kept files, the vault's `DirStore`, the
saved-logins store, hints and options, and the sealed container state (`.next` files
renamed into place). A crash or a full disk therefore leaves the old file or the new
one, never half of one. Filter lists are written without `fsync` but are rebuildable
and not state. What remains is damage after the write, which only a second copy
covers.

Two facts constrain copies of the sealed files. Removing a key slot or rotating a
keyring's keys does not revoke an older copy of the keyring file, which still opens
with the old credentials (ADR 0008). And an older plugin-set seal or sealed grants file
would bring back a grant the user revoked (`docs/plugins/permissions.md`). Copies kept
in the profile are copies anyone who takes the profile also takes.

History, tab lists of plain workspaces and private sessions live only in memory
(ADR 0007, `docs/privacy.md`); there is nothing on disk to copy.

## Decision

Two mechanisms, both in `crates/app/src/backup/`: automatic local snapshots of the plain
state files, restored without asking at start; and an export of the whole state into
one file sealed with a vault keyring of its own, imported at the next start.

### Snapshots

- **What:** the plain state files only (`inventory::Kind::snapshotted`):
  `settings.json`, `site-permissions.json`, `plugins/installed.json`,
  `plugins/marketplaces.json`, `plugins/<id>/config.json`, `plugins/<id>/store.json`.
  Keyrings, sealed files, the plugin-set seal and `grants.sealed` are left out for the
  reasons above; they have their own crash safety (two-phase rekey, `.next` files).
- **Where:** `backups/snapshots/<unix time>/` in the profile, directories 0700 and files
  0600. A snapshot is written as `<time>.partial` and renamed when complete; leftovers
  are removed. Files unchanged since the newest snapshot are hard links to its copy.
- **When:** at each start, on a thread of its own once the window is open, if a file
  changed since the newest snapshot. Only files that pass their check are copied.
- **How many:** the five newest, plus the oldest one at least 1, 2, 3, 7, 14 and 30 days
  old (`snapshots::retained`), so a damage noticed late still has a good copy.
- **Restore:** at start, before anything reads the profile, each plain state file is
  checked with the parser the browser loads it with. One that fails is moved to
  `backups/broken/` (the 20 newest are kept) and replaced by its newest snapshot that
  passes. The browser says so on standard error (`warning:`) and in the window, and
  Settings › Backups lists it. Without a passing snapshot the file stays where it is, a
  copy goes to `backups/broken/`, and the browser says it was not restored.

Restoring without asking, rather than offering to: the decision has to be made before
the settings are loaded, and an offer shown later would come too late. The settings
writer replaces a file it could not read with the defaults at the next change (a tab
moved, a window resized), and the next snapshot would then hold the defaults. The
damaged file is never deleted, so a restore the user did not want can be undone by
hand.

### Export and import

- **Protection:** a recovery code generated for the backup (140 bits, the vault's
  format; the default in the UI) or a passphrase of at least 12 characters. The backup
  is a vault keyring created for it with one password slot (Argon2id, m = 64 MiB,
  t = 3, the vault's production costs), and one blob sealed under it with
  XChaCha20-Poly1305. No new cryptographic dependency; the keyring parser and its cost
  limits apply to a hostile file as to the profile's own keyrings.
- **Format (version 1):** `NLBACKUP`, version, the keyring, the sealed blob. The header
  is part of the sealing context, so a changed version or length fails authentication.
  The sealed archive lists entries by name in strictly ascending order with bounded
  lengths. Names follow a closed grammar: one to three components of
  `[A-Za-z0-9._-]`, no leading dot, no `.tmp`, either a fixed root file or under
  `plugins/`, `vault/`, `passwords/`, `sealed/` or `session/`. Limits: 256 MiB of
  data, 4096 entries, 64 MiB and 64 KiB per entry. Before any key derivation the
  file's size, layout and keyring are checked, and a keyring with more than two slots
  or any slot that is not a password is refused (otherwise a hostile file could ask for
  many derivations).
- **Contents:** the plain state files, the keyrings, saved logins and everything else
  under `plugins/`, `vault/`, `passwords/`, `sealed/` and `session/`, including
  installed plugin packages, the plugin-set seal, protected containers' sealed data and
  the open tabs sealed for the next start (ADR 0048), which the imported keyrings open.
  The record of the last run's exit (`run-state.json`) describes this machine and is
  left out. The sealed files
  stay sealed inside the backup: their keyrings' passphrases are still needed after an
  import. Protected containers are included because their tabs and site data are the
  user's and exist nowhere else; leaving them out would leave their keyrings in the
  backup with nothing to open. A file that fails its check is left out and listed.
  Never in a backup: Chromium's files, plain containers' cookies, caches, the
  snapshots, anything of a private session.
- **Consistency:** while the files are read, the threads that write keyrings and logins
  (`passwords::keys`), plugin stores and installs are held, each for at most 30 s. The
  settings thread is not held: it writes each change as it is made, atomically, so a
  backup has the settings of a moment before the export at worst.
- **Import:** the user picks the file with the desktop's file chooser and types the
  passphrase or code. The whole backup is opened and every entry is checked with the
  parser the browser reads it with before anything changes; Settings shows what it
  holds and what it will replace. Confirmed, it is written to `backups/import/` and
  applied at the next start, before anything reads the profile, so no thread holds a
  keyring, a store or a container open while it is replaced. The stage is checked
  again then, since other programs can write the profile. What it replaces (the state
  files and directories and every `container-<n>` directory) is moved to
  `backups/replaced/<time>/`, never deleted. Each move is idempotent, so an import
  interrupted by a crash resumes at the next start.

## Consequences

- A damaged state file no longer silently resets the browser; the user sees what was
  restored and from when.
- A profile can be moved to another machine or a new build with one file, and the file
  reveals no password, user name, bookmark or setting without its passphrase or code.
- A backup is as strong as its protection against offline guessing: a 12-character
  passphrase at Argon2id's cost is the floor, a recovery code is far stronger. A backup
  exported before a key slot was removed still opens the keyrings with the old
  credentials, like any copy of the keyring files (ADR 0008).
- The decrypted stage sits in the profile between confirmation and the next start. It
  holds the same files the profile will hold (sealed files stay sealed), with the same
  permissions.
- A removed bookmark, a forgotten site permission or a deleted container's name stays
  in the snapshots for up to 30 days, in plain form like the live files
  (`docs/privacy.md` section 7).
- Snapshots and replaced copies use disk space: plain state files are small, and
  replaced items stay until the user removes them.
- The format is a storage format: changes need a new version, and an older build names
  a newer backup's version instead of guessing.
- Files added to the profile later are not in snapshots or backups until their name is
  added to `format::ROOT_FILES`/`ROOT_DIRS` and `inventory::kind_of`; files under
  `sealed/` and `session/` are included automatically, with their size bound only.

Revisit if users ask for scheduled exports or restores from a chosen snapshot, if the
profile's state outgrows the 256 MiB limit, or if a synchronisation service makes the
file the wrong unit.
