# tp-*-mixed20: purge before freezing under the default budget (2026-11-29)

Eight runs made on 2026-11-29, interleaved in this order: `tp-base-1`, `tp-exp-1`,
`tp-base-2`, `tp-exp-2`, `tp-base-3`, `tp-exp-3`, `tp-base-4`, `tp-exp-4` (all
`-mixed20-2026-11-29`). Builds as in `../tp-base-1-mixed5-2026-11-29/README.md`:

- `tp-base-*`: debug build of commit c5d252f (CEF 158.0.6, Chromium 158.0.8127.89).
- `tp-exp-*`: the same plus a temporary patch
  (`../tabpurge-screen-2026-11-29/scripts/gc-before-freeze.patch`, not committed) that
  sends `Memory.simulatePressureNotification` (`critical`) and
  `HeapProfiler.collectGarbage` to a tab one governor tick (2 s) before freezing it.

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --settle
120 --binary <binary>`, default budget (1 GiB, the governor acts at 95 %), idle window
30 s, one sample per run, one run per row; no percentiles or confidence intervals are
computed.

Environment: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350 (Radeon 860M), 30 GiB
RAM, zram swap 15.2 GiB (zstd) with 9.7-10.0 GiB in use before each run (last column),
zswap off, MGLRU on (0x0007), CPU governor `performance`, AC power, Wayland desktop
session. The harness ran under a CPU quota of 1.5 CPUs on a machine shared with other
workloads; idle CPU is indicative only. No run logged an error other than Chromium's
expected `UnitExists` line, and none logged `zram swap is full`.

| Run | Governed (MiB) | SwapPss (MiB) | Honest total (MiB) | Anonymous refaults (pages) | Idle CPU | Live / discarded | zram used before (GiB) |
|---|---|---|---|---|---|---|---|
| `tp-base-1` | 871 | 46 | 890 | 12494 | 1.5 % | 5 / 15 | 10.0 |
| `tp-exp-1` | 907 | 29 | 919 | 9530 | 1.5 % | 5 / 15 | 10.0 |
| `tp-base-2` | 876 | 37 | 892 | 16001 | 2.0 % | 5 / 15 | 10.0 |
| `tp-exp-2` | 860 | 32 | 874 | 9716 | 2.2 % | 5 / 15 | 9.9 |
| `tp-base-3` | 906 | 92 | 945 | 30703 | 1.6 % | 5 / 15 | 9.9 |
| `tp-exp-3` | 745 | 25 | 756 | 12065 | 1.3 % | 4 / 16 | 9.8 |
| `tp-base-4` | 896 | 74 | 928 | 12185 | 2.6 % | 5 / 15 | 9.8 |
| `tp-exp-4` | 901 | 44 | 920 | 7127 | 1.6 % | 5 / 15 | 9.7 |

The `same-20` set was not run: the governor never freezes a tab whose origin is open
in another tab (`can_freeze` in `crates/app/src/governor.rs`), so with twenty
vscode.dev tabs the patch, which acts when a tab is frozen, never runs, and base and
exp behave the same.

The purge did not keep more tabs alive: five live tabs in seven runs, four in
`tp-exp-3`. The honest total stays at the budget by design in both builds.

Anonymous refaults (pages read back from zram, counted over the cgroups of the
processes alive at the end) were lower with the purge in all four pairs (median 9623
against 14248 pages), and `SwapPss` at the end was lower in all four too. With four
pairs, a base spread of 12185-30703 pages and refaults counted only for the renderers
that survived, this is a hint, not a result; the mechanism is unknown (the screening
runs in `../tabpurge-screen-2026-11-29` found no memory freed by either command). The
patch is not adopted. A follow-up would separate the two commands and measure refaults
when tabs are revisited.
