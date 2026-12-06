# 0058. The AppImage's installer and the root-owned updater

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-06

## Context

ADR 0056 decides that the AppImage is both an installer and a portable copy, and that
every install and update after the first runs a root-owned updater in
`/opt/northlight-browser`, through polkit or a timer, which checks the release
manifest itself. Building it raised questions ADR 0056 leaves open:

- **Where the AppImage's manifest comes from.** A first install has no network check of
  its own to rely on: the root step needs a signed statement of what the file must
  contain, in the file it was given.
- **How root gets the file.** An AppImage runs from a FUSE mount that root cannot read,
  and a path given by a process of the user can be swapped between the check and the
  read.
- **A copy that cannot start.** Where unprivileged user namespaces are unavailable
  (Ubuntu 24.04 and later, through AppArmor), CEF does not start at all from a
  user-owned file (ADR 0056: Chromium needs the setuid helper or user namespaces, and
  the browser never runs without its sandbox), so the browser cannot show an install
  card in its window. Under AppArmor's restriction, creating a user
  namespace succeeds but gives no capabilities, so a probe alone would report a
  sandbox that does not work (kernel `apparmor_restrict_unprivileged_userns`).
- **The running browser during an update.** Renderers and helpers start from the
  installed tree for as long as the browser runs; replacing files under it breaks it.
- **Package installs.** The updater must never touch an installation a package manager
  owns.
- **Tools.** appimagetool's bundled `mksquashfs` writes zstd only; the updater reads the
  image with its own reader (no FUSE, no `unsquashfs` as root) and accepts gzip only, to
  avoid a zstd decoder in root code.

## Decision

A new crate, `updater` (GPL-3.0-or-later), is the root step of AppImage installs and
updates; the browser only ever runs it through `pkexec` with fixed words, and a
systemd timer runs it daily.

**Release file.** `devkit release embed` appends to the AppImage the release manifest
that lists it and the manifest's signature, followed by their length and the magic
`browser release embedded v1\0` (`package::releases::embedded_trailer`). The manifest's
SHA-256 for the AppImage covers the file without that trailer. Installing from a file
checks, in this order and before reading the image: the trailer's size limits, the
delegation's signature, lifetime and expiry against the compiled-in root key and the
delegation serial floor, the manifest's signature and architecture, the hash and size
of the file against the release it lists, that this release is newer than the
installed one, and after unpacking that `build-info.json` names the same version.
The freshness of an embedded manifest is not checked (a download may be old); its
serial is not recorded as a floor, so a later network manifest is not refused because
of it.

**First install.** The browser copies the updater out of its own AppImage into a new
directory of mode 0700 and runs `pkexec <copy> install <mode>` with the AppImage on
standard input. The root step reads at most the artifact limit into a staging
directory it creates (`/opt/.northlight-browser-staging-*`, mode 0700, on the
filesystem of `/opt`), so no path from the user's processes is ever opened by root.
That updater copy comes from the downloaded file and runs as root once the
administrator authorizes it, through polkit's generic `pkexec` action: a first install
trusts the download, as installing a `.deb` does (ADR 0056).

**Install.** The image is a squashfs (gzip only) read by the updater's own reader with
limits (4096 entries, depth 16, 1 GiB per file, 2 GiB in all), refusing `..`, absolute
paths, links, devices, duplicate names and any file outside the tree's fixed list.
Files must match `MANIFEST.sha256` exactly; owners and modes are fixed (root:root,
0755 or 0644, `chrome-sandbox` 4755). The tree replaces `/opt/northlight-browser` in
one `renameat2(RENAME_EXCHANGE)`, undone if a later step fails. The updater writes the
desktop file, icons and metainfo the tree lists, the `/usr/bin` symlink, the polkit
policy (`auth_admin` for all three cases, never `auth_admin_keep`, for
`/opt/northlight-browser/updater` only), the systemd service and timer (daily,
randomized by up to 6 hours, persistent), the mode in `/etc/northlight-browser/update.conf`
and its state in `/var/lib/northlight-browser/state.json`, all owned by root.

**The running browser.** The previous tree stays in the staging directory while any
process runs from it, with its `chrome-sandbox` setuid bit cleared at once, and is
removed by a later run when none does. The browser notices that its executable moved
and offers "Restart to update" in the notice tray, which can be put off until the next
start.

**Updates.** `update` (Settings, "Update now") and `timer` (the systemd service) fetch
the manifest and its signature themselves over HTTPS without redirects, proxy or
identifying headers, verify delegation, signature and freshness, refuse a manifest
serial or delegation serial below the floors kept in the state, download the newest
release's AppImage, and install it with the code above. `timer` acts only in the
silent mode; in the other modes it makes no request, and the browser's own update
check (ADR 0056) tells the user, whose "Update now" (in the update notice or in
Settings, Privacy, beside the update check) runs `update`. The mode changes only
through `set-mode`, which asks for the password. A step that fails is reported in
Settings and as a message in the notice tray.

**Package installs.** The updater ships in every format's tree, so that all formats
carry the same files, but refuses any installation without its state file. A copy
installed by a package manager shows in Settings that its updates come from the
package manager (the repository, when one was added, or a new download).

**A copy that cannot start.** Before CEF, a copy started from an AppImage checks the
kernel's settings (AppArmor's restriction, `unprivileged_userns_clone`,
`max_user_namespaces`) and then probes creating user and network namespaces. Where the
sandbox is unavailable it starts the installed copy, or asks through `pkexec` to
install itself in the silent mode and starts it, with a desktop notification saying
why (there is no window to show a notice in yet); `--portable` is refused with the
reason. Otherwise the notice tray offers the install card ("Install Northlight
Browser", the three modes, "Run without installing"; the last can be remembered in the
profile).

**Portable copies** use `<data dir>/northlight-browser-portable`, never the installed
copy's profile.

**Building.** `packaging/appimage/build.sh` runs appimagetool 1.9.1 and the type 2
runtime of 2025-11-08, pinned by SHA-256, in a container, with Debian's `mksquashfs`
in place of the bundled one so that the image is gzip.

**Until the project has a release key and a host**, `RELEASE_ROOT_KEY` and
`RELEASE_MANIFEST_URL` are unset and the updater refuses every install and update with
that reason. A build with the `test-source` feature reads both from a root-owned file
for the container tests; `packaging/stage.sh` refuses to ship it.

## Consequences

- A user's process can start an install or update but cannot choose what is
  installed: the updater fetches and verifies the manifest itself, and the user's only
  inputs are the verb, the mode and, for the first install, the bytes of a file that
  must carry a manifest signed by the project.
- The first install runs code from the download as root, after the administrator's
  password; it is as trustworthy as the download, which the install card says.
- gzip makes the AppImage larger than appimagetool's zstd default (226 MB for the
  development build of 2026-12-06); a zstd decoder in the updater would be a new
  dependency in root code.
- An old tree stays on disk until the browser that used it exits and the updater runs
  again.
- The updater adds a daily request by root for silent-mode installs, independent of the
  browser's update-check setting; the privacy documentation names it.
- Not verified: `pkexec` and the polkit policy end to end (the containers have no
  polkit; the tests run the root step as root directly), the systemd timer under a real
  systemd, and the AppArmor restriction itself (containers cannot reproduce it).
- Revisit if the AppImage moves to zstd, if Flathub replaces the AppImage, or when the
  maintainers choose the release key and hosting.
