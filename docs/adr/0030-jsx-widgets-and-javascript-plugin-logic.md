# 0030. Widgets written in JSX, with JavaScript logic in the plugin host

Status: Proposed
Date: 2026-12-02

## Context

The product owner asked that widgets can be written in basic JSX, and decided
(2026-12-02) that this includes JavaScript logic (state, event handlers, computation),
not only markup bound to data.

Facts:

- Widgets are hybrid (ADR 0022): static, data-bound or driven by the plugin's logic.
  The browser renders only component trees it validated (`plugins::components`,
  [components](../plugins/components.md)), and always draws the last tree it holds.
- Plugin logic is a WebAssembly module run by wasmi in sandboxed plugin host processes
  (ADR 0018); the browser checks every request against the plugin's grants. The SDK is
  Rust only.
- The UI page runs only its own scripts, allowed by hash; no plugin code may run there,
  since it holds the browser's interface and bridge.
- JSX is already the interface's own authoring language (SolidJS, `ui/`), and TypeScript
  types for the protocol are generated from the Rust types (`crates/ipc/bindings/`).
- Running JavaScript inside the host means a JavaScript engine inside the sandbox:
  either an engine compiled to WebAssembly (an interpreter run by an interpreter), or a
  native engine in the host process (isolation between plugins would then rest on that
  engine's C code). Footprint and speed of both are UNVERIFIED; a spike measures them on
  this project's machines.

## Decision

Widgets are written as JSX function components against the SDK's components, which
mirror the component vocabulary one to one. `devkit build` compiles each widget one of
two ways, chosen from what the widget uses:

- **Static**: a widget that uses only literals, bindings to its data source and
  configuration (`data.temp`, `config.city`), `<For>`, `<Show>` and actions named by
  string (`action="refresh"`) is evaluated once at build time by the SDK's JSX runtime,
  in which `data` and `config` are proxies that produce bindings. The output is the
  JSON layout of ADR 0022. It needs no plugin host, costs no memory beyond its tree, and
  works on every platform.
- **Logic**: a widget that uses state, effects, handlers or computation is bundled with
  the plugin's other code into one JavaScript module, run by a JavaScript engine inside
  the plugin host as the plugin's logic. ADR 0018 applies unchanged: the same process
  placement by capability grade, memory and time limits, grants checked by the browser,
  requests and deliveries of the `ipc` protocol. The SDK's small runtime runs the
  components, compares their output with the last tree and sends keyed patches
  (`widget_render`, `widget_patch`); the UI page never runs plugin code.

Rules for both:

- Components are the vocabulary's nodes (`Stack`, `Text`, `Button`, `List`, ...) plus
  `For`, `Show` and `Switch`; there is no DOM, HTML, `style`, `className`, colour or
  font property, and text is always text. Using any of them is a build error.
- `<Show>` in a static widget compiles to a new vocabulary node, `when`, that tests one
  bound value (`exists`, `eq`, `ne`, `lt`, `gt` against a literal) and is validated like
  every other node.
- Hooks: `useState`, `useEffect`, `useData(source)`, `useConfig()`, `useStorage(key)`,
  `useInterval(ms)` (a plugin timer: at least 1 s while one of the plugin's widgets is
  visible and 60 s otherwise, host-api section 3.1). APIs follow the
  capabilities of [host-api](../plugins/host-api.md): `net.fetch` for granted hosts,
  `storage`, `tabs`, `notify`, modals and menus, each failing with 403 when not granted.
- No code from elsewhere: `eval`, `new Function` and dynamic `import` are removed from
  the engine, so everything a plugin runs is in its signed package.
- A plugin's logic is one module: WebAssembly built with the Rust SDK, or JavaScript
  built with the JavaScript SDK, never both.
- Tooling: an npm package (name provisional, follows the product name; MIT or
  Apache-2.0 like the Rust SDK) with the components' types, the build-time runtime,
  the bundler configuration and a test harness; `devkit build` runs it with Node when the
  plugin has a `package.json`. Node is needed only by authors of JavaScript plugins.
  `devkit check` validates the output with the browser's own validators.
- Engine: chosen by the runtime spike. The default is an engine compiled to
  WebAssembly and run by the host's WebAssembly runtime, which keeps one isolation
  boundary for every plugin. A native engine would need its own decision that revisits
  ADR 0018's isolation argument (for example, JavaScript plugins in hosts of their own).
  Measured (`results/plugin-runtime-s1-2026-12-02/`, one machine, mains power, some
  background load recorded in the run): QuickJS compiled to WebAssembly and run by
  wasmi takes 24.9 ms (p50) for a click on a 200-node widget, 5.2 MiB per extra host
  process, and its time cannot be bounded with fuel; native QuickJS-ng takes 0.63 ms
  and 0.84 MiB. The product owner chose native QuickJS-ng, one sandboxed host per
  JavaScript plugin (ADR 0018, Consequences), pending both maintainers' review.

## Consequences

- Widget authors write familiar JSX; simple widgets cost nothing at run time, and only
  widgets with logic pay for a host and an engine.
- The JavaScript engine is the largest new attack surface in the host. It runs only
  signed code, with `eval` removed, inside the sandbox of ADR 0018.
- An interpreter run by an interpreter is slow; logic widgets suit interaction and light
  computation, not heavy work. Budgets for memory per instance and time per update are
  set from the spike's measurements.
- The JavaScript API surface must stay in step with the Rust SDK; both are generated
  from or checked against the `ipc` types.
- Revisit if the spike shows an engine in WebAssembly too slow or too large for a
  logic widget, or if the static subset proves too narrow for common widgets.
