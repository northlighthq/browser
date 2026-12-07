# Testers' guide

For people who try the browser's test builds and report what they find. The first is
`0.1.0-alpha.1`, published as a pre-release on the project's GitHub releases page
(`https://github.com/uqlock/browser/releases`).

## What alpha means

The browser is in early development. An alpha build has missing features and bugs, and
it can lose data: settings, open tabs, bookmarks, saved passwords, a whole profile.

- Keep using another browser for anything important: banking, work, accounts you cannot
  recover. Do not move your only copy of passwords or bookmarks into this one. Importing
  from another browser (Settings › Import & backups) leaves the other browser's data in
  place unless you choose to remove it; do not.
- Back up the profile before you rely on it, and again before each update:
  - Settings › Import & backups › Back up & restore, "Export", writes the whole profile
    state, keyrings and saved logins included (still sealed), into one file protected
    by a recovery code or a passphrase. Keep the file and the code or passphrase.
  - Or close the browser and copy its profile directory:
    `tar -C ~/.local/share -czf ~/browser-profile-$(date +%F).tar.gz nyzuri-browser`
    (an AppImage run without installing uses `nyzuri-browser-portable` instead; with
    `XDG_DATA_HOME` set, the profile is under it). The copy holds your cookies and
    sealed passwords: keep it private.
- A profile that a build from before the rename left in `northlight-browser` (or
  `northlight-browser-portable`) moves to the new name at the first start, which the
  browser prints; if both directories exist it uses `nyzuri-browser` and leaves the
  other as it is.
- Never start an older build on a profile a newer one used: it refuses the profile and
  exits (`docs/known-issues.md`, "Profiles and versions").

## Install

Each release has four files and a `SHA256SUMS` file. Check what you downloaded before
you install it:

```sh
sha256sum -c --ignore-missing SHA256SUMS
```

Every format installs the same files into `/opt/nyzuri-browser`, owned by root, with
a menu entry and the `nyzuri-browser` command. Only x86_64 Linux is built.

- **AppImage** (any distribution; the only format that updates itself):

  ```sh
  chmod +x nyzuri-browser-0.1.0-alpha.1-x86_64.AppImage
  ./nyzuri-browser-0.1.0-alpha.1-x86_64.AppImage
  ```

  On start it offers to install itself: choose how updates are installed (see
  "Updates" below) and give the administrator's password. "Run without installing"
  runs it from the file, with a profile of its own, where the system allows Chromium's
  sandbox without root. On Ubuntu 24.04 and later it does not: there the AppImage asks
  for the administrator's password and installs itself, in the silent update mode,
  before the browser starts; it never runs without its sandbox. An AppImage needs FUSE; if it does not start and
  mentions FUSE, install your distribution's `fuse3` package. To uninstall: Settings ›
  Privacy & security › Privacy, under the update check, "Uninstall".
- **Debian 13 and Ubuntu 24.04 or later** (not Debian 12):

  ```sh
  sudo apt install ./nyzuri-browser-0.1.0-alpha.1-x86_64.deb
  sudo apt remove nyzuri-browser      # to uninstall
  ```

- **Fedora** (current release):

  ```sh
  sudo dnf install ./nyzuri-browser-0.1.0-alpha.1-x86_64.rpm
  sudo dnf remove nyzuri-browser      # to uninstall
  ```

- **Arch Linux** and others: use the AppImage. The tarball
  (`nyzuri-browser-0.1.0-alpha.1-x86_64.tar.zst`) is the install tree for
  packagers; the AUR package is not published yet.

### Building from source

Developers can build and run the browser from the repository instead, as `README.md`
describes ("Requirements", "Build and run"). Such a build uses CEF's stock libcef,
which lacks the project's patches (`docs/known-issues.md`, "Builds with a stock
libcef"), and never updates. Start it on a throwaway profile, an empty directory that
it uses instead of your real profile, so that a bug can be reproduced from a known
state:

```sh
cargo run -p app -- --user-data-dir="$(mktemp -d)"
```

An installed copy takes the same switch: `nyzuri-browser --user-data-dir="$(mktemp
-d)"`.

## What to test first

The headline features, in about the order a new user meets them. `README.md`, "What
works today", says more about each.

1. **The first-run flow** on a new profile: saved passwords, import, theme and layout,
   tabs at start, what is blocked.
2. **Tabs**: many of them, for hours, on the sites you use. Selecting several, pinning,
   groups, dragging between windows, private tabs. Background tabs are frozen and
   discarded to save memory: come back to old tabs and say when one lost its state.
3. **Workspaces**: creating, switching, moving tabs between them, restoring them at the
   next start (after unlocking the keyring).
4. **The shield** in the address bar: blocked ads and trackers, allowing a site, sites
   that break with blocking on.
5. **Passwords and the vault**: saving and filling logins, locking and unlocking with a
   password, recovery code, security key or the TPM, and Settings › Passwords & keys.
6. **Containers**: separate sessions for the same site, protected containers, a
   workspace's default container.
7. **Plugins**: Settings › Plugins, installing one, what it asks for, its widgets.
8. **Search**: the address bar's suggestions, search engines and keywords, searching
   the open tabs (`Ctrl+Shift+A`), searching in Settings.
9. **Bookmarks and the new tab page**: `Ctrl+D`, the new tab page's shortcuts and
   search.
10. **Search**, DuckDuckGo's results in the browser's look with a card of other
    sources beside them (off by default): choose "Search" in Settings › Search &
    address bar › Search engine, then search from the address bar. Each search then
    also sends the query to the card's five sources (`docs/privacy.md`, "Defaults",
    exception 7); private tabs show no card. Choose another engine to turn it off.

Also: your own habits, on your desktop (X11 or Wayland, your compositor or window
manager), and what the "Unreleased" or latest section of `CHANGELOG.md` lists.

## Known issues

`docs/known-issues.md` lists what is already recorded; check it before reporting. In
this alpha in particular:

- Installing through the administrator's password (polkit) and the daily update task
  (a systemd timer) were tested in containers without polkit or systemd, never on a
  real desktop; Ubuntu's restriction of user namespaces was not reproduced either. A
  report of how they behave on your system helps.
- The `.deb` and `.rpm` come from no repository: your package manager does not update
  them (see "Updates").
- Location requests are denied, there is no printing to a printer (printing saves a
  PDF), and web push does not work (`README.md`, "Known gaps").

## Updates

- **What the browser checks.** Once a day (10 minutes or more after it starts) the
  browser fetches the project's signed list of releases from `updates.uqlock.com` with
  two plain requests that carry nothing about you, and tells you when a newer release
  exists, more firmly when it fixes a security problem in yours. Settings › Privacy &
  security › Privacy, "Check for updates", turns this off (`docs/privacy.md`).
- **AppImage installs** are updated by a root-owned updater, in the mode chosen at
  install, which Settings › Privacy & security › Privacy changes (with the
  administrator's password):
  - *Silent*: a daily system task downloads and installs new releases; restart the
    browser to use them ("Restart to update" in the notices).
  - *Download and ask*: the browser tells you, and "Update now" installs the release.
  - *Notify only*: the browser only tells you; "Update now" still works.

  The updater downloads the new AppImage from the project's GitHub release and installs
  it only if its size and SHA-256 match the signed list.
- **`.deb` and `.rpm`**: download the new package from the releases page and install it
  as above, over the old one.
- **An AppImage run without installing**: download the new AppImage.

Your profile is kept across updates; back it up first anyway (see "What alpha means").

## Report a problem

1. In the browser, open Settings › Advanced › Diagnostics and choose "Show report".
   Read it: it names this build and what the browser found on your system (kernel,
   distribution, session, sandbox, memory compression, which devices for saved
   passwords exist), and counts the plugins. It holds no page address, file path,
   account or key. Tick "Include plugin ids" only if the problem may involve a plugin.
2. Choose "Copy" and open an issue on `https://github.com/uqlock/browser/issues` with
   the form that fits:
   - **Bug report**: the report, how you installed the browser, the steps, what you
     expected and what happened instead.
   - **Crash**: what crashed and what you were doing, and the crash report that
     `coredumpctl info` shows (the form says how). Never attach a core dump: it holds
     your pages, cookies and possibly passwords. If the browser does not start, paste
     the `version` and `commit` lines of `/opt/nyzuri-browser/build-info.json`
     instead of the diagnostics report.
   - **Idea**: what you are trying to do and what the browser could do about it.
3. Say whether the problem also happens on a throwaway profile
   (`--user-data-dir="$(mktemp -d)"`).

Leave out anything private: addresses of pages you were signed in to, user names,
passwords, file paths that contain your name. Security issues are never reported in a
public issue: see `SECURITY.md`.
