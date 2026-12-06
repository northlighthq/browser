# 0024. No Chrome extension runtime; a porting guide and tool instead

Status: Superseded by 0058 (`docs/adr/0058-chrome-extensions-and-the-web-store.md`)
Date: 2026-11-30

## Context

Users and authors will ask for Chrome extensions. The product owner decided: no `.crx`
or Manifest V3 runtime; only the browser's plugin API, with a porting guide and a tool
that analyses an extension's manifest and `chrome.*` usage, maps each API, flags gaps
and scaffolds a plugin.

Facts:

- The browser disables Chromium's extension system (`--disable-extensions` and
  `--disable-component-extensions-with-background-pages` in `tuning.rs`); with
  extensions on, one blank tab took two more processes and 58.6 MB more PSS
  (`results/fixed-blank-2026-11-29` against `results/fixed-blank-noext-2026-11-29`).
  `guard` refuses `--load-extension` on the real profile.
- Content scripts and request interception are the extension features most used by
  data-stealing extensions, and they run code in or beside every page.
- How much of the extension interface (action buttons, popups, permission dialogs) CEF's
  Alloy style provides is UNVERIFIED; Alloy shows no Chrome UI.
- Plugin logic runs as WASM in the plugin host (`docs/adr/0018-wasm-plugin-host.md`).

## Decision

The browser runs no extensions of any manifest version and installs no `.crx` file.
`--disable-extensions` stays, and `guard` keeps refusing `--load-extension`. Extension
authors port to the plugin API, helped by `docs/plugins/porting-chrome-extensions.md`
(concept and API map with gaps) and `devkit port` (analysis report and scaffold), which
reads extensions as hostile input and never executes them.

## Consequences

- No extension ecosystem on day one; each useful extension needs a rewrite, and those
  built on content scripts or request blocking cannot be ported.
- The memory and attack-surface savings of a disabled extension system are kept.
- The porting map is a maintained artefact: when the plugin API changes, a test keeps
  the map's equivalents pointing at existing API items.
- Revisit if a large share of users leave over missing extensions and a contained
  runtime for a safe subset (no content scripts, no request access) becomes cheap in
  memory.
