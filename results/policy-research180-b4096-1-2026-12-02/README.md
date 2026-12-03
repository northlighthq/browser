# Research-180 with a 4 GiB budget, exploratory (2026-12-02)

One exploratory run of the tab set a researcher keeps open (180 pages, 105 of them on
a site open in more than one tab) under a 4096 MiB budget, to see where memory goes at
that scale before choosing what to change. **It is not a measurement under the
protocol of `../README.md`:** n = 1, and the quiet gate was not met (two `tokensave`
processes at 50 % CPU each when it started, 5-minute load 4.87). Use its numbers as
orientation only; do not quote them as results.

What it showed, with that caveat:

- No tab was discarded (180 live, 79 frozen): the discard limits of `6de650d` (12 hours
  unused, 100 tabs open) held, and the budget was kept by compression.
- 101 tabs were never frozen. Most of them are on a site open in several tabs (arXiv,
  Wikipedia, GitHub), which the governor of `6de650d` never froze. Unfrozen
  background tabs keep running timers: 21.3 % idle CPU, and 612 219 anonymous
  refaults (608 521 pages read back from zram) while compressing them.
- Honest total 4089 MiB (governed 2080 MiB, SwapPss 6404 MiB at a zram ratio of 3.19).
  Web renderers held 1317 MiB resident and 6397 MiB in zram (197 processes), the
  browser process 379 MiB, the GPU process 174 MiB, the UI page's renderer 91 MiB.
- Showing a compressed tab took 22-177 ms (`--switch-probe`, five pages).

## Method

- Binary: release build at `6de650d` (`environment.commit`), run as
  `target/release/nlmeasure` (renamed because a service on this machine regroups
  executables named "browser", see `../ram-breakdown-2026-12-01/README.md`); switch
  `--memory-budget-mb=4096`.
- `tools/bench/memory.mjs`: tab set `tools/bench/tabsets/research-180.txt`, settle
  120 s, idle 30 s, tab gap 1.5 s, switch probe, private headless Weston, throwaway
  profile, own systemd scope with one cgroup per renderer. Loading the 180 tabs took
  277 s.

  ```sh
  node tools/bench/memory.mjs --tabset tools/bench/tabsets/research-180.txt \
    --label policy-research180-b4096-1 --settle 120 --idle 30 --gap 1500 \
    --switch-probe 5 \
    --binary target/release/nlmeasure -- --memory-budget-mb=4096
  ```

- Machine: AMD Ryzen AI 7 350 (Radeon 860M), 30 GiB, Arch Linux, kernel 7.1.9-arch1-2,
  zram 15.2 GiB (zstd; 6.2 GiB used by other programs before the run), zswap off,
  MGLRU on (`0x0007`), `performance` governor and AC power (read after the run, not
  recorded in `run.json`), Wayland session; CEF 158
  (Chromium 158.0.8127.89). Run between 23:19 and 23:28 local time; 1-minute load
  3.57 before and 4.48 after.
- One sample; no percentiles or confidence intervals. The machine has 30 GiB, so the
  run says nothing about how an 8 GB machine with a smaller zram device behaves when
  the system itself runs short.
