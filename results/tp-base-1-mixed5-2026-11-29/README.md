# tp-*-mixed5: purging background tabs before freezing (2026-11-29)

Six runs made on 2026-11-29, interleaved in this order: `tp-base-1`, `tp-mpof-1`,
`tp-exp-1`, `tp-base-2`, `tp-mpof-2`, `tp-exp-2` (all `-mixed5-2026-11-29`). They
retest, now that freed heap memory is returned to the system (`heap.rs`), two measures
that showed no effect before, and add a third:

- `tp-base-*`: debug build of commit c5d252f (CEF 158.0.6, Chromium 158.0.8127.89),
  unchanged.
- `tp-mpof-*`: the same build with `--enable-features=MemoryPurgeOnFreeze`.
- `tp-exp-*`: commit c5d252f plus a temporary patch
  (`../tabpurge-screen-2026-11-29/scripts/gc-before-freeze.patch`, not committed):
  when the governor decides to freeze a tab, it first sends the tab
  `Memory.simulatePressureNotification` with level `critical` and
  `HeapProfiler.collectGarbage` through `CefBrowserHost::ExecuteDevToolsMethod`, and
  freezes it on the next governor tick, 2 s later, so the collection runs before the
  page is frozen.

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-5.txt --settle
120 --binary <binary> -- --memory-budget-mb=100000 [--enable-features=MemoryPurgeOnFreeze]`.
With that budget the governor neither compresses nor discards, so the figures show
what the four background tabs cost once frozen (they are frozen after 30 s, the
measurement starts after 120 s). Idle window 30 s, one sample per run, one run per
row; no percentiles or confidence intervals are computed from two runs.

Environment: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350 (Radeon 860M), 30 GiB
RAM, zram swap 15.2 GiB (zstd), 10.0-10.5 GiB of it in use before each run
(`environment.swapsBefore`), zswap off, MGLRU on (0x0007), CPU governor `performance`,
AC power, Wayland desktop session. The harness ran under a CPU quota of 1.5 CPUs on a
machine shared with other workloads: memory figures are little affected, idle CPU is
indicative only.

| Run | Governed (MiB) | Renderers, `Pss_Anon` (MiB) | Total PSS (MiB) | Idle CPU | Live / frozen |
|---|---|---|---|---|---|
| `tp-base-1` | 794 | 547 | 941 | 2.8 % | 5 / 4 |
| `tp-mpof-1` | 800 | 544 | 1052 | 1.5 % | 5 / 4 |
| `tp-exp-1` | 790 | 537 | 1042 | 1.8 % | 5 / 4 |
| `tp-base-2` | 767 | 515 | 1013 | 2.7 % | 5 / 4 |
| `tp-mpof-2` | 783 | 528 | 1029 | 1.4 % | 5 / 4 |
| `tp-exp-2` | 794 | 539 | 1043 | 1.9 % | 5 / 4 |

Neither `MemoryPurgeOnFreeze` nor pressure plus garbage collection before freezing
lowered memory: the six governed totals lie within 33 MiB of each other and the two
base runs differ by 27 MiB. The screening runs in `../tabpurge-screen-2026-11-29` are
consistent with that: Chromium already halves a hidden renderer 13-20 s after the tab
is hidden, before the governor freezes it, and freezing changes nothing with or
without the feature. Neither measure is adopted.
