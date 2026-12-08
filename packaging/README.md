# Linux packages

Every Linux format is built from one install tree, staged from a release build
(ADR 0056). Nothing here publishes anything: `release.sh` prepares a release and
prints the commands that publish it (see Releasing); there is no package repository or
AUR entry yet.

## The install tree

```
/opt/nyzuri-browser/
  nyzuri-browser                the browser (RUNPATH $ORIGIN: finds libcef.so beside it)
  plugin-host, plugin-host-js   plugin host processes, looked up beside the executable
  sealer                        TPM helper, looked up beside the executable
  updater                       root step of AppImage installs and updates (ADR 0058);
                                refuses any installation it did not make
  libcef.so, *.pak, icudtl.dat, v8_context_snapshot.bin,
  libvk_swiftshader.so, libvulkan.so.1, vk_swiftshader_icd.json, locales/
                                the patched libcef and its runtime files
  chrome-sandbox                Chromium's setuid sandbox: root:root 4755 in packages
  LICENSE, LICENSE-MIT, LICENSE-APACHE, LICENSE-CEF.txt, CREDITS.html
  libcef-manifest.json          the libcef build's manifest (CEF commit, patches)
  build-info.json               version, commit, build image, libcef.so's SHA-256
  MANIFEST.sha256               SHA-256 of every other file of the tree
/usr/bin/nyzuri-browser -> /opt/nyzuri-browser/nyzuri-browser
/usr/share/applications/<APP_ID>.desktop
/usr/share/icons/hicolor/*/apps/<APP_ID>.{png,svg}
/usr/share/metainfo/<APP_ID>.metainfo.xml
```

An installed copy can be checked with `cd / && sha256sum -c /opt/nyzuri-browser/MANIFEST.sha256`.

The names come from `name.env`: `NAME` is `nyzuri-browser` and `APP_ID` is
`com.uqlock.Nyzuri`. `stage.sh` refuses to run when they differ from the names compiled
into the browser (`APP_DIR_NAME`, the profile directory; `updates::install::APP_ID`,
the Wayland app id and X11 window class, which the desktop file's name and
`StartupWMClass` match) and into the updater. The packages replace the ones built
under the earlier working name, `northlight-browser` (ADR 0072).

The installed `$ORIGIN` RUNPATH and the helpers looked up beside the executable are
safe because packages install the directory owned by root: a user's programs cannot
put a library or helper there. Only the browser executable has a RUNPATH;
`chrome-sandbox` has none. Owners and modes come from a fixed list in `stage.sh`, not
from the source files: directories, executables and libraries 0755, other files 0644,
everything owned by root, only `chrome-sandbox` setuid (4755). The tree holds no
symlinks or hard links besides `/usr/bin/nyzuri-browser`, and no extended
attributes (ACLs, file capabilities).

What root ownership does and does not protect: it keeps the installed files from
being changed by the user's programs (the installation at rest) and makes the setuid
sandbox possible. It does not stop malware running as the user from starting a
modified copy of the browser of its own against the user's profile. Nor does it fix
which libcef the installed browser loads: the dynamic loader searches
`LD_LIBRARY_PATH` before `RUNPATH`, and the browser does not refuse that variable, so
a program running as the user can start the installed executable with a libcef of its
own.

## Building

Needs podman; the packages are built with each distribution's own tools inside
containers, never on the host's system.

```sh
npm --prefix crates/app/ui ci && npm --prefix crates/app/ui run build
CEF_PATH=~/.cache/cef packaging/build.sh       # release build in rust:1.99.1-slim-bookworm
packaging/stage.sh --libcef <patched libcef dir> --cef-dist ~/.cache/cef/<cef version>
packaging/deb/build.sh                         # dpkg-deb in ubuntu:24.04
packaging/rpm/build.sh                         # rpmbuild in fedora:latest
packaging/aur/update.sh                        # PKGBUILD and .SRCINFO for the staged release
packaging/appimage/build.sh                    # appimagetool in debian:bookworm-slim
```

Everything is written to `target/packaging/`: the cargo build to `build/`, the tree to
`out/root/`, and `out/` also receives the tarball
`nyzuri-browser-<version>-x86_64.tar.zst` (the AUR package's source), the `.deb`
and the `.rpm`.

- **Release build.** `build.sh` builds `browser`, `plugin-host`, `plugin-host-js`,
  `sealer` and `updater` on Debian 12 (glibc 2.36). Executables linked on a newer system ask for that
  system's glibc symbol versions (`plugin-host-js` built on Arch in 2026-12 needed
  `GLIBC_2.44`) and do not start elsewhere. `stage.sh` refuses any executable needing a
  glibc newer than 2.36, so the executables run on Debian 12 and later, Ubuntu 24.04
  and later, current Fedora and Arch. The `.deb` is built in Ubuntu 24.04, the oldest
  system it supports, because `dpkg-shlibdeps` takes minimum versions from the build
  system (built in Debian 13 it asked for a libxcomposite1 newer than Ubuntu 24.04's).
  It depends on the `t64` library package names, which Debian 13 shares and Debian 12
  lacks; it does not install on Debian 12.
- **libcef.** The packages ship the project's patched libcef (`ci/libcef/`), not
  CEF's stock build. `--libcef` is an extracted package from the `libcef-official` or
  `libcef-dev` job (docs/libcef-builds.md); `stage.sh` refuses one whose manifest names
  another CEF commit or other patches than `patches/cef/`, whose `libcef.so` has
  another Build ID than its manifest, or that lacks the checks `ci/libcef/build.sh`
  makes (glibc malloc, and the entry points the patches add, such as
  `cef_keyboard_lock_refused`), so that a stock libcef is never staged. The tree's
  `build-info.json` records libcef's SHA-256 and manifest. `--cef-dist` is the stock distribution of the same
  CEF commit, as the cef crate downloads it, for CEF's license and Chromium's notices
  (`CREDITS.html`), which the patched package lacks.
- **Version.** The app crate's version followed by the commit's time and hash, for
  example `0.0.1+git202612051819.ga92259c50` (Debian `…-1`, RPM `0.0.1^git…`, pacman
  `0.0.1.git…`). A pre-release such as `0.1.0-alpha.1` must sort before `0.1.0` in
  every format: Debian and RPM write it `0.1.0~alpha.1` (`~` sorts before anything,
  even the end of the version; `+` and RPM's `^` sort after it), so the `.deb` is
  `0.1.0~alpha.1+git…-1` and the `.rpm` `0.1.0~alpha.1^git…`; pacman's pkgver allows
  no `-` or `~` and is `0.1.0alpha.1.git…` (`vercmp` puts letters that follow a
  number before the number alone, and a dot after it: `0.1.0alpha.1.git… <
  0.1.0.git…`, but `0.1.0.alpha.1 > 0.1.0`). `stage.sh` therefore refuses a
  pre-release that starts with a digit or holds a hyphen. The release manifest and
  the updater order versions as Semantic Versioning does (ADR 0068).
  Timestamps in the tree are the commit's time (`SOURCE_DATE_EPOCH`).
  `stage.sh` refuses a working tree with uncommitted changes unless `ALLOW_DIRTY=1`,
  which adds `.dirty` to the version.
- **Dependencies** are derived from the executables' `NEEDED` entries: `dpkg-shlibdeps`
  for the `.deb`, rpm's dependency generator for the `.rpm`, `pacman -F` in
  `aur/update.sh` for the PKGBUILD. The libraries in the tree are private: the `.rpm`
  provides none of them. Libraries loaded with `dlopen` when present (libfido2,
  PulseAudio, OpenGL) and a font are recommended (optional dependencies on Arch).
- **No maintainer scripts.** Each distribution's triggers refresh the desktop
  database, icon cache and AppStream data.
- **AUR.** `aur/nyzuri-browser-bin/PKGBUILD` downloads the tarball from a GitHub
  release that does not exist yet. `aur/update.sh` rewrites its version, dependencies
  and checksum for a staged release and regenerates `.SRCINFO`; the committed values
  name the last release it was pointed at.
- **AppImage.** `appimage/build.sh` puts the tree's `opt/` and `usr/share/` into an
  AppDir with `AppRun`, the desktop file and the icon, and packs it with appimagetool
  1.9.1 and the type 2 runtime of 2025-11-08, both pinned by SHA-256 and downloaded
  into `target/packaging/appimage-tools/`, run only in a container. The image is
  gzip-compressed, without extended attributes and owned by root: appimagetool's
  bundled `mksquashfs` writes only zstd, so Debian's replaces it, and the updater's
  reader accepts only gzip. The result carries no release manifest: `maintainer
  release add` lists it and `maintainer release embed <dir> <AppImage> --out <file>`
  appends the signed manifest, which the installer checks before anything else.
  Started, the AppImage offers to install itself; where the system allows no sandbox
  without root it asks to be installed before the browser starts (ADR 0058).
- **Icons** in `icons/` are Nyzuri's dark tile, uqLock's mark (`docs/brand/`, not
  covered by the code's licence): `icon.svg` is a copy of
  `docs/brand/nyzuri-icon-dark.svg`, and the browser's window icon (`ui/icon.rs`)
  embeds `icon-64.png` and `icon-128.png`. The PNGs from 32 px up were rendered with
  `rsvg-convert -w N -h N icons/icon.svg -o icons/icon-N.png`; at 16 and 24 px the
  arcs of the full drawing blur into each other, so those two come from versions
  fitted to the pixel grid:
  `rsvg-convert ../docs/brand/nyzuri-icon-dark-N.svg -o icons/icon-N.png`.

## Testing

```sh
packaging/test/run.sh debian     # or ubuntu, fedora, arch
```

Each run installs the package in a fresh container (for `arch`: builds the AUR package
with `makepkg` as a non-root user from the local tarball first), checks ownership,
the setuid bit, `MANIFEST.sha256` and that every library is found, starts the browser
through `/usr/bin/nyzuri-browser` as a user without `LD_LIBRARY_PATH` under Xvfb on
a throwaway profile, checks that a `file://` URL loads, that `chrome-sandbox` runs and
that the renderer is in the setuid sandbox's namespaces with Chromium's seccomp filter,
then uninstalls and checks that nothing of the package is left in `/opt` or `/usr`. It
also reports, without failing, whether a bare file path loads: desktop launchers pass
`%u` as a URL, but the browser does not yet turn a path typed in a terminal into a
`file://` URL.

The test container gets `CAP_SYS_ADMIN`, which the setuid sandbox needs to create
namespaces, `CAP_SYS_PTRACE`, so that the test can read the browser's processes'
namespaces, and a seccomp profile that forbids user namespaces (`test/no-userns.json`),
so that Chromium has to use the setuid sandbox rather than its namespace sandbox. A
container cannot reproduce the AppArmor restriction of unprivileged user namespaces on
Ubuntu 24.04 and later; the tests say nothing about it.

### AppImage

```sh
CEF_PATH=~/.cache/cef packaging/build.sh --test-updater
packaging/stage.sh --libcef <patched libcef dir> --cef-dist ~/.cache/cef/<cef version>
packaging/test/appimage.sh debian     # or ubuntu, fedora, arch
```

`--test-updater` also builds the updater with its `test-source` feature, which takes the
release root key and the manifest's address from `/etc/nyzuri-browser/test-source`
(root's, writable by root only) instead of the compiled-in values; `stage.sh` refuses
to stage that build. `appimage.sh` makes two test releases from the staged tree (0.0.1
and 0.0.2, the same executables with that updater and `build-info.json` changed),
packs them with `appimage/build.sh`, and signs them with throwaway keys
(`cargo run -p updater --example test_releases`) into
`target/packaging/appimage-test/` (`REBUILD=1` makes them again). In a container with
the same capabilities and seccomp profile as above, it:

- runs the AppImage as a user without user namespaces: `--portable` stops with the
  reason, and without it the copy asks to be installed through `pkexec`, which the
  container lacks, and starts nothing;
- extracts the AppImage's own updater and runs `updater install silent` as root with
  the AppImage on standard input (what `pkexec` would run), then checks owners, modes,
  `MANIFEST.sha256`, the symlink, the polkit policy, the systemd units, the mode and
  the state, and that the installed browser loads a page with `chrome-sandbox`;
- serves releases from a local HTTP server (`test/release-server.py`, which redirects
  release file downloads twice, as GitHub does, and in one case the manifest too) and
  runs the updater against each: the same version again, a tampered AppImage, a wrong
  signature, an expired manifest, a lower serial and a redirected manifest are each
  refused and leave the installation unchanged; `set-mode notify` makes the timer
  install nothing; in the silent mode the timer installs 0.0.2, downloaded through the
  redirects, while the browser runs, which keeps its old tree (without the setuid bit)
  and still opens a new tab;
- uninstalls and checks that nothing named after the browser is left in `/opt`,
  `/usr`, `/etc` or `/var/lib`.

Not covered: polkit and `pkexec` (not in the containers), the systemd timer under a
running systemd, and the AppArmor restriction of Ubuntu 24.04 and later.

## Releasing

Releases are hosted in two places (ADR 0068): the files (AppImage, `.deb`, `.rpm`,
tarball) are attached to the GitHub release `v<version>` of `uqlock/browser`, and the
signed release manifest and its signature are served by the `uqlock/updates`
repository's site at `https://updates.uqlock.com/<channel>/x86_64/manifest.json`. The
updater fetches the AppImage from
`https://github.com/uqlock/browser/releases/download/v<version>/<file>`, following
GitHub's redirect; the manifest is never fetched through a redirect.

The release root key and the release key are made once, outside the repository, with
`devkit key new <file>` (uqlock/devkit), which writes the sealed key with mode 0600 and
prints only its public half. The root key's public half (64 hex digits) and the
manifest's address are compiled into the browser (`updates::RELEASE_ROOT_KEY`, `RELEASE_MANIFEST_URL`)
and the updater (`source::RELEASE_ROOT_KEY`, `RELEASE_MANIFEST_URL`) before the
release build.

Each build follows one release channel (ADR 0077), chosen when it is built with
`NYZURI_CHANNEL` (`stable` when unset, `beta` or `nightly`; any other value fails the
build). The browser and the updater put the channel into the manifest's address, refuse
another channel's manifest, and the browser shows the channel next to its version. A
copy never changes channel by itself: another channel is another build. Every channel
has a manifest directory of its own, and its releases share the GitHub release tags,
so a version is released on one channel only (`0.3.0-beta.1`, then `0.3.0`).

```sh
export NYZURI_CHANNEL=stable   # or beta, nightly
packaging/build.sh && packaging/stage.sh --libcef <dir> --cef-dist <dir>
packaging/deb/build.sh && packaging/rpm/build.sh && packaging/appimage/build.sh
packaging/release.sh --root-key <root key file> --release-key <release key file> \
  --manifest-dir <that channel's manifest dir> --minimum <version> --channel "$NYZURI_CHANNEL"
```

`release.sh` publishes nothing. The root key file must be at hand for every release:
its public half is read each time, and the key is unsealed only for a new delegation.
It refuses a staged tree from a dirty working tree, or whose browser or updater lacks
the root key or the manifest's address of the channel given (`--channel`, `stable` by
default), then:

- copies the maintainers' manifest directory (`delegation.json`, `releases.json`,
  `releases.json.sig`, kept outside the repository between releases; empty for the
  first release) into `target/packaging/release/<version>/work/manifest/`, and never
  changes the original;
- reuses its delegation while it delegates to the release key for at least 30 more
  days, and otherwise signs a new one with the root key
  (`maintainer release delegate`);
- names the files `<name>-<version>-x86_64.{AppImage,deb,rpm,tar.zst}` (GitHub renames
  assets whose names hold special characters such as the staged names' `+`), adds the
  release to the manifest and signs it (`maintainer release add --channel`, which
  raises the serial and refuses a manifest of another channel), and appends the signed manifest to the AppImage (`maintainer release embed`);
- writes `github/` (the four files and `SHA256SUMS`) and `site/<channel>/x86_64/`
  (`manifest.json` and `manifest.json.sig`), and prints the commands that publish them:
  the tag and `gh release create … --prerelease` first, then the commit to the updates
  site, then copying `work/manifest/` back into the manifest directory.

The manifest directory carries the serial forward: a release prepared from an older
copy of it gets a serial that copies which saw the published manifest refuse. The
manifest expires after `--days` (7 by default);
`maintainer release sign <manifest dir> --key <release key>` signs it again with a new serial before then, and its two files
are published the same way.
