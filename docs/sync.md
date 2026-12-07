# Sync

Sync keeps bookmarks, settings, themes and shortcuts the same on each of the user's
computers, and can list each computer's open tabs on the others, through storage the user connects: a folder on this computer (which another
program, such as Syncthing or a mounted share, can carry to the other computers) or a
WebDAV server (Nextcloud, ownCloud and many hosts). The project runs no server. The
storage only ever holds encrypted files and is treated as untrusted. Design:
`docs/adr/0057-sync-on-the-users-own-storage.md`; threat model:
`docs/security/threat-model.md`; claims and their tests: `docs/security/claims.md`,
"Sync".

History, plugins, passwords and cookies do not sync yet, and only a folder and WebDAV
can be connected.

## Using it

Settings, Sync:

1. **Connect storage.** "A folder" opens the system's folder chooser. "WebDAV" asks for
   the address of a folder on the server (`https://`; for Nextcloud,
   `https://<host>/remote.php/dav/files/<user>/<folder>/`), the user name and an app
   password (Nextcloud: Settings, Security, "Create new app password"). The browser
   creates a folder named `northlight-sync` there and looks for synced data in it.
2. **Turn sync on** (no synced data there yet) or **join** (there is): give this
   device a name the others will show.
   - Turning on creates the sync keyring. Its card asks how to unlock sync on this
     device (a password, a security key or the TPM, as for other keyrings) and then
     shows the **recovery code** once, with a copy button and "I wrote it down". The
     code is what lets another device join; nothing else can.
   - Joining asks for that recovery code, then how to unlock sync on this device. A
     wrong code is refused and changes nothing; tries are slowed down like other
     unlock attempts.
3. **What syncs**: bookmarks, settings (sidebar layout, address bar, search engines,
   tab placement, address colours, session restore, caret browsing), themes (theme,
   overrides, light or dark, following the system), shortcuts (shortcuts, gestures, Vim
   mode and its keys), and open tabs (off until turned on; see "Open tabs" below). Each
   is a switch. A kind turned off on a device is neither sent nor taken there; turned
   on again, the device takes the synced values where there are any and sends only
   what the synced data lacks.
4. **Status**: when the last sync ended, what went wrong, and the devices of the group
   with when each last wrote. "Sync now" runs a round at once.
5. **Stop sync** on this device keeps the synced data for the other devices. **Stop
   sync and delete synced data** deletes the browser's files from the storage (the
   group's keyring last, so a device that syncs meanwhile finds no half-deleted
   group), which stops sync on every device; files the user put there stay. Both
   forget the sync keyring on this device.

Removing a single device from the group is not offered: it needs a new sync key that
every remaining device must learn, which is not built yet. Until then, a device that
should no longer sync stops sync itself; a lost device keeps what it synced and could
still read new changes with its keyring unlocked, so after losing one, stop sync with
the data deleted and turn it on again with a new recovery code.

## When it runs

A round lists the storage, reads the files it has not read yet, writes this device's
changes, and applies what the others changed. One runs:

- when the sync keyring is unlocked (at start it is locked, like other keyrings);
- 3 seconds after a synced setting changed, once the changes settle;
- every 5 minutes while the keyring is unlocked;
- when the user clicks "Sync now";
- one second after a round during which something synced changed, so that the change
  is not lost and the round's results are applied over current values;
- with open tabs on, 30 seconds after the open tabs changed, if they still differ from
  what the last round sent, and when open tabs are turned on or off.

Nothing runs while the sync keyring is locked, including after it locks with the other
keyrings; Settings, Sync says so and offers to unlock. At exit the browser waits up to
15 seconds for a round in progress to finish.

## What is stored where

In the storage, in `northlight-sync/`:

- `keyring`: the sync keyring as a copy that only the recovery code opens (the
  vault's keyring format, ADR 0008). Devices' own unlock methods are never in it.
- `<32 hex digits>.nls`: one file per change set or snapshot. Names are random. Each
  file is signed by its device's Ed25519 key, carries the device, a counter that grows
  by one per file and the previous file's hash, and is sealed under the sync key with
  the vault's AEAD (XChaCha20-Poly1305). Files are padded to 1 KiB, 2 KiB, 4 KiB, … up
  to 16 MiB. Every 32 change files a device writes a snapshot of everything and deletes
  its own older files.

The storage provider learns the number, padded sizes and times of these files, so when
and roughly how much the user changes; not their content, which device wrote which
file, or what the records are.

In the profile, in `sync/`: the sync keyring's id (`keyring`), and sealed under the
sync keyring: this device's id, signing key and name and the storage connection with
the WebDAV app password (`secrets`), and how far this device read every other device
and the merged records (`state`). The sync keyring itself is in `vault/` with the other
keyrings. Backups (ADR 0049) hold the keyring but not `sync/`: on a profile restored
from a backup sync is off, and the old sync keyring is listed with the others in
Passwords & keys. Joining again on such a profile is not verified yet.

## How changes merge

Every record field carries a hybrid logical clock stamp; the latest stamp wins, ties
broken by device id, and deleted records are kept as tombstones so a deletion reaches
every device. Changes stamped more than an hour ahead of this device's clock wait. A
device's files are applied strictly in counter order; a missing file holds back the
device's newer ones (Settings, Sync notes this) until it arrives or a snapshot replaces
it. Values the browser cannot use (a theme this copy lacks, a shortcut that fails the
settings checks) are left as they were, said in Settings, Sync, and not sent back.

Bookmarks merge field by field: one device can move a bookmark into a folder while
another renames it, and both changes stay. A bookmark is one record per address; a
folder is a record of its own, named by a random id, so renaming or moving it never
touches what it holds. Each device repairs the merged tree the same way (ADR 0068): a
bookmark or folder whose folder is gone (or became a smart folder) moves to the top
level, a loop of folders is broken at the folder with the smallest id, a folder nested
deeper than eight levels moves to the top level, and values that fail the settings checks (an unknown colour or icon, a
malformed tag) are dropped. Which folders are closed in the sidebar, when a bookmark
was added, and the read later list with its offline copies stay on each device.
Older copies of the browser keep bookmarks they know and ignore folders and the new
fields; they never remove them from the synced data.

## What the browser refuses and reports

Each round reports, in Settings, Sync and as a notice in the window, files that it did
not apply because they:

- do not open or verify (changed by someone without the key, or damaged);
- belong to another sync group;
- went back: a device's newest files disappeared (the storage was restored from a
  backup, or files were removed); older ones are not applied again;
- fork: two different files with the same counter from one device;
- are signed by a key other than the one the device first used;
- claim to come from this device, which did not write them.

An older file the storage shows again under a new name is ignored without a report. The
storage can still withhold files (a device then waits for the missing one) and delete
everything; it cannot forge or change a device's changes, or take them back to an
older state, without it being reported, and replayed or reordered files are never
applied out of order.

## Requests

None until sync is turned on (`docs/privacy.md`, section 1). Connecting storage checks
it once (WebDAV: `MKCOL` and `PROPFIND` of the folder, and `GET` of `keyring` when
there is one). While sync is on, each round sends one `PROPFIND`, a `GET` per new file,
a `PUT` per file written and a `DELETE` per file a snapshot replaced. Requests go from
the browser process, outside Chromium's network stack and its proxy settings, with
Basic authentication and the user agent `sync`, which names neither the browser nor
its version: no cookies (a cookie the server sets is never sent back), no proxy, no
redirects followed, 15 seconds to connect and 120 seconds per request. Only `https://` addresses are taken; plain
`http://` only to `localhost`, `127.0.0.1` or `::1`, and only on a throwaway profile
started with `--sync-allow-http-loopback` (for tests).

## Open tabs

With "Open tabs" on in Settings, Sync, each round carries this device's open tabs, and
History (the sheet) lists the other devices' under "On other devices": one section
per device, with when it last wrote, its tabs under its workspaces, groups as labels
and pinned tabs marked. A click opens the page in a new tab here, as a bookmark would
(in the shown workspace, in its container if it has one). Nothing of another device's
windows is merged into this one's: its tabs, workspaces and groups stay its own, and
this device's are never changed by them. The sheet's search finds them too.

- **Sent**: the tabs of the default session that show an `http` or `https` page, with
  their titles, the names of their workspaces and groups, group colours and whether
  they are pinned; at most 500 tabs and 192 KiB, the rest only counted.
- **Never sent**: private tabs, tabs of a container, tabs of a private group, blank
  tabs, the browser's own pages and `file:` pages, and addresses with a user name or
  password.
- **Each device's own**: one record per device, written by that device alone; a file
  in which a device writes another's is not applied, and a record that breaks the
  format's rules (an address that is not a web page, a name too long, a group in
  another workspace) is not shown and is said instead.
- **Off**: turning open tabs off on a device deletes its record from the group, so the
  others stop listing them, and stops listing theirs. Stopping sync with its keyring
  unlocked does the same; stopped while locked, the device's last tabs stay listed on
  the others until the synced data is deleted.

Open tabs say where the user is browsing now, which is why they are off by default: the
storage provider still sees only padded, sealed files, but one more of them at most
every 30 seconds while tabs change.

## Files for pages

While the sync keyring is unlocked, the upload menu a page's file chooser opens
(ADR 0061) offers "From <storage>…": the user's own files on the connected storage,
from the folder or WebDAV collection that was connected (the folder that holds
`northlight-sync/`, which is never shown or read). Folders come first, then the files
the page accepts; names starting with a dot are not listed. Choosing a file copies it,
up to 100 MB, into the same private directory as a file from a link and hands it to
the page; nothing is uploaded. Listing a folder sends one `PROPFIND` and choosing a file
one `GET` (with the same rules as sync's requests); opening the menu sends nothing.
Private tabs may use it, and keep the copy in memory (`docs/privacy.md`, section 7).

## For developers

- `crates/sync`: the format, merge and trust decisions; pure (no I/O, no clock).
- `crates/app/src/syncing/`: `storage.rs` the storage interface (list, read, write,
  delete in `northlight-sync/`, and `Browse` for the upload menu's "From <storage>…",
  which `remote.rs` and `shell/upload_remote.rs` use),
  `folder.rs`, `webdav.rs`, `records.rs` (settings to records and back), `tabs.rs`
  (open tabs as a record's value, and its checks), `worker.rs` (the `sync` thread).
- `crates/app/src/passwords/keys/sync_keyring.rs`: the sync key never leaves the
  vault's thread; the `sync` thread asks it to open and seal each file.
- `crates/app/src/shell/syncing.rs` and `ui/src/settings/sync.tsx`: the settings and
  the triggers.
- End to end: `tools/e2e/checks/sync.mjs`, with the WebDAV fixture in
  `tools/e2e/lib/webdav.mjs`. Two profiles are started one after the other, so the
  second device syncs after the first quit; two browsers syncing at once are covered by
  the `sync` crate's convergence test and `syncing::worker` tests only.
