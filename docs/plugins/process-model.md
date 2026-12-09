# Plugins: process model, budgets and code layout

Status: proposed design. Decision record: `docs/adr/0018-wasm-plugin-host.md`.

## 1. Processes

| Process | Runs | Plugin role |
|---|---|---|
| Browser process | Rust, CEF UI and IO threads, worker threads | Owns every decision: manifests, grants, registry, broker, audit, network for plugins, automation sessions, handle tables. Never runs plugin code. |
| UI page renderer | The browser's SolidJS page, the top bar and the surface | Draws widgets, modals, menus, the install card and the hold-to-confirm sheet from data the browser sends. Never runs plugin code. |
| Web renderers | Tabs | Unchanged. Plugins reach page content only through the automation API, carried out by the browser. |
| Plugin hosts (`plugin-host`) | WASM runtime: the shared host with one instance per loaded ordinary plugin, a dedicated host with exactly one instance (section 1.1) | Runs plugin logic. No network, no files, no CEF, no display. Started on demand, exits when idle. |
| Helpers (`bus`, `device`, `runner`; proposed) | One resource each: a D-Bus connection, one device, one declared program (`docs/adr/0034-system-capabilities-brokered-by-the-browser.md`) | No plugin code. Started by the browser for a grant, killed when it is revoked; own cgroup leaves under `<scope>/plugins`. |

A plugin host is not a CEF subprocess: it is a separate executable built from the crate
`host`, like `sealer` (ADR 0008, amendment "TPM helper process"), so that the WASM
runtime is never linked into `browser` and no host maps `libcef.so`.

### 1.1 Shared and dedicated hosts

Every host is the same executable with the same sandbox. They differ in what they run:

- The **shared host**, at most one per browser process, runs the instances of every
  loaded plugin whose manifest lists no sensitive capability.
- A **dedicated host** runs the instance of one plugin whose manifest lists a sensitive
  capability ([permissions](permissions.md), section 2: `automation`,
  `credentials.fill`, and any capability graded sensitive later), as required or
  optional. It runs that plugin and nothing else: never another plugin, sensitive or
  not. Each such plugin that is loaded has its own. A plugin that lists a capability
  the catalog marks as running alone (`page.scripts`,
  `docs/adr/0035-plugins-that-modify-pages.md`) is placed the same way.

The reason is the shared host's weak point: isolation between its instances rests on the
WASM runtime, and an escape from one instance gives the union of the co-resident
plugins' grants ([threat-model](threat-model.md), section 4). Keeping every plugin with
a sensitive capability out of the shared host keeps agent sessions, element references
of agent tabs and login handles out of that union.

Placement follows the manifest, not the grants held at the moment: an optional
sensitive capability can be granted while the plugin is loaded, and sensitive grants
are honoured only while their keyring is unlocked (permissions, section 4.4). Deciding
from grants would mean moving a running instance between processes whenever either
changes; deciding from the manifest never does. A plugin that lists a sensitive
capability it was never granted therefore still runs alone. The decision is one pure
function, `plugins::placement::host_for(&Manifest) -> HostKind`, which asks the
capability catalog for each capability's grade, and whether the catalog marks it as
running alone, instead of naming capabilities, so a capability graded sensitive or
marked later is covered without changing it.

The number of plugin host processes is at most one plus the number of loaded plugins
with a sensitive or running-alone capability, and zero while no plugin with logic is loaded. There is no
further cap; each host exits when its instances are unloaded (section 5.2).

## 2. Starting a host

The browser starts a host from a worker thread (never the UI or IO thread) when an
instance must be loaded and the host it belongs in (section 1.1) does not run: the
shared host for an ordinary plugin, a new dedicated host for a plugin with a sensitive
capability. Every host is started the same way:

1. The executable is found next to the browser's (`current_exe()`), never through
   `PATH`. A missing or unreadable executable is an error shown on the plugins page.
2. The browser creates a Unix stream socket pair (`SOCK_CLOEXEC` on its end) and starts
   the host with an empty environment, stdin and stdout on `/dev/null`, stderr on a pipe
   the browser reads (bounded, see [developer-experience](developer-experience.md)),
   the socket as fd 3, and the arguments `--ipc-fd=3 --protocol=<n>`.
3. The child is placed into its host's cgroup under `<scope>/plugins` (section 7) before it
   executes the host (`clone3` with `CLONE_INTO_CGROUP` where the kernel has it,
   otherwise the child writes its own PID to `cgroup.procs` through a descriptor the
   parent opened before forking), so that every page the host allocates is charged
   there (CLAUDE.md, "cgroup charging").
4. The host sets up its sandbox (section 3) before it reads a byte from the socket, then
   waits for `Init` ([ipc](ipc.md), section 4). A host that does not answer `Init` within
   5 s is killed and reaped; the failure is shown.

Every host is always reaped. Its PID is never trusted for anything but signalling and
cgroup bookkeeping.

Placement rules, enforced by the supervisor in the browser:

- The browser sends `load` to the shared host only for plugins `host_for` places there,
  and to a dedicated host only once, for the plugin it was started for. A dedicated
  host whose plugin is unloaded is not reused for another plugin; it exits (section
  5.2).
- The host enforces its side too: `init` tells a dedicated host `max_instances: 1`, and
  a second `load` is a protocol violation that makes it exit with a non-zero code.
- Instance ids are unique across hosts ([ipc](ipc.md), section 3), and the browser
  accepts a message about an instance only from the host that runs it (ipc, section 6).

## 3. Sandbox (Linux)

Chromium's sandbox does not cover a process it did not launch, so every host, shared or
dedicated, builds its own from kernel facilities, in this order, before reading any
input (implemented in `crates/host`, `host::sandbox`; tests in `crates/host/tests/`):

| Step | Mechanism | Required | If unavailable |
|---|---|---|---|
| No new privileges | `prctl(PR_SET_NO_NEW_PRIVS, 1)` | yes | host exits |
| Close inherited descriptors | everything but 0, 1, 2, 3 (`close_range`) | yes | host exits |
| Namespaces | `unshare(CLONE_NEWUSER \| CLONE_NEWNET \| CLONE_NEWIPC \| CLONE_NEWUTS \| CLONE_NEWNS)`, ID maps, then an empty read-only root (`pivot_root` onto an empty tmpfs) | no (defence in depth) | runs; the plugins page says "plugin isolation is reduced: {reason}" |
| No capabilities | the ambient and bounding sets emptied (`PR_CAP_AMBIENT_CLEAR_ALL`, `PR_CAPBSET_DROP`), then the effective, permitted and inheritable sets (`capset`), and all five read back as empty | yes | host exits |
| Non-dumpable | `prctl(PR_SET_DUMPABLE, 0)` | yes | host exits; logic disabled with the reason |
| Filesystem | Landlock ruleset handling every access right with no rule (no path reachable) | no (defence in depth) | runs; same notice |
| Resource limits | `RLIMIT_CORE` 0, `RLIMIT_NOFILE` 16, `RLIMIT_FSIZE` 0; one malloc arena (`mallopt(M_ARENA_MAX, 1)`, see below) | yes | host exits |
| Worker threads | started here, after every step above and before the filter | yes | host exits |
| System calls | seccomp-bpf allowlist, `SECCOMP_RET_KILL_PROCESS` otherwise, installed with `SECCOMP_FILTER_FLAG_TSYNC` | yes | host exits; logic disabled |

The order follows from what the kernel refuses (`results/plugin-runtime-sandbox-2026-12-02/`,
kernel 7.1):
- Landlock (`EPERM`) and seccomp (`EACCES`) refuse to install without no-new-privileges,
  so it comes first.
- `unshare(CLONE_NEWUSER)` fails with `EINVAL` once the process has a second thread, so
  the namespaces come before the worker threads.
- The user namespace makes the host root inside it, with every capability over its own
  namespaces, which mounting the empty root needs. Nothing after that does, so every
  capability is dropped right after it. Emptying the bounding set needs `CAP_SETPCAP`;
  without a user namespace the host is an ordinary user without it, and its bounding set
  is left as inherited, which grants nothing under no-new-privileges (and `execve` is
  refused by the filter anyway).
- A process that is already non-dumpable cannot write its own `setgroups` and `uid_map`
  (`EACCES`), so non-dumpable comes after the namespaces. The window between start and
  that step is the time to set up the namespaces, before any input is read. The browser
  sends nothing but `init` before the host's `ready`, which follows the seal, and then
  reads `TracerPid` in `/proc/<pid>/status`: a host still traced, or whose status
  cannot be read, is killed before any plugin is loaded. The browser warns once when
  `kernel.yama.ptrace_scope` is 0 or Yama is missing (threat model, "Not covered").
- Landlock applies to the calling thread and the threads it creates afterwards, so it
  comes before the worker threads. The seccomp filter is installed last, with `TSYNC`,
  so that the threads already started are covered and no `clone` is needed after it.

The whole sequence took 1.4-1.9 ms in the spike (one sample per runtime option, a
diagnostic). On the maintainers' machine (Arch, kernel 7.1) unprivileged user
namespaces are enabled (`kernel.unprivileged_userns_clone` 1, no AppArmor restriction)
and Landlock reports ABI 9; a ruleset that grants nothing makes reading `/etc/hostname`
fail with `EACCES`. Other distributions were not checked (Ubuntu restricts
unprivileged user namespaces through AppArmor by default, so there the host is expected
to run with the reduced-isolation notice; UNVERIFIED).

The seccomp allowlist is what wasmi, glibc and the Rust standard library need in a
process whose threads all exist. It was measured with `strace -f` over every
integration test of the real host, two workers included, from the filter on
(`results/plugin-host-syscalls-2026-12-02/`); the spike's single-threaded host had
made `brk`, `mmap`, `munmap`, `mremap`, `rt_sigprocmask`, `getrandom`, `write` and
`exit_group` (`results/plugin-runtime-sandbox-2026-12-02/`). The list
(`host::sandbox::filter::ALLOWED`, with a reason per entry):

| Calls | Why |
|---|---|
| `read`, `write` | the socket (fd 3), and error lines on stderr |
| `brk`, `mmap`, `munmap`, `mremap` | the allocator: the one heap, and large blocks (linear memories, modules, bodies); `mmap` refused when it asks for `PROT_EXEC` |
| `futex` | locks and the workers' queues |
| `getrandom` | `nl_random`, as the system call itself |
| `clock_gettime` | the clocks when the vDSO falls back to the system call (not reached on the measuring machine, clock source `tsc`) |
| `exit_group` | exit |

Refused although processes usually need them, each with its reason:
- `exit`, `rt_sigprocmask`, `sigaltstack`: worker threads never end. A thread that
  panics and ends takes the host with it, which the browser handles as a crash.
- `rt_sigreturn`: no signal handler returns.
- `mprotect`, `pkey_mprotect`, `madvise`: protections never change, and glibc needs
  the other two only for per-thread arenas.
- `close`, `fcntl`: the socket is never closed.
- `recvmsg`, `sendmsg`: frames carry their attachments in-band, and no descriptor
  ever travels.

Three glibc behaviours shaped the list, and the host avoids each before the filter:
- A thread's first allocation and first hash map: every worker allocates and creates
  hash seeds when it starts.
- glibc 2.41's `getrandom` sets up vDSO state with `rt_sigprocmask`: `nl_random` makes
  the system call directly.
- glibc's per-thread arenas ask `sched_getaffinity` when created and read
  `/proc/sys/vm/overcommit_memory` with `openat` the first time they shrink. A worker
  freeing memory under the filter was killed with `SIGSYS`
  (`tests/sandbox.rs`, `a_worker_can_free_memory_under_the_filter`). The host limits
  malloc to one arena, so every thread allocates from the main heap (each thread still
  caches small blocks in its tcache); the cost of the shared lock is not measured.

No `clone`: every thread exists before the filter. `clone3` takes its flags through a
pointer, which seccomp cannot inspect, so it is answered with `ENOSYS`. The filter also
checks the architecture and refuses x32 system calls. A sweep over every other call
number below 1024 (`tests/sandbox.rs`) expects the kill; the kernel exempts only
`uretprobe` and `uprobe` from seccomp, which outside a probe trampoline raise `SIGILL`
or return an error. Not done: a test that removes each allowed call in turn and
expects the kill; the measurement above stands in for it, so an entry needed only on
another machine (another libc, clock source or kernel) is a crash there, not a silent
gap.

wasmtime would add `sigaltstack` per call, `memfd_create`, `fcntl` and `close` (the
module's copy-on-write memory image) and `rt_sigreturn` for traps raised as `SIGSEGV`;
the image is written to the memfd, so `RLIMIT_FSIZE` 0 kills it with `SIGXFSZ`.

Because the runtime is an interpreter (`docs/adr/0018-wasm-plugin-host.md`), the host
never needs writable-and-executable or newly executable memory, and the filter refuses
`PROT_EXEC` outright.

Dependencies: the filter is a hand-written classic BPF program
(`host::sandbox::filter`, run over every call number by an interpreter in its unit
tests), because `seccompiler`'s latest release, 0.5.0 of 2025-03-07, is older than the
dependency policy's 12 months; Landlock goes through the `landlock` crate (MIT or
Apache-2.0, 0.4.8 of 2026-11-20; crates.io, checked 2026-12-02).

Other platforms: no plugin host until a sandbox is designed for them. Declarative
contributions work; plugins with logic show "plugin logic is not supported on {os}" and
stay disabled. Never a silent no-op.

## 4. Inside the host

- **Runtime**: wasmi (ADR 0018), one `Engine`, one `Store` per instance with `StoreLimits`
  (linear memory, tables, one instance per store, trap on failed growth) and fuel
  metering (`host::wasm`). Details fixed by the implementation:
  - `memory.grow` past the limit traps as `memory` instead of returning -1, so a
    plugin that runs out of memory is reported, not left to handle a failure it
    rarely checks.
  - A table may hold 65,536 elements (one per function whose address is taken).
  - Every invocation (`nl_start`, `nl_handle`, and the `nl_alloc` calls that copy
    its input) gets the `load`'s fuel anew.
  - `nl_start` returning non-zero ends the load as `load_failed` with `trap`, and
    asking `nl_random` for more than 256 bytes traps as `other`.
  - `usage` is sent at most once per second per instance, with the fuel used since
    the last one; `memory_bytes` is the linear memory only, not the host's own
    allocations for the instance (translated code, the store).
- **Threads**: one thread reads and writes the socket; a fixed pool of worker threads
  runs instances, two in the shared host and one in a dedicated host (`init` sets it).
  An instance runs on one worker at a time; each invocation runs to completion (no
  blocking host functions, see [host-api](host-api.md), section 2).
- **Per instance**: a bounded inbox (64 messages); a message that does not fit is
  refused back to the browser as `Busy`, which the browser counts and, for events, turns
  into the bus's dropped-events notice.
- **Modules** arrive as bytes over IPC from the browser, which read them from the
  verified package and checked their hashes. The host never opens a file. A module is
  validated once per load and translated lazily (each function on its first call).
  Against eager translation that lowered the widget template's module memory from 644
  to 264 KiB, and its cold load from 3.83 to 2.80 ms. It added nothing measurable per
  delivery (`results/plugin-runtime-s1-2026-12-02/`). Those numbers are for wasmi's
  `CompilationMode::Lazy`, which also validates each function on its first call; the
  host uses `LazyTranslation`, which validates the whole module at load, so that an
  invalid function fails the load instead of a later delivery. Its cost against
  `Lazy` is UNVERIFIED.
- **No WASI.** The host offers only the functions in [host-api](host-api.md). A module
  importing anything else fails to link and the plugin is shown as failed with the
  missing import's name.
- **Code**: `host::sandbox` (section 3), `host::server` (the socket thread and the
  protocol state), `host::scheduler` (workers, inboxes, the `Runtime` trait),
  `host::abi` (per-instance guest bookkeeping: the 32 outstanding calls, guest
  message checks, log rate, usage), `host::wasm` (the wasmi `Runtime`) and `host::js`
  (the QuickJS-ng `Runtime`). The
  browser-side checks that answers arrive in order hold in the host too: `loaded` is
  sent before any request the guest made in `nl_start`; a `reply` or `net_chunk` for a
  call that is not outstanding is a protocol violation, found by the worker that runs
  the instance (the host exits non-zero; if the browser closes the socket first, it
  exits cleanly before the worker reaches it). Deliveries for an instance whose load
  failed are dropped until the browser unloads it.
- **The JavaScript host** (`plugin-host-js`, QuickJS-ng 0.18.0 through `rquickjs`,
  native, ADR 0018 Consequences and ADR 0030) is a second executable of the same crate
  (`src/main_js.rs`): one host process per JavaScript plugin, never shared, with the
  same `sandbox` steps in the same order, the same `server` loop and framing (generic
  over `scheduler::Runtime`; each executable passes its runtime as a `server::Engine`),
  and `host::js` as its `Runtime`. Its ABI is [host-api](host-api.md), section 1.1.
  Details fixed by the implementation:
  - **One instance on one worker.** The runtime starts one worker thread
    (`Runtime::WORKERS`), and `init` with any limits but `workers` 1 and
    `max_instances` 1 is a protocol violation (`Runtime::init`).
  - **Filter.** Each executable names its filter (`sandbox::Profile`). The JavaScript
    host's is measured on its own (`results/plugin-host-js-syscalls-2026-12-02/`) and
    needed no call beyond the WebAssembly host's list, so the two allow the same calls.
    glibc reads the time zone file on the first local-time conversion, which the filter
    would answer by killing the host; the runtime calls `tzset` before the sandbox, so
    every date uses the zone of the host's start.
  - **Source only.** The module must be UTF-8 text without C0 control characters other
    than tab, line feed, vertical tab, form feed and carriage return
    (`js::source::check`); QuickJS bytecode starts with its version byte (a control
    character), so a package's bytecode fails the load as `invalid_module`. The host
    compiles the source in a context of its own, the only one with QuickJS's `eval`
    intrinsic, and evaluates nothing there; the plugin's context gets that bytecode and
    has no `eval` intrinsic, so `eval`, `Function` and the constructors of async and
    generator functions throw. Every module name fails to resolve: a static import
    fails the load as `missing_import` with its name (QuickJS resolves imports while
    compiling), `import()` rejects.
  - **Memory.** QuickJS allocates through the host's allocator (`js::memory::Limited`,
    glibc's `malloc` under the load's `memory_mib`), not through QuickJS's own limit:
    QuickJS throws `null` instead of its out-of-memory error when it cannot allocate the
    error, and inside promise jobs it can lose the failure altogether. The allocator
    records every refusal, and an invocation during which one happened is a `memory`
    trap, even if the plugin caught the error. `usage.memory_bytes` is what the
    allocator holds (glibc's usable sizes), engine included.
  - **Time.** Fuel becomes a deadline: an invocation may run `fuel / fuel_per_ms_hint`
    milliseconds (`init`'s hint, at least 1 ms; 50 ms at the initial values). QuickJS's
    interrupt handler ends code past it with an exception the plugin cannot catch, and
    the host checks it between promise jobs, which run after `start` or `handle`
    returns, under the same deadline. Compiling the module is not under the deadline;
    evaluating it is. `usage.fuel_used` is the invocations' wall time at the hinted
    rate.
  - **Traps.** `fuel` and `memory` as above; `stack` for QuickJS's stack overflow
    (1 MiB of the worker's 2 MiB), including a promise rejected by one and never
    handled; `other` for any other uncaught exception, whose name and message are
    sent as an error log line. Other unhandled rejections are not traps. A load fails
    with `invalid_module` (not source, a syntax error, no `start` or `handle` function
    exported), `missing_import`, `memory`, `fuel` or `trap` (an exception while
    evaluating the module or in `start`, or a top-level `await` that never settles).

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

Each host has these rules on its own; nothing that happens to one host stops another.

- A host starts with its first instance and exits 10 s after its last instance was
  unloaded (initial value). A dedicated host therefore lives as long as its plugin's
  instance, plus those 10 s. A plugin set that wakes rarely costs no process most of
  the time.
- The browser sends `Ping` every 5 s to each running host; no `Pong` within 5 s, or a
  worker busy in one invocation for more than 2 s of wall time (fuel normally ends it
  long before), and that host is killed. The heartbeat names the instance each worker
  is running, so the browser can blame the right plugin.
- A host crash ends every instance in that host. In the shared host, the plugin that
  was running gets a failure and the others are reloaded on their next wake-up; three
  crashes of the shared host within 10 minutes disable the shared host's plugins for
  the session with a notice, since the cause may not be a plugin. A dedicated host runs
  one plugin, so its crash counts as that plugin's failure (three failures disable it,
  section 5.1); the other hosts keep running.
- The governor never freezes a host; it asks the hosts to unload idle instances, least
  recently used first across all hosts, before it discards background tabs. An
  instance with a visible modal or an active automation session is unloaded only when
  the user stops it.

## 6. Budgets (targets, not measurements)

These are design targets. Values marked as measured come from
`results/plugin-runtime-s1-2026-12-02/`. That run was on the reference machine (Ryzen
AI 7 350) on mains power, with the host pinned to one CPU at up to 3.5 GHz; on battery
this machine runs at most 2 GHz, which was not measured. The measurement work package
stores further runs in `results/` and replaces every value marked UNVERIFIED.

| Item | Target |
|---|---|
| Plugins installed, no logic loaded | No extra process. No measurable change in governed memory or idle CPU against no plugins (`tools/bench/memory.mjs`, mixed tab sets). |
| Declarative widget (component tree held by the browser, rendered by the UI page) | Bounded by the tree limits ([components](components.md)); browser-side cost per widget UNVERIFIED. |
| Declarative data source | One HTTPS request per refresh on the browser's network worker; no process. |
| Host process with no instance | Not running. |
| Host baseline while running (runtime, threads, buffers), per host | Measured without worker threads or a socket: 360 KiB governed (`Pss_Anon + Pss_Shmem`) for a sandboxed wasmi host with no module. With worker threads, UNVERIFIED. |
| Dedicated hosts | One more process, with its own baseline, per loaded plugin with a sensitive capability; none while such plugins are unloaded. Measured: 1.2-1.4 MiB of the cgroup's `memory.current` (kernel memory included) per sandboxed host with one widget loaded; with the agent template, UNVERIFIED. |
| Instance linear memory | Default limit 16 MiB; a manifest may declare up to 64 MiB (`limits.memory_mib`); above 16 MiB the install card says so. |
| Instance runtime overhead (translated code, tables) | Measured: 121-129 KiB governed per instance of the widget, logic and agent templates (the linear memory they touched included), plus the module's translation once per host (216-264 KiB lazily). Module size capped at 8 MiB. |
| Fuel per invocation | Sized so an invocation ends within 50 ms on the reference machine. Rust modules used 3.0-3.7 million fuel per millisecond (measured), so the initial value is 150 million. Exhaustion traps the invocation; three in a row fail the plugin. Fuel does not track time for every guest: QuickJS compiled to WebAssembly used 26 to 393 million per millisecond, probably because wasmi charges bulk memory operations by the byte. For such guests only the watchdog bounds time (section 5.2), and it is coarse: 2 s, and it kills the host. A JavaScript engine therefore needs a deadline of its own, such as QuickJS's interrupt handler. |
| Sustained CPU per plugin | At most 1 s of fuel-equivalent time per minute outside agent sessions; beyond that the plugin's timers and data refreshes are deferred and the plugins page says so. |
| All hosts together | `cpu.max` on `<scope>/plugins`, 50 % of one core outside agent sessions, 100 % during one (initial values; effect on responsiveness UNVERIFIED). Dedicated hosts share this budget; they do not add to it. |
| Idle wake-ups | Zero when no timer or refresh is due; minimum timer interval 60 s, minimum data refresh 5 min, except during agent sessions. |
| Menus, hotkeys, gestures, placements | No plugin round trip on the UI thread, by construction. |

## 7. Memory accounting (Linux)

- The hosts live in child cgroups of `<scope>/plugins`, itself a child of the
  browser's own scope (ADR 0001): `shared` for the shared host and `dedicated-<n>` for
  each dedicated host, with a number the browser assigns (never the plugin id, which
  comes from a package). Processes live only in these leaves, as cgroup v2 requires
  once `<scope>/plugins` enables controllers for its children.
- Each leaf's `memory.high` is the sum of its loaded instances' limits plus the host
  baseline, its `memory.max` that plus 25 %. A host killed at `memory.max` is reported
  as "plugin logic stopped: memory limit", and the instance that was growing (from the
  host's last report; in a dedicated host, its only instance) gets the failure.
- Per-plugin memory shown on the plugins page is the instance's linear memory size and
  runtime structures as the host reports them. The host is the only source of that
  number; a compromised host could misreport it, which only misleads the display, not
  the cgroup limit.
- The governor counts `<scope>/plugins`, all hosts together, inside the browser's
  budget (governed total as in CLAUDE.md, "Measurements").
- Other platforms: no plugin logic (section 3), so nothing to account.

## 8. Crate and module boundaries for the refactor

The code-quality refactor that precedes the platform has split `shell.rs` into modules
(section 8.2) and added a CodeQL baseline (`docs/code-quality.md`). What remains of it
should produce the boundaries below, so plugin work packages add code in the right
place.

### 8.1 New crates

| Crate | Kind | Holds | Depends on | Must not depend on |
|---|---|---|---|---|
| `ipc` | library, pure | Message types for browser to host and host to guest, the event kinds and payloads, frame codec (incremental, and over `Read`/`Write`), protocol limits, validation, schema export for non-Rust SDKs (not yet) | `serde`, `serde_json`, `ring` (attachment digests) | `cef`, `app`, anything with I/O of its own |
| `package` | library, pure | Manifest types and parser, package container reader and writer, Ed25519 signing and verification, marketplace index format, install URL parser, product-name constants (`URL_SCHEME`, `PACKAGE_EXTENSION`, signature domains) | `ipc`, `serde`, `serde_json`, `unicode-normalization`, `ed25519-dalek`, `sha2`, `argon2` and `chacha20poly1305` (publisher key files); the browser's catalogs are passed in (`manifest::Vocabulary`) | `cef`, `app`, `plugins` |
| `plugins` | library | Browser-side plugin logic without CEF: contribution registry, grant store and consent text, broker table (`required_capability`), rate limits, audit log, lifecycle state machine, host placement (`host_for`), host supervisor for the shared and dedicated hosts (spawning through an injected launcher), handle tables, placement validation, data-source scheduler; moves in `events.rs`, `bus.rs` and `components.rs` from `app` | `ipc`, `package` | `cef` (CEF work is done by `app` through traits) |
| `host` | executable `plugin-host` and library | Sandbox setup, wasmi runtime, scheduler, ABI glue | `ipc`, `wasmi`, `landlock`, `libc`, `serde_json` | `cef`, `package` (it never sees packages, only module bytes) |
| `sdk` | library for authors | Guest-side ABI glue, typed API, macros, test harness | `ipc` (guest feature) | everything browser-side |
| `devkit` | executable (name provisional, from the product name) | Author and marketplace CLI: new, build, pack, sign, check, dev, port, marketplace | `package`, `ipc` | `cef` |

`ipc`, `package`, `sdk`, `devkit` and `host` are licensed MIT or Apache-2.0 at the
user's choice, so that authors and other tools can use them whatever the browser's
licence. The licence of `plugins` and the rest of the browser is not decided yet
(`README.md`).

`ipc` and `package` now live in uqlock/commons, and `devkit` in uqlock/devkit, with its
marketplace commands in uqlock/marketmaker (ADR 0074).

`plugins` holds one capability catalog (`capabilities.rs`), shared by events and
components ([permissions](permissions.md)). `menus.rs`,
`actions.rs` and `keymap.rs` stay in `app` (they depend on `commands::Command`) and
accept plugin contributions through types from `plugins`.

### 8.2 Shell modules

`shell.rs` is already split into modules under `crates/app/src/shell/` (`CLAUDE.md`,
repository map): the state, the `Command` dispatch table with its handlers per domain,
the window and layout, the UI page bridge and `UiState`, tab views and the CEF handler
families, the overlay and surface, menus, site cards, passwords and the inspector. The
platform adds two modules beside them:

| Module | Holds |
|---|---|
| `plugins.rs` (new) | carrying out broker requests on the UI thread; emitting `contribution.*` events |
| `automation.rs` (new) | DevTools sessions for automated tabs, element references, input |

They follow the rules of the existing modules: handler state stays small, and no
`RefCell` borrow is held across a CEF call (CLAUDE.md, "Re-entrancy").

### 8.3 Cross-cutting cleanup that the platform relies on

- One way to post work to the UI thread and one worker facility for blocking jobs, so
  the plugin IO thread, the network worker and the automation code do not each invent
  their own.
- One DevTools-protocol client for browser-held sessions (`devtools.rs` today serves
  snapshots, freezing and site cards); automation uses it.
- Fuzz targets (`cargo fuzz`, development only, not shipped) for the `ipc` frame
  decoder, the manifest parser, the package reader and the index parser. The CodeQL
  baseline over the workspace exists (`docs/code-quality.md`).
