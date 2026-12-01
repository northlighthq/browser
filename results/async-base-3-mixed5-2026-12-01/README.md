# async runs: mixed-5 before and after the UI-thread and UI-message changes

Six runs made on 2026-12-01, interleaved: `async-base-1`, `async-new-1`, `async-base-2`,
`async-new-2`, `async-base-3`, `async-new-3` (all `-mixed5`).

- `async-base-*`: debug build of commit `7da00d3`.
- `async-new-*`: debug build of commit `0dc2ef6`: commands moved instead of cloned, one
  settings thread, download files and folders chosen off the UI thread, the governor's
  frame queries outside the shell borrow, coalesced UI state pushes, favicons and the
  link status in messages of their own, the new tab photo served once.

`run.json` records the checked-out commit (`ffadd30`), not the binaries'.

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-5.txt --label
<label> --binary <binary> -- --ozone-platform=x11 --memory-budget-mb=100000`, on a
private Xvfb display, default settle (45 s) and idle (30 s) windows, so the governor
neither compresses nor discards. No run used swap.

Machine: AMD Ryzen AI 7 350 (16 CPUs), 30 GiB RAM, Arch Linux, kernel 7.1.9-arch1-2,
zram swap 15.2 GiB (zstd, about 9.5 GiB in use by other programs), zswap off, MGLRU
0x0007, governor `performance`, on mains power. CEF 158.0.6. The machine was shared with
other builds: load average (1 min) between 6.4 and 8.5 during the series.

| Run | Honest total (MiB) | Browser process PSS (MiB) | Renderers PSS (MiB, 10) | PSS total (MiB) | Idle CPU |
|---|---|---|---|---|---|
| `async-base-1` | 810 | 221 | 680 | 1072 | 4.3 % |
| `async-new-1` | 816 | 223 | 684 | 1079 | 4.7 % |
| `async-base-2` | 816 | 223 | 686 | 1080 | 5.3 % |
| `async-new-2` | 812 | 228 | 682 | 1092 | 5.0 % |
| `async-base-3` | 819 | 228 | 688 | 1100 | 4.7 % |
| `async-new-3` | 811 | 228 | 680 | 1092 | 4.3 % |

No difference beyond the spread between runs of one build (810-819 MiB before, 811-816
MiB after): the changes neither save nor cost memory with five web pages open, where no
new tab page and few UI pushes are involved. These runs are also the governor baseline
after the fixes: no governor default was changed (see the ntp and uistate runs of the
same day for what the changes did save).
