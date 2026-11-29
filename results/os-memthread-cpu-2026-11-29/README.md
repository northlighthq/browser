# os-memthread-cpu: CPU used by memory sampling

Question: how much CPU does the governor's memory thread use, and how much do the
browser-owned scope and the skipped page-table walks save?

Method (2026-11-29, about 09:30-09:50 local time): each variant was launched from a
shell on a throwaway profile with `--memory-budget-mb=4096` (so that nothing is
compressed or discarded). The five pages of `tools/bench/tabsets/mixed-5.txt` were
opened one every 1.5 s through the UI command channel. After 30 s, the CPU ticks
(`utime + stime` from `/proc/<pid>/task/<tid>/stat`, 100 per second) of the thread named
`memory` and of all browser processes were read twice, 60 s apart. Variants ran
alternately, one pair after another, with a local helper script that is not part of
`tools/`. Debug builds of commit `602a89d` (baseline) and of the uncommitted change.
Preliminary: four pairs, other programs and browser builds ran at the same time, no
confidence intervals.

Environment: as in `os-a-baseline-mixed-2026-11-29/README.md` (Arch Linux, kernel
7.1.9, Ryzen AI 7 350, 30 GiB, zram only, MGLRU on, governor `performance`, AC power,
CEF 158.0.6), with 662-702 processes on the system.

| Pair | Baseline memory thread | New memory thread | New variant |
|---|---|---|---|
| 1 | 190 ticks (3.2 % of a core) | 138 (2.3 %) | scope: processes listed from `cgroup.procs` |
| 2 | 192 (3.2 %) | 151 (2.5 %) | scope |
| 3 | 218 (3.6 %) | 54 (0.9 %) | scope, page-table walks skipped while the cgroup counters are unchanged |
| 4 | 176 (2.9 %) | 51 (0.85 %) | scope and skipped walks |

A 30 s split of the memory thread (scope variant) gave 1 user tick and 77 system ticks:
the cost is the kernel walking page tables for `smaps_rollup`, so it does not depend on
the build profile. The totals for all browser processes (566-1195 ticks per minute)
vary with what the five live pages do and are not a clean comparison.
