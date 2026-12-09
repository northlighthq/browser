# 0080. Links to other programs: a policy per scheme, defaults in code, overrides kept apart

Status: Proposed
Date: 2026-12-09

Security-sensitive: what a web page can make the desktop run. Needs review by both
maintainers before it is accepted or merged, and references
`docs/security/threat-model.md` ("Links to other programs").

## Context

A link whose scheme Chromium does not load itself (`mailto:`, `zoommtg:`, `magnet:`) is
cancelled before it starts and the tab asks whether to hand it to the desktop's handler
(`navigation::external`, `shell::external_links`): `xdg-open` on Linux, `ShellExecuteW`
with "open" on Windows. Until now every external scheme was asked about except six that
were refused outright (`ms-msdt`, `search-ms`, `search`, `ms-officecmd`, `vbscript`,
`shell`). Three weaknesses:

- **Drive letters are schemes.** `c:/Users/Public/Downloads/evil.exe` parses as scheme
  `c`. The question named the address, and after one "Open" `ShellExecuteW` would run the
  file, which the page can have downloaded first under a name it can predict.
- **The refused list was short.** Schemes whose handlers have opened remote documents or
  run code from a link were asked about like `mailto:`: Office's `ms-word:`,
  `ms-excel:`, `ms-powerpoint:` (`ofe|u|https://…` opens a remote document),
  `ms-appinstaller:` (installs a package from the web; Microsoft turned the handler off by
  default in December 2023 after it was used to deliver malware), `microsoft-edge:`
  (opens the address in another browser, outside this one's protections), `hcp:` (Help
  Center, CVE-2010-1885), `ms-its:`, `mk:` and `its:` (compiled HTML help, which runs
  script with local rights), `jnlp:` (Java Web Start downloads and runs code), `ldap:`,
  `ms-cxh:`, `ms-settings:`; on Linux, network file systems that `xdg-open` hands to a
  file manager, which mounts the share the page names (`smb:`, `sftp:`, `nfs:`).
- **Windows trusts the registry key, not the scheme.** `ShellExecuteW` treats any
  `HKEY_CLASSES_ROOT` key as a handler, file types (ProgIDs such as `exefile`) included.
  Windows treats a scheme as an Internet scheme only if its key has a `URL Protocol`
  value. Chromium checks exactly that before it names an application for a scheme
  (`IsValidCustomScheme` in `chrome/browser/shell_integration_win.cc`); its
  `OpenExternal` (`chrome/browser/platform_util_win.cc`) itself only quotes the address.

The maintainers want links to other programs to keep working by default (`zoommtg:`,
`magnet:`), each still asked about; a default per scheme written in code; the user able
to change any scheme between "ask" and "refuse", in Settings › Chromium and in the
Advanced section; and only the user's changes kept, so that a default changed in a later
release reaches everyone who did not touch that scheme.

Two places could hold the policy: entries of the Chromium catalog (`system::flags`, ADR
0045), or a setting of its own shown on both pages.

## Decision

The policy is a setting of its own, `external_schemes` in `settings.json`, kept by
`navigation::external`, and shown in two places: a page "Links to other programs" in the
Advanced section, and a section of the same name on Settings › Chromium. Both draw the
same items from the same state; Settings › Chromium is itself a page of Advanced, so the
user meets the policy beside the engine's options and on a page of its own.

- **Defaults in code.** `external::REFUSED` lists the schemes refused by default, each
  with its reason, the one the settings show. Every other external scheme is asked
  about. The list is the same on every platform: a scheme no program handles is refused
  harmlessly. `steam:` is refused by default: `steam://run/<app>//<arguments>` hands the
  page's arguments to a game, which has run code from a link (ReVuln, "Steam Browser
  Protocol Insecurity", 2012); people who use it can switch it to "ask".
- **Only differences are kept.** `external_schemes` maps a scheme to `ask` or `refuse`.
  Setting a scheme to its default removes its entry, in the browser, not only in the
  page. Entries are not removed when they are read: a choice equal to today's default
  stays the user's choice if a later default changes.
- **Overrides are checked when read.** An entry whose value is not `ask` or `refuse` is
  dropped alone, with a warning; a value of another JSON type makes the file invalid,
  like every other typed field. A name that is not a lowercase external scheme (an
  internal scheme such as `http`, a one-character scheme, text that is no scheme) is
  dropped alone, with a warning.
- **Always refused:** a one-character scheme (a drive letter), whatever the setting, as
  are addresses over 2048 characters and addresses holding spaces or control
  characters.
- **Windows:** before `ShellExecuteW`, `HKEY_CLASSES_ROOT\<scheme>` must exist and hold
  a `URL Protocol` value; otherwise nothing runs and the tab says why. This was written
  against the Windows documentation and Chromium's source and passes the cross-build;
  it was not run on Windows (UNVERIFIED).

Why not the catalog: both of the catalog's controls reach Chromium (a feature at the next
start or a preference of each request context, with "applies at the next start" and
"pending" built around them); the scheme policy is the browser's own decision and never
reaches Chromium. The catalog is closed and its ids are fixed names of the build; the
schemes are an open set the user may add to. And `docs/chromium-flags.md` accepts the
catalog in a file any program of the user can write only because nothing in it weakens a
protection, which "ask" for a refused scheme does.

That last point is the project's rule that security settings are read only from
admin-owned locations. `settings.json` is accepted here because of what an override can
do: it moves a scheme between "refuse" and "ask", never to "open without asking"; an
asked link still needs the user's click on the page and "Open" on the question; a drive
letter is refused whatever the file says; and a program that can write the file already
runs as the user, with every power the handler would give it.

## Consequences

- A refused link says why, and the settings say what each refused scheme did; a user who
  needs one switches it to "ask" in either place.
- Changing a default in a later release reaches every user who left the scheme alone.
  One who set it to the then-default value keeps that choice.
- `settings.json` gained a field: the profile's format generation rises (ADR 0066).
- The list is judgement, not enumeration: a new abused scheme is asked about until it is
  added. Revisit if the list grows past what a person can read, or if a handler-side
  defence (Windows' own prompts) makes entries unnecessary.
