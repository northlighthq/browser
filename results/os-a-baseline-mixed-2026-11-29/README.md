# os-a runs: browser-owned systemd scope, one cgroup per renderer (mixed-20)

Two runs made back to back on 2026-11-29, about 09:20-09:30 local time:

- `os-a-baseline-mixed`: the build of commit `602a89d` (`target/debug/browser-baseline`).
- `os-a-scope-mixed`: the same commit plus the uncommitted change that creates the
  browser's own delegated scope, places each renderer in its own cgroup, passes the
  original `argv` to CEF and compresses only renderers of compressible tabs.

Both: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --settle 120`
(idle window 30 s), default budget (1024 MiB), debug builds, no extra switches. One run
each; no confidence intervals. Preliminary: other programs and other browser builds were
running on the machine at the same time.

Environment: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350, 30 GiB RAM, AMD
Radeon 840M/860M and NVIDIA RTX 5060 Max-Q, zram swap only (`/dev/zram0`, 15.2 GiB,
zstd), zswap off, MGLRU on (`0x0007`), CPU governor `performance`, on AC power, CEF
158.0.6 (Chromium 158.0.8127.89).

**The zram device was full during both runs** (`environment.swapsBefore`: 18 MB and
41 MB free of 15.2 GiB), filled by other programs. `memory.reclaim` could not move
memory into zram, so the compression path was not exercised: `swapPssTotal` is 14 MB
and 0 MB. The runs only show that the new process layout does not change the result
when compression is unavailable:

| Run | Governed | Honest total | Total PSS | Idle CPU | Live / discarded | Cgroups measured |
|---|---|---|---|---|---|---|
| `os-a-baseline-mixed` | 802 | 808 | 1053 | 4.2 % | 3 / 17 | 2 (bench scope, Chromium scope) |
| `os-a-scope-mixed` | 832 | 832 | 1086 | 4.5 % | 3 / 17 | 7 (browser leaf, renderer leaves) |

Figures in MiB. The differences are within what consecutive runs of live pages vary.
`byKind` in `os-a-scope-mixed` lists every process as `browser` because the harness
did not yet parse the space-separated process titles; fixed in the harness afterwards.
