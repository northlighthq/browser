# Threat model

Status: partial. This document covers the key vault, saved passwords and what they keep
on disk. The rest of the browser (sandbox, startup guard, UI bridge, plugins) is not
modelled here yet; ADRs state their own assumptions until it is. Every claim below that
the project makes in public is in `docs/security/claims.md` with the test behind it.

Sources: `docs/adr/0008-vault.md` (vault, unlock methods, memory hardening),
`docs/adr/0014-saved-passwords.md` (saved logins), `docs/adr/0025-protected-container-encryption-levels.md`
and `docs/adr/0026-sealed-site-data-of-protected-containers.md` (protected containers;
what an infostealer gets of their sealed cookies, tabs and site data is stated there),
`docs/adr/0027-locked-saves-and-user-name-hints.md` (saving while locked, user-name
hints), `docs/adr/0033-scam-prevention.md` section 7 (saved-password tags for the
password check while locked), `docs/adr/0046-importing-from-other-browsers.md` (importing
from other browsers: what it reads, what it leaves in the source profile),
`docs/adr/0048-sealed-session-restore.md` (the open tabs kept between runs, sealed to the
Passwords keyring's inbox key), `docs/adr/0057-sync-on-the-users-own-storage.md` and
`docs/sync.md` (sync through storage the user connects).

## Assets

- Saved logins: sites, user names, passwords, notes, and the never-save sites.
- Keyring master secrets, and what they release: the stores, protected containers'
  state and site data, the review list of logins saved while locked, the saved passwords' options.
- The fact that the user has an account on a site.
- Logins submitted while the saved passwords are locked, until the next unlock.
- The open tabs kept between runs: addresses, titles, groups (ADR 0048).

## Adversaries

| Adversary | In scope | Notes |
|---|---|---|
| Infostealer running once as the user, copying the profile and leaving | Yes, main target | Has the files, unlimited offline time, no user interaction. |
| Infostealer resident as the user, keyring locked | Partly | Can read and write the profile, watch the screen and keystrokes (X11), wait. Theft should need a user action it cannot fake. |
| Infostealer resident as the user, keyring unlocked | Partly | As above; cannot read the browser process's memory (non-dumpable on Linux, a restricted access list on Windows) unless it runs as root or an administrator. |
| Someone with a copy of the disk or a backup | Yes | As the first row, without the OS keyring. |
| A compromised or hostile web page | Yes | Chromium's sandbox and site isolation; the vault is never exposed to renderers. |
| Malware running as root or administrator | No | Reads any process's memory and every key store. |
| Physical attacker with the unlocked, running machine | No | |

## What each adversary gets

| Adversary | Gets | Does not get |
|---|---|---|
| Copies the profile and leaves | Keyring files (which methods each keyring has), sealed stores (size in 4 KiB buckets), the Passwords keyring id, recovery-code labels; the inbox public key; the number and times of logins waiting in the queue (each a fixed 6 202 bytes); with hints on, the hints' salt and one file per site with logins (their number). With the password check on (the default), the tags file: its salt, the number of saved logins of the Passwords keyring (protected containers' excluded), which of them share a site or a password, and a 16-bit tag per password, which narrows a cracking list to one candidate in 65 536 and nearly confirms a password from a short list the attacker already holds (ADR 0033 section 7). The session files: the session key (public), whether tabs are kept, their size in 4 KiB buckets, when they were written and how many runs left tabs; the run record (start times, failed starts). | Any site, user name or password without breaking an unlock method (Argon2id at 64 MiB, t = 3 per password guess; a 140-bit recovery code; the security key and a touch; this machine's TPM, its PIN and its lockout). With hints on, a site's hints need its origin and one Argon2id run (32 MiB, t = 6) per guess: a dictionary attack over popular sites is slowed, not stopped. The tags file names no site: each guessed site costs the same run, and a password never comes out of a tag, only a candidate list. |
| Resident, keyring locked | As above, plus keystrokes and the screen (X11): a typed password or TPM PIN. It can write the profile: replace the inbox public key (then it can read logins saved while locked until the next unlock, which detects the replacement and says so), queue logins of its own for the next unlock (merged without replacing a saved password and listed for review), plant hint files for origins it guesses (choosing one fills nothing unless the store has that login for that site), and replace or delete the tags file to cause or hide a "may be" warning about a password typed while locked. It can replace the session key while the browser is not running (then it can read the tabs saved until the next unlock, which detects the replacement and says so), plant a sealed session that is offered at the next start, and forge the run record to force safe mode. | Anything from the browser without the user's method: no command or page opens a keyring. A security key needs a touch it cannot make. It cannot turn hints on (the option is sealed). |
| Resident, keyring unlocked | It can drive the browser's UI like a user (synthetic X11 input), read what is filled into a page whose renderer it controls, and read a revealed or copied password from the UI page or the clipboard. Revealing and copying need a fresh method check; auto-lock bounds the time a keyring stays open. | The master secret (locked pages, left out of core dumps; the process is non-dumpable). |
| Hostile web page | Logins saved for its own origin, only after the user picks one in the browser's dropdown on that page. | Other origins' logins, which sites have logins, a fill on load, a fill in a cross-origin frame. A user-name hint's login is filled only if the store has it for the field's origin. |
| Root or administrator | Everything. | Out of scope. |

## Importing from other browsers

The importer (ADR 0046) decrypts another browser's saved passwords and cookies of the
same user. Against the adversaries above it adds no capability: an infostealer running
as the user can read those profiles with public tools whether or not this browser
exists. What it must not do is make theft easier or leave more behind:

- It runs only from the settings, after the user reviewed which files of which profile
  it reads; no switch, page, plugin or first-run step starts it. An infostealer that
  drives the UI like a user (resident, synthetic input) could start an import, which
  gives it nothing it could not read from the source profile itself.
- It writes no decrypted copy anywhere: databases are opened in memory, passwords are
  sealed into the vault on arrival. Imported tabs become ordinary tabs: since sealed
  session restore (ADR 0048) they are kept between runs only in the sealed session,
  like every other tab.
- It offers to remove the imported passwords and cookies from the source profile,
  where they stay readable to any program of the user (Chromium without a keyring uses
  a fixed, public key). The removal wipes the database pages (`secure_delete`, vacuum)
  but cannot reach copies outside the profile: backups, snapshots, sync servers, or
  blocks the file system or an SSD keeps. Sync can also bring removed passwords and
  cookies back; the offer says so, specifically when the source's settings show sync
  turned on or an account signed in (`import::sync`). Removing cookies empties the
  source profile's whole cookie table (removing only the imported ones would leave a
  stealable copy of the rest), which the offer says before the user confirms.

## Files the browser hands out

Some features give a renderer read access to files on disk, which Chromium otherwise
gives only for a file the user picked in a chooser or dropped:

- Dragging a finished download out of the downloads sheet (`shell/download_drag.rs`):
  the UI page's renderer is given read access to the finished downloads of the session
  (through `DOM.setFileInputFiles` on the browser's own DevTools channel to that page),
  so that a drag it starts may carry them. Only files the browser lists as finished
  downloads are given, never a path the page names. That renderer runs only the
  browser's own pages (the UI page, its top bar and its surface; web content never
  shares it), and the files are already readable by any program of the user. A
  compromised UI renderer could read them; it can already drive the browser.
- The upload menu (`shell/upload_menu.rs`, `navigation/uploads.rs`, ADR 0061), shown by
  default when a tab asks to open files, answers the page's chooser with a file the
  browser picked for the user, as the system's chooser would:
  - *A recent download*, by one click on its row. Only finished downloads of the tab's
    own session are listed (a private session's to its own tabs only, and no download
    of an unknown session at all), only types the page's `accept` list names, and only
    files that still exist; the page never sees the list, only the file the user
    picked. A page that opens the chooser where the user is about to click (on
    `mousedown`, or for a double click) could land that click on a row: a choice counts
    only once the menu has been on screen for 350 ms, and the menu hangs off the
    element, never over it.
  - *A file fetched from a link the user typed*. The page gets what the link returns,
    so the request is the browser's own, not the page's: a request context of its own
    with no cookies, HTTP authentication, cache or referrer (`fetch::stream`), `https`
    only, no user name or password in the address, every redirect checked again and at
    most five, and no host on this computer or the local network (loopback, private,
    link-local and other non-public IP addresses, `localhost`, single-label names and
    `.local`, `.lan`, `.internal`, `.home.arpa`), at the start or after a redirect.
    Residual risk: a public host name that resolves to a private address (DNS
    rebinding, split-horizon DNS) is not caught, since Chromium resolves it; a user
    who types such a link hands the page what that host serves to them. At most
    100 MB, refused as soon as the server announces more or sends more; a type the
    page does not accept is refused. The file is written on a worker thread into a
    directory of its own, readable by the user alone: under the profile
    (`uploads/`), or for a private tab under `$XDG_RUNTIME_DIR` (memory, gone at
    logout), never on disk. It is removed when the tab's browser closes, and an
    earlier run's leftovers when the browser starts (a crash leaves them until then).
    The menu shows only the site a file comes from, and the browser logs nothing of
    the address.
  - *Where the menu hangs from* is asked of the page in an isolated world its scripts
    cannot see or change; the answer is only a place, clipped to the page's own tab,
    so a hostile page can at most put the menu elsewhere in its own area.
  - Every request is answered once: a file, the system's chooser, or a cancel when
    the menu closes, is taken over by another menu or card, or its tab is switched,
    navigated or closed.
  - *A file from the sync storage* ("From <storage>…", `shell/upload_remote.rs`,
    `syncing/remote.rs`): offered only while the sync keyring is unlocked; the
    connection, with its app password, is asked of the vault's thread for each listing
    and file on a thread of the browser's own, and never reaches the UI thread, the UI
    page or the page. The sync folder is refused in any letter case as a path and never
    listed; WebDAV listings keep only the collection's own children with names that
    contain no separator or control character; below a connected folder no symbolic
    link is followed (a link planted there cannot lead outside it). The file follows
    the link rules for size, type, private directories and removal, nothing is
    written to the storage, and nothing of the path or name is logged. Residual risk:
    whoever controls the storage chooses what a listed file contains, as for a link.
- Sync's open tabs (`syncing/tabs.rs`, ADR 0057): a device holding the sync key
  controls only its own open tabs record; a file that writes another device's is not
  applied, and a record is validated whole before anything of it is shown (counts,
  lengths, group and workspace indices, `http` and `https` addresses without
  credentials). The other devices' tabs are only listed; opening one is a user's
  click, in a new tab, as from a bookmark. Residual risk: a device holding the key can
  list pages it chooses under its own name, which the user may open.

## The AppImage's installer and updater

Source: `docs/adr/0058-appimage-installer-and-updater.md`. The asset is the installed
tree in `/opt/nyzuri-browser`, whose `chrome-sandbox` is setuid root, and the files
the updater writes outside it.

| Adversary | Gets | Does not get |
|---|---|---|
| Malware running as the user | It can start an install, an update, a mode change or an uninstall through `pkexec` (each asks for the administrator's password every time), replace the AppImage a user is about to install for the first time, and edit the browser's profile to hide the notices of the browser's own update check. | A tree other than a release the project signed: the updater reads no path, environment or configuration from the user, fetches the manifest itself and checks every file. A newer polkit authorization than the one asked for (`auth_admin`, never kept). |
| The release host or the network | It can withhold the manifest (the browser says so after 14 days), serve an older signed one only until it expires (at most 14 days, and never below a serial accepted before) and see the requests. | Any change to a release, or an older release installed over a newer one. |
| Someone holding the online release key | Any release, until the root key's next delegation revokes it (its serial rises). | Releases after that delegation, or a delegation of its own. |

Not covered here: the first install, which runs the downloaded file's own updater as
root once the administrator authorizes it, so it is only as trustworthy as the
download (ADR 0056); and the gap ADR 0056 records, a modified browser started by
malware running as the user.

## Sync

Sources: `docs/adr/0057-sync-on-the-users-own-storage.md`, `docs/sync.md`. The assets
are the synced records (bookmarks, settings, themes, shortcuts), the sync key (the
master secret of the sync keyring), each device's signing key, and the WebDAV user name
and app password. The storage (a folder another program carries, or a WebDAV server) is
untrusted.

| Adversary | Gets | Does not get |
|---|---|---|
| The storage provider, or anyone who can read and write the storage | The number of files, their padded sizes (1 KiB doubling to 16 MiB) and when they are written, so when and roughly how much synced data changes; the storage copy of the sync keyring, which opens with the recovery code only (offline guessing at Argon2id's cost against 140 random bits). It can withhold files (a device waits for a missing one and says so), and delete everything (devices report the group gone). A WebDAV server also sees the user name and the app password it issued. | Any record, device name or which device wrote which file; a change to, or rollback of, a device's files without it being reported and not applied; a replayed or reordered file applied out of order (replays are ignored without a report) (`docs/security/claims.md`, "Sync"). Through a synced folder, a file outside it written or read through a symbolic link it planted. |
| Copies the profile and leaves | The sync keyring file (as for every keyring) and the sealed `sync/` files: their sizes and times. | The signing key, the connection and its app password, the merged records: all sealed under the sync keyring. |
| Resident, sync keyring locked | As for other keyrings; it can also change the connection's files in the profile, which then fail to open, so sync stops and says so. | Any synced record or credential; nothing is read or written while locked. |
| Resident, sync keyring unlocked | Everything synced, and the power to write changes in this device's name that every device applies, as it can drive the browser's settings directly. A device that keeps its keyring unlocked and is then lost keeps reading new changes: the sync key cannot be rotated yet, so the remedy is to delete the synced data and start a new group with a new code. | The sync key in its memory (non-dumpable process). |

## Links from other programs

Source: `docs/adr/0063-links-from-other-programs.md`. A second start of the browser on
the profile in use hands its command line to the running browser, and a first start
names its addresses on its own command line; any program running as the user can make
either, as often as it likes.

| Adversary | Gets | Does not get |
|---|---|---|
| A program that can start the browser (resident infostealer, or any program of the user) | With "Ask before opening" (the default): up to the user's number of questions a minute (10 by default, at most 10 waiting), each naming a site; a page opened only if the user chooses Open. With "Open": up to that many tabs a minute, in the default session, activated, marked "Opened by another program" and kept in the collapsed group "From other apps". On Linux, a question about a local `.html` or `.htm` page outside the profile, whatever the setting (except "Refuse"), naming its whole path: a page it may have written a moment before opens if the user chooses Open. The window brought forward. Its question shown in front of the tray, ahead of the browser's messages about its own protection, which wait behind it ("1 more") until the questions are answered: by asking up to 10 times a minute it can keep those messages out of sight for as long as the user leaves the questions unanswered (accepted: a question the user is waiting for would otherwise always be hidden by this build's standing protection message). | Any change to the running browser's switches, profile, sessions or windows; a non-web page (`javascript:`, `data:`, internal pages, view-source), a local file that is not an HTML page, a page inside the profile (also through a symbolic link) or a local page opened without a question; an address with a user name or password; a container's or private session's cookies; a tab that looks like one the user opened; more tabs or questions than the rate allows (`docs/security/claims.md`, "Links from other programs"). |
| A program that can write the profile | The setting itself, like any profile setting: it can switch it to "Open" or raise the rate to 60 a minute. | Past the rate's ceiling, or unmarked tabs. |

On Windows the browser registers no URL association yet: links reach it only from a
command line that a program builds itself. When an installer registers it as a
browser (`StartMenuInternet`, `URLAssociations`, a ProgID's `shell\open\command`), the
command must end the switches before the link, as the Linux desktop file does
(`Exec=… -- %u`): `"…\browser.exe" -- "%1"`. Without the `--`, a link that starts with
`-` (or, on Windows, `/`, which Chromium's command line also reads as a switch prefix)
would reach Chromium as a switch, past what the startup guard refuses. `"%1"` alone
does not keep a link that holds a `"` in one argument; with `--` any extra pieces are
further links, each asked about. Chrome registers `"…\chrome.exe" --single-argument
%1` instead (`base::CommandLine::GetCommandLineStringForShell`), which takes the rest of
the command line as one argument; whether the browser should do the same is open, and
neither form was tried on Windows (UNVERIFIED).

## Pages that open tabs

Source: `docs/adr/0081-pop-ups-made-by-chromium-and-adopted-as-tabs.md`. A request the
browser starts itself carries the target site's SameSite=Strict cookies and
`Sec-Fetch-Site: none`, which sites use to tell the user's own navigation from another
site's. A page's `target=_blank` links, `window.open` and forms posted to a new tab are
therefore made by Chromium, as the page's requests, and their views adopted as tabs;
a page can open only web pages and blank tabs. Still opened by the browser, and so
still with Strict cookies: links opened with Ctrl or the middle button (CEF can only
cancel them or load them in the same tab), a pop-up window's own pop-ups and links,
and a blocked pop-up the user opens from its notice. In each case the user's click on
the page, or on the notice, comes first.

## Links to other programs

Sources: `docs/adr/0080-links-to-other-programs-policy-per-scheme.md`,
`crates/app/src/navigation/external.rs`. A page can ask the desktop to run the handler
of a scheme the browser does not load itself (`mailto:`, `zoommtg:`). Every such link is
asked about, after a click on the page, naming the origin of the frame that asked; a
frame of another origin is refused without a question. Schemes whose handlers have run
code or fetched remote documents from a link are refused by default, each with its
reason, and a one-character scheme (a Windows drive letter, which `ShellExecuteW` would
run as a file) is always refused. The user can move any scheme between "ask" and
"refuse"; the choice is kept in `settings.json`, which any program of the user can
write. That is accepted because the file can only turn a refusal into a question,
never into a link opened without one, and a program that writes it already runs with
the user's rights. On Windows the scheme's registry key must also hold a `URL Protocol`
value, as Chromium requires, so that a file type is never run as a link handler
(UNVERIFIED: not run on Windows). The list is a judgement: a newly abused scheme is asked
about until it is added.

## File choosers

Source: `docs/adr/0064-file-chooser-helper-process.md`. The browser process is
non-dumpable, which the desktop portal refuses as a caller, so each file chooser request
is asked by a helper process of the browser's executable that is dumpable on purpose,
for as long as its chooser is open. It holds the chooser's request (the dialog title
and accepted types a page asked for) and the portal's answer, never a secret or a path
of the profile, and inherits no descriptor but its standard streams.

| Adversary | Gets | Does not get |
|---|---|---|
| Resident as the user, while a chooser is open | Through `ptrace` or `/proc/<pid>/mem` on the helper: the request, and the power to make the helper report files the user did not choose, so that the page receives them. It could read those files itself and can drive the browser's interface anyway (above). | The browser process's memory. A path the browser's checks refuse (not `file://`, `.` or `..` segments, an encoded `/`, NUL, not UTF-8, several files where one was asked for), an unchecked message or a message over 4 MiB (`docs/security/claims.md`, "File choosers"). |

## Plugins and protected containers

Source: `docs/adr/0065-protected-containers-and-plugins.md`. A plugin the user installed
can keep whatever it learns, in its storage or at the hosts it was granted, and it
outlives a container's lock. Protected containers therefore do not exist for plugins,
except the ones the user allowed, one by one, for a plugin granted `containers.protected`.

| Adversary | Gets | Does not get |
|---|---|---|
| A hostile or compromised plugin, whatever it was granted (`tabs.private`, `downloads.read` and every tab grade included) but `containers.protected` | What it gets elsewhere: ordinary tabs within its grants, and private tabs only with `tabs.private`. | Anything about a protected container's tabs or files at any protection level: no event names them, not even by id, so their number and timing are not visible either; requests naming them get 404 and lists leave them out, the download list included; its menu entries, shortcuts, address-bar keyword, filter lists, request rules, style sheets and content scripts do not act there (`docs/security/claims.md`, "Plugin host" and "Plugins and downloads"). A tab, group or download the browser did not record, or a container it does not know, counts as hidden. |
| A hostile or compromised plugin granted `containers.protected` (always with hold-to-confirm) | In each protected container the user allowed for it, what it gets in ordinary tabs within its other grants, which it can keep after the container locks (the sheet says so). | The protected containers the user did not allow for it, as above; the address-bar keyword and `tab_open` in allowed ones. Once the user turns a container off, revokes the grant or deletes the container: events already queued about it, requests from the next one, lists and rules from the next request, scripts and styles from the next document; revoking forgets every allowed container (`docs/security/claims.md`, "Plugin host"). Code already running in a document keeps running until the document goes. |
| Resident as the user, able to write the profile | Can add a container to an installed plugin's record. It takes effect only for a plugin holding `containers.protected`, a Critical grant, so that plugin does not start before the Passwords keyring is unlocked and the plugin-set seal is checked, and never on a profile without a Passwords keyring (ADR 0084). Can narrow a record (remove grants or containers, turn a plugin or an event kind off) or revoke a sensitive grant without being noticed: the browser accepts such changes without the keyring, because it makes them itself while the keyring is locked (`docs/adr/0067-plugin-changes-while-the-keyring-is-locked.md`). | Nothing more once the seal is checked: a record that adds anything to the one last sealed disables the plugin; the unsealed copy of the sealed records counts only when the seal's digest proves it, and a tombstone of revoked grants can only take grants away. |

## Search: the skin and the sources card

Source: `docs/adr/0070-search-skin-and-sources.md`. With the Search engine (not the
default), the browser adds a stylesheet and a script to DuckDuckGo's HTML results pages
(`html.duckduckgo.com/html/`) in an isolated world, through a DevTools session of its
own, and sends each address-bar search's query to five more hosts for its sources card
(`docs/privacy.md`, Defaults, exception 7). The card is a popup of the UI page, so its
document is the UI page's, with the same bridge.

| Adversary | Gets | Does not get |
|---|---|---|
| DuckDuckGo, or a page served at `html.duckduckgo.com` (also a network attacker who could break its TLS) | Whatever DuckDuckGo gets from any browser for the search (address, query, headers). Its markup decides what the skin draws: it can make the skin give up (the page keeps its own look) or style its own content with the skin's rules. Through the skin's binding it can at most send the "painted" signal early or not at all, which hides the veil early or after its 6 s deadline. | The skin's world, its functions and the binding's name (random per session, defined only in that world), nothing the browser holds, and anything from the sources card, which is drawn outside the page. No main-world script is added. |
| One of the card's sources (`<language>.wikipedia.org`, `www.wikidata.org`, `api.stackexchange.com`, `api.github.com`, `hn.algolia.com`), or whoever answers in its name | The query of each address-bar search with Search, the IP address, the tabs' User-Agent, `Accept-Language`, the locale's language (Wikipedia, Wikidata) and `Sec-GPC` per the user's choice; never a cookie, a referrer, the DuckDuckGo results or other sources' answers. Its answer, at most 256 KB, decides the card's items for it: up to three titles, texts and links. | Code or markup in the UI page: items are plain text, without control, bidirectional or invisible characters, and links only `http(s)` without credentials, opened through the browser's commands as if typed; identifiers are checked before they are put in a link. A redirect is not followed; an answer over the limit or not the expected JSON shows as "Not available". A query from a private tab, a request before the search, a retry (`docs/security/claims.md`, "Search"). |
| Resident as the user | What it gets anyway: it can watch the screen and the network. | Nothing new: the card keeps no state on disk and the skin's world exists only while the tab shows the results. |

The card's answers are read on CEF's UI thread, as search suggestions are: the readers
are pure Rust without `unsafe` (`metasearch::card`), bounded by the 256 KB cap.

## Chromium components and the Widevine CDM

Source: `docs/adr/0078-optional-chromium-components-and-the-widevine-check.md`.

On Linux, Chromium's zygotes load the Widevine CDM before their sandbox starts, from the
directory the profile's hint file `WidevineCdm/latest-component-updated-widevine-cdm`
names, without checking the library. A program that can write the profile (an infostealer
resident as the user) could therefore have its own library run in the zygotes and every
renderer forked from them, whatever the user chose, and outlast its own removal.

| Adversary | Gets | Does not get |
|---|---|---|
| Resident as the user, patched libcef | With Widevine off: nothing; libcef ignores the hint and every CDM directory. With Widevine on: another Widevine library Google signed, such as an older version (rollback is not detected). | Its own library in any of the browser's processes: libcef loads only bytes whose tree hash both Google keys signed, from a sealed copy of the bytes it checked, and only in the browser process's registration, the generic zygote and a CDM process. |
| Resident as the user, stock libcef | Its library loaded if it writes the hint after the browser's check, which runs once, before CEF starts (a race it can win by watching the profile). | A hint left from before the start: the browser moves it aside unless Widevine is on and the library is Google's, and says so in the window when the library was not Google's. |
| On the network path | Which components the browser asks for, from the update check's timing and sizes. | The component list or the files in clear: with the patch, update checks and downloads go over HTTPS only; without it no component is fetched once one is chosen. |
| A program that starts the browser on the real profile | Nothing new: `--allowed-components`, `--allow-widevine-cdm` and `--component-updater` are refused there by the startup guard. | |

## Profile files another program of the user can change

Every program running as the user can write the profile ("Infostealer resident as the
user"). Sealed files (saved logins and what goes with them, protected containers' state
and site data, the plugin-set seal and sealed grants, the sync files, the saved session)
fail to open when changed, and signed or hash-pinned ones (plugin packages, scriptlet
code, the release manifest) are refused; the rows above cover what replacing or deleting
them gains. The plain files below are only checked for shape when read, with the parsers
`backup/inventory.rs` names, so a well-formed change is used as if the user had made it.
Per-site shield exceptions are not among them: they are kept in memory for the session.

| File | What a change gains | Why it is not sealed |
|---|---|---|
| `site-permissions.json` | A remembered "Allow" for an origin of its choice, used without a prompt in the default session and plain containers: camera, microphone, notifications, clipboard, several downloads, pop-ups. Screen and system audio capture and location are never remembered, so they cannot be granted this way. | The program can open the camera and microphone itself; what it gains is a page of its choice using them through the browser. Sealing the file under the Passwords keyring would leave every remembered answer unused until the first unlock of each run, which changes how permissions work for every user; not done. |
| `settings.json` | Protections turned off: ad blocking, threat lists (the phishing list is on by default), scam checks, privacy defaults (Global Privacy Control, Do Not Track, third-party cookies, WebRTC), the update check, the Chromium options the user chose. Data sent elsewhere: a search engine of its own (an HTTPS template) gets every address-bar search, remote suggestions get what is typed, downloads go to another folder of its choice outside the system's own (`navigation::downloads`). Scriptlets turned on: the reviewed code is downloaded and the lists' ordinary scriptlets run (trusted ones only from lists downloaded in the run, below). "Links from other programs": see that section. Whether a protected container can be turned into a plain one through this file without notice was not examined. | Read at start, before any keyring is unlocked, and it holds what the browser needs to start. |
| `filter-lists/*.txt` | Rules of its choice in the enabled lists: exceptions, elements hidden or shown, ordinary scriptlets (reviewed code, its arguments) in the sites it names, a threat list replaced by one that passes the shape check. Not trusted scriptlets: those need a copy of uBlock Origin's lists downloaded over HTTPS in this run (ADR 0083). No compiled engine is read from the profile. | The lists come from third parties and change daily: nothing signs them. The hash kept in memory needs no key. |
| `plugins/installed.json`, packages | A whole plugin it wrote and signed with a key of its own. With a grant of the Critical or Sensitive grade (scripts in pages, `page.scripts.main`, live address-bar input, private tabs, protected containers, page snapshots, clipboard reading) it does not start before the first unlock of the Passwords keyring in the session compares the plugin-set seal, which then turns it off; without a Passwords keyring it never starts, and the first seal made after one is set up turns it off ([ADR 0084](../adr/0084-critical-plugins-wait-for-the-plugin-set-seal.md)). With grants up to the High grade only (tab addresses and titles, history, downloads, `net:` hosts, request rules and styles on the sites it names) it runs until that unlock, and for good on a profile without a keyring, whose plugins page says changes cannot be detected (`docs/plugins/packages.md`, section 9). Grants and containers added to a record: see "Plugins and protected containers". | Sealed already; checking the seal needs the keyring, which is locked at start. Holding every plugin back until an unlock would change how plugins work for every user; only plugins holding a Critical or Sensitive grant wait. |
| `plugins/marketplaces.json` | A marketplace with a key of its choice; installing from it still goes through the install card. | As for any setting. |
| `plugins/<id>/config.json`, `store.json` | That plugin's settings and kept state, within its grants. | The plugin's own data. |
| `landing-notes.json`, the new tab page's images | Text and images on the new tab page. | Content only. |
| `updates/state.json`, `run-state.json` | See "The AppImage's installer and updater" and "What each adversary gets". | |
| `profile-generation` | The browser refuses the profile (a higher number), or an older build opens it. | Read before anything else. |
| `backups/snapshots/`, `backups/import/` | A state file replaced at the next start, after the same check as an import (a planted stage too, also one marked as resumed): no more than writing that file. | |
| Chromium's files (`profile/`, `container-N/`) | Cookies and site data of plain contexts. Content-setting exceptions in `Preferences` are replaced from `site-permissions.json` before a context's first page; its other keys (a proxy, for one) were not examined. | Chromium's formats. |

Of these, only `site-permissions.json` gives device access, and apart from plugins
(above, and only after an unlock) only scriptlet rules in the lists give execution in pages; trusted scriptlets, which can rewrite forms and
responses, are no longer reachable through the profile.
## Programs that start the browser

Source: `docs/adr/0082-startup-guard-allowlist.md`. A program of the user (a resident
infostealer, or anything the user runs) can start the browser on the real profile with
a command line and an environment of its choice.

| Adversary | Gets | Does not get |
|---|---|---|
| A program that can start the browser on the real profile | Links (asked about, ADR 0063), the switches on `guard::REAL_PROFILE_SWITCHES` (the profile, X11 or Wayland, safe mode, `--portable`, the tab governor's budget and discard rules), and an environment whose loader variables are only warned about (when they name a path the user could change; root-owned paths and library names are not reported). A throwaway profile with any switch but the sandbox's: it holds none of the user's data. | Any other switch: a debugging channel, code loading, a weaker sandbox, TLS key logging (`--ssl-key-log-file` or `SSLKEYLOGFILE`, refused on every profile unless a debug build runs on a throwaway one), logs with URLs, field trials, or `--password-store=basic`; the browser does not start (`docs/security/claims.md`, "Startup and the profile directory"). |

## Cookies of the default session

Chromium encrypts the cookie values of the default session (`Default/Cookies` below the
profile's root) and of plain containers and protected containers at the "Passwords"
level (their own directories) with one key for the whole browser. It keeps that key in
the desktop's keyring: the Secret Service, or KWallet on KDE. Observed with CEF 158 on a
throwaway profile (a local page set a persistent cookie; `sqlite3` on `Default/Cookies`):
values tagged `v11` (the keyring's key) with a Secret Service on the session bus, under
Hyprland and with no desktop named; `v10` (a fixed key, the same for every Chromium)
without a session bus, also with `--password-store=gnome-libsecret`. In both cases the
`value` column was empty. KDE sessions and the containers' cookie files were not
observed. The browser does not choose the store itself: Chromium's own choice already
uses the keyring wherever one runs, and `--password-store` is refused on the real
profile, so a program cannot ask for the fixed key (ADR 0082). When the service
Chromium will use is not on the session bus, the browser starts and says so on standard
error and, on the real profile, in the window (`security::cookie_key`). A bus that does
not answer within half a second is not waited for: the browser starts and says on
standard error only that the keyring could not be checked.

| Adversary | Gets | Does not get |
|---|---|---|
| Copies the profile and leaves | With a keyring: the cookie names, sites and times, and values it cannot decrypt without the keyring's secret, which is not in the profile (with GNOME Keyring or KWallet its own files hold it, sealed by the login password). Without a keyring: every cookie value of the default session and of the containers that keep cookies on disk; the browser had warned. | Protected containers' cookies at the Cookies or Everything levels: kept in memory and sealed by the browser (ADR 0025). |
| Resident as the user, keyring unlocked | Every cookie: any program of the user can ask the Secret Service or KWallet for the key, as the browser's own importer does for other browsers. The keyring protects against copies and other users, not against this. | Protected containers' cookies at the Cookies or Everything levels while their keyring is locked. |
## Other users of the machine

Chromium writes the default session's cookies, history and site data below the profile's
root with the process's umask (0755 directories with the common umask 022). The browser
makes the root and the cache directory below it private to the user (0700) at every
start, before Chromium writes anything, and refuses to start when it cannot
(`docs/security/claims.md`, "Startup and the profile directory").

| Adversary | Gets | Does not get |
|---|---|---|
| Another, unprivileged user of the machine | Whether the profile exists (the parent directory's listing). | Any file below the profile's root: a directory without group and other bits cannot be entered by them, whatever the modes of the files inside. Files that were already open to others before the browser started were readable until then. |
| Root or administrator | Everything. | Out of scope. |

## Not covered

- Harmful code in a reviewed uBlock Origin release. With scriptlets on (off by default,
  ADR 0054), that code runs in the main world of every site uBlock Origin's lists name,
  with the page's privileges. The hashes guarantee only that the code is the release
  that was reviewed; the manual review before a release is pinned or signed is the
  defence.
- A session compromised before a password was saved (it sees it typed).
- A plugin planted in the profile with grants up to the High grade (tab addresses and
  titles, history, downloads, `net:` hosts, request rules and styles on the sites it
  names) runs from start until the first unlock of the Passwords keyring in the
  session, and for good on a profile without a keyring. Plugins holding a Critical or
  Sensitive grant wait for that unlock (ADR 0084). Rolling `installed.json` and the
  seal back together to an older authentic pair is not detected.
- A Widevine hint written by malware resident as the user after the browser's check,
  on a stock libcef (see "Chromium components and the Widevine CDM"): the check there is
  a tripwire, not a defence. Use the patched libcef.
- A plugin host in the moment between its start and its sandbox. `execve` makes the host
  dumpable again (it needs that to write its user namespace's ID maps), and it makes
  itself non-dumpable only partway through sealing its sandbox. In that window another
  process of the user may attach to it with `ptrace` where Yama
  allows that (`ptrace_scope` 0, or no Yama; the browser warns then), or open its
  `/proc/<pid>/mem`, and take over its socket to the browser, with the grants of the
  plugins it will run. The browser sends a host nothing but its limits before the host's
  `ready`, which comes after the seal, and kills a host that is still traced then
  (`TracerPid`). Not seen: a tracer that changed the host and let go before `ready`,
  and a `/proc/<pid>/mem` descriptor opened in the window, which stays usable after the
  host becomes non-dumpable. Such malware runs as the user already and can start a
  modified browser (next item); accepted.
- A modified browser started by malware resident as the user. Root-owned installed files
  (ADR 0056) keep the installation intact, but such malware can start its own copy, or
  the installed binary with code injected through `LD_PRELOAD`, `LD_LIBRARY_PATH`, a
  `.desktop` file or a `PATH` entry of its own, against the user's profile, and read
  what a keyring yields once the user unlocks it there. The browser warns when
  `LD_PRELOAD` or `LD_AUDIT` is set, when a loader variable of GTK, GIO, libglvnd or
  Vulkan names a path a program of the user could change (ADR 0082), and, on the real
  profile, when `LD_LIBRARY_PATH`
  names a directory the user could change (or the current directory), on standard
  error and, on the real profile, in the window; a refusal would only be a tripwire,
  since that code has run before `main`, and malware that avoids these variables
  (its own copy, a `.desktop` file) is not seen at all.
- Copies of keyring files taken before a method was removed (ADR 0008), and rollback of
  keyring or store files to older authentic versions (undetected). An exported backup
  (ADR 0049) is such a copy: its keyrings open with the methods they had when it was
  exported, and an import is a rollback the user asked for. The backup file itself
  is sealed under a keyring of its own (a recovery code or a passphrase of at least 12
  characters), so whoever copies it guesses offline at Argon2id's cost; local snapshots
  never hold keyrings or sealed files.
- A replaced inbox public key is detected only at the next unlock, not before logins are
  sealed to it in a new session. The same holds for the session key (ADR 0048), which
  seals every open tab, not an occasional login.
- Senders of logins saved while locked are not authenticated; the review list is the
  defence.
- Chromium's own files hold the sites visited (cache, cookies); hiding the origin in
  the queue, the hints and the tags protects only what the password features add.
- The tags file is read before the warning it drives: its contents are untrusted (a
  planted file is checked whole, and at most causes or hides a warning that says "may
  be"), and the check while locked is only as good as the file an attacker left.
