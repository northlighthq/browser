# 0018. Plugin logic as WebAssembly in sandboxed plugin host processes

Status: Proposed
Date: 2026-11-30

Supersedes `docs/adr/0005-plugin-system.md`. This decision is security-sensitive: it
adds a process kind, a sandbox, a protocol and a permission broker. It needs review by
both maintainers before it is accepted or merged.

## Context

ADR 0005 proposed running plugin code as JavaScript in one windowless browser per
plugin on a custom `plugin://` origin. Its premises have changed:

- The product owner decided that plugin logic runs as WebAssembly, written in Rust or
  any language that compiles to it, in one shared sandboxed plugin host process with an
  isolated instance per plugin, and that the SDK's typed bindings come from the same
  Rust types as the host protocol.
- The maintainers then decided that plugins holding sensitive grants (`automation`,
  `credentials.fill`, and any capability graded sensitive) run in a plugin host
  process of their own, one per such plugin, never shared with other plugins; other
  plugins share one host.
- Low resident memory is one of the browser's two goals. A renderer per running plugin
  scales with the number of plugins; with extensions enabled, one blank tab took two
  more processes and 58.6 MB more PSS (`results/fixed-blank-2026-11-29` against
  `results/fixed-blank-noext-2026-11-29`). The cost of a renderer showing a small page
  was never measured here.

What still holds from ADR 0005 and is implemented: plugins declare capabilities; events
are notifications delivered after the fact (`events.rs`, `bus.rs`), redacted to the
receiver's grants, queued per receiver with coalescing, acknowledgements and a
dropped-events notice; menus and the keymap are data; the shield card's sections use
the declarative component model (`components.rs`).

Facts that constrain the runtime and the process:

- Chromium's sandbox applies to processes Chromium launches. A helper of our own must
  bring its own; `sealer` (ADR 0008, amendment "TPM helper process") is the precedent
  for a separate executable found next to the browser's, with an empty environment, a
  bounded versioned wire format and `PR_SET_DUMPABLE` 0.
- Cargo unifies features across a workspace build, so a runtime linked into the
  browser's executable cannot be kept out by a feature flag (the reason `sealer` is
  its own crate).
- A JIT compiles to native code at run time and needs memory that becomes executable;
  an interpreter needs none, so a seccomp filter can refuse `PROT_EXEC` entirely.
- Rust runtimes considered (versions from crates.io on 2026-11-30):

  | Runtime | Licence | Maintenance | Execution | Limits | Notes |
  |---|---|---|---|---|---|
  | wasmi 2.0.4 (2026-11-28) | MIT or Apache-2.0 | wasmi-labs; regular releases; two published audits (SRLabs, 0.31.0, 2023-12-20; Runtime Verification, 0.36-0.38, 2024-11-27) | Interpreter | Fuel metering; `StoreLimits` (memory size, tables, instances, trap on failed growth) | No component model; pure Rust |
  | wasmtime 51.0.0 (2026-11-20) | Apache-2.0 WITH LLVM-exception | Bytecode Alliance; monthly releases, security process, continuous fuzzing | Cranelift JIT (a portable interpreter backend also exists) | Fuel, epoch interruption, resource limiter, pooling allocator | Component model and WIT; largest dependency tree; needs executable memory with the JIT |
  | wasmer 7.5.0 (2026-10-01) | MIT | Wasmer Inc. | JIT back ends | Metering middleware | Fewer reasons to prefer it over wasmtime |
  | WAMR | Apache-2.0 WITH LLVM-exception | Bytecode Alliance | Interpreter, AOT, JIT | | C code: memory-safety risk inside the sandbox |
  | wasm3 | MIT | Minimal maintenance announced by its author | Interpreter | | C; not maintained for new features |

  wasmi 2.0.5 and wasmtime 51.0.0 were measured on the same test plugins
  (`results/plugin-runtime-s1-2026-12-02/`, mains power, one CPU at 3.5 GHz):

  | | wasmi, lazy translation | wasmtime, Cranelift |
  |---|---|---|
  | Host executable, stripped, over a host without a runtime | +2.2 MB | +10.6 MB |
  | Host baseline, sandboxed, no module (governed) | 360 KiB | 504 KiB |
  | Memory per instance, widget / logic / agent templates | 129 / 124 / 121 KiB | 60 / 24 / 28 KiB |
  | Memory per module (translation), widget | 264 KiB | 6.4 MiB (compilation) |
  | Plugin load, cold, widget | 2.80 ms | 144.68 ms; 0.65 ms from a precompiled module |
  | Widget click: re-render a 200-node tree (~18 KiB of JSON), p50 | 1.00 ms | 0.19 ms |
  | Compute benchmark (sieve, sort, JSON, hash), p50 | 24.77 ms | 4.18 ms |

  Checking a 200-node tree in the host (decoding and validation) takes 0.31 ms p50. One
  more sandboxed host process with one Rust widget adds 1.2-1.4 MiB to its cgroup's
  `memory.current` (wasmi lazy and eager). wasmtime's Pulley interpreter was slower
  than wasmi in every timing (click 3.89 ms, compute 70.38 ms) and as large as
  wasmtime.

## Decision

Plugin logic is a core WebAssembly module per plugin, run by **wasmi** in sandboxed
**plugin host processes** (`plugin-host`, crate `host`): one **shared host** per browser
process for plugins without a sensitive capability, and one **dedicated host** per
loaded plugin whose manifest lists a sensitive capability, which runs that plugin alone.
Each plugin gets its own store and instance with a linear-memory limit (default 16 MiB,
at most 64 MiB) and a fuel budget per invocation. A host has no network, files or CEF;
it reaches the browser only through the `ipc` protocol, and the browser checks every
request against the plugin's grants.

- **Runtime: wasmi.** It is an interpreter (no executable memory, so the sandbox
  refuses `PROT_EXEC`), pure Rust, MIT or Apache-2.0 like the SDK, audited twice, with
  fuel and store limits built in. wasmtime is the measured alternative: if the spike
  shows wasmi too slow for the reference agent or a widget workload, the decision is
  revisited with numbers in `results/`, and the sandbox must then allow JIT memory.
  The spike found wasmi fast enough for plugins written in Rust: a widget re-renders a
  200-node tree in 1.00 ms (p50), against an invocation's 50 ms budget. Modules are
  translated lazily, which lowers module memory (264 against 644 KiB for the widget)
  and load time (2.80 against 3.83 ms) at no measured cost per delivery.
- **ABI: core module, JSON messages.** Four exports (`memory`, `nl_alloc`, `nl_start`,
  `nl_handle`) and five imports (`nl_send`, `nl_log`, two clocks, `nl_random`); no
  WASI, no component model. Requests and deliveries are the Rust types of the `ipc`
  crate, so the SDK's bindings are the host protocol's types (the product decision),
  and non-Rust authors get a JSON Schema exported from them. Nothing blocks inside an
  invocation: requests are answered by later deliveries.
- **Process: separate executable,** each host started on demand from a worker thread,
  with an empty environment and one socket, placed in its own cgroup under
  `<scope>/plugins` before it executes, exiting 10 s after its last instance unloads.
- **Placement:** decided from the manifest by grade (`plugins::placement::host_for`),
  required and optional capabilities alike, not from the grants held: a grant given
  while the plugin runs, or a keyring still locked, then never requires moving an
  instance between processes. A dedicated host is never reused for another plugin and
  refuses a second instance. Instance ids are unique across hosts, and a host that
  names an instance it does not run is killed.
- **Sandbox (Linux):** non-dumpable, `no_new_privs`, closed descriptors, resource
  limits and a seccomp allowlist are required (the host refuses to run without them);
  user, network, IPC and mount namespaces and an empty Landlock ruleset are added where
  the kernel allows, and their absence is shown. Other platforms: no plugin logic until
  a sandbox is designed for them; declarative contributions still work.
- **Licence:** `ipc`, `package`, the SDK and the protocol and manifest specification
  are MIT or Apache-2.0 at the user's choice, so plugins, SDKs in other languages and
  other tools can implement the protocol whatever the browser's own licence.
- **Broker:** the browser maps each request to the capability it needs with an
  exhaustive `match`, checks grant, scope, arguments and rate, and carries it out on the
  right thread. A malformed frame means a broken host, which is killed.
- **Kept from ADR 0005:** declared and graded capabilities, the event bus as
  implemented, notifications instead of hooks, menus and keymap as data, the
  component vocabulary, declarative contributions that need no code.
- **Dropped from ADR 0005:** the `plugin://` scheme, plugin pages and their
  `pluginQuery` router, windowless browsers, and Tier 2 surfaces.

Details: `docs/plugins/process-model.md`, `docs/plugins/ipc.md`,
`docs/plugins/host-api.md`.

## Consequences

- Plugins cost no process while unloaded, one shared process while any ordinary plugin
  is loaded, and one more process per loaded plugin with a sensitive capability;
  per-plugin cost is its linear memory and runtime structures (about 125 KiB per
  instance of the templates, plus the module's translation once per host), plus a
  host process for each dedicated host (1.2-1.4 MiB of `memory.current` with one
  widget loaded; `results/plugin-runtime-s1-2026-12-02/`).
- Isolation between plugins in the shared host rests on wasmi's memory safety, not on
  processes. A runtime escape there gives one plugin the other shared-host plugins'
  memory and lets it send requests as any of them, which is the union of their grants.
  That union never holds a sensitive capability, an agent session or a login handle,
  because plugins that list a sensitive capability run in hosts of their own. Secrets
  never enter any host, and sensitive operations need browser-drawn confirmation or a
  visible session.
- A plugin that lists an optional sensitive capability it was never granted still pays
  for a process of its own.
- An interpreter is slower than a JIT (about six times wasmtime on the compute
  benchmark: 24.77 against 4.18 ms); heavy computation in plugins is discouraged and
  bounded by fuel. For Rust modules fuel tracks time closely (3.0-3.7 million units
  per millisecond on the reference machine at 3.5 GHz). It does not for every guest
  (next item).
- Logic written in JavaScript needs an engine inside the sandbox. QuickJS-ng (through
  `rquickjs`), measured for a widget that re-renders the same 200-node tree:

  | Engine | Click, p50 | Compute, p50 | Memory |
  |---|---|---|---|
  | Compiled to WebAssembly, run by wasmi (lazy) | 24.92 ms | 529.16 ms | 552 KiB per instance, plus 1.4 MiB of translation per host |
  | The same module run by wasmtime (Cranelift) | 1.37 ms | 55.36 ms | 300 KiB per instance, plus 34 MiB compiling it, or a 3.6 MiB precompiled module |
  | Linked into the host natively | 0.63 ms | 28.75 ms | 282 KiB per instance; 844 KiB of `memory.current` for one more sandboxed host |

  Under wasmi, JavaScript runs 18 times slower than native QuickJS on the compute
  benchmark and 21 times slower than the same algorithm in Rust under wasmi. Its fuel
  per millisecond varies fifteenfold between workloads, so only a wall-clock bound
  limits its time. A tree at the 500-node limit would take about 60 ms per click if
  the time scales with the tree (an estimate, not measured), past the 50 ms budget.
  A native engine is 40 times faster per click. Isolation would then rest on the
  engine's C code and on the process sandbox. That holds only with one JavaScript
  plugin per host process, so that an engine compromise gains no other plugin's
  grants. The product owner chose the native engine (2026-12-02): one sandboxed host
  process per JavaScript plugin, never shared, source compiled inside the host (package
  bytecode is never loaded), `eval` and dynamic import removed, QuickJS's memory limit
  and an interrupt-handler deadline. This changes this ADR's isolation argument for
  JavaScript plugins and still needs review by both maintainers.
- The sandbox is ours to maintain: a seccomp list that must follow the runtime and the
  standard library, and two new dependencies to review (`seccompiler` or hand-written
  BPF, `landlock`). The spike's filter is hand-written classic BPF of 57 instructions;
  under it, with namespaces and an empty Landlock ruleset, wasmi needed eight system
  calls after the sandbox point, and no `clone` and no `PROT_EXEC`
  (`results/plugin-runtime-sandbox-2026-12-02/`).
- JSON across the ABI costs parsing time per message; message rates are bounded, so this
  is accepted. Decoding and validating a 200-node tree of about 18 KiB takes 0.31 ms
  in the host.
- Plugin authors cannot use browser JavaScript APIs; porting Chrome extensions means
  rewriting their logic (`docs/adr/0024-no-chrome-extension-runtime.md`).
- Revisit if: wasmi's throughput fails the measured workloads; a runtime escape is
  published for wasmi (which would argue for more plugins in hosts of their own); the
  host baseline, multiplied by the dedicated hosts, breaks the memory goal; or the
  component model becomes necessary for non-Rust authors.
