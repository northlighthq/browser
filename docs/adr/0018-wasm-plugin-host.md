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

  Footprint (binary size, resident memory per instance, start-up time) is UNVERIFIED
  for all of them on this project's machines; the first work package measures wasmi
  and wasmtime on the same test plugins.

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
  per-plugin cost is its linear memory and runtime structures, plus a host baseline for
  each dedicated host (UNVERIFIED until measured).
- Isolation between plugins in the shared host rests on wasmi's memory safety, not on
  processes. A runtime escape there gives one plugin the other shared-host plugins'
  memory and lets it send requests as any of them, which is the union of their grants.
  That union never holds a sensitive capability, an agent session or a login handle,
  because plugins that list a sensitive capability run in hosts of their own. Secrets
  never enter any host, and sensitive operations need browser-drawn confirmation or a
  visible session.
- A plugin that lists an optional sensitive capability it was never granted still pays
  for a process of its own.
- An interpreter is slower than a JIT; heavy computation in plugins is discouraged
  and bounded by fuel.
- The sandbox is ours to maintain: a seccomp list that must follow the runtime and the
  standard library, and two new dependencies to review (`seccompiler` or hand-written
  BPF, `landlock`).
- JSON across the ABI costs parsing time per message; message rates are bounded, so this
  is accepted (UNVERIFIED, measured in the spike).
- Plugin authors cannot use browser JavaScript APIs; porting Chrome extensions means
  rewriting their logic (`docs/adr/0024-no-chrome-extension-runtime.md`).
- Revisit if: wasmi's throughput fails the measured workloads; a runtime escape is
  published for wasmi (which would argue for more plugins in hosts of their own); the
  host baseline, multiplied by the dedicated hosts, breaks the memory goal; or the
  component model becomes necessary for non-Rust authors.
