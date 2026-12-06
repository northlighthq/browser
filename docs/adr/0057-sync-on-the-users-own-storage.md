# 0057. Sync: end-to-end encrypted, on storage the user connects

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-05

## Context

Users want the same bookmarks, history, open tabs, workspaces, passwords, settings,
themes, plugins and sign-ins on each of their computers, and to attach files kept in
their own cloud storage to uploads in web pages.

Facts that constrain the design:

- The project runs no server and keeps no accounts, and wants none: a sync server
  holding every user's data is a target, costs money and must be kept running.
- The browser already keeps secrets in keyrings with several unlock methods (password
  and recovery codes, FIDO2 `hmac-secret`, TPM with a PIN; `crates/vault`), seals
  protected containers' cookies and tabs under their keyring (ADR 0025) and seals the
  session (ADR 0048).
- History is kept in memory only (`navigation/history.rs`): readable browsing history
  on disk is what infostealers collect. Syncing history needs an encrypted store.
- Cookies live in Chromium's cookie store. The browser reads and writes them through
  CEF's cookie manager (the importer does, `shell/importer.rs`).
- A synced cookie or sign-in token lets whoever holds it act as the user on that site
  without a password or second factor. Synced cookies are as sensitive as passwords.
- Storage the user can connect: WebDAV (Nextcloud, ownCloud and many hosts), Microsoft
  OneDrive (Graph API), Dropbox, Google Drive, S3-compatible object stores, and any
  folder another program synchronises (Syncthing, a mounted share). OneDrive, Dropbox
  and Google Drive need an OAuth application registered by the project with each
  provider, and their review where the provider requires it; WebDAV, S3 and a folder
  need none.

## Decision

Sync stores only encrypted files on storage the user connects; the provider learns
neither content nor names, and the browser treats it as untrusted.

**Storage connections.** A connection is one of: a local folder, WebDAV, S3-compatible,
OneDrive, Dropbox, Google Drive; others are added behind the same interface (list,
read, write, delete files in one directory the browser owns, and for uploads, browse
the user's files). OAuth providers use the authorization-code flow with PKCE and a
loopback redirect, ask for the narrowest scope that allows an application folder
(Google Drive `drive.appdata` for sync, with file browsing for uploads asked for only
when the user uses it), and their tokens, like WebDAV and S3 credentials, are sealed in
the vault. Requests go from the browser process (as for SponsorBlock, ADR 0055), with no
cookies. The project registers the OAuth applications; until it has, those providers
are listed as unavailable.

**Keys.** A random 256-bit sync key lives in a keyring of its own, unlocked by that
keyring's methods. A new device joins by one of:
- the sync recovery code shown when sync was set up;
- a FIDO2 security key enrolled on the sync keyring;
- pairing with a device already joined: the new device shows a short code, the user
  types it on the old one, and the two run a password-authenticated key exchange
  through files in the storage, after which the old device seals the sync key to the
  new one.

Nothing that unlocks the sync key is ever written to the storage unsealed, so the
provider and whoever copies the storage cannot read it. Removing a device rotates the
sync key and re-encrypts.

**Format.** Each device writes its own append-only log of encrypted, padded changes
and an occasional encrypted snapshot, under random file names; each change is signed
by the device's key, and each log carries a counter that only grows. A device reads
the others' logs and merges per record: last writer wins per field by a hybrid logical
clock, deletions are kept as tombstones, and open tabs stay per device (shown as "tabs
on other devices", never merged into the local window). The storage can withhold or
replay files; it cannot forge or reorder a device's changes undetected. A device that
sees another's counter go backwards says so.

**What syncs, each a separate choice:**
- bookmarks; settings, themes, shortcuts; installed plugins (records and grants; each
  package is downloaded and verified again on each device);
- open tabs and workspaces of the default session, never private tabs;
- history, which this ADR also makes persistent locally, encrypted under the sync
  keyring, only when its sync is on;
- passwords: synced records stay sealed under the passwords keyring, which is synced
  as a keyring with its own unlock methods; a device can hold the records but not open
  them until the user unlocks there;
- cookies and sign-ins, off by default, with a warning: the default session's cookies
  for the sites the user chooses or all of them; protected containers' only when chosen
  per container, sealed under the container's keyring; private tabs' never.

**Uploads from storage.** The upload menu's "from remote storage" uses the same
connections to browse the user's files, downloads the chosen file into a private
temporary directory and gives that to the page; nothing is uploaded to the provider by
choosing.

**Phases.** 1: local folder and WebDAV; bookmarks, settings, themes, shortcuts. 2: tabs,
workspaces, history, plugins. 3: passwords. 4: cookies and sign-ins. OneDrive, Dropbox
and Google Drive once their applications are registered; S3 when asked for.

## Consequences

- No server to run or pay for; the user chooses who stores the files and can move them.
- The provider sees the number, sizes (padded) and times of files, which reveals when
  and roughly how much the user browses.
- History becomes persistent for users who sync it, encrypted; others keep memory-only
  history.
- Malware resident as the user that waits for the sync keyring to be unlocked can read
  everything synced, as it can read passwords today (threat model, "Resident, keyring
  unlocked"); with cookies synced, a stolen device unlock also yields sign-ins.
- A lost recovery code with no other joined device and no enrolled security key loses
  the synced data; local data stays.
- The project takes on OAuth application registration and the providers' reviews,
  which can be withdrawn by the provider.
- Requests to the user's storage are caused by the user turning sync on; the privacy
  documentation names them.
- Revisit if users cannot set up storage themselves in practice (then consider a
  hosted store that still only sees ciphertext), or if a provider's API terms forbid
  this use.

## Implementation notes (phase 1, 2026-12-06)

What phase 1 built, and where it settles details the decision left open (`docs/sync.md`
describes it for users; `docs/security/claims.md`, "Sync", lists the tests):

- **Crates.** The format, merge and trust decisions are the pure crate `sync` (no I/O,
  no clock, no CEF; GPL-3.0-or-later, as it builds on `vault`). The browser's side is
  `app::syncing` (storage, records, the `sync` worker thread), the vault thread's sync
  jobs (`passwords/keys/sync_keyring.rs`) and Settings, Sync (`shell/syncing.rs`).
- **The sync key** is the master secret of a vault keyring; the keyring's id is the
  group's id. The storage holds a copy of that keyring with only the recovery code's
  slot (file `keyring`), so joining by code is "open the copy, add this device's own
  method". Turning on writes that copy first and refuses if one appeared meanwhile.
  Enrolling a FIDO2 key on the storage copy and pairing add slots or seal the key to
  the new device the same way, without a format change.
- **Only the vault's thread holds the key.** The `sync` thread lists, reads and writes
  the storage and hands each file to the vault's thread to open, or to sign and seal.
  The device's Ed25519 key, its name, the connection (with the WebDAV app password) and
  the merge state are sealed under the sync keyring in `<profile>/sync/`, with seal
  contexts of their own. A locked keyring stops a round before the storage is touched.
- **Files.** `<32 hex>.nls`, random names; a signed header (group, epoch, device,
  public key, counter, previous file's hash) and a payload sealed with the vault's
  AEAD, padded to 1 KiB doubling to 16 MiB. A snapshot every 32 change files replaces
  the device's older files.
- **Merge.** Per field, last writer wins by hybrid logical clock (ties by device id),
  tombstones kept; stamps more than an hour ahead wait. A kind turned on, and a device
  joining, take the synced values where there are any. Records are applied on the UI
  thread through the settings' own setters and checks, and only if nothing synced
  changed while the round ran; values the browser refuses are reported and not sent
  back.
- **Triggers.** On unlock of the sync keyring, 3 s after synced settings settle, every
  5 minutes, and on request; never while locked.
- **WebDAV.** `ureq` (already a dependency), https only, no cookies, no proxy, no
  redirects, timeouts; plain http only to loopback with a switch that only throwaway
  profiles accept. "Delete synced data" deletes only the format's names and leaves the
  WebDAV folder itself (deleting a collection would delete what another device is
  writing).
- **Uploads.** `syncing::storage::Browse` (list a path, fetch a file with a size limit,
  confined to the connection's root) is the interface the upload menu's "From remote
  storage…" can use; the menu does not use it yet, and the connection is readable only
  while the sync keyring is unlocked.
- **Left out of phase 1.** Removing a device (it needs rotation: a new sync key sealed
  to every remaining device and re-encryption, so the sync keyring refuses rotation
  until then); FIDO2 enrolment on the storage copy and pairing; a notice topic of its
  own for sync's alerts (they use the passwords' topic).

## Implementation notes (phase 2, 2026-12-06)

What the second step built (`docs/sync.md`, "Open tabs" and "Files for pages"; claims
and tests in `docs/security/claims.md`):

- **Uploads.** The upload menu's "From <storage>…" (ADR 0061) uses `Browse` on the
  sync connection while the sync keyring is unlocked: the root is the folder or
  collection the user connected, `northlight-sync/` is never listed or read, and no
  symbolic link is followed below a connected folder. Private tabs may use it (the
  storage is the user's own and a request carries nothing of the private session).
- **Open tabs** are a new record kind, `tabs`: one record per device, named by the
  device's id, written only by that device (like `device` records: another device's
  file that writes one about someone else is skipped and counted), whose field `v`
  holds the device's tabs of the default session, with their workspaces and groups as
  names. Not private tabs, container tabs, private groups or pages other than `http`
  and `https`; at most 500 tabs and 192 KiB, the rest counted. A device never takes
  another device's record as its own value, never applies it to its windows, and
  deletes its own record when the user turns open tabs off there. Another device's
  value is input from another computer: it is checked whole (counts, lengths, indices,
  addresses) and shown as refused if it breaks a rule. Off by default, since open
  tabs say where the user is browsing now; a round carries them 30 s after they
  change, and with every other round.
- **Workspaces, groups and pinned tabs stay per device.** They are shown with the
  other device's tabs (workspaces as headings, groups as labels, pinned tabs marked)
  and never merged: a workspace is how one computer's windows are arranged, two
  devices' workspaces of the same name need not mean the same thing, and merging tab
  lists would open or close tabs on a device behind the user's back. Opening one of
  another device's tabs is a new tab here, as from a bookmark.
- **Versioning.** The file format, its epoch and the payload are unchanged: an older
  build skips and counts the operations of a kind it does not know, so devices of the
  group can be updated one at a time. The local merge state keeps version 1; it holds
  `tabs` records as soon as one device of the group sends them, and an older build
  refuses such a state ("unknown kind") and says so in Settings, Sync instead of
  syncing on part of it; the sync choices in the settings file gain a `tabs` field,
  which an older build refuses as it refuses any unknown setting. Downgrades are not
  otherwise supported.
- **Left for later in phase 2.** Plugins: their records and grants need the package
  itself on the storage (a verified package blob per version), the install card and
  hold-to-confirm consent on each new device, and removals that propagate; the
  settings records leave plugins out today so that a device holding the sync key
  cannot install code on another. History: it needs a persistent, encrypted local
  history first, kept only while its sync is on.
- **Stopping.** A device that stops sync with its keyring unlocked first writes the
  deletion of its open tabs record; stopped while locked (nothing can be written
  then), its last record stays listed on the others until the group is deleted.
