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
