# 0066. Profile format generation

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-06

## Context

Testers move between builds, older ones included. Every state file of the profile has a
strict reader: `settings.json` refuses unknown fields (`deny_unknown_fields`), install
records and the plugin-set seal are checked against each other, and keyrings, saved
logins, protected containers' states, the session of open tabs and sync's files are
sealed formats with versions. A build that opens a profile a newer build wrote does not
merely ignore what it does not know. With `settings.json` it moves the file to
`backups/broken/` and restores its newest readable snapshot, so every setting changed
since is lost from the live file, or it runs with the defaults, which replace the file at
the next save (`profile_upgrade::a_settings_file_from_a_newer_build_is_set_aside_and_restored`,
`docs/known-issues.md`). Other files fail in other ways, and Chromium's own databases in
the profile are migrated forward by a newer CEF. Nothing warned before an older build
started on a newer profile.

Facts that constrain the design:

- The preflight in `lib.rs` runs before anything else in the browser process. It creates
  the profile's directories (`create_dir_all` of the CEF cache path). Then the run lock
  is taken (`system::exits::begin`, which creates `run.lock` and writes
  `run-state.json`), and only then is anything else read or written: staged imports,
  restored snapshots, the settings, the session, Chromium's files.
- A second start while the browser runs does not hold the lock: it applies no import,
  restores no snapshot and moves no container's data, and hands its links to the
  running browser.
- The build's version or commit cannot be compared across builds: commits are not
  ordered, and versions do not say which formats changed.
- A desktop launch shows no terminal. A start the preflight refuses can already show a
  desktop notification (`desktop_notification`, used by the AppImage's refusals).

## Decision

Each profile records the newest format generation that wrote it, and a build of a lower
generation refuses to start on it, with a clear message, and changes nothing.

- **The generation** is `system::generation::GENERATION`, a number in code that goes up
  by one with every change after which a file the build writes in the profile (its own
  or Chromium's, through a CEF update) is one the previous build cannot read without
  losing data. With strict parsers this includes every field added to `settings.json`.
- **The stamp** is `<profile>/profile-generation`: the number in decimal and a newline,
  written atomically (a temporary file with mode 0600, synced, renamed, the directory
  synced). Its format never changes.
- **The check** runs in the preflight, right after the profile's location is known and
  before its directories are created, before the lock, before any file in the profile is
  read or written. It reads the stamp without following a link, at most 32 bytes:
  - no stamp: a profile from before this change (generation 0, "legacy"), which opens;
  - a number up to this build's: opens;
  - a larger number, including one too large to represent: refused with
    `error: this profile was used by a newer version of the browser (profile format N;
    this version reads up to format M); this version would lose its data, so it did not
    open it. Start the newer version, or use another profile with --user-data-dir.`;
  - anything else (empty, signs, spaces, other text, a link, a directory, a larger file,
    a read error other than a missing file): refused with a message that names the
    file. Taking an unreadable stamp for a missing one would let an older build in if
    the stamp's own format ever changed.

  The refusal exits with status 1. On the real profile it is also shown as a desktop
  notification, since a start from a menu has no terminal. Throwaway profiles get the
  same rule without the notification: they are started from a terminal.
- **The stamp is written** by the run that holds the profile's lock, right after it took
  the lock and before it changes anything else (staged imports, snapshots, settings,
  Chromium's files), and only when the stamp is lower than the build's. The stamp is
  checked again under the lock: a newer build may have started and stopped since the
  preflight, and the run is then refused too. A run without the lock never writes it. A
  stamp that cannot be written is a warning: the run continues as builds before the stamp
  did.
- **A forgotten raise is caught by a test where it can be:**
  `system/generation/formats.golden` records the generation with a fingerprint of the
  formats the tests can see: Chromium's major version, every constant named `*VERSION*`,
  `*FORMAT*` or `*MAGIC*` in the crates that write the profile (each classified as a
  profile format or not, so a new one must be classified), and the TypeScript
  declarations of the settings file's types (ts-rs, doc comments removed). When the
  fingerprint changes and the generation did not, the test fails and says what to do;
  the golden is only rewritten (`UPDATE_PROFILE_FORMATS=1`) once the generation was
  raised.

"The start succeeded" is taken to mean that the preflight passed and the run holds the
lock, not a later point such as the first window: every write after the lock may be in
the new build's formats (a restored snapshot, migrated settings, Chromium's databases),
and a newer build that wrote them and then failed before stamping would leave a profile
an older build damages.

## Consequences

- An older build from this one on never damages a newer profile: it stops before
  touching it. Builds older than this one do not know the stamp and still behave as
  before (`docs/known-issues.md`).
- Every raise ends downgrades to builds before it. Because settings refuse unknown
  fields, that is every new setting; making the settings reader tolerate unknown fields
  would make fewer raises necessary, but then an older build that saves the settings
  drops what it did not read.
- A profile written by a newer build cannot be opened by an older one even to read it.
  The message says to start the newer build or use another profile.
- The golden does not see formats without a version constant or a TypeScript
  declaration: `run-state.json`, the fields of `installed.json`, `site-permissions.json`
  and the other JSON files, and Chromium's files within one major version. The rule
  still applies to them; reviewers check it.
- Not guarded by the stamp: a backup made by a newer build and imported here (the
  backup format records no generation), and sync change files written by builds of
  other ages on other devices.
- Race left open: an older and a newer build started within the same moment on a
  profile; the check under the lock narrows it to the time between taking the lock and
  reading the stamp, after the lock's own files (`run.lock`, `run-state.json`) were
  written.
- Revisit if downgrades become a supported path (then readers must keep what they do
  not know), or if the stamp needs to say more than a number: a new file with its own
  name, never a new format of this one.
