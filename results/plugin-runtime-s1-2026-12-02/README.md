# Plugin runtime: wasmi, wasmtime and QuickJS (2026-12-02)

Measures the plugin host's runtime options with the spike in `spikes/plugin-runtime/`:
- wasmi with eager and with lazy translation;
- wasmtime with Cranelift, and with its Pulley interpreter;
- for widget logic written in JavaScript, QuickJS-ng compiled to WebAssembly under
  each of those runtimes, and QuickJS-ng linked into the host natively.

Driver: `node spikes/plugin-runtime/run.mjs --name plugin-runtime-s1` at commit
`caaaf9c`. Only the driver changed since `30bdada`, whose sources built the binaries
(`spikes/plugin-runtime/build.sh`).

Memory figures are the host process's own `Pss_Anon + Pss_Shmem` (the governed figure
of `../README.md`) unless stated. Times are wall-clock milliseconds inside the host,
with the host pinned to one CPU.

## Result

| | wasmi (lazy) | wasmtime (Cranelift) | Pulley | native QuickJS |
|---|---|---|---|---|
| Host executable, stripped (bytes; no runtime: 454,272) | 2,678,792 | 11,024,648 | 11,132,040 | 2,803,664 |
| Host baseline, no module (KiB; with the sandbox) | 352 (360) | 500 (504) | 508 (512) | 196 (200) |
| Rust widget: per instance / module once (KiB) | 129 / 264 (eager: 129 / 644) | 60 / 6,568 | 64 / 7,492 | |
| Rust logic, agent: per instance (KiB) | 124, 121 | 24, 28 | 32, 34 | |
| JavaScript widget: per instance / module once (KiB) | 552 / 1,428 (eager: 552 / 4,536) | 300 / 34,416 | 313 / 36,572 | 282 / none |
| Rust widget load, cold, total (ms) | 2.80 (eager: 3.83) | 144.68 (cached: 0.65) | 148.85 (cached: 7.23) | |
| JavaScript widget load, cold, total (ms) | 42.88 | 1,344.19 (cached: 3.19) | 1,403.65 (cached: 80.88) | 1.24 |
| Rust widget click → 200-node tree (ms, p50 / p95) | 1.00 / 1.03 | 0.19 / 0.19 | 3.89 / 4.11 | |
| JavaScript widget click → 200-node tree (ms, p50 / p95) | 24.92 / 25.24 | 1.37 / 1.43 | 61.36 / 61.81 | 0.63 / 0.64 |
| Compute benchmark, Rust (ms, p50) | 24.77 (eager build) | 4.18 | 70.38 | |
| Compute benchmark, JavaScript (ms, p50) | 529.16 (eager build) | 55.36 | 1,255.47 | 28.75 |
| One more sandboxed host process with one JavaScript widget (KiB, memory.stat) | 5,215 | | | 844 |

Further results:
- **Checking a guest's output.** The host decodes and validates the widget's ~18 KiB
  tree (`ipc` `GuestCall` and `plugins::components`) in 0.31 ms p50.
- **Double interpretation.** JavaScript inside wasmi is 18.4 times slower than native
  QuickJS on the compute benchmark (529.16 / 28.75 ms). It is 21.4 times slower than the
  same algorithm in Rust under wasmi (529.16 / 24.77 ms). A click re-render costs 39
  times the native time (24.92 / 0.63 ms). Under wasmtime the same JavaScript is 1.9
  times native QuickJS on compute and 2.2 times on a click.
- **Lazy translation.** In wasmi it costs nothing per delivery. It cuts module memory
  and load time, and moves part of the module's cost to the first instance (intercept
  of the slope: Rust widget 275 KiB lazy against 50 eager; JavaScript 1,649 against
  62). The module plus its first instance (module + intercept + slope) take, for one
  Rust widget, about 668 KiB lazy against 823 eager. For the QuickJS module they take
  about 3,629 KiB against 5,150.
- **Precompiled bytecode and a Wizer snapshot.** Neither changes the per-instance cost
  in wasmi. Bytecode (`js-bc`) saves 3-6 ms of load. The snapshot (`js-wizer`) saves
  5-10 ms but costs more memory per instance in wasmi (723 against 552 KiB): its
  data segment initialises the whole heap. Under wasmtime it costs less (272 against
  300 KiB), since wasmtime maps the image copy-on-write.
- **Fuel against time.** Fuel per millisecond is stable for Rust modules: about 3.0
  million per ms for a click (2,943,030 fuel in 0.97 ms) and 3.7 million on compute
  (92,035,953 in 24.77 ms). It is not stable for QuickJS in wasmi: 25.7 million per ms
  on a click (640,394,621 in 24.87 ms) and 393 million per ms on compute
  (208,127,650,818 in 529.16 ms). wasmi 2.0.5 charges `memory.copy`, `memory.fill`,
  `memory.init` and `memory.grow` by the number of bytes (`wasmi_core` `fuel.rs`,
  `fuel_for_copying_bytes`). The C code of QuickJS copies and clears memory much more
  than the Rust guests do, which is the likely cause; it was not profiled. A fuel
  budget therefore bounds a QuickJS guest's time only loosely.

## Method

Each step runs `rtbench` (one binary per option, copied to `~/.cache/nl-spike-rt/`) in
a fresh process unless stated otherwise.

- **Sizes**: file sizes of the hosts, before and after `strip`, and of the guest
  modules.
- **Baseline**: `rtbench baseline` creates the engine and the linker with every import,
  loads no module and reads `/proc/self/smaps_rollup`. 10 processes per option, without
  and with the sandbox (`--sandbox kill`: namespaces, Landlock, rlimits, seccomp).
- **Instances**: one process compiles the module once, then loads N instances. Each
  instance is started and given its first delivery. The process reads its memory after
  the compilation (`module once`) and after the N instances; N = 1, 10, 50, 3
  processes each. The per-instance figure is the least-squares slope of the added
  governed memory over N (9 points); the intercept is in `run.json`. The instance memory
  limit is 16 MiB for Rust guests and 64 MiB for JavaScript guests; `linearBytesPerInstance`
  is the linear memory each instance had reserved. No step used swap (`maxSwapPss` 0).
- **Processes**: in a transient systemd user scope, start N idle hosts (N = 1, 8, 24;
  2 repetitions). Each host has the sandbox and one instance with its first delivery,
  and waits on a pipe. The step reads the scope's `memory.stat`. The figure is the
  slope over N of `memory.current`; `anon`, `kernel`, `pagetables` and the other fields
  are in `run.json`.
- **Load**: the phases of loading a plugin:
  - compile (module translation);
  - instantiate;
  - script: for JavaScript, evaluating the widget's source (4,474 bytes) or loading
    its bytecode (8,795 bytes);
  - start (`nl_start`);
  - first delivery (the data delivery that makes the widget render).

  Cold is 20 fresh processes with one load each. Warm is 31 loads in one process,
  without the first. Cached is wasmtime and Pulley deserializing a module compiled
  once beforehand (`compiledBytes` is the compiled module's size); 20 processes.
- **Deliver**: widgets alternate a click (`component_action` on a row, a re-render of
  the 200-node tree, ~18 KiB of JSON out) and a data refresh (2,619 bytes in, the tree
  out). `logic` gets batches of browser events and `agent` gets model replies with an
  attachment (39,756 bytes out). Each output is checked by the host as the browser would
  check it. 3 processes × 200 deliveries; the first two of each process are dropped.
  That leaves 297 clicks and 297 refreshes per widget, and 594 deliveries for `logic`
  and `agent`.
- **Compute**: one guest call with n = 200,000. It runs a sieve, sorts n/8 numbers,
  does a JSON round trip of n/200 objects and hashes the result, the same algorithm in
  Rust and in JavaScript. Every option returns the same checksum, 2807563343. 6 calls
  per option in one process; the first is dropped, leaving 5.
- **Statistics**: p50 and p95 by nearest rank (samples sorted ascending, element
  `ceil(q·n) − 1`). No confidence intervals were computed. With n = 5 (compute) the
  p95 is the maximum.

## Machine and conditions

- **Hardware and system**:
  - AMD Ryzen AI 7 350 (16 CPUs, SMT pairs n and n+8), 30.4 GiB RAM;
  - Arch Linux, kernel `7.1.9-arch1-2`;
  - zram swap of 15.2 GiB (zstd; 2.1 GiB in use), zswap off, MGLRU on (`0x0007`);
  - no GPU involved.
- **Power and frequency**: on mains power (`ACAD` online). `amd-pstate-epp` (active),
  governor `performance`, EPP `performance`, platform profile `performance`, maximum
  frequency 3.51 GHz.
- **Toolchain**: rustc 1.99.1, node v26.8.0.
- **Runtimes**:
  - wasmi 2.0.5 (features `stable`, `std`, `validate`, `auto-dispatch`);
  - wasmtime 51.0.0 (`runtime`, `cranelift`, `std`; Pulley as target `pulley64`);
  - wasmtime-wizer 51.0.0;
  - rquickjs 0.15.0, which bundles QuickJS-ng.
- **Placement**:
  - every `rtbench` process ran with `taskset -c 3` (CPU 3; SMT sibling 11, not
    reserved);
  - no `cpu.max` limit at any level of the driver's cgroup chain (`max 100000`), cpuset
    0-15.
  - This machine's process manager (`procmgrd`) moves programs whose path contains
    `node` to the odd CPUs, which is why the CPU is odd. It also lowers the priority of
    programs whose path contains `browser` or `idea`, which is why the binaries run
    from a copy outside the repository. `environment.childPlacement` shows each child's
    cgroup, `Cpus_allowed_list` 3 and nice 0.
- **Gates**, from the driver's header:
  - the memory steps (baseline, instances, processes) ran on mains power with
    load1 < 4;
  - the timing steps (load, deliver, compute) started only on mains power with
    load1 < 1.0 and no `cargo` or `rustc` running.

  All six steps passed their gate (`conditions[].gate` is `quiet`); none timed out.
  The gate is checked only when a step starts. The load during each step, below,
  rose above the gate's limit during the load and deliver steps.

Other programs running during the measurements (`conditions[].before.top` and
`after.top`, names only):
- an idle debug build of this browser (9 processes, about 1 % CPU) from another
  checkout, a test window left open;
- the desktop session: a Firefox instance, `vesktop` and terminals, each under 7 % CPU.
- **Baseline and instances**: a `dotnet` process used one core (93-97 %). Load1 was
  2.52 before and 3.24 after.
- **Load**: a .NET build server (`VBCSCompiler`, then `dotnet`) used 10-22 % of a core.
  Load1 went from 0.89 to 2.97.
- **Deliver**: `VBCSCompiler` used about 14 %, and a test run (`Framea.Tests`, 56 %)
  was seen at the end. Load1 went from 0.58 to 1.62.
- **Compute**: `VBCSCompiler` used 12 %. Load1 was 0.78 before and 0.83 after.

These processes ran on other CPUs; nothing else was pinned to CPU 3, though the
scheduler may place work on its sibling, CPU 11. Spread of the timings:
- Deliveries and compute: p95 within 10 % of p50, except Pulley with JavaScript
  loaded from bytecode (click 61.33 / 80.07 ms, refresh 64.62 / 84.40 ms) and the host
  check (0.31-0.46 ms p50, p95 up to 50 % higher).
- Load phases under 1 ms (instantiate, start, lazy compile): p95 up to three times
  p50.
- Some long cold loads: p95 up to 47 % above p50. Examples are wasmtime compiling the
  QuickJS module (1.34 / 1.97 s) and Pulley loading cached JavaScript (80.88 /
  106.13 ms).

Treat those p95 values as disturbed. The p50 values agree across the `js`, `js-bc` and
`js-wizer` variants of each runtime.

## Not measured

- **Module memory after wasmtime deserializes a precompiled module.** The instances
  step compiles; the 5-35 MiB "module once" figures are Cranelift's compilation in the
  process. Loading a precompiled module instead was timed only (`*-cached`).
- **Battery power and lower frequencies.** This machine on battery runs in the
  low-power profile at 2 GHz at most, and every time here would be longer there by an
  unmeasured factor.
- **Several JavaScript widgets in one process, and garbage collection over long runs.**
  Only 50 instances per process were measured, each after its first delivery.
- **Hosts with worker threads, and a real socket.** Every host here was
  single-threaded and read its input from memory.
