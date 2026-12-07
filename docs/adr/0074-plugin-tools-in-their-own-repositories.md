# 0074. Plugin tools and shared crates in their own repositories

Status: Proposed
Date: 2026-12-07

## Context

Plugin and theme authors build on code that lived in this repository: the crates `ipc`
(the plugin protocol), `package` (manifests, packages, signatures, marketplace indexes)
and `theme` (themes and layouts), the authors' CLI `devkit` with its templates, the
JavaScript SDK in `sdk/js` and the demo plugin in `examples/plugins/demo-counter`. All
of them are `MIT OR Apache-2.0` (ADR 0053), while the browser is `GPL-3.0-or-later`.

Keeping them here had costs for authors and for the project:

- An author had to clone the whole browser, with CEF and tpm2-tss as build
  requirements, to install `devkit` or the SDK.
- The SDK could not be packed for npm: its types imported the generated bindings by a
  path into the browser's tree (`../../../crates/ipc/bindings/`), which an installed
  package does not have.
- `devkit` mixed the authors' commands with those of marketplace maintainers
  (`devkit marketplace`) and of the browser's own maintainers (`devkit release`,
  `devkit scriptlets`), which sign the browser's release and scriptlet manifests.
- `cargo test` of the browser needed Node, the SDK's dependencies and the
  `wasm32-unknown-unknown` target, because the `devkit` tests built its templates.

## Decision

The shared crates and the authors' tools move into three repositories, each
`MIT OR Apache-2.0`, with their history (`git subtree split`):

- **uqlock/commons**: `package`, `ipc` and `theme`, with their tests, fuzz targets and
  generated bindings. Released by tag (`v0.1.0` first). The browser, devkit and
  marketmaker depend on it by git URL and tag, never by branch.
- **uqlock/devkit**: the `devkit` CLI (`new`, `build`, `check`, `key new|show|rotate`,
  `pack`, `sign`), its templates, the JavaScript SDK (`@uqlock/widgets`, which carries
  copies of the bindings it needs, checked against commons by devkit's tests) and the
  demo plugin.
- **uqlock/marketmaker**: the marketplace maintainers' tool (`init`, `add`, `sign`,
  `check`, `key new|show`), formerly `devkit marketplace`.

The browser maintainers' commands stay here as the crate and binary `maintainer`
(`release delegate|add|sign|embed`, `scriptlets add|remove`); their keys are made with
`devkit key new`. The plugin SDK types that `plugins` owns (widget layouts,
capabilities) are generated into `crates/plugins/bindings/`.

What the browser's tests used from the SDK is committed as fixtures: the SDK's expected
widget files (`crates/plugins/tests/fixtures/sdk/`), the demo plugin's build
(`tools/e2e/fixtures/demo-plugin/`) and the counter fixture of the JavaScript host
(`crates/host/tests/fixtures/counter.js`). The checks that compared the SDK with the
`theme` crate's layouts run in devkit. The end-to-end test runs the installed `devkit`
and `marketmaker` (or the ones `BROWSER_E2E_DEVKIT` and `BROWSER_E2E_MARKETMAKER` name)
to pack, sign and list plugins, rather than committed signed packages: a marketplace
index expires within 180 days, and packages would go stale as the fixture plugins
change.

## Consequences

- Authors install `devkit` and the SDK without the browser's build requirements, and
  the SDK can be published to npm as it is.
- `cargo test` here needs neither Node for the SDK nor the WebAssembly target; it
  fetches commons over git once.
- A change to `package`, `ipc` or `theme` takes a commons commit, a tag and a tag bump
  in each consumer. Two consumers on different tags can disagree on a format: devkit
  and marketmaker follow the browser's tag.
- The committed fixtures are snapshots: a change to the SDK's output or to the demo
  plugin reaches the browser's tests only when the fixtures are copied again.
- The end-to-end test needs two more programs installed.
- The browser's `formats` test reads `package`'s sources from where cargo checked out
  commons (`cargo metadata`).

Revisit if the cost of keeping tags in step outweighs the separation, for example if
most changes touch commons and the browser together.
