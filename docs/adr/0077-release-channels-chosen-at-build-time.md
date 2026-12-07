# 0077. Release channels chosen at build time

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-07

## Context

ADR 0056 publishes one signed release manifest per architecture, and every build
followed the stable channel: the browser's update check and the root-owned AppImage
updater (ADR 0058) fetched `https://updates.uqlock.com/stable/x86_64/manifest.json`
(ADR 0068). Testers need builds that get releases before stable does, and the
maintainers want a nightly line that never reaches stable users by mistake.

`package::releases` (uqlock/commons 0.2.0) puts the channel into every manifest
(`"channel": "stable" | "beta" | "nightly"`, under the manifest's signature) and has
`check_fresh` refuse a manifest of another channel than the one the copy follows. Every
channel's manifest is signed through the same release root key and delegation, so the
signature alone does not tell a stable copy that a manifest was meant for beta: the
channel field is what stops a host, or anyone able to serve files at the stable address,
from handing stable copies a nightly release.

Where the copy's channel comes from decides who can change it:

- A setting in the profile can be changed by any program running as the user. The
  security guidelines read security settings only from admin-owned locations, and the
  root-owned updater must never take its source of releases from a user-writable file.
- A value compiled into the executables is changed only by installing another build,
  which already needs the user's consent (and root, for an installed AppImage).

## Decision

Each build follows one channel, chosen when it is built: the build-time variable
`NYZURI_CHANNEL` (`stable` when unset, `beta` or `nightly`); any other value fails the
build. A copy never changes channel by itself; another channel is another build.

- `crates/app/build.rs` and `crates/updater/build.rs` read `NYZURI_CHANNEL`, check it
  against `package::releases::Channel`, and hand it to the code. Both put it into the
  manifest's address, `https://updates.uqlock.com/<channel>/x86_64/manifest.json`,
  written out whole in the executable so that `packaging/release.sh` can check it, and
  pass the channel to `check_fresh`.
- The browser shows the channel where it shows its version (Settings, Privacy, and the
  diagnostics' "Channel" line). A stored manifest of another channel, left in a profile
  last used by another channel's copy, is not shown.
- `packaging/build.sh` passes `NYZURI_CHANNEL` into its container and records it in the
  build environment that `build-info.json` carries. `packaging/release.sh --channel`
  (stable by default) refuses executables built with another channel's address, and
  writes the manifest under `site/<channel>/x86_64/`. `maintainer release add
  --channel` records the channel of a new manifest and refuses to add a release to an
  existing manifest of another channel; each channel has a manifest directory of its
  own.
- All channels share the GitHub release tags (`v<version>`) and the release files'
  address, so a version is released on one channel only (`0.3.0-beta.1`, then
  `0.3.0`).

Not decided here, and not built: signing manifests in CI, and building or publishing
nightly releases automatically. Until the maintainers decide how the release key is
used for those, every channel's manifest is signed by hand as stable's is.

## Consequences

- A copy cannot be moved to another channel by anything running as the user, and a
  manifest served at the wrong channel's address is refused with "the manifest is for
  the beta channel, and this copy follows stable", as a manifest for another
  architecture is. The channel is visible to the update host in the address, as the
  architecture already is.
- Testers install a beta or nightly build to follow that channel; there is no switch
  in the settings.
- Open question: the rollback state is not kept per channel. The profile's state
  (`updates/state.json`, the serial and delegation serial last accepted) and the
  updater's `/var/lib/<name>/state.json` are shared by every channel's copy. A profile,
  or an AppImage installation, moved from one channel's build to another's keeps the
  other channel's serials, so the new channel's manifests are refused as older until
  their serials pass those. This fails visibly (the update check reports the refusal),
  but it is a dead end for a tester returning from beta to stable. Keeping the serials
  per channel, or resetting them when the channel changes, would fix it; either needs a
  decision on what a channel change may reset, because the serial floor is the
  rollback protection.
- Also open: installing an AppImage of another channel by hand is not refused; the
  installed tree then follows that AppImage's channel, with the serials above.
- Revisit if a channel switch in the settings becomes a requirement: it would need the
  channel to live in an admin-owned location for the updater, and per-channel rollback
  state.
