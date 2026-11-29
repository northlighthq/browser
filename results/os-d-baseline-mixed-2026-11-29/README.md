# os-d runs: renderer-only compression against the baseline, second pair (mixed-20)

Two runs made back to back on 2026-11-29, about 10:40-10:50 local time:

- `os-d-final-mixed` (first): the kept variant, the same as `os-b-final-mixed`:
  browser-owned delegated scope with one cgroup per renderer, original `argv` passed to
  CEF, compression only from renderers whose tabs may all be compressed (in the
  background for at least 10 s, not loading, not playing audio), compression paused
  while zram is full, page-table walks skipped while the scope's cgroup counters are
  unchanged.
- `os-d-baseline-mixed` (second): the build of commit `602a89d`.

Both: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --settle 120`
(idle window 30 s), default budget (1024 MiB), debug builds, no extra switches. One run
each, no confidence intervals. Preliminary: other programs and browser builds ran on the
machine at the same time. Environment as in `os-b-baseline-mixed-2026-11-29/README.md`.
Free zram before: 5.8 GB for both.

| Run | Governed | Honest total | SwapPss | Refaults (pages) | Idle CPU | Live / discarded |
|---|---|---|---|---|---|---|
| `os-d-final-mixed` | 846 | 968 | 287 | 20468 | 1.7 % | 4 / 16 |
| `os-d-baseline-mixed` | 796 | 926 | 305 | 74935 | 3.2 % | 4 / 16 |

Figures in MiB except refaults (`cgroup.refaultAnon`, 4 KiB pages read back from swap).
Same number of live tabs; the kept variant read 3.7 times fewer pages back from swap and
used about half the idle CPU, with an honest total 42 MiB higher (both under the 95 %
threshold of the budget, 973 MiB).

`SwapPss` by process kind (`processes` in `run.json`): new build 287 MiB in renderers and
0 in every other process; baseline 50 MiB in renderers and 234 MiB in the GPU process
(79), the browser process (78) and the network service (77), the rest in audio and
zygotes.
