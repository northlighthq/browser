<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/nyzuri-banner-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/brand/nyzuri-banner-light.svg">
    <img alt="Nyzuri" src="docs/brand/nyzuri-banner-dark.svg" width="420">
  </picture>
</p>

# Nyzuri Browser

Nyzuri Browser, by uqLock, is a minimal, Linux-first desktop web browser built on
Chromium through the [Chromium Embedded Framework](https://bitbucket.org/chromiumembedded/cef)
(CEF). It uses Chromium's engine for compatibility and its sandbox for security, and
none of Chrome's or Google's user interface.

**Status:** early development. Not ready for daily use.

To try it and report what you find, see `docs/testing-guide.md`; recorded limitations
are in `docs/known-issues.md`.

## Testers

Test builds are published as pre-releases on the project's GitHub releases page,
starting with `0.1.0-alpha.1`: an AppImage that installs and updates itself, a `.deb`
and an `.rpm` for x86_64 Linux. They can lose data, so keep another browser for
anything important. `docs/testing-guide.md` explains how to install each format and
back up the profile, what to test first, the known issues, how updates work in these
builds, and how to report a bug, a crash or an idea through the issue forms. Security
issues go privately to the maintainers as `SECURITY.md` describes.

## Goals

- Low memory use with many open tabs, reloading as few of them as possible when the user
  returns.
- Hardening against automated credential and cookie stealers.
- A small, keyboard-friendly interface of its own.

## What works today

- A single slim bar: back, forward, reload/stop, address bar and tabs.
- Tabs: open, close, switch, cycle; `target=_blank` links and popups without a size open
  as tabs, sized `window.open` popups (sign-in, payment) in a window of their own.
  Several tabs are selected with Ctrl+click and Shift+click, or picked up with Ctrl
  while dragging, and are then dragged, pinned, grouped, moved or closed together.
- Address bar: URLs, bare host names and search queries. `javascript:` and `data:` input
  is treated as a search; input with a user name and password (`user:pass@host`) is
  refused rather than searched or opened.
- "View page source" in a page's context menu opens its source in a new tab of the
  same session (a private tab's source is fetched privately).
- Search engines: six built in, plus your own (https URL with `%s`, optional keyword
  such as `w query`). Suggestions from the search engine are off unless turned on; see
  `docs/adr/0010-private-search-suggestions.md` for what they send.
- An error page for failed navigations (Reload tries the address again), and a page
  for tabs whose page crashed, with a Reload link.
- A tab governor that keeps memory and CPU low. Background tabs are frozen after 30 s
  (no CPU use, state kept). When the browser exceeds its memory budget
  (`--memory-budget-mb`, default 1024 MiB), the memory of background tabs is compressed
  into zram (Linux, zram swap only) and, if that is not enough, the least recently used
  tabs are discarded and reload when you return to them (with a libcef built with the
  browser's patch, ADR 0037, a discarded tab keeps its history, scroll position and form
  contents; with a stock libcef they are lost). Only tabs unused for 12 hours
  are discarded, and only while 100 or more tabs are open (`--discard-after-minutes`,
  `--discard-min-tabs`), unless the whole system runs out of memory (under 5 % of RAM
  available and under 10 % of swap free): then the least recently used tabs go first,
  whatever their age, so the kernel does not kill tabs instead. Tabs playing audio
  (with the patched libcef, until a minute after they went silent; with a stock libcef,
  any tab that started audio until it navigates), loading or holding typed input are
  protected, pinned tabs are never discarded, tabs of
  a site open in several tabs are frozen only while the site holds no Web Lock or
  IndexedDB database, and "Keep tab active" in a tab's menu (a bolt on its icon) keeps a
  tab from being frozen, compressed or discarded. A discarded tab's running service
  worker is stopped, so its process exits within seconds; it restarts when the site is
  used again.
- More than one window (`Ctrl+N`), each with its own sidebar, tabs and layout and one
  workspace of its own; workspaces, groups and containers are shared. Tabs move to
  another window from their menu or by dragging: out of the window into a new one, or
  onto another window's sidebar. They keep their pages
  (`docs/adr/0051-more-than-one-window.md`).
- Keyboard shortcuts: `Ctrl+T`, `Ctrl+N`, `Ctrl+Shift+N`, `Ctrl+W`, `Ctrl+L`,
  `Ctrl+Tab`, `Ctrl+Shift+Tab`, `Ctrl+R`/`F5`, `Ctrl+Shift+R`/`Shift+F5`/`Ctrl+F5`
  (reload without the cache), `Alt+Left`, `Alt+Right`, `Ctrl+Shift+A` (search the
  open tabs of every workspace), `F11` (full screen), `Ctrl+S`
  (save the page) and `Ctrl+D` (bookmark it), which a page may take for itself first,
  as web editors do.
- Private tabs and private groups: cookies, storage and cache kept in memory, apart
  from other tabs, and discarded when the session's last tab closes. Containers: named
  sessions with their own cookies and storage in the profile, optionally the default of
  a workspace (`docs/adr/0007-session-isolation.md`).
- Restoring tabs: the open windows and their tabs, workspaces, groups and pinned tabs
  are kept between runs sealed to the saved passwords' keyring, and offered at the next
  start, which restores them after an unlock
  (`docs/adr/0048-sealed-session-restore.md`). Repeated failed starts start the browser
  in safe mode.
- Startup hardening: the Chromium sandbox is always on, remote debugging is off, and
  switches that open debugging channels, load extensions or weaken isolation are refused on
  the real profile.
- Downloads are saved to the XDG download directory under a sanitized, unique name,
  or to a folder chosen in the system's folder chooser, for the browser or for one
  container; a folder inside the profile or the system's folders is refused.
- PDFs open in Chromium's built-in viewer (PDFium), drawn in the theme's dark colours.
  Its drawing and text annotations are printed, and saved with the document through
  the file chooser ("With your changes").
  Printing (`Ctrl+P`, Print… in the page menu, a page's print button or the viewer's)
  asks first, then saves the page as a PDF in the download folder and lists it with the
  downloads.
- Full screen: a page that asks for it (videos, slide decks, the PDF viewer's Present)
  fills the screen under a short hint naming the site; Esc always leaves. With a libcef
  built with the browser's keyboard lock patch no page can lock the keyboard, so the
  browser's shortcuts always reach it; with a stock libcef a page that was in full
  screen can keep them. See `docs/adr/0052-libcef-refuses-keyboard-lock.md`.
- Themes: four built in, editable in Settings › Appearance › Themes with contrast and colour
  rules that refuse unreadable values, and exportable as `theme.json`
  (`docs/themes.md`). Web pages are never themed.
- Ad and tracker blocking with Brave's adblock engine: network requests are blocked and
  matched page elements are hidden (cosmetic filtering). EasyList and EasyPrivacy are on
  by default; uBlock filters, Quick fixes and regional lists can be turned on in the
  settings. Lists are downloaded over HTTPS on first start, checked, kept in the profile
  and refreshed daily; no list ships with the browser, so a first start without network
  blocks nothing until a download succeeds. The shield in the address bar counts blocked
  requests and allows ads on a site for the session. See
  `docs/adr/0011-cosmetic-filtering-and-filter-list-updates.md`.
- Scriptlets (`##+js(...)` rules, which remove YouTube's video ads in uBlock Origin), off
  by default: when turned on in the first-run flow or in Settings › Privacy & security › Ad blocking, the
  browser downloads uBlock Origin's scriptlets (GPLv3, by the uBlock Origin authors) from
  its GitHub repository at one reviewed commit and uses them only if every file's SHA-256
  is the reviewed one. They run before the page's scripts when its renderer already showed
  the site, and late on the first page of a site reached from another site or in a new
  tab. See `docs/adr/0054-scriptlets-downloaded-on-request.md`.
- SponsorBlock, off by default (Settings › Privacy & security › SponsorBlock): on YouTube watch pages, the
  segments the SponsorBlock community marked are drawn on the player's progress bar and
  skipped, muted, offered with a Skip button or only shown, per category, with notices
  and Undo in the player. Each video is looked up at sponsor.ajay.app by the browser
  process with 5 characters of a hash of its id, never the id or cookies. The segment
  data is CC BY-NC-SA 4.0. See `docs/adr/0055-sponsorblock.md`.
- Update check (Settings › Privacy & security › Privacy, "Check for updates"): once the project publishes a
  signed release manifest, the browser fetches it once a day and says when a newer
  release exists, and how to update this copy (system package, AppImage); it never
  downloads or runs a release. Off in developer builds. See `docs/adr/0056-distribution-and-updates.md`.
- Chromium components (Settings › Privacy & security › Privacy, "Chromium components"),
  each off by default: certificate revocation lists, certificate and Certificate
  Transparency data, hyphenation dictionaries, and protected video (Widevine, for
  Netflix and similar). With the browser's own libcef, components with no use in this
  browser are never fetched, downloads go only over HTTPS, and a Widevine module is
  loaded only while protected video is on and only when Google's signatures over it
  check out (UNVERIFIED: that build has not been compiled and run yet). With a stock libcef no
  component is downloaded and the profile's Widevine module is checked once before the
  engine starts. See `docs/adr/0078-optional-chromium-components-and-the-widevine-check.md`.

- Permission requests (camera, microphone, screen, notifications, clipboard, multiple
  downloads, pointer lock) are asked in the browser's own prompt; an answer applies once
  or is remembered for the site, and the lock card forgets it again. See
  `docs/adr/0038-remembered-site-permissions.md`.
- Pop-ups a page opens without a click are blocked. With a libcef built with the
  browser's pop-up patch the tab says so and offers to open the pop-up, or to allow or
  keep blocking the site's pop-ups (a remembered permission like the others); with a
  stock libcef they are blocked silently. See `docs/adr/0040-blocked-popup-notice.md`.
- A first-run flow on a new profile, over the window: saved passwords, import, theme
  and layout, tabs at start, and what is blocked by default, each skippable and also
  in Settings.
- Importing from another browser on the same computer (Linux): Settings › Import &
  backups reads bookmarks, saved passwords, the last session's tabs, cookies (off by
  default) and the search engine and download folder from a closed Chromium- or
  Firefox-family profile you choose, after showing which files it reads. Passwords are saved encrypted in the
  vault, and the browser offers to remove the imported passwords and cookies from the
  other browser. See `docs/adr/0046-importing-from-other-browsers.md`.

- File choosers (`<input type=file>`, `showOpenFilePicker`, `showSaveFilePicker`) show the desktop's own dialog through the XDG desktop portal;
  the page gets only the files picked there. See
  `docs/adr/0041-file-choosers-through-the-desktop-portal.md`. By default a page's
  request to open files first shows the upload menu: the system's chooser, a file from
  an https link (fetched without cookies) or one of the session's last downloads; a
  setting opens the system's chooser at once. See `docs/adr/0061-upload-menu.md`.
- Backups: the profile's settings, site permissions and plugin records are snapshotted
  at start, and a damaged one is restored from its newest good snapshot, with a notice.
  Settings › Import & backups › Back up & restore exports the whole profile state (keyrings and saved logins
  included, still sealed) into one file protected by a recovery code or a passphrase,
  and imports one at the next start. See `docs/adr/0049-profile-backups.md`.
- Sync (Settings › Sync), off by default: bookmarks, settings, themes and shortcuts,
  end-to-end encrypted, through a folder or a WebDAV server the user connects; other
  computers join with a recovery code. See `docs/sync.md` and
  `docs/adr/0057-sync-on-the-users-own-storage.md`.

Known gaps: location requests are denied (there is no location service); web
push and periodic background sync do not work (background sync does); there is no
download progress UI, bookmarks, history UI or settings; Linux only. Printing to a
printer is not supported: printing saves a PDF in the download folder.

## Requirements

- Linux 5.3 or newer: the browser watches the processes it starts through process
  descriptors (`pidfd_open`; the file chooser's helper process, see
  `docs/adr/0064-file-chooser-helper-process.md`) and starts plugin hosts with
  `clone3`. Newer kernel features have fallbacks: `CLONE_INTO_CGROUP` (5.7) and
  `CLOSE_RANGE_CLOEXEC` (5.11); plugin hosts without Landlock run and say which layer
  of their sandbox is missing.
- Linux with unprivileged user namespaces enabled (needed by Chromium's sandbox when
  the browser runs from a build directory; installed packages use the setuid
  `chrome-sandbox` instead).
- For memory compression: cgroup v2 and zram as the only swap; otherwise tabs are only
  frozen and discarded. A systemd user session (`busctl`) lets the browser run in a
  delegated scope with one cgroup per renderer, so that only background tabs are
  compressed; without it the browser prints a warning and compresses only cgroups that
  hold nothing but its own processes.
- For choosing files (uploads, file pickers): xdg-desktop-portal with a backend that
  has a file chooser (xdg-desktop-portal-gtk, -gnome or -kde; on Hyprland and wlroots
  desktops the gtk backend provides it). Without it, file choosers are cancelled and
  the browser says what is missing.
- Rust, installed through [rustup](https://rustup.rs); the toolchain version is pinned in
  `rust-toolchain.toml`.
- About 2 GB of free disk space for the CEF binaries downloaded by the first build.
- Node.js 22.12 or newer, to build the UI and run the end-to-end tests.
- tpm2-tss, to build (the TPM helper process links it for the TPM unlock method of saved
  passwords). The helper, `sealer`, must sit next to the `browser` executable; using the
  TPM needs access to `/dev/tpmrm0` (on Arch: group `tss`, which the browser offers to
  add the user to through polkit, or `sudo gpasswd -a $USER tss`; then log in again). libfido2 is optional at run time; FIDO2 security keys are used through it when
  it is installed.

## Build and run

```sh
npm --prefix crates/app/ui ci
npm --prefix crates/app/ui run build
cargo build
cargo run -p app -- https://example.org
```

The UI is written in TypeScript with SolidJS and built by Vite into a single HTML file
that the binary embeds; rebuild it after changing anything under `crates/app/ui/`.

The first build downloads the CEF distribution (about 340 MB). The browser stores its
profile in `$XDG_DATA_HOME/nyzuri-browser` (default `~/.local/share/nyzuri-browser`).
A profile from before the rename, in `northlight-browser`, is moved there at the first
start (`docs/adr/0072-product-name-nyzuri-browser.md`).
A build does not open a profile that a newer build used: it says so and exits without
changing it (`docs/adr/0066-profile-format-generation.md`).
To try it without touching that profile:

```sh
cargo run -p app -- --user-data-dir="$(mktemp -d)" https://example.org
```

An address on the command line is a link from another program, as when a mail client
starts the browser: by default the browser asks before opening it
(`docs/adr/0063-links-from-other-programs.md`).

## Packaging

`packaging/` builds Linux packages (`.deb`, `.rpm`, an AUR `-bin` PKGBUILD and a tarball)
from one install tree in `/opt/nyzuri-browser`, with the project's patched libcef and
a root-owned setuid `chrome-sandbox`; see `packaging/README.md` and ADR 0056. It also
builds an AppImage that installs itself through a root-owned updater, which then keeps
it updated in the mode the user chose (ADR 0058). The release build, the packaging and
the package tests run in podman containers. Pre-releases are published on
GitHub (see `docs/testing-guide.md`); their release manifest is served from
`updates.uqlock.com` (ADR 0068).

## Tests

```sh
cargo test                    # unit tests
node tools/e2e/smoke.mjs      # end-to-end test against the real browser (needs a display, devkit and marketmaker)
node tools/e2e/governor.mjs   # end-to-end test of freezing, discarding and service workers (about a minute)
node tools/e2e/wayland-drag.mjs [--hyprland]   # a tab dragged out of the window on Wayland, on a headless mutter
```

CI runs formatting, the UI build, clippy and the unit tests, and CodeQL analyses the code;
the end-to-end tests run locally only. See `docs/code-quality.md`, which also explains how
to run CodeQL locally and lists the triaged findings.

## Benchmarks

`tools/bench/memory.mjs` launches the browser in its own systemd user scope, opens a tab
set from `tools/bench/tabsets/`, lets it settle and records memory (cgroup totals and PSS
per process type) and idle CPU into `results/`. `tools/bench/run.mjs` runs Speedometer 3.0,
JetStream 2.2, a startup and idle test and the memory benchmark over repeated launches of
our debug and release builds and stock Chromium, and summarizes them with medians and
spreads. See `results/README.md`.

## Security

Report security issues privately as [SECURITY.md](SECURITY.md) describes, never in a public issue.

## License

The browser is free software under the GNU General Public License, version 3 or (at
your option) any later version (`GPL-3.0-or-later`, [LICENSE](LICENSE)): the crates
`app`, `vault`, `sealer`, `plugins`, `import` and `winmain`, and everything in this
repository that does not say otherwise.

The pieces plugin and theme authors build on are under `MIT OR Apache-2.0`
([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)), so plugins and themes
can use any license: the crates `host` and `maintainer` here, and the
repositories [uqlock/commons](https://github.com/uqlock/commons) (the crates `ipc`,
`package` and `theme`), [uqlock/devkit](https://github.com/uqlock/devkit) (the `devkit`
CLI, the JavaScript SDK and the example plugins) and
[uqlock/marketmaker](https://github.com/uqlock/marketmaker).

Each crate's `Cargo.toml` states its license. See
`docs/adr/0053-gpl-for-the-browser.md` for the reasons.

The Nyzuri name and logo are uqLock's marks and are not covered by these licenses: the
files in `docs/brand/` and their copies (`packaging/icons/`,
`crates/app/ui/src/assets/brand/`, `crates/app/assets/new-tab-icon.png`); see
`docs/brand/README.md`.
