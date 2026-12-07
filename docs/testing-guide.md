# Testing guide

For people who try the browser before it is released and report what they find. The
browser is in early development (`README.md`): expect missing features and bugs, and do
not rely on it for anything you cannot afford to lose.

## Install

No packages are published yet (`README.md`, "Packaging"). Build from source as
`README.md` describes under "Requirements" and "Build and run":

```sh
npm --prefix crates/app/ui ci
npm --prefix crates/app/ui run build
cargo build
```

The first build downloads the CEF distribution (about 340 MB). A build from source uses
CEF's stock libcef, which lacks the project's patches; `docs/known-issues.md` says what
that changes, and `docs/libcef-builds.md` how to build the patched one.

## Run on a throwaway profile

A throwaway profile is an empty directory that the browser uses instead of your real
profile. Start there: nothing you do touches the real profile, and a bug you find can be
reproduced from a known state.

```sh
cargo run -p app -- --user-data-dir="$(mktemp -d)"
```

Without an address the browser opens a blank tab; an address on the command line is
treated as a link from another program, which the browser asks about before opening it
(`docs/adr/0063-links-from-other-programs.md`).

## Run on your real profile

Without `--user-data-dir` the browser uses `$XDG_DATA_HOME/northlight-browser`, by
default `~/.local/share/northlight-browser`. Before you use it day to day:

- Export a backup now and then (Settings › Import & backups › Back up & restore). The
  browser also snapshots its settings, site permissions and plugin records at every
  start (`docs/adr/0049-profile-backups.md`).
- Do not go back to an older build on the same profile: an older build refuses settings
  a newer one wrote and restores an older snapshot of them (`docs/known-issues.md`,
  "Profiles and versions").
- If the browser ends three times within 15 minutes, each time before it has run for
  three minutes, it starts in safe mode, in which
  plugins do not replace parts of the interface and themes do not arrange the window.
  `--safe-mode` starts it that way on purpose (`CHANGELOG.md`).

## What to try

- Everything in `README.md`, "What works today".
- What changed recently: the "Unreleased" section of `CHANGELOG.md`, which describes
  each change from the user's side.
- Your own habits: the sites you use, with many tabs open for a long time, on your
  desktop (X11 or Wayland, your compositor or window manager).
- Search, DuckDuckGo's results in the browser's look with a card of other sources
  beside them (off by default): choose "Search" in Settings › Search & address bar ›
  Search engine, then search from the address bar. Each search then also sends the
  query to the card's five sources (`docs/privacy.md`, "Defaults", exception 7);
  private tabs show no card. Choose another engine to turn it off.

Before reporting, check `docs/known-issues.md`.

## Report a problem

1. In the browser, open Settings › Advanced › Diagnostics and choose "Show report".
   Read it: it names this build and what the browser found on your system (kernel,
   distribution, session, sandbox, memory compression, which devices for saved
   passwords exist), and counts the plugins. It holds no page address, file path,
   account or key. Tick "Include plugin ids" only if the problem may involve a plugin.
2. Choose "Copy" and open a bug report on the project's issue tracker with the "Bug
   report" form, which asks for the report, the steps, what you expected and what
   happened instead.
3. Say whether the problem also happens on a throwaway profile.

Security issues are never reported in a public issue: see `SECURITY.md`.
