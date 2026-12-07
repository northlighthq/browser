# landing-idle-2: CPU of an idle new tab page (after the reduced-motion fix)

Question: as `landing-idle-2026-12-07`, after the fix to the animated background's
reduced-motion rule (commit `223d4b50`).

Result: under reduced motion the animated background now rests and the page costs what
a static one does (3.55 % of one core, from 37.5 % before the fix). Static backgrounds
cost 3.6-4.05 %, mostly the browser process; hidden behind another tab the animated
page costs 2.9 %. Moving, it costs 47.5 % of one core on Xvfb, about 40 points of it
in the GPU process, which composites in software there. With a working GPU that cost
was not measured (UNVERIFIED). Animated backgrounds are a choice the user makes; the
default background is the photo, and the default motion setting moves them only on
mains power.

## Method

`node tools/bench/landing-idle.mjs --label landing-idle-2` (protocol in
`../README.md`, "New tab page idle cost"): 3 runs of 5 phases in turn, 5 s settle,
20 s measured per phase, CPU ticks (`utime + stime` from `/proc/<pid>/stat`) of every
process descended from the browser, split by `--type=`. Figures are percent of one core;
per phase the median of 3 samples with minimum and maximum. No confidence intervals:
3 samples per phase.

| Phase | Median | Min-max | Background moving |
|---|---|---|---|
| `theme` | 4.05 % | 3.25-4.70 | no |
| `photo` | 3.60 % | 3.35-4.45 | no |
| `animated` | 47.50 % | 46.90-62.60 | yes |
| `animated-hidden` | 2.90 % | 2.80-2.95 | no |
| `animated-reduced-motion` | 3.55 % | 3.55-3.70 | no |

By process type, run 1: `animated` browser 2.9, GPU 39.45, renderer 4.55;
`animated-reduced-motion` browser 2.9, GPU 0.25, renderer 0.4.

The 62.6 % `animated` sample is run 0. The run started right after a workspace
`cargo test` (load average 36.7 / 22.2 / 13.8 at the start, 4.1 / 10.4 / 11.7 at the
end), and run 0's GPU process took 53.45 % against 39.45-39.9 % in runs 1 and 2. It is
kept and counted; the median does not depend on it.

## Environment

- Arch Linux, kernel 7.3.7-2-cachyos; AMD Ryzen AI 7 350 (16 threads), 31.8 GB RAM;
  NVIDIA RTX 5060 Max-Q and AMD Radeon 860M, neither used: private Xvfb display
  (`Xvfb :194`, 1400x900x24, `--ozone-platform=x11`), software compositing.
- Swap: zram0, 15.9 GB, zstd, full (15.92 GB used) at the end of the run: the machine
  was under memory pressure from other work; zswap off (`N`); MGLRU `0x0007`; CPU
  governor `powersave`; on mains power (`ACAD` online, battery full).
- CEF 158.0.6; debug build (`target/debug/browser`) of commit `223d4b50`, with the
  benchmark script and this directory uncommitted; extra switches: none.
- Other agents' sessions ran on the machine; heavy jobs were serialised by a lock, so no
  build ran during the measurement.
- The `animated-hidden` phase can overlap the tab governor freezing the hidden tab,
  which would also stop its animation; the phase does not tell the two apart.
