# 0069. Product name: Nyzuri Browser

Status: Accepted
Date: 2026-12-07

## Context

The browser was developed under the working name "Northlight" (`northlight-browser`).
"Northlight" is a registered software trademark of Remedy Entertainment (classes 9 and
42), so the browser cannot be distributed under it. The product belongs to the
organisation uqLock, which owns the domain `uqlock.com`; the repository moved to
`https://github.com/uqlock/browser` (the old addresses redirect).

Testers already run builds under the working name: their profiles are in
`~/.local/share/northlight-browser` (or `$XDG_DATA_HOME/northlight-browser`, and
`northlight-browser-portable` for AppImages run without installing), and packages named
`northlight-browser` and `northlight-browser-bin` are installed.

The working name also appears inside formats: domain-separation and signing labels of
sync, the FIDO2 relying party id of the vault, the folder sync keeps on the user's
storage, the plugin package extension and the `NL` prefix of the profile's file magics.
Changing any of them would make existing vaults, sealed data, signed files and sync
groups unreadable.

## Decision

The product is **Nyzuri Browser** ("Nyzuri" where space is short), made by uqLock. The
name may change again before a public release, so it stays in the constants that hold
it: `packaging/name.env`, `system::profile::APP_DIR_NAME`, `updates::install`
(`DISPLAY_NAME`, `APP_ID`), `crates/updater/src/lib.rs` and `package::names`;
`packaging/stage.sh` refuses to build when the browser's and the updater's constants
differ from `name.env`.

- Slug, command and package name: `nyzuri-browser` (`/opt/nyzuri-browser`,
  `/usr/bin/nyzuri-browser`, AUR `nyzuri-browser-bin`).
- Application id: `com.uqlock.Nyzuri`, which names the AppStream file, the desktop file
  and the icons, and is the window's Wayland app id and X11 class (the desktop file's
  `StartupWMClass`). The updater's polkit action is `com.uqlock.nyzuri.updater`
  (polkit allows lowercase only).
- Install links use the scheme `nyzuri://`. Plugin ids with a label starting with
  `nyzuri` or `northlight` stay reserved for the browser's own plugins.
- The JavaScript SDK is the npm package `@uqlock/widgets`; its build still resolves
  imports of `@northlight/widgets`, so sources written before the rename still build
  once the SDK is installed under its new name. Built plugins do not contain the name.
- Names that live only while the browser runs change with the name: the drag and drop
  types `application/x-nyzuri-*`, the uploads directory under `$XDG_RUNTIME_DIR`, the
  isolated world of the site data codec.

**Profile move.** At start, for the real profile only (never a `--user-data-dir`):

- only `northlight-browser` exists: it is renamed to `nyzuri-browser` in one
  `renameat2(RENAME_NOREPLACE)` on the same file system, while its run lock is held, and
  the browser says so on stderr. Nothing is copied. A symbolic link is moved as the link.
  If the old profile is in use or the rename fails, the browser refuses to start (stderr
  and a desktop notification) instead of opening an empty profile;
- both exist (and are not one directory through a link): the browser warns, uses
  `nyzuri-browser` and leaves the other as it is;
- the old location is not a directory: a warning, nothing moves;
- otherwise nothing happens.

The same applies to `northlight-browser-portable`. A `--user-data-dir` naming either old
location is treated as a real profile by the switch guard. The move happens before the
profile's format generation is checked, and the profile format does not change: the
generation stays as it is.

**Packages** replace the old ones: the `.deb` has `Conflicts`, `Replaces` and `Provides`
on `northlight-browser`, the `.rpm` `Obsoletes` and `Provides` it, the AUR package
conflicts with and replaces `northlight-browser` and `northlight-browser-bin`. Their
files never overlapped (`/opt/<name>`).

**AppImage installs** made by the updater under the old name are not migrated by the new
updater. No release was published under the earlier name: the release root key and
address were compiled in shortly before the rename, and without them the updater
refuses every install and update (`crates/updater/src/source.rs`), so such
installations exist only where someone built and installed an unreleased copy, or in
the packaging tests. One is removed with `sudo /opt/northlight-browser/updater
uninstall` before installing the new one. Once releases carry a key, real installations exist, and a
later rename needs the updater to move them.

**Kept labels.** These spell the working name and never change, because data written
with them must stay readable:

- `sync::file::SIGN_DOMAIN` and `SEAL_CONTEXT` (`northlight sync file v1`);
- `passwords::keys::sync_keyring::SECRETS_CONTEXT` and `STATE_CONTEXT`;
- `sync::group::DIR`, the `northlight-sync` folder on the user's storage;
- `vault::methods::fido2::RP_ID` (`vault.northlight-browser.invalid`), the relying
  party of every security key credential made so far (each slot stores its own, so
  new slots could use another id; that is left for a reason to change it);
- `package::names::PACKAGE_EXTENSION` (`nlplugin`), the plugin ABI's `nl_` prefix and
  the `NL` prefix of the profile's file magics (listed in
  `system/generation/formats.golden`).

## Consequences

- The window's Wayland app id and X11 class and the desktop file's name change, so
  window rules, a default-browser setting and pinned launchers made for
  `northlight-browser` must be set again.
- Testers keep their data across the rename without doing anything; a build from before
  the rename started afterwards creates a new, empty profile under the old name, and the
  next start of a new build warns that both exist.
- The kept labels mean "northlight" remains visible to anyone reading the formats or the
  sync folder. Renaming one needs a format version of its own, with a reader for the old
  label.
- The AUR package's committed version and checksum still name the last tarball built
  under the old name until `packaging/aur/update.sh` is run on a staged release.
- If the name changes again, the same constants and the same move apply, with the
  current name as the earlier one.
