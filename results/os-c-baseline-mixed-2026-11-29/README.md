# os-c runs: renderers first, then the browser cgroup (mixed-20)

Two runs made back to back on 2026-11-29, about 10:20-10:30 local time:

- `os-c-scope-mixed` (first): like `os-b-final-mixed`, except that compression takes
  memory first from the renderers whose tabs may all be compressed and the rest from the
  browser cgroup (browser, zygotes, GPU and utility processes), and that compression may
  start as soon as any live tab is in the background (as in the baseline).
- `os-c-baseline-mixed` (second): the build of commit `602a89d`.

Both: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --settle 120`
(idle window 30 s), default budget (1024 MiB), debug builds, no extra switches. One run
each, no confidence intervals. Preliminary: other programs and browser builds ran on the
machine at the same time. Environment as in `os-b-baseline-mixed-2026-11-29/README.md`.
Free zram before: 4.6 GB and 3.6 GB.

| Run | Governed | Honest total | SwapPss | Refaults (pages) | Idle CPU | Live / discarded |
|---|---|---|---|---|---|---|
| `os-c-scope-mixed` | 789 | 879 | 220 | 17120 | 2.5 % | 4 / 16 |
| `os-c-baseline-mixed` | 748 | 858 | 252 | 34086 | 3.3 % | 4 / 16 |

Figures in MiB except refaults (`cgroup.refaultAnon`, 4 KiB pages read back from swap).
This variant was not kept: `node tools/e2e/governor.mjs` failed with it, and with an
earlier variant that also compressed the browser cgroup ("over budget, background tabs
are discarded" timed out after 30 s); the baseline binary passed the same test right
before. Likely cause, not verified: with a 128 MiB budget, below the browser's fixed
cost, compressing the browser cgroup (which here also holds the network service and the
zygotes) kept freeing at least a quarter of each request, so the governor kept
compressing instead of discarding.
