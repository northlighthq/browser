# 0056. Distribution: one install tree, Linux packages and a self-installing AppImage, signed updates

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-05

## Context

The browser has only ever run from `target/debug` on developers' machines. Users need
ways to install it that keep the protections it depends on and that bring Chromium's
security fixes to them within days.

What the protections require of an installation:

- Chromium's Linux sandbox needs either a setuid-root `chrome-sandbox` next to the
  executable or unprivileged user namespaces. Ubuntu restricts unprivileged user
  namespaces through AppArmor (since 23.10, by default since 24.04), so a Chromium-based
  program run from a user-owned file there gets no sandbox unless an AppArmor profile,
  installed by root, allows it. The project never runs without the sandbox
  (`--no-sandbox` is refused), so on such systems the browser must be installed by root.
- The threat model (`docs/security/threat-model.md`) includes malware running as the
  user. Root-owned files keep an installation intact at rest and make the setuid
  sandbox possible. They do not stop such malware from starting a modified copy, or the
  real binary with code injected through `LD_PRELOAD`, a `.desktop` file or a `PATH`
  entry of its own, against the user's profile. Today the browser only warns about
  `LD_PRELOAD` and `LD_AUDIT` (`lib.rs`) and does not check `LD_LIBRARY_PATH`; a
  refusal would be a tripwire, since preloaded code runs before `main`. Installation
  does not close this gap.
- `libcef.so` must be found at start without `LD_LIBRARY_PATH` and must precede libc in
  the `NEEDED` list (CLAUDE.md, "Link order"). The helpers `plugin-host`,
  `plugin-host-js` and `sealer` are looked up next to the executable.
- The browser ships the project's patched libcef (`patches/cef/`, built by
  `ci/libcef/`), not CEF's stock build, and every CEF security release has to reach
  users quickly. `ci/libcef/build.sh` checks the patches' exported markers; its
  `manifest.json` is unsigned and the artifact is kept on the build node. A full
  end-to-end run on a stock libcef passes with the patch checks skipped, not failed.
- A key that is lost cannot sign a statement naming its successor
  (`crates/package/src/rotation.rs`), and a key that leaks can sign one naming the
  attacker's key. Plugin rotation statements are bound to plugin ids under their own
  domain.
- The privacy claims (`docs/security/claims.md`) promise no request the user did not
  cause besides filter-list downloads, enforced by `tools/privacy/idle-check.mjs`.

What users expect: one click on the download in a browser. A `.deb` or `.rpm` opens a
graphical installer on most desktops; an AppImage runs without any installer. Many
users install browsers from Flathub.

Formats that do not fit now:

- Android: CEF has no Android build. An Android browser would be another product
  (another engine and interface).
- macOS: CEF supports it, but it needs helper app bundles instead of one executable,
  Developer ID signing and notarization (Apple Developer Program), and the memory
  governor (cgroups, `memory.reclaim`) and the TPM unlock have no macOS counterpart.
- Flatpak: under Flatpak, Chromium's sandbox is replaced by Flatpak's (zypak) and the
  browser does not create its own systemd scope (ADR 0001), so the memory governor
  would most likely not work. Unverified.
- Windows: ADR 0004 is Proposed and the Windows build has not yet run on Windows.

## Decision

Every Linux format is built from one install tree produced by one staging step from a
release build. In order of work:

1. **Install tree** (`packaging/stage.sh`): `/opt/northlight-browser/` holding the
   executable, `plugin-host`, `plugin-host-js`, `sealer`, the patched libcef runtime,
   `chrome-sandbox`, the license files and a manifest of every file's SHA-256.
   - Staging refuses a libcef without the patches' markers, and records its SHA-256.
   - Owners and modes come from a fixed list, never from the source: root:root,
     0755 for executables and directories, 0644 for data, 4755 for `chrome-sandbox`
     only. No symlinks, hard links, extended attributes or capabilities are carried
     over.
   - The `browser` executable's `RUNPATH` is `$ORIGIN`, safe because the directory is
     root-owned; `chrome-sandbox` has no `RUNPATH`.
   - Outside the tree: a `/usr/bin/northlight-browser` symlink, a `.desktop` file,
     icons and AppStream metainfo. The name lives in one place (`packaging/name.env`):
     `northlight-browser` is a working name, and the application ID needs a domain the
     project owns.
2. **`.deb` and `.rpm`**, with the files as above. A repository comes later, and only
   as the user's explicit choice: APT through a deb822 source with `Signed-By=` naming
   the project's key in `/usr/share/keyrings`, HTTPS, `Valid-Until` in the Release file
   and a pin that lets this origin supply only the browser's packages; DNF with
   `gpgcheck=1`, `repo_gpgcheck=1` and `includepkgs=` (RPM's imported keys are trusted
   for every repository; the documentation says so).
3. **AUR**: a `-bin` package from the release tarball, then one built from source.
4. **AppImage**, one file for two uses:
   - **Installer** (the download offered on the website). A first install trusts the
     download, as installing a `.deb` does: the project publishes its signature and
     fingerprint so users can check it independently. Root opens the AppImage file
     itself (a FUSE mount is not readable by root), copies it into a staging
     directory made with `mkdtemp`, mode 0700, on the filesystem of `/opt`, verifies
     there a release manifest signed by the release key and the files against it,
     applies the fixed owners and modes, refuses `..`, absolute paths, links and
     device files, and renames the tree into place. It takes no paths or environment
     from processes running as the user. It adds the menu entry, and the repository
     only when the user chooses it.
   - Every later install or update runs a root-owned updater already in
     `/opt/northlight-browser`, named by a fixed path in its polkit policy, which asks
     with `auth_admin` (never `auth_admin_keep`) and has the release root key compiled
     in. A process of the user can then start an update but cannot choose what is
     installed.
   - **Portable**: run without installing where the system allows a sandbox without
     root. Where it does not (Ubuntu 24.04 and later), the browser says why it has to
     be installed instead of failing with Chromium's sandbox error. The portable copy
     uses a profile of its own, never the installed copy's, so a replaced portable
     file cannot unlock the installed copy's vault.
5. **Updates.**
   - Keys: an offline release root key (or one per maintainer, both required) is
     compiled into the browser and the updater. It signs only delegations to an online
     release key, each with an expiry, and revocations. A lost root key means users
     reinstall through their package manager or a new download. The release keys are
     separate from the plugin, marketplace and scriptlet keys, and never kept on the
     build node.
   - The release manifest has its own signature domain, a serial that never decreases,
     an expiry of days (re-signed on a schedule), a channel and an architecture, and
     per release the version, date, a minimum version that must update, and each
     artifact's name, size and SHA-256.
   - The browser checks it once a day with a plain GET that carries no version,
     identifier or cookies, tells the user, and says so when no fresh manifest could
     be obtained for several days (freeze). The check is a request the user did not
     cause: the privacy claim and the idle check name it, and the user can turn it
     off. Its state lives in the user's profile, so malware running as the user can
     hide notices; the documentation says so.
   - Installation verifies the delegation, signature, freshness and hashes in
     root-owned code (the package manager, or the updater above), keeps the last
     accepted serial in a root-owned place (`/var/lib/northlight-browser`) and refuses
     a version older than the installed one.
   - Limits: a manifest is valid for at most 14 days and a delegation for at most 400;
     each architecture has its own manifest and URL; the browser says it cannot check
     after 14 days without an accepted manifest.
   - The first step only notifies, for every install kind; downloading and installing
     (the user's choice at install time, silent by default) come with the updater.
   - The release key, the repository key and the hosting are the maintainers'
     decisions; until they exist the code and tests use throwaway keys and the update
     check is off.
6. **Release builds** pass the end-to-end tests against the exact libcef they ship,
   with a skipped libcef-patch check counted as a failure, and the artifact's hash is
   carried from the build node to the signer.
7. **Windows** once the build has run sandboxed on Windows: an MSI installed per
   machine under `Program Files`, signed (SignPath Foundation, otherwise Certum's open
   source certificate), and a portable zip that states it protects less.
8. **Later**: Flatpak once the governor is shown to work inside it; macOS.

Packages are built and tested in containers (Debian, Ubuntu, Fedora, Arch), never on a
developer's own system: install, start on a throwaway profile, confirm the setuid
sandbox is the one in use, uninstall.

## Consequences

- Every format carries the same files, so a fault found in one is found in all.
- Installed copies keep the full sandbox and root-owned files on every distribution;
  the portable AppImage is the one way to run the browser from a user-owned file, and
  it says so.
- The gap above remains: malware running as the user can launch a modified browser
  against the profile. The threat model records it.
- The project takes on release builds, an offline root key and an online release key,
  a repository key, a repository and a release manifest re-signed every few days.
- The first install from the website is only as trustworthy as the download and its
  published signature.
- The update check adds a request the user did not cause, which users can turn off.
- The AppImage's root step, the updater, the `RUNPATH` change and the repository setup
  are security-sensitive and need review by both maintainers.
- Revisit when Flathub becomes the main channel of the users we want to reach, when
  the Windows build runs, or if the product is renamed (paths, package names and the
  application ID change with it).
