# landing-idle: CPU of an idle new tab page (first run, found a bug)

Question: how much CPU does an idle new tab page cost with a static background and with
an animated one, and does the animated one stop when the page is hidden or the user
asks for reduced motion (ADR 0069)?

Result: static backgrounds cost about what the idle browser costs (3.6-3.8 % of one
core, mostly the browser process). The animated background cost 47.5 % of one core on
Xvfb, 40 % of it in the GPU process (software compositing; see below). Hidden behind
another tab it stopped (2.95 %). Under reduced motion it did **not** stop (37.5 %):
one of its three layers kept running because the page's reduced-motion rule reset that
layer's play state. The fix and a second run are in `landing-idle-2-2026-12-07`; this
run is kept as the record of the bug.

## Method

`node tools/bench/landing-idle.mjs --label landing-idle` (protocol in
`../README.md`, "New tab page idle cost"): 3 runs of 5 phases in turn, 5 s settle,
20 s measured per phase, CPU ticks of every process descended from the browser from
`/proc/<pid>/stat` (`utime + stime`), split by `--type=`. Figures are percent of one
core; per phase the median of 3 samples, with minimum and maximum. No confidence
intervals: 3 samples per phase.

| Phase | Median | Min-max | Background moving |
|---|---|---|---|
| `theme` | 3.55 % | 3.55-3.65 | no |
| `photo` | 3.80 % | 3.60-4.00 | no |
| `animated` | 47.50 % | 47.40-47.65 | yes |
| `animated-hidden` | 2.95 % | 2.90-2.95 | no |
| `animated-reduced-motion` | 37.50 % | 37.45-37.70 | no (but one layer ran) |

By process type, run 1: `animated` browser 3.1, GPU 39.95, renderer 4.6;
`animated-reduced-motion` browser 3.1, GPU 30.15, renderer 4.45.

## Environment

- Arch Linux, kernel 7.3.7-2-cachyos; AMD Ryzen AI 7 350 (16 threads), 31.8 GB RAM;
  NVIDIA RTX 5060 Max-Q and AMD Radeon 860M, neither used: the browser ran on a private
  Xvfb display (`Xvfb :194`, 1400x900x24, `--ozone-platform=x11`), where Chromium
  composites in software. Animated figures are therefore an upper bound for a machine
  with a working GPU; the GPU-composited cost was not measured (UNVERIFIED).
- Swap: zram0, 15.9 GB, zstd, 15.87 GB used during the run (the machine was under
  memory pressure from other work); zswap off (`N`); MGLRU `0x0007`; CPU governor
  `powersave`; on mains power (`ACAD` online, battery full).
- CEF 158.0.6; debug build (`target/debug/browser`) of commit `02faa092` with the
  benchmark script uncommitted; extra switches: none.
- Load average before 3.65 / 4.86 / 5.31, after 2.34 / 3.70 / 4.68: other agents'
  sessions ran on the machine; heavy jobs were serialised by a lock, so no build ran
  during the measurement.
- The `animated-hidden` phase can overlap the tab governor freezing the hidden tab,
  which would also stop its animation; the phase does not tell the two apart.
