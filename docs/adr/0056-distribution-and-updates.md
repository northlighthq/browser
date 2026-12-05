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
- The threat model (`docs/security/threat-model.md`) is malware running as the user.
  Files the user can write, such as an executable in `~/Downloads`, can be replaced by
  such malware to read what the vault decrypts; files owned by root cannot.
- `libcef.so` must be found at start without `LD_LIBRARY_PATH` and must precede libc in
  the `NEEDED` list (CLAUDE.md, "Link order"). The helpers `plugin-host`,
  `plugin-host-js` and `sealer` are looked up next to the executable.
- The browser ships the project's patched libcef (`patches/cef/`, built by
  `ci/libcef/`), not CEF's stock build, and every CEF security release has to reach
  users quickly.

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
   executable, `plugin-host`, `plugin-host-js`, `sealer`, the patched libcef runtime
   (`libcef.so`, `.pak` files, `icudtl.dat`, `v8_context_snapshot.bin`, SwiftShader,
   `locales/`), `chrome-sandbox` (installed root:root, mode 4755), the license files
   and a manifest of every file's SHA-256. A release build sets the executable's
   `RUNPATH` to `$ORIGIN`, so `libcef.so` is found without a launcher script. Outside the
   tree: a `/usr/bin/northlight-browser` symlink, a `.desktop` file, icons and AppStream
   metainfo. The name lives in one place (`packaging/name.env`): `northlight-browser` is
   a working name, and the application ID needs a domain the project owns.
2. **`.deb` and `.rpm`**, with the files owned by root and `chrome-sandbox` setuid; a
   signed APT and RPM repository later.
3. **AUR**: a `-bin` package from the release tarball, then one built from source.
4. **AppImage**, one file for two uses:
   - **Installer** (the download offered on the website): on first start it offers to
     install. Installing asks for the administrator password once (polkit), copies the
     image's install tree into a root-owned staging directory, checks every file
     against the manifest there, never in the user-mounted image, and then moves the
     tree into `/opt`. It adds the menu entry and, where APT or DNF exist, the
     project's repository, so updates arrive through the system's updater.
   - **Portable**: run without installing where the system allows a sandbox without
     root. Where it does not (Ubuntu 24.04 and later), the browser says why it has to
     be installed instead of failing with Chromium's sandbox error.
5. **Updates**: a manifest of releases, signed with the project's Ed25519 release key
   (the `package` crate's signing, as for plugins and the scriptlet manifest), names
   each release's version, files and SHA-256 values. The browser checks it once a day
   and tells the user; installation verifies the signature and hashes in root-owned
   code (the package manager, or the AppImage installer's polkit step), never in code
   the user can write. The release key, the repository GPG key and the hosting are the
   maintainers' decisions; until they exist the code and tests use throwaway keys and
   the update check is off.
6. **Windows** once the build has run sandboxed on Windows: an MSI installed per
   machine under `Program Files`, signed (SignPath Foundation, otherwise Certum's open
   source certificate), and a portable zip that states it protects less.
7. **Later**: Flatpak once the governor is shown to work inside it; macOS.

Packages are built and tested in containers (Debian, Ubuntu, Fedora, Arch), never on a
developer's own system: install, start on a throwaway profile, confirm the setuid
sandbox is the one in use, uninstall.

## Consequences

- Every format carries the same files, so a fault found in one is found in all.
- Installed copies keep the full sandbox and root-owned files on every distribution;
  the portable AppImage is the one way to run the browser from a user-owned file, and
  it says so.
- The project takes on release builds, a release signing key, a repository and a
  release manifest. A lost or leaked release key means every installation must be told
  of a new one through a release signed with the old one; the key's rotation follows
  the `package` crate's rotation chains.
- Release builds (`panic = "abort"`, thin LTO, stripped) have to pass the end-to-end
  tests, not only debug builds.
- The polkit step of the AppImage installer runs as root and reads a file the user
  downloaded: it is security-sensitive and needs review by both maintainers, as do the
  `RUNPATH` change and the updater.
- Revisit when Flathub becomes the main channel of the users we want to reach, when
  the Windows build runs, or if the product is renamed (paths, package names and the
  application ID change with it).
