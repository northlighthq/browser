# sw runs: stopping the service worker of a discarded tab (memory.mjs pairs)

Six `memory.mjs` runs made on 2026-11-29 between 14:56 and 15:14, in this order:
`sw-before-mixed-1`, `sw-after-mixed-1`, `sw-after-mixed-2`, `sw-before-mixed-2`,
`sw-before-sw-1`, `sw-after-sw-1`. This README describes all six.

- `sw-before-*`: debug build of commit `c5d252f` (`target/debug/browser-before`).
- `sw-after-*`: the same plus the change that stops a discarded tab's running service
  worker once the tab has closed (`crates/app/src/workers.rs`), uncommitted at the time
  (`target/debug/browser`).

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/<set>.txt --settle 120
--binary <binary>` with the default 1024 MiB budget and default idle window (30 s).
Tab sets `mixed-20` and `sw-20` (twenty sites that register service or shared workers).
CEF 158.0.6 (Chromium 158.0.8127.89).

Machine: AMD Ryzen AI 7 350, 30 GiB RAM, Arch Linux, kernel 7.1.9, zram swap 15.2 GiB
(zstd) as the only swap with about 10.3-10.6 GiB already used by other programs before
each run (`swapsBefore`), zswap off, MGLRU on, CPU governor `performance`, on AC,
NVIDIA RTX 5060 and AMD Radeon 860M GPUs. The harness ran under a CPU quota of 1.5
CPUs on a machine shared with other workloads; idle CPU figures are indicative only.
One run per row.

| Run | Set | Governed | Honest total | Total PSS | Processes | Idle CPU | Live / discarded |
|---|---|---|---|---|---|---|---|
| `sw-before-mixed-1` | mixed | 884 | 896 | 1158 | 18 | 1.6 % | 5 / 15 |
| `sw-after-mixed-1` | mixed | 865 | 883 | 1141 | 18 | 1.8 % | 5 / 15 |
| `sw-after-mixed-2` | mixed | 898 | 898 | 1151 | 17 | 1.3 % | 5 / 15 |
| `sw-before-mixed-2` | mixed | 728 | 750 | 981 | 16 | 1.6 % | 4 / 16 |
| `sw-before-sw-1` | sw | 886 | 910 | 1150 | 17 | 2.6 % | 4 / 16 |
| `sw-after-sw-1` | sw | 890 | 927 | 1151 | 17 | 2.8 % | 4 / 16 |

Figures in MiB. No difference attributable to the change: the steady state after the
settle has no running service worker in either build (see
`sw-lifetime-2026-11-29`), and the spread between repeated runs of the same build
(750-896 MiB for `before` on mixed) is larger than any effect. The change acts in the
first ~30 s after a discard, which this protocol does not sample; that window is
measured in `sw-discard-probe-2026-11-29` and `sw-discard-fixture-2026-11-29`.

An earlier set of four runs with an intermediate version of the change was deleted
before publication: that version stopped the worker as the discard was issued, and on
real sites the closing page restarted it at once (`sw-discard-probe-2026-11-29`).
