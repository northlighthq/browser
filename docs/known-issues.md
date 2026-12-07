# Known issues

Limitations that are already recorded elsewhere in the repository, gathered for testers
so that they are not reported again. Each entry links to where it is recorded; that
source is the authority and says more. Something missing from this list is not
necessarily fixed or absent: check the sources, and report it if in doubt.

The diagnostics report (Settings › Advanced › Diagnostics) shows several of the facts
the entries below depend on: the session type (X11 or Wayland) and which libcef patches
the build has.

## Profiles and versions

- **A build refuses a profile a newer build used.** Each profile records the format
  generation of the newest build that wrote it (`profile-generation` in the profile);
  a build of a lower generation prints why and exits without changing anything, and
  on the real profile it also shows a desktop notification. Start the newer build, or
  use another profile with `--user-data-dir`. Every new setting raises the
  generation, so going back to an earlier build is often refused
  (`docs/adr/0066-profile-format-generation.md`). Builds older than the one that
  introduced the stamp do not know it and behave as the next entry says.
- **Builds from before the format stamp damage a newer profile's settings.** `settings.json` is
  parsed strictly: a field the build does not know makes the whole file invalid
  (only an unknown value of a layout choice is dropped on its own; `settings::parse`).
  At start, the older build moves such a file to `backups/broken/` in the profile and
  restores the newest snapshot that it can read, with a notice
  (`backup::snapshots::restore_broken`, `docs/adr/0049-profile-backups.md`), so every setting changed since that snapshot is
  lost from the live file; the newer file is kept in `backups/broken/`. If no snapshot
  can be read, the file is left in place with a copy in `backups/broken/`, the browser
  prints a warning naming the file and the unknown field ("using the default interface
  settings") and runs with default settings, which replace the file the next time
  settings are saved. Such a build has no other downgrade protection: nothing warns
  before it starts on a newer profile.
  Verified for `settings.json` with an older build and by
  `profile_upgrade::a_settings_file_from_a_newer_build_is_set_aside_and_restored`;
  the other files the browser keeps were not checked against an older build.
- **Upgrades are tested from one older build only.** `crates/app/tests/fixtures/README.md`
  names the commit the upgrade fixture was written by and what it holds; profiles
  written by other builds are not tested.

## Wayland sessions

- **Screen sharing is refused.** Chromium would ask the desktop's ScreenCast portal
  from the browser process, which the portal is expected to refuse; the browser now
  refuses the request itself and says why in a notice. Whether the real portal refuses
  is UNVERIFIED (`docs/security/claims.md`, "File choosers";
  `docs/chromium-feature-gaps.md`, row 26). In an X11 session a page that is allowed to
  share gets the whole screen, with no choice of screen or window (same row).
- **A link from another program may not bring the window to the front.** The
  activation token of the start that hands the link over cannot be passed on through
  CEF (`docs/adr/0063-links-from-other-programs.md`, Consequences;
  `docs/security/claims.md`, "Links from other programs"). Untested on Wayland.

## Builds with a stock libcef

Packages are built with the project's patched libcef (`packaging/README.md`); a build
from source uses CEF's stock libcef unless `docs/libcef-builds.md` is followed. The
diagnostics report's "libcef patches" line says which patches are present. With a stock
libcef:

- **Pop-ups a page opens without a click are blocked silently**: no notice, no way to
  open them or to allow the site (`README.md`, "What works today";
  `docs/adr/0040-blocked-popup-notice.md`). The same holds for packages whose libcef
  has the first version of the pop-up patch (0.1.0-alpha.1): its call into the browser
  trapped in official builds and ended the browser, so the browser does not use it. The
  diagnostics report then says "blocked pop-up notice no".
- **A page that was in full screen and locked the keyboard keeps the browser's
  shortcuts**, Ctrl+Shift+L included, until it unlocks or the user leaves it; Esc still
  leaves full screen (`docs/adr/0047-page-fullscreen-takes-the-window.md` and
  `docs/adr/0052-libcef-refuses-keyboard-lock.md`, Consequences).
- **A discarded tab loses its history, scroll position and form contents** when it
  reloads, and a tab that started audio stays protected from discarding until it
  navigates (`README.md`, "What works today";
  `docs/adr/0037-patched-libcef-for-discarding-in-place.md`).

## Full screen

- That a page's full screen covers the screen on a real desktop, and that the desktop
  ending full screen gives the browser its regions back, is UNVERIFIED: the end-to-end
  test runs without a window manager
  (`docs/adr/0047-page-fullscreen-takes-the-window.md`, Consequences).
- A page in a pop-up window of its own does not take the window when it asks for full
  screen (same source).

## Missing Chromium features

`docs/chromium-feature-gaps.md` lists what desktop Chrome users expect and whether the
browser has it, as checked on 2026-12-04. Some of its rows are out of date: page full
screen (ADR 0047), printing to a PDF (ADR 0043) and importing from other browsers (ADR
0046) are in `CHANGELOG.md`; for those, the ADR and the changelog are current.

## Installing and updating

- Only pre-releases are published, on GitHub; there is no package repository or AUR
  entry yet (`README.md`, "Packaging";
  `docs/adr/0058-appimage-installer-and-updater.md`).

## What the browser does not claim

`docs/security/claims.md` marks as "Not claimed" what the browser does not protect
against. Among them, for testers:

- A protected container's downloaded files are ordinary, unencrypted files
  ("Download folders").
- Scriptlets are not shown to remove YouTube's video ads: there is no repeatable test
  ("Scriptlets").
- Certificate revocation is not checked with Chromium's CRLSet while component updates
  are off, which is the default, and the browser does not claim to be hard to
  fingerprint ("Privacy").
- A same-user infostealer can defeat a password-protected keyring with a keylogger or
  by reading the browser's memory ("Vault").
