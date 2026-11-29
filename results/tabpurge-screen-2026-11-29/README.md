# tabpurge-screen: per-tab memory purges, screening (2026-11-29)

Screening runs for purging a background tab's memory before it is frozen, using what
CEF 158 exposes without rebuilding Chromium: the DevTools methods
`Memory.simulatePressureNotification` (`moderate`, `critical`) and
`HeapProfiler.collectGarbage`, and the `MemoryPurgeOnFreeze` feature. These are not
`memory.mjs` runs; they follow single tabs over time with their own scripts
(`scripts/`) and only decide what was worth a benchmark run. The benchmark runs are
`tp-*-mixed5-2026-11-29` (see `tp-base-1-mixed5-2026-11-29/README.md`).

## Environment

Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350, 30 GiB RAM, zram swap 15.2 GiB
(zstd), zswap off, MGLRU on (0x0007), CPU governor `performance`, AC power. Debug build
of commit c5d252f (CEF 158.0.6, Chromium 158.0.8127.89), Wayland desktop session. The
scripts ran under a CPU quota of 1.5 CPUs on a machine shared with other workloads;
zram had between 0.1 and 6 GB free during the runs (the browser logged
`zram swap is full` in some of them). None of these runs compressed or discarded
anything (`--memory-budget-mb=100000`), so free zram does not affect the figures.

All figures are `Pss_Anon + Pss_Shmem` in MiB, from `smaps_rollup`, summed over the
renderer processes that appeared while a tab loaded (its main renderer and its
cross-site frame renderers).

## Probe: one command per background tab (`scripts/probe.mjs`)

Five pages (YouTube, The New York Times, vscode.dev, a Wikipedia article, The Verge)
are opened one after the other. Each page loads, gets 15 s more, then a blank tab is
opened so the page is in the background. 12 s later (`mine0`) the treatment is sent to
the page's DevTools target; 8 s later (`mine1`) the renderers are measured again. The
governor freezes every page 30 s after it went to the background; `frozen` is measured
35 s after the last page. `others` is the change, during the 8 s, of every other
browser process (browser, GPU, network, utility and the other tabs' renderers). Before
the treatment a random marker is stored in the page; after all tabs were frozen, each
tab is activated again and the marker is read back: it was intact in every tab of
every run (no reload, no lost JavaScript context). Sums over the five pages:

| Run | Treatment | mine0 | mine1 | frozen | others (8 s) |
|---|---|---|---|---|---|
| `probe-none-135721` | none | 1227 | 698 | 576 | -45 |
| `probe-critical-140119` | `simulatePressureNotification` critical | 1219 | 703 | 565 | -46 |
| `probe-gc-140516` | `HeapProfiler.collectGarbage` | 1209 | 680 | 577 | -42 |
| `probe-moderate-140914` | `simulatePressureNotification` moderate | 1245 | 702 | 574 | -44 |
| `probe-none-141312` | none | 1194 | 703 | 512 | -55 |
| `probe-critical-141710` | `simulatePressureNotification` critical | 1210 | 693 | 570 | -46 |
| `probe-gc-142109` | `HeapProfiler.collectGarbage` | 1229 | 677 | 561 | -42 |

All commands were accepted (the replies arrived in 0-2 ms for the pressure
notification, 49-122 ms for the garbage collection). No treatment changed `mine1`,
`frozen` or `others` beyond the spread of the two untreated runs (512-576 frozen). The
DevTools protocol describes `simulatePressureNotification` as acting "in all
processes", but no process changed measurably after it, including the browser process
and the tabs frozen earlier.

The drop from `mine0` to `mine1` (about 43 %) happens in the untreated runs too.

## Timeline: one background tab over 100 s (`scripts/timeline.mjs`)

vscode.dev and The New York Times, one after the other: the page loads, gets 15 s
more, a blank tab is opened, and the page's renderers are sampled every second for
100 s. The governor freezes the page at about 30 s. Values at 10, 25, 35, 60 and 99 s
after the page went to the background:

| Run | Page | 10 s | 25 s | 35 s | 60 s | 99 s |
|---|---|---|---|---|---|---|
| `tl-base-142515` | vscode.dev | 386.0 | 166.8 | 166.8 | 166.8 | 140.4 |
| `tl-base-142515` | nytimes | 329.6 | 180.3 | 174.4 | 174.0 | 162.1 |
| `tl-mpof-142913` | vscode.dev | 378.6 | 165.4 | 165.5 | 164.8 | 138.2 |
| `tl-mpof-142913` | nytimes | 222.1 | 179.7 | 173.5 | 173.3 | 158.6 |
| `tl-base-143310` | vscode.dev | 378.6 | 164.7 | 164.7 | 164.7 | 137.4 |
| `tl-base-143310` | nytimes | 330.2 | 181.0 | 174.5 | 174.7 | 162.8 |
| `tl-mpof-143708` | vscode.dev | 379.1 | 165.9 | 165.9 | 165.9 | 139.1 |
| `tl-mpof-143708` | nytimes | 337.4 | 179.8 | 172.8 | 172.9 | 161.1 |
| `tl-bytecode5-145716` | vscode.dev | 386.8 | 165.9 | 165.9 | 166.0 | 140.1 |
| `tl-bytecode5-145716` | nytimes | 336.6 | 181.9 | 174.9 | 174.6 | 162.8 |

`mpof` runs add `--enable-features=MemoryPurgeOnFreeze`. `bytecode5` adds
`--js-flags=--flush-code-based-on-time --bytecode-old-time=5`, which should let V8
drop the bytecode of functions not run for 5 s at its next full collection. This V8
does not know `--flush-code-based-on-time` (its flag table has `bytecode_old_time`
but no `flush_code_based_on_time`; the dashed names found in the binary come from
Chromium's feature code), so the run did not test bytecode flushing as intended
(`jsflags-saver-1-mixed5-2026-11-29/README.md`). It changed nothing, and
as a process-wide flag it would also cost recompilation in the visible tab, so it was
not pursued. Without any command from the
browser, a hidden renderer shrinks by half 13-20 s after the tab is hidden, before the
governor freezes it, and again by 10-25 MiB at about 70 s and 90 s. Freezing itself
changes nothing, with or without `MemoryPurgeOnFreeze`. Which Chromium mechanism does
this was not identified. A purge sent before freezing at 30 s therefore finds the
renderer already shrunk, which is consistent with the probe results; this is an
inference from these runs, not a measurement of the mechanism.

A frozen vscode.dev renderer at that point (`scripts/smapsgroup.py`, one sample): 122
MiB, of which 73 in V8 mappings, 35 in PartitionAlloc and 14 in glibc malloc. Its V8
heap (`Runtime.getHeapUsage`) was 56.3 MiB used of 59.8 MiB, so the JavaScript heap of
a frozen tab is nearly all live data. Calls of `HeapProfiler.collectGarbage` on the
frozen page did not change the used size; whether the collection runs at all while
the page is frozen was not verified.

## Files

- `data/probe-*.json`, `data/tl-*.json`: raw results.
- `scripts/probe.mjs`, `scripts/timeline.mjs`: the drivers (`node probe.mjs <binary>
  <none|gc|moderate|critical> <out.json>`; extra switches in `PROBE_SWITCHES`, separated
  by spaces for `probe.mjs` and by `|` for `timeline.mjs`).
- `scripts/summary.mjs`, `scripts/heap.mjs`, `scripts/smapsgroup.py`: summaries, V8 heap
  usage of every page target, renderer memory by mapping kind.
- `scripts/gc-before-freeze.patch`: the temporary patch of the `tp-exp-*` builds.
