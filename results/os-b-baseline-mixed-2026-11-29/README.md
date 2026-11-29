# os-b runs: renderer-only compression against the baseline (mixed-20)

Two runs made back to back on 2026-11-29, about 10:05-10:15 local time:

- `os-b-baseline-mixed`: the build of commit `602a89d` (`target/debug/browser-baseline`).
- `os-b-final-mixed`: the same commit plus an uncommitted change: browser-owned delegated
  scope with one cgroup per renderer, original `argv` passed to CEF, compression only
  from renderers whose tabs may all be compressed (never from the browser, GPU or
  utility processes), compression paused while zram is full, and page-table walks
  skipped while the scope's cgroup counters are unchanged.

Both: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --settle 120`
(idle window 30 s), default budget (1024 MiB), debug builds, no extra switches. One run
each, no confidence intervals. Preliminary: other programs and browser builds ran on the
machine at the same time, and free zram changed a lot during the runs.

Environment: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350, 30 GiB RAM, AMD
Radeon 840M/860M and NVIDIA RTX 5060 Max-Q, zram swap only (`/dev/zram0`, 15.2 GiB,
zstd), zswap off, MGLRU on (`0x0007`), CPU governor `performance`, on AC power, CEF
158.0.6 (Chromium 158.0.8127.89).

Free zram (`environment.swapsBefore` / `swaps`): baseline 40 MB before, 2.2 GB after
(other programs released swap during the run); final 2.0 GB before, 4.6 GB after.

| Run | Governed | Honest total | SwapPss | Refaults (pages) | Idle CPU | Live / discarded |
|---|---|---|---|---|---|---|
| `os-b-baseline-mixed` | 635 | 922 | 762 | 44459 | 6.3 % | 8 / 12 |
| `os-b-final-mixed` | 883 | 931 | 120 | 21472 | 2.0 % | 4 / 16 |

Figures in MiB except refaults (`cgroup.refaultAnon`, 4 KiB pages read back from swap).
Both stayed under the budget. Compressing only renderers compressed much less memory
and kept half as many tabs alive in this pair: in the baseline, the browser, network and
GPU processes (about 210 MiB PSS together) gave up most of their memory to zram, and in
the final variant they kept it (about 540 MiB PSS). The baseline's zram space grew by
2.2 GB while it ran, which the governor's compression back-off makes path-dependent; the
next baseline runs (`os-c-baseline-mixed`, `os-d-baseline-mixed`) kept 4 tabs alive.
Fewer refaults (a half to a quarter) and lower idle CPU held in every pair.
