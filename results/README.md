# Measurements

Every run directory (`<label>-<date>/`) contains `run.json`, written by
`tools/bench/memory.mjs` (memory with a tab set) or `tools/bench/run.mjs` (browser
benchmarks, see below). Runs are never edited; a bad run is replaced by a new one.

## Protocol (memory.mjs)

1. The browser is launched on a fresh throwaway profile inside its own systemd user scope,
   with a DevTools port so the harness can drive the UI.
2. The tab set (`tools/bench/tabsets/*.txt`) is opened through the UI command channel,
   one tab every 1.5 s. Each new tab becomes active; at the end the first tab is
   activated, so the others are background tabs.
3. The harness waits until no tab is loading, then `settleSec` seconds more.
4. It samples all descendants of the launched process, waits `idleSec` seconds and
   samples again.

## Fields in `run.json`

| Field | Meaning |
|---|---|
| `cgroup.memoryCurrent` | Sum of `memory.current` over every cgroup holding a browser process. Chromium moves its browser process into its own `app-org.chromium.Chromium-*.scope`, so there can be two; from the `os-*` runs on, the browser creates that scope itself with one cgroup per renderer, and the figure sums those leaf cgroups. Includes page cache of the CEF binaries (`file`), which is shared and reclaimable. |
| `cgroup.anon` / `file` / `kernel` | Split from `memory.stat`. `anon` is the memory the browser actually owns. |
| `cgroup.refaultAnon` / `pswpin` | `workingset_refault_anon` and `pswpin` from `memory.stat`, summed over the cgroups: anonymous pages read back from swap since the cgroups were created, the cost of having compressed memory that was still in use. Recorded from the `os-*` runs on. |
| `pssTotal` | Sum of PSS over all browser processes; shared pages are divided between the processes that map them. |
| `governedTotal` | Sum of `Pss_Anon + Pss_Shmem` over all browser processes: the browser's own memory without clean file cache. This is the figure the tab governor keeps under its budget. |
| `honestTotal` | `governedTotal + swapPssTotal / zramRatio`: memory the browser occupies including the compressed size of what it swapped to zram. Same formula as the governor. |
| `systemDelta` | `MemTotal - MemAvailable` at measurement minus the same value before launch. Noisy: it includes every other program on the machine. |
| `byKind` | PSS and process count per process type. Renderers forked from the zygote keep the zygote's command line and are classified by their parent. |
| `idleCpuPercent` | CPU time used by all browser processes during the idle window, as a percentage of one core. |
| `environment` | Kernel, CPU, RAM, swap devices before (`swapsBefore`, from the `os-*` runs on) and after the run, zswap and MGLRU state, commit; from the `ram-breakdown` runs on also the load average after the run and the display protocol. |
| `conditionsBefore` | Load average and processes using at least 20 % of a core over 2 s (names only) before launch. From the `ram-breakdown` runs on, like every field below. |
| `byKind.*.governed` / `pssShmem` / `pssFile` / `swapPss` | The same split as the totals, per process type. `byKind` keeps its old classification: the sandboxed zygote's second process counts as a renderer and non-Chromium children (GTK's `bwrap`/`glycin` image loaders) as `browser`. |
| `byRole` | Like `byKind`, with each process's role: `browser` (the launched process only), `renderer:ui` (the renderer of the UI page, which also hosts the windows it opens: surface, top bar, dock), `renderer:web`, `renderer:no frames` (spare or exiting renderers), `gpu-process`, `utility:<service>`, `zygote`, `zygote(unsandboxed)`, `other:<name>`. |
| `processes[].frames` | Frames each renderer hosts, from a short trace on every page target (`TracingStartedInBrowser` lists the frames with the browser-side PID of their renderer): page (URL without query, or the title of our own pages), frame (`main` or the subframe's URL) and, for tabs, whether the tab is active or sleeping. |
| `processes[].smaps` | Mappings grouped by kind (`[heap]`, 64 MiB-aligned glibc arenas, `[anon:*]` names set by Chromium, bss of each binary, thread stacks, memfd shared memory, file mappings by binary and access). `governed` per group is an estimate (all of Pss for anonymous and shared memory, the copy-on-write share for file mappings); `smapsGovernedResidual` is its difference from `Pss_Anon + Pss_Shmem`. `topAnon` lists the largest anonymous mappings of the browser process and the UI renderer. |
| `processes[].memoryInfra` | Chromium memory-infra dump (`Tracing.requestMemoryDump`, detailed, no forced GC) taken after the samples: top-level allocator sizes. For glibc, `malloc.allocated_objects_size` is `mallinfo2().uordblks`, bytes in use in the heaps, and `malloc.virtual_size` is `arena + hblkhd`, bytes the heaps hold plus chunks served by `mmap` (Chromium's `malloc_dump_provider_mallinfo.cc`; read from the current source, not from the 158 branch). |
| `gpuDrm` | DRM `fdinfo` of the GPU process per DRM client: GPU buffers (VRAM and GTT; on an integrated GPU both are system RAM), outside the governed figure. |
| `switchProbe` | With `--switch-probe N`, after the detail pass: for up to N frozen tabs (live, in tab order), the time in ms from the activate command until the page ran two animation frames, and the anonymous pages its renderers' cgroups read back from swap meanwhile (`refaultPages`). Includes the DevTools round trips (a few ms). |
| `detailError` | Why the detail pass (`byRole` and the fields above) failed; the headline figures are unaffected, because the pass runs after them. |

## Notes

- The tab sets use public pages without login, so content changes over time; compare runs
  made close together.
- Results depend on the machine's memory pressure: when the system swaps, `swapCurrent`
  grows and resident figures shrink. Check `cgroup.swapCurrent` before comparing runs.

## UI state traffic (ui-state.mjs)

`tools/bench/ui-state.mjs` measures what the browser sends to its UI page: it opens
`--tabs` local pages (default 20) with a favicon each, wraps `JSON.parse` in the UI page
over DevTools (the page parses every message it receives with it), and records each
message's type and length in characters during three phases of `--phase` seconds
(default 10): idle, 60 pointer moves a second over a grid of links (each move onto
another link), and a download streamed over the phase. It also records the CPU time of
all browser processes in each phase. Nothing in the browser is changed for the
measurement, so builds can be compared; `--binary` picks one. The browser runs on a
private Xvfb display when Xvfb is installed (`BROWSER_BENCH_DISPLAY=shared` uses the
current one). `run.json` holds `phases` (states, all messages by type, characters, CPU
seconds), `finalChars` and `finalCharsByField` (the size of the last state and of each of
its fields), and the load average before and after.

## New tab page idle cost (landing-idle.mjs)

`tools/bench/landing-idle.mjs` measures the CPU time of all browser processes while a
new tab page sits idle (ADR 0068). It launches the browser on a throwaway profile (on a
private Xvfb display when Xvfb is installed, `BROWSER_BENCH_DISPLAY=shared` uses the
current one), sets animated backgrounds to move always, and runs five phases, `--runs`
times in turn (default 3): `theme` and `photo` (static backgrounds), `animated` (Drift,
the tab in front), `animated-hidden` (the same page behind another tab) and
`animated-reduced-motion` (DevTools emulates `prefers-reduced-motion: reduce`). Each
phase sets its background, opens a fresh new tab page (a page draws the board it was
given and cannot reload itself), closes the previous one and waits `--settle` seconds
(default 5); the CPU ticks
of every process descended from the browser are then counted over `--phase` seconds
(default 20), split by process type. `run.json` holds every sample
(`cpuPercentOfOneCore`, `byType`, and whether the page's background was moving) and
per phase the median, minimum and maximum. On Xvfb Chromium composites in software, so
the animated figures there are an upper bound for a machine with a working GPU.

## Browser benchmarks (run.mjs)

`tools/bench/run.mjs` compares builds of our browser with each other and with stock
Chromium over repeated launches:

```sh
node tools/bench/run.mjs --suite speedometer --browser debug,release,chromium --runs 5 --name sp3
node tools/bench/run.mjs --suite startup --browser release,chromium --runs 10 --name startup
node tools/bench/run.mjs --suite jetstream --browser release,chromium --runs 3 --name js2
node tools/bench/run.mjs --suite memory --browser release --runs 3 --tabset tools/bench/tabsets/mixed-20.txt --name mem
```

Suites:

| Suite | What it measures | Headline |
|---|---|---|
| `speedometer` | Speedometer 3.0 (`WebKit/Speedometer` branch `release/3.0`, commit `8d67f28d`; its `resources/main.mjs` is identical to the one served at browserbench.org/Speedometer3.0), 10 iterations per launch. Started through DevTools once the browser is quiet (see below); the harness then only polls the target list and the browser's CPU time, so it adds no work to the page. A run fails if the viewport is below Speedometer's minimum or if the browser uses under 25 % of a core for 90 s (stalled: a running Speedometer keeps a core busy). | `score` (higher is better), per-suite mean times in ms |
| `jetstream` | JetStream 2.2 (`WebKit/JetStream` tag `JetStream2.2`, commit `332d8ee1`), opened once the browser is quiet and started by its own `?report=true` mode; results arrive as its `POST /report`. | `score`, the geometric mean of the benchmark scores |
| `startup` | Process launch to first contentful paint of a local page (`performance.timeOrigin` + FCP minus the launch time, both on the system clock), then `--idle` seconds of idle CPU and memory with that page open (`honest total`: `Pss_Anon + Pss_Shmem` plus `SwapPss` over the zram ratio, as in `memory.mjs`). Fresh profile, warm page cache: a truly cold start needs `drop_caches`, which needs root. | `launch to first contentful paint (ms)` |
| `memory` | `tools/bench/memory.mjs` per run; its `run.json` is kept under `memory/<target>-<n>/`. Our browser only, because it drives our UI. | `honest total (MiB)` |

Targets: `debug` and `release` (`target/<profile>/browser`), `chromium` (`/usr/bin/chromium`
or `--chromium <path>`), and `chromium-tuned` (stock Chromium with the switches our browser
adds, read from `crates/app/src/tuning.rs`, to isolate their effect). Chromium runs with
`--no-first-run --no-default-browser-check --password-store=basic --window-size=1280,850`;
our window is fixed at 1280x800 with a 40 px UI bar, and the taller Chromium window gives
a similar viewport (about 1245x687 each under Weston). Every launch uses a fresh throwaway
profile and a DevTools port; teardown uses `Browser.close` and kills only processes the
harness started. Switches after `--` go to every target.

Display (`--display`, default `headless`): the harness starts a private Weston compositor
(`weston --backend=headless --renderer=gl`, 1920x1080 at 60 Hz) and runs every browser on
it through Wayland. A window that is covered, minimised or on another workspace of a
desktop session gets no frame callbacks, so animation frames stop and Speedometer stalls;
the private compositor avoids that and leaves the desktop untouched. `--display desktop`
uses the current session instead (needed to compare with a manual run there; keep the
window visible). The browsers render on the GPU Weston renders on: on a hybrid-GPU machine
pick it with `__EGL_VENDOR_LIBRARY_FILENAMES`, for example
`__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json` for the
integrated AMD GPU. `display` in `run.json` records the compositor, its GL renderer, the
refresh rate and that variable; a browser whose GPU vendor differs from Weston's is flagged.

Benchmark sources are downloaded from GitHub at the pinned commits into `target/bench/`
(git-ignored) on first use and served from `127.0.0.1`; nothing is vendored. Speedometer's
`LICENSE` and JetStream's driver (`JetStreamDriver.js`; the repository has no top-level
license file) are BSD-2-Clause; the bundled workloads keep their own licenses.
`sources.archiveSha256` records the archive used.

Protocol:

1. `--warmup` launches per target (default 1) run first and are excluded from the summary.
2. `--runs` rounds follow; each round runs every target once and the start target rotates
   each round, so drift (heat, background load) spreads over all targets.
3. Before each launch the harness waits `--cooldown` seconds (default 10) and records the
   conditions: load average, power source, CPU governors, energy preference, platform
   profile, available memory, swap use and processes using more than 20 % of a core
   (name and CPU only; review the names before publishing a run). Load average is
   recorded again after the run.
4. Speedometer and JetStream start only once the browser is quiet: after `--settle`
   seconds (default 5), as soon as all its processes together use under 10 % of a core
   over 2 s, or after 60 s more (`settle.quiet` is then false). Startup work (profile
   creation, filter lists, component updates) otherwise competes with the first
   iterations. The `startup` suite waits a fixed `--settle` before its idle window.
5. Warnings are printed and stored when a run starts on battery, with a governor or
   platform profile other than `performance`, with a load average above a quarter of
   the usable CPUs, with other processes using half a core or more, with less than 20 %
   of memory available, with a restricted CPU affinity (fewer usable CPUs than online
   ones; the browsers inherit it), or with a CPU quota (`cpu.max`) on the harness cgroup.
   A quota is inherited by our browser but not by Chromium, which moves itself into its
   own systemd scope, so it skews comparisons; `browser.cpuQuotas` records the quotas of
   each browser's processes. After the series, targets that differ in viewport, device
   pixel ratio, display backend, GPU renderer or CPU quota are flagged.
6. `run.json` is rewritten after every launch (`complete: false` until the end) and
   `README.md` is generated at the end. An existing directory is never overwritten.

Statistics, per target and metric over the non-warm-up runs: median, quartiles (linear
interpolation), min, max, mean and sample standard deviation. A metric is flagged
`highVariance` when `(max - min) / median` exceeds 5 %. Failed runs are counted and
excluded.

Fields in `run.json`: `settings`, `targets` (binary relative to the repository, build
profile, extra switches, Chromium `--version`), `sources`, `display`, `environment`
(kernel, distro, CPU, usable and online CPUs, RAM, swap, zram algorithm, zswap, MGLRU,
session type, GPUs from sysfs, commit and whether `crates/` or the Cargo files had
uncommitted changes), `runs[]` (one entry per launch: `conditions`, `browser` with the
version from DevTools, display backend (`wayland`/`x11`, from the browser's connections to
the display server), CPU quotas and GPU renderer, `settle`, `viewport`, `metrics`, suite
details such as Speedometer's per-iteration `score.values` and all `subtests`), `summary`
and `warnings`.

Caveats:

- Stock Chromium and CEF are different Chromium versions (see `browser.version`), so a
  difference between them mixes engine changes with ours. `chromium-tuned` against
  `chromium` isolates our switches on the same engine.
- The Speedometer workload runs in an 800x600 frame, so window size matters little above
  Speedometer's minimum. `visibilityAtEnd` records the page visibility after the run, but
  on Wayland a covered window still reports `visible`; the stall check catches it.
- `debug` and `release` share the same `libcef.so`; only our Rust code differs.
- `durationSec` has a resolution of 5 s (the polling interval).
- Scores under Weston and on the desktop are not interchangeable: the display path,
  refresh rate and GPU differ. Compare runs made in the same mode.
- On a shared or busy machine the numbers only prove that the harness works. Use runs
  with warnings for development, not for published comparisons.

## Network audit (tools/privacy)

`tools/privacy/netaudit.mjs` records what the browser sends without being asked:

1. The browser starts on a fresh throwaway profile on a private Xvfb display with a
   DevTools port and `--log-net-log` (default capture mode: no cookies, credentials or
   bodies). `--prefs` seeds `Default/Preferences` first; switches after `--` are added.
2. It waits `--idle-before` seconds (default 120), navigates the tab to `--page`
   (default `https://example.org/`) through DevTools, waits `--idle-after` seconds
   (default 300) and closes the browser with `Browser.close`.
3. The socket table of every browser process is sampled twice a second. With
   `--strace`, the browser runs under `strace -f -e trace=connect,sendto,sendmmsg`
   (with `--allow-ptrace`) to see host names resolved and connections made outside
   Chromium's network stack, such as the filter-list downloads.

`tools/privacy/summarize.mjs <dir>` writes the `run.json`: each URL request with its
time, phase (`idle-start`, `page` for 30 s after the navigation, `idle-after`), traffic
annotation id (hashes resolved against Chromium's `annotations.xml` at the build's tag),
method, HTTP status and the scheme, host and path of every hop; preconnections; host
names resolved; and, from `strace`, the names resolved through systemd-resolved. Query
strings, IP addresses, the profile path and Google cache node names are left out: the
raw files hold the machine's addresses and stay out of the repository.

`tools/privacy/probe.mjs` serves a fixture page on `127.0.0.1` with a frame, a worker
and subresources on `localhost` (another site) and records the privacy headers they
receive (cookie names only) and what the page reports about itself.

## Summary (2026-11-29)

Machine: AMD Ryzen AI 7 350, 30 GiB RAM, zram swap (zstd, about 2.5:1), kernel 7.1,
MGLRU on. Two tab sets of twenty heavy pages: `mixed-20` (different public sites) and
`same-20` (one heavy single-page application twenty times). Settle 120 s for the final
runs, 40-60 s for earlier ones. Figures in MiB.

"Governed" is `Pss_Anon + Pss_Shmem`; the honest total adds the zram share of swapped
memory. Runs from `v8-shield-governor-same` on record it directly (`honestTotal` =
governed + `SwapPss` / measured zram ratio, the governor's own formula); earlier rows
estimate it as `cgroup.swapCurrent` / 2.5, which overstates it because `Swap` counts
shared pages in full.

| Run | Set | Total PSS | Governed | In zram | Honest total | Processes | Idle CPU | Live / discarded |
|---|---|---|---|---|---|---|---|---|
| `baseline-mixed` | mixed | 2976 | 2786 | 377 | ~2940 | 43 | 10.1 % | 20 / 0 |
| `e4-same-baseline` | same | 5366 | 5039 | 293 | ~5160 | 33 | 13.0 % | 20 / 0 |
| `v3-governor-mixed` | mixed | 1190 | 916 | 0 | 916 | 15 | 2.5 % | 3 / 17 |
| `v3-governor-same` | same | 1031 | 787 | 0 | 787 | 10 | 1.4 % | 1 / 19 |
| `v6-compress-mixed` | mixed | 1120 | 849 | 492 | ~1046 | 16 | 2.7 % | 4 / 16 |
| `v6-compress-same` | same | 980 | 733 | 675 | ~1003 | 12 | 2.4 % | 3 / 17 |
| `v8-shield-nodiscard` | mixed | 2962 | 2683 | 0 | 2683 | 37 | 7.7 % | 20 / 0 |
| `v8-shield-governor` | mixed | 1112 | 845 | 288 | ~960 | 15 | 2.3 % | 4 / 16 |
| `v8-shield-governor-same` | same | 887 | 632 | 1248 | 1067 (measured) | 13 | 2.1 % | 4 / 16 |
| `v9-threshold-same` | same | 780 | 524 | 1280 | **965** (measured) | 13 | 2.8 % | 4 / 16 |
| `v9-threshold-mixed` | mixed | 1064 | 800 | 352 | **901** (measured) | 15 | 2.8 % | 4 / 16 |

From `v9` the governor acts at 95 % of the budget, so the measured total stays under it.

Ad blocking (`v8-shield-nodiscard` against `e8-tuned-nodiscard`, both without
discarding) saves about 400 MiB of PSS, four processes and a quarter of idle CPU on
the mixed set.

The governor keeps the honest total at the 1 GiB budget by design. Compression into zram
keeps more tabs alive with their state at the same budget (mixed 3 → 4, same 1 → 3).
The rest of the tabs stay in the tab strip and reload when activated.

Fixed cost with one blank tab (`fixed-blank-noext`): 141 MiB anonymous memory, 9
processes. After visiting twenty sites the browser, network service and GPU processes
grow to about 400 MiB governed, which bounds how many tabs can stay alive under 1 GiB.

### Experiments without benefit (mixed set, no discarding)

| Run | Change | Total PSS vs ~3370 baseline |
|---|---|---|
| `e1-no-spare-no-bfcache` | spare renderer and back/forward cache off | 3278 (kept) |
| `e2-low-end-device` | `--enable-low-end-device-mode` | 3336 |
| `e3-v8-optimize-for-size` | `--js-flags=--optimize-for-size` | 3424 |
| `e6-gc-freeze` | full GC before freezing | 3431 |
| `e7-pps-nospare-nobfcache` | `--process-per-site` | 3340 |
| `e8-tuned-nodiscard` | `MemoryPurgeOnFreeze` feature | 3358 |
| `e13-governor-noquic` / `e14-governor-gpumem` | `--disable-quic` / GPU memory cap | no difference |

`e5-same-process-per-site` halved memory with twenty live same-site tabs (5366 → 2698),
but `e10-same-tuned-governor` showed that the shared renderer keeps the memory of
discarded tabs, so `--process-per-site` is not used.

Runs before `v3` measured total PSS for the budget, and early runs (`governor-mixed`,
`e9`, `e10`) used a governor without discard cooldown; they are kept for the record.

### Browser-owned scope and per-renderer cgroups (preliminary)

From the `os-*` runs on, the browser runs in its own delegated systemd scope with one
cgroup per renderer and compresses only renderers of background tabs (see
`docs/adr/0001-own-systemd-scope-and-renderer-cgroups.md`). Pairs run back to back
against the build of `602a89d`, one run each, on a machine shared with other workloads;
each run directory has a README with the details.

| Pair | Variant (first / second value) | Honest total | Refaults (pages) | Idle CPU | Live tabs of 20 |
|---|---|---|---|---|---|
| `os-a` | baseline / scope (zram full, nothing compressed) | 808 / 832 | n/a | 4.2 % / 4.5 % | 3 / 3 |
| `os-b` | baseline / renderer-only | 922 / 931 | 44459 / 21472 | 6.3 % / 2.0 % | 8 / 4 |
| `os-c` | baseline / renderers then browser cgroup (not kept) | 858 / 879 | 34086 / 17120 | 3.3 % / 2.5 % | 4 / 4 |
| `os-d` | baseline / renderer-only | 926 / 968 | 74935 / 20468 | 3.2 % / 1.7 % | 4 / 4 |

Compressing only renderers of background tabs read a half to a quarter as many pages
back from swap and used less idle CPU in every pair. Live tabs were equal in `os-d` and
halved in `os-b`, whose baseline gained 2.2 GB of free zram while it ran; more pairs are
needed before claiming anything about live tabs. In `os-d`, all 287 MiB of `SwapPss`
of the new build was in renderers; the baseline's 305 MiB was mostly in the browser,
GPU and network processes (234 MiB), which explains its refaults. `os-terminal` shows
that, started from a terminal, the baseline compressed nothing ("no cgroup contains only
browser processes") while the new build compressed a background renderer (104 MiB).
`os-memthread-cpu` measured the memory
thread at 2.9-3.6 % of a core before and 0.85-0.9 % after, almost all of it kernel time
spent walking page tables for `smaps_rollup`.

### Service workers

`sw-lifetime-2026-11-29`: 9 of the 20 sites in `sw-20` registered a service worker on a
first visit. Chromium stopped each about 30 s after its last event; from 88 s on none
was running, so stopping all workers then saved nothing (1964 → 1962 MiB). Workers ran
in their pages' renderers (8 of 9 sites). Shared workers (6, from two sites) live as
long as their pages. That is why `/json/list` in the runs above shows no
`service_worker` targets. `sw-capabilities-2026-11-29`: notifications, push and
periodic background sync are denied (no permission prompt); background sync and fetch
interception work, and a stopped worker restarts on demand (first fetch 3.6-6.7 ms
instead of 0.5-1.3 ms with the fixture's tiny worker).

A discarded tab whose worker was still running kept its renderer for up to 29 s
(`sw-discard-probe-2026-11-29`: 2-3 of 15-16 discards per run on `mixed-20` and
`sw-20`; `sw-discard-fixture-2026-11-29`). The browser now stops such a worker once
the tab has closed: the worker stopped within 1 s of the discard on real sites and
the fixture's renderer exited 2.1 s after the discard instead of 25 s. The `memory.mjs`
pairs (`sw-before-*`, `sw-after-*`) show no difference in steady state, where no
worker runs in either build.

### glibc heap tuning

CEF's processes use glibc malloc, which keeps freed memory (`memprofile-2026-11-29`).
With a fixed 128 KiB `mmap` threshold and `malloc_trim(0)` every 5 s in the browser and
renderer processes, the `heap-*-mixed5` runs (five live tabs, governor inactive) went
from 1041 / 1058 to 797 / 803 MiB governed, with no measurable change in idle CPU. See
`heap-tuned-1-mixed5-2026-11-29/README.md`.

The GPU, network, storage and audio processes have no trimming thread; from the
`alloc-hook-*` runs on they trim from inside libcef's `free` (`__libc_free`), at most
every 5 s. With twenty live tabs the network service went from 104 / 109 to 41 / 41
MiB and the total from 2016 / 2038 to 1949 / 1970 MiB governed. See
`alloc-hook-1-mixed20-2026-11-29/README.md`.

Replacing glibc malloc with mimalloc (3.3.2 and 2.3.2, interposed from the executable)
held 14-60 % more memory than the tuned glibc heap on the mixed-5 set
(`alloc-mi3-1-mixed5-2026-11-29/README.md`).

`--js-flags=--memory-saver-mode` (accepted by CEF 158's V8) lowered renderer memory
by 14-37 MiB with five live tabs; its CPU cost under load is not measured yet, so it is
not enabled (`jsflags-saver-1-mixed5-2026-11-29/README.md`).

### Reporting a low-end device to sites

`capability-signals-2026-11-29` loaded 33 heavy sites with and without per-tab
low-end signals: `Save-Data: on`, `navigator.connection.saveData`, `deviceMemory` 2,
`hardwareConcurrency` 2 and `prefers-reduced-motion: reduce`. The runs were an A/A
pass and two A/B repetitions, with both browsers loading the same site at the same
time.

- Save-Data, `deviceMemory` and `hardwareConcurrency` lowered renderer memory on none
  of the 30 usable sites.
- Reduced motion lowered it on Figma (-28 %) and Discord (-49 %) while they were the
  visible tab.
- On `mixed-20` (`rm-*-mixed-2026-11-29`), forcing reduced motion for the whole
  browser left the governed total unchanged (2035 / 2025 against 2033 / 2019 MiB),
  because those tabs are in the background.

### Purging background tabs before freezing

Retested after the heap tuning (`tabpurge-screen-2026-11-29`, screening;
`tp-base-1-mixed5-2026-11-29` and `tp-base-1-mixed20-2026-11-29`, benchmark runs with
their own READMEs). `Memory.simulatePressureNotification`, `HeapProfiler.collectGarbage`
and the `MemoryPurgeOnFreeze` feature freed no measurable memory: on `mixed-5` (four
frozen tabs, no discarding), governed totals were 794 / 767 (base), 800 / 783
(`MemoryPurgeOnFreeze`) and 790 / 794 MiB (pressure plus collection 2 s before
freezing). Chromium already halves a hidden renderer 13-20 s after the tab is hidden,
before the 30 s freeze. Under the default budget the purge kept no more tabs alive
(5, 5, 4, 5 live against 5 in every base run); anonymous refaults were lower in all
four pairs (median 9623 against 14248 pages), which is not yet enough to adopt it.
