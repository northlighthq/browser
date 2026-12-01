# async2 runs: mixed-5 before and after the async changes, repeated on a quiet machine

These six runs repeat the `async-*-mixed5-2026-12-01` series, which may be skewed:
end-to-end runs and builds of other branches of this project overlapped some of those runs. Same binaries,
same command, made on 2026-12-01, interleaved: `async2-base-1`, `async2-new-1`,
`async2-base-2`, `async2-new-2`, `async2-base-3`, `async2-new-3` (all `-mixed5`). No other
benchmark, build or end-to-end run of this project ran during the series.

- `async2-base-*`: debug build of commit `7da00d3`.
- `async2-new-*`: debug build of commit `0dc2ef6` (see `async-new-1-mixed5-2026-12-01`
  for what it contains).

`run.json` records the checked-out commit (`5959f8a`), not the binaries'.

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-5.txt --label
<label> --binary <binary> -- --ozone-platform=x11 --memory-budget-mb=100000`, on a
private Xvfb display, default settle (45 s) and idle (30 s) windows, so the governor
neither compresses nor discards. No run used swap.

Machine: AMD Ryzen AI 7 350 (16 CPUs), 30 GiB RAM, Arch Linux, kernel 7.1.9-arch1-2,
zram swap 15.2 GiB (zstd, about 9.5 GiB in use by other programs), zswap off, MGLRU
0x0007, governor `performance`, on mains power. CEF 158.0.6. Load average (1 min)
between 3.1 and 4.5 during the series; desktop programs (a chat client, a browser) kept
running.

| Run | Honest total (MiB) | Browser process PSS (MiB) | Renderers PSS (MiB, 10) | PSS total (MiB) | Idle CPU |
|---|---|---|---|---|---|
| `async2-base-1` | 807 | 229 | 678 | 1084 | 4.1 % |
| `async2-new-1` | 811 | 229 | 680 | 1087 | 3.9 % |
| `async2-base-2` | 813 | 228 | 683 | 1089 | 3.7 % |
| `async2-new-2` | 807 | 229 | 679 | 1084 | 4.1 % |
| `async2-base-3` | 817 | 228 | 687 | 1092 | 3.5 % |
| `async2-new-3` | 813 | 229 | 683 | 1089 | 4.7 % |

Same conclusion as the first series: no difference beyond the spread between runs of one
build (807-817 MiB before, 807-813 MiB after). The changes neither save nor cost memory
with five web pages open. No governor default was changed.
