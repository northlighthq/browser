# 0046. Importing from other browsers

Status: Accepted
Date: 2026-12-04

## Context

People who switch browsers expect to bring their bookmarks, saved passwords, open tabs
and, often, their signed-in sessions. Every major browser ships an importer, and doing
it requires decrypting the source browser's secrets, which is exactly what infostealers
do. The question is not whether the knowledge is dangerous (it is public: Chromium's
`os_crypt` sources, Firefox's NSS and `key4.db` format, the importers of Firefox, Edge,
Brave and Vivaldi, and libraries such as `firefox_decrypt` and the many "Chrome password
dumper" projects all document it), but what keeps an importer from being a stealer that
ships inside the browser, and what the import leaves behind.

What an importer reads on Linux:

- Chromium family (Chrome, Chromium, Brave, Edge, Vivaldi, Opera): `Bookmarks` (JSON),
  `Login Data` and `Login Data For Account` (SQLite), the cookie database
  (`Network/Cookies`, SQLite), the newest `Sessions/Session_*` file (Chromium's command
  log, "SNSS") and `Preferences` (JSON). Passwords and cookies are encrypted with
  AES-128-CBC under a key derived (PBKDF2-HMAC-SHA1, salt `saltysalt`, one iteration) from
  either the documented fixed password `peanuts` (values tagged `v10`, written when no
  keyring was used) or a random secret Chromium keeps in the Secret Service or KWallet
  (values tagged `v11`) (`components/os_crypt/sync/os_crypt_linux.cc`,
  `posix_key_provider.cc`). Cookie database version 24 and later prefix each decrypted
  value with SHA-256 of its host.
- Firefox family (Firefox, LibreWolf, Zen, Floorp): `profiles.ini`, `logins.json` with
  `key4.db` (NSS: keys encrypted with PBES2, PBKDF2-HMAC-SHA256 and AES-256-CBC, or the
  legacy PBE-SHA1-3DES, under the primary password, empty when none is set),
  `places.sqlite`, `cookies.sqlite`, `sessionstore-backups/recovery.jsonlz4` (LZ4 with a
  Mozilla header), `prefs.js` and `search.json.mozlz4`.

Linking NSS to decrypt `key4.db` was considered and rejected: `libcef.so` carries its own
copy of NSS symbols, and loading the system's NSS into the browser process risks symbol
clashes and starts a second crypto library with its own configuration. The formats
involved are small and documented, so the decryption is done in Rust with `ring`,
`aes`, `cbc` and `des`.

## Decision

The browser imports bookmarks, saved passwords, the tabs of the last session, cookies
and the settings with an equivalent here (default search engine, download folder) from
another browser's profile of the same user on the same computer, only when the user asks
for it in the settings, and never weakens what it imports: passwords are sealed into the
vault as they arrive. What makes it an importer and not a stealer:

1. **Consent, step by step.** The settings' "Import" category lists the profiles found;
   the user picks one profile and the kinds of data (cookies are off by default and
   explained). The browser then shows which files that reads, and whether the source
   browser runs. What each step reads: looking for browsers lists the known directories
   and reads Chromium's `Local State` and Firefox's `profiles.ini` for the profiles'
   names; the review reads the profile's lock and, when Firefox passwords are chosen,
   whether `key4.db` has a primary password. No bookmark, password, cookie, tab or
   setting is read before the user presses "Import" on that review.
2. **No headless path.** No command-line switch, first-run step, plugin request or
   message from a page can start, steer or read an import. The only entry is the UI
   page's own `Command::Import`, whose `Start` is refused unless a `Review` of the same
   profile preceded it. A test switch (`--import-sources-home`) points the profile
   search at another directory and makes the importer never ask the system keyring; the
   startup guard refuses it on the real profile, and it starts nothing by itself.
3. **Locality.** It reads only the current user's profile directories under their home
   (system, Flatpak and Snap installations), opens no network connection, and sends
   nothing anywhere. The system keyring is asked through its API (libsecret, loaded at
   run time) for the one secret Chromium stored there, once per import; no key is
   guessed, and the only fixed key is Chromium's documented `peanuts` for `v10` values.
   KWallet and the newer `v12` (XDG secret portal) values are not supported and are
   reported as not decrypted.
4. **The source is closed.** A profile its browser holds (Chromium's `SingletonLock`,
   Firefox's `lock`, naming a live process) is not read, and is checked again right
   before reading and before any removal.
5. **Nothing written outside the source, nothing kept.** Databases are read into memory
   and opened there (SQLite's `deserialize`, read-only), never copied to a temporary
   file. Decrypted values live in zeroed-on-drop buffers until they are sealed into the
   vault or handed to CEF's cookie store. Imported tabs are opened unloaded in a new
   workspace and, like every tab here, are not written to disk. Logs name files and
   counts, never an address with its query, a user name, a password or a cookie value.
6. **Sealed on arrival.** Passwords go into the Passwords keyring, which must exist and
   be unlocked (the browser asks to unlock it first); a login already saved for the same
   site and user name is never replaced. Cookies go into the default session's cookie
   store, never a private one; partitioned cookies and those of Firefox containers are
   left out.
7. **Offer to clean the source.** After an import, the browser offers to remove the
   imported passwords and cookies from the source profile, explaining that they stay an
   easy target for infostealers there (protected only by the user's login, or the fixed
   `peanuts` key), and that sync may undo or spread the removal. Removing passwords is
   offered only when every login read is saved here. Removing cookies is offered once
   at least one was set here, and removes all cookies of that profile: the confirmation
   says how many of them could not be imported (partitioned, expired, refused) and are
   lost with it. It is the only write to the source
   profile, made after an explicit confirmation, with the browser closed: Chromium's
   password and cookie tables are emptied with SQLite's `secure_delete`, vacuumed and
   checkpointed; Firefox's `logins.json` and its backup are deleted and `moz_cookies` is
   emptied the same way.

The reading half is the `import` crate (pure parsers over bytes plus file reads of the
chosen profile, tested with fixtures built in the tests); `app` maps what was read
(`importing.rs`), seals passwords through the vault's thread, sets cookies through CEF
and drives the steps (`shell/importer.rs`).

## Consequences

- The importer is code that decrypts other browsers' secrets inside this browser. It
  adds no capability to malware already running as the user (which can do the same
  with public tools), but a bug in it could: every parser treats the profile as hostile
  input (bounded sizes and depths, malformed records skipped and counted), and the entry
  points are limited to the UI page's command, tested end to end.
- Imported cookies often do not keep the user signed in: sites using Device Bound
  Session Credentials bind sessions to the original device's key, and some sites check
  other signals. The settings say so before cookies are chosen.
- The keyring item names Chromium forks use (`application` attribute and label) are
  verified for Chrome, Chromium and Brave from their sources; Edge, Vivaldi and Opera
  are taken from their documentation and other importers and are unverified. A wrong
  name means `v11` values are reported as not decrypted, never guessed.
- Folders of bookmarks are not kept (bookmarks are one list, ADR 0028), and at most 500
  bookmarks exist; imported ones go after the user's own until the limit.
- Linux only for now; other platforms refuse the command with a message.
- Revisit if Chromium changes its storage again (application-bound encryption already
  exists on Windows; a Linux equivalent would make cookie and password import
  impossible by design, which this importer must then report rather than work around),
  or if the browser gains another way to bring data in that shares this path.
