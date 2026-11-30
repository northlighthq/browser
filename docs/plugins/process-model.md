# Plugins: process model, budgets and code layout

Status: proposed design. Decision record: `docs/adr/NNNN-wasm-plugin-host.md`.

## 1. Processes

| Process | Runs | Plugin role |
|---|---|---|
| Browser process | Rust, CEF UI and IO threads, worker threads | Owns every decision: manifests, grants, registry, broker, audit, network for plugins, automation sessions, handle tables. Never runs plugin code. |
| UI page renderer | The browser's SolidJS page, the top bar and the surface | Draws widgets, modals, menus, the install card and the hold-to-confirm sheet from data the browser sends. Never runs plugin code. |
| Web renderers | Tabs | Unchanged. Plugins reach page content only through the automation API, carried out by the browser. |
| Plugin host (`plugin-host`) | WASM runtime with one instance per loaded plugin | Runs plugin logic. No network, no files, no CEF, no display. Started on demand, exits when idle. |

There is one plugin host process per browser process, whatever the number of plugins.
It is not a CEF subprocess: it is a separate executable built from the crate `host`,
like `sealer` (ADR 0008, amendment "TPM helper process"), so that the WASM runtime is
never linked into `browser` and the host never maps `libcef.so`.

## 2. Starting the host

The browser starts the host from a worker thread (never the UI or IO thread) when an
instance must be loaded and no host runs:

1. The executable is found next to the browser's (`current_exe()`), never through
   `PATH`. A missing or unreadable executable is an error shown on the plugins page.
2. The browser creates a Unix stream socket pair (`SOCK_CLOEXEC` on its end) and starts
   the host with an empty environment, stdin and stdout on `/dev/null`, stderr on a pipe
   the browser reads (bounded, see [developer-experience](developer-experience.md)),
   the socket as fd 3, and the arguments `--ipc-fd=3 --protocol=<n>`.
3. The child is placed into the plugin cgroup (`<scope>/plugins`, section 6) before it
   executes the host (`clone3` with `CLONE_INTO_CGROUP` where the kernel has it,
   otherwise the child writes its own PID to `cgroup.procs` through a descriptor the
   parent opened before forking), so that every page the host allocates is charged
   there (CLAUDE.md, "cgroup charging").
4. The host sets up its sandbox (section 3) before it reads a byte from the socket, then
   waits for `Init` ([ipc](ipc.md), section 4). A host that does not answer `Init` within
   5 s is killed and reaped; the failure is shown.

The host is always reaped. Its PID is never trusted for anything but signalling and
cgroup bookkeeping.

## 3. Sandbox (Linux)

Chromium's sandbox does not cover a process it did not launch, so the host builds its
own from kernel facilities, in this order, before reading any input:

| Step | Mechanism | Required | If unavailable |
|---|---|---|---|
| Non-dumpable | `prctl(PR_SET_DUMPABLE, 0)` | yes | host exits; logic disabled with the reason |
| No new privileges | `prctl(PR_SET_NO_NEW_PRIVS, 1)` | yes | host exits |
| Close inherited descriptors | everything but 0, 1, 2, 3 | yes | host exits |
| Resource limits | `RLIMIT_CORE` 0, `RLIMIT_NOFILE` 16, `RLIMIT_FSIZE` 0 | yes | host exits |
| Namespaces | `unshare(CLONE_NEWUSER \| CLONE_NEWNET \| CLONE_NEWIPC \| CLONE_NEWNS)` then an empty mount view | no (defence in depth) | runs; the plugins page says "plugin isolation is reduced: {reason}" |
| Filesystem | Landlock ruleset handling every access right with no rule (no path reachable) | no (defence in depth) | runs; same notice |
| System calls | seccomp-bpf allowlist, `SECCOMP_RET_KILL_PROCESS` otherwise | yes | host exits; logic disabled |

The seccomp allowlist is what the runtime and the Rust standard library need for an
already-started process: `read`, `write`, `recvmsg`, `sendmsg` (only fd 3 and the stderr
pipe), `mmap`, `munmap`, `mremap`, `madvise`, `brk`, `mprotect` (all three without
`PROT_EXEC`), `futex`, `clock_gettime`, `clock_nanosleep`, `getrandom`, `sched_yield`,
`rt_sigreturn`, `rt_sigprocmask`, `sigaltstack`, `exit`, `exit_group`, `clone` with
thread flags only, `set_robust_list`, `rseq`. `clone3` takes its flags through a pointer,
which seccomp cannot inspect, so it is answered with `ENOSYS` and the C library falls
back to `clone`. The worker threads are created before the filter is installed, so even
`clone` may be droppable if the start order allows (UNVERIFIED). No `socket`, `connect`, `open`, `openat`, `execve`, `ptrace`, `process_vm_*`,
`bpf`, `io_uring_*`, `userfaultfd`, `perf_event_open`. The exact list is produced by the
sandbox work package from `strace -f` of the host under the test plugins and kept as a
constant with a comment per entry; a test runs the host with each removed call and
expects the kill.

Because the runtime is an interpreter (`docs/adr/NNNN-wasm-plugin-host.md`), the host
never needs writable-and-executable or newly executable memory, and the filter refuses
`PROT_EXEC` outright.

Dependencies: `seccompiler` (Apache-2.0, from Firecracker) or a hand-written BPF
program, and the `landlock` crate (MIT or Apache-2.0). Each is a dependency decision
under the dependency policy, made in the sandbox work package.

Other platforms: no plugin host until a sandbox is designed for them. Declarative
contributions work; plugins with logic show "plugin logic is not supported on {os}" and
stay disabled. Never a silent no-op.

## 4. Inside the host

- **Runtime**: wasmi (ADR), one `Engine`, one `Store` per instance with `StoreLimits`
  (linear memory, tables, one instance per store, trap on failed growth) and fuel
  metering.
- **Threads**: one thread reads and writes the socket; a fixed pool of two worker
  threads runs instances. An instance runs on one worker at a time; each invocation
  runs to completion (no blocking host functions, see [host-api](host-api.md),
  section 2).
- **Per instance**: a bounded inbox (64 messages); a message that does not fit is
  refused back to the browser as `Busy`, which the browser counts and, for events, turns
  into the bus's dropped-events notice.
- **Modules** arrive as bytes over IPC from the browser, which read them from the
  verified package and checked their hashes. The host never opens a file. A module is
  validated and translated once per load; lazy translation (translate functions on
  first call) is used if it lowers memory (UNVERIFIED, measured in the spike).
- **No WASI.** The host offers only the functions in [host-api](host-api.md). A module
  importing anything else fails to link and the plugin is shown as failed with the
  missing import's name.

## 5. Lifecycle

### 5.1 Plugin states

| State | Entered when | Cost |
|---|---|---|
| Installed, disabled | User disabled it, or it failed three times | Manifest and install record in memory |
| Enabled, unloaded | Enabled; no instance | Contributions in the registry; widgets shown from their last tree; declarative data sources refresh in the browser |
| Loading | A wake-up: a subscribed event with `wake: true`, a command, a component action, a timer, a data result for a logic widget, an agent session start | Module sent, instance created |
| Loaded | `start` returned | The instance's linear memory and runtime structures |
| Unloading | 30 s without an invocation, pending request, open modal, timer due within 30 s or active automation session; or the governor asks | Instance dropped; its memory is freed in the host |
| Failed | Trap, fuel exhausted three times in a row, memory limit, invalid request flood, validation error, missing import | Instance dropped; reason shown |

- Events with `wake: false` are dropped while the plugin is unloaded; events with
  `wake: true` load it and are queued until `start` returned. Wake-ups are rate-limited
  per plugin (initially 6 per minute); beyond that, events are dropped and counted.
- State that must survive unloading goes to plugin storage
  ([storage-and-network](storage-and-network.md)); plugins are written for frequent
  unloading, as service workers are.
- Three failures within 10 minutes disable the plugin until the user re-enables it.

### 5.2 Host states

- The host starts with the first instance and exits 10 s after the last instance was
  unloaded (initial value). A plugin set that wakes rarely therefore costs no process
  most of the time.
- The browser sends `Ping` every 5 s while the host runs; no `Pong` within 5 s, or a
  worker busy in one invocation for more than 2 s of wall time (fuel normally ends it
  long before), and the host is killed. The heartbeat names the instance each worker is
  running, so the browser can blame the right plugin.
- A host crash ends every instance. The plugin that was running gets a failure; the
  others are reloaded on their next wake-up. Three host crashes within 10 minutes
  disable plugin logic for the session with a notice, since the cause may not be a
  plugin.
- The governor never freezes the host; it asks it to unload idle instances, least
  recently used first, before it discards background tabs. An instance with a visible
  modal or an active automation session is unloaded only when the user stops it.

## 6. Budgets (targets, not measurements)

These are design targets. None is measured yet; the measurement work package stores
runs in `results/` and replaces every value marked UNVERIFIED.

| Item | Target |
|---|---|
| Plugins installed, no logic loaded | No extra process. No measurable change in governed memory or idle CPU against no plugins (`tools/bench/memory.mjs`, mixed tab sets). |
| Declarative widget (component tree held by the browser, rendered by the UI page) | Bounded by the tree limits ([components](components.md)); browser-side cost per widget UNVERIFIED. |
| Declarative data source | One HTTPS request per refresh on the browser's network worker; no process. |
| Host process with no instance | Not running. |
| Host baseline while running (runtime, threads, buffers) | UNVERIFIED; measured in the spike, budget set from it. |
| Instance linear memory | Default limit 16 MiB; a manifest may declare up to 64 MiB (`limits.memory_mib`); above 16 MiB the install card says so. |
| Instance runtime overhead (translated code, tables) | UNVERIFIED; module size capped at 8 MiB. |
| Fuel per invocation | Sized so an invocation ends within 50 ms on the reference machine; the fuel value is set from measurement (UNVERIFIED). Exhaustion traps the invocation; three in a row fail the plugin. |
| Sustained CPU per plugin | At most 1 s of fuel-equivalent time per minute outside agent sessions; beyond that the plugin's timers and data refreshes are deferred and the plugins page says so. |
| Whole host | cgroup `cpu.max` 50 % of one core outside agent sessions, 100 % during one (initial values; effect on responsiveness UNVERIFIED). |
| Idle wake-ups | Zero when no timer or refresh is due; minimum timer interval 60 s, minimum data refresh 5 min, except during agent sessions. |
| Menus, hotkeys, gestures, placements | No plugin round trip on the UI thread, by construction. |

## 7. Memory accounting (Linux)

- The host lives in `<scope>/plugins`, a child cgroup of the browser's own scope
  (ADR 0001). Its `memory.high` is the sum of the loaded instances' limits plus the host
  baseline, its `memory.max` that plus 25 %. A host killed at `memory.max` is reported
  as "plugin logic stopped: memory limit", and the instance that was growing (from the
  host's last report) gets the failure.
- Per-plugin memory shown on the plugins page is the instance's linear memory size and
  runtime structures as the host reports them. The host is the only source of that
  number; a compromised host could misreport it, which only misleads the display, not
  the cgroup limit.
- The governor counts the host's cgroup inside the browser's budget (governed total as
  in CLAUDE.md, "Measurements").
- Other platforms: no plugin logic (section 3), so nothing to account.

## 8. Crate and module boundaries for the refactor

The refactor that precedes the platform should produce these boundaries, so plugin work
packages add code in the right place instead of growing `shell.rs` (11,606 lines).

### 8.1 New crates

| Crate | Kind | Holds | Depends on | Must not depend on |
|---|---|---|---|---|
| `ipc` | library, pure | Message types for browser to host and host to guest, frame codec over `Read`/`Write`, protocol limits, validation, schema export for non-Rust SDKs | `serde`, `serde_json` | `cef`, `app`, anything with I/O of its own |
| `package` | library, pure | Manifest types and parser, package container reader and writer, Ed25519 signing and verification, marketplace index format, install URL parser, product-name constants (`URL_SCHEME`, `PACKAGE_EXTENSION`, signature domains) | `ipc`, `serde`, `ring` | `cef`, `app` |
| `plugins` | library | Browser-side plugin logic without CEF: contribution registry, grant store and consent text, broker table (`required_capability`), rate limits, audit log, lifecycle state machine, host supervisor (spawning through an injected launcher), handle tables, placement validation, data-source scheduler; moves in `events.rs`, `bus.rs` and `components.rs` from `app` | `ipc`, `package` | `cef` (CEF work is done by `app` through traits) |
| `host` | executable `plugin-host` | Sandbox setup, wasmi runtime, scheduler, ABI glue | `ipc`, `wasmi`, sandbox crates | `cef`, `package` (it never sees packages, only module bytes) |
| `sdk` | library for authors | Guest-side ABI glue, typed API, macros, test harness | `ipc` (guest feature) | everything browser-side |
| `devkit` | executable (name provisional, from the product name) | Author and registry CLI: new, build, pack, sign, check, dev, port, registry | `package`, `ipc` | `cef` |

`components.rs` and `events.rs` each define a `Capability` enum today; the move into
`plugins` merges them into one catalog ([permissions](permissions.md)). `menus.rs`,
`actions.rs` and `keymap.rs` stay in `app` (they depend on `commands::Command`) and
accept plugin contributions through types from `plugins`.

### 8.2 `shell.rs` split

Proposed modules under `crates/app/src/shell/`, along the lines the file already has
(state structs, `wrap_*!` handler groups, `run(Command)`):

| Module | Takes from `shell.rs` |
|---|---|
| `mod.rs` | `Shell`, the thread-local state, `run(Command)` dispatch only |
| `window.rs` | window and panel delegates, layout, corners, title bar |
| `bridge.rs` | `UiQueryHandler`, `Bridge`, `UiState` and its parts |
| `tabs.rs` | `TabEntry`, tab clients and their life span, load, request and resource handlers |
| `surface.rs` | `SurfaceUse`, snapshots, adopting the surface |
| `sitecards.rs` | `OpenCard`, cookie visits, SSL status |
| `downloads.rs`, `find.rs`, `permissions.rs`, `suggest.rs`, `dock.rs` | their handlers and state |
| `passwords.rs` | exists |
| `plugins.rs` (new) | carrying out broker requests on the UI thread; emitting `contribution.*` events |
| `automation.rs` (new) | DevTools sessions for automated tabs, element references, input |

Rules for the split: one logical move per commit with no behaviour change; the
end-to-end tests pass after each; handler state stays small; no `RefCell` borrow
across a CEF call (CLAUDE.md, "Re-entrancy").

### 8.3 Cross-cutting cleanup that the platform relies on

- One way to post work to the UI thread and one worker facility for blocking jobs, so
  the plugin IO thread, the network worker and the automation code do not each invent
  their own.
- One DevTools-protocol client for browser-held sessions (`devtools.rs` today serves
  snapshots, freezing and site cards); automation uses it.
- CodeQL baseline over the workspace, and fuzz targets (`cargo fuzz`, development only,
  not shipped) for the `ipc` frame decoder, the manifest parser, the package reader and
  the index parser.
