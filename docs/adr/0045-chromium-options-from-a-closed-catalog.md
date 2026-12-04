# 0045. Chromium options from a closed catalog

Status: Proposed
Date: 2026-12-04

## Context

Users ask for the controls Chrome offers in chrome://flags and chrome://settings. The
browser already sets Chromium switches, features and preferences of its own for memory
(`system/tuning.rs`) and privacy (`security/privacy.rs`), and refuses dangerous switches
on the real profile (`security/guard.rs`). Findings with CEF 158, detailed in
`docs/chromium-flags.md`:

- chrome://flags and chrome://settings do not render in Alloy-style views (the tab stays
  on `about:blank`); chrome://version and chrome://gpu do.
- Chromium turns the chrome://flags list in the profile's `Local State`
  (`browser.enabled_labs_experiments`) into switches at every start, after the startup
  guard has read `argv`. A planted list added `--disable-site-isolation-trials`,
  `--unsafely-treat-insecure-origin-as-secure` and `--ignore-gpu-blocklist`.
  `--no-experiments` stops that conversion. `docs/security/threat-model.md` counts a
  resident infostealer that can write the profile as in scope; that document does not
  model the startup guard yet.
- chrome://flags' metadata in the binary names and describes several hundred flags but
  does not say which weaken a protection, and Chromium ignores an unknown feature name
  without a message.
- Features are read once at startup; profile preferences can be set at run time on each
  request context through `set_preference`.

## Decision

The browser offers Chromium options only from a catalog compiled into it
(`system/flags.rs`), each entry chosen by hand and checked to work on the CEF version in
use, and never exposes chrome://flags or a free-form switch or feature list. Chromium
always starts with `--no-experiments`, on every profile.

- An entry is a Chromium feature (applied at the next start, through the browser's own
  `--enable-features` and `--disable-features`) or a preference of every request context
  (applied at once). The user's choice per entry is kept in `settings.json` by catalog id
  and checked against the catalog when loaded.
- Everything the browser sets itself and every switch or feature that weakens a
  protection is listed as refused, with the reason, and shown read-only in the settings.
  Tests require that every switch and feature the browser sets is either in the catalog
  or refused, and that every guard switch is refused.
- An entry that changes a feature the browser sets for memory says what choosing it
  undoes; the user's choice replaces the browser's (removed from the browser's list, so
  `--disable-features` does not silently win).
- `--safe-mode` also starts Chromium without the user's feature choices, so a choice that
  keeps Chromium from starting can be undone.
- The browser does not restart itself; a change waiting for a restart is marked.

## Consequences

- Easier: the user gets a few useful options with their cost stated, and the
  chrome://flags list in `Local State` no longer adds switches the guard refuses (the
  resident infostealer of `docs/security/threat-model.md` can write that file). Other
  ways a profile file might change Chromium's features were not examined.
- Harder: every option costs a manual check per CEF bump (a renamed feature is ignored
  silently), and the catalog stays small. Options that would weaken a protection cannot be
  offered from `settings.json`; they would need an administrator-owned file.
- Risk: the measurements in `results/` assume the defaults; options such as the
  back-forward cache change memory use without the governor knowing.
- Revisit if CEF renders chrome://flags in Alloy views with a way to restrict it, if
  Chromium stops honouring `--no-experiments`, or if the browser starts keeping tabs
  across restarts (a restart button becomes reasonable).
