# glibc `arena_max=2` on mixed-20 (2026-12-01)

Does limiting glibc malloc to two arenas per process return the free memory the
browser and network service keep in their heaps? Candidate 4 of
`../ram-breakdown-2026-12-01/README.md`, measured against its set (a).

**Result: no measurable saving; not adopted.** The honest total moved from 925 to
892 MiB median, inside the run-to-run spread (868-936 against 849-934). The roles the
change targets did not shrink: browser process 149 MiB in both, network service 40 MiB
in both, GPU process 100 to 96 MiB. The browser process's heaps held 30 MiB more than
was in use, against 26 MiB in the baseline: the retained memory is in the main heap
(`[heap]`), which the arena limit does not touch.

## Method

- Three runs, `runs/arena2-mixed20-1` to `-3`, against `a-gov-mixed20-2` to `-4` of
  `../ram-breakdown-2026-12-01/runs/` (the baseline, unchanged).
- Same binary as the baseline (release build of the browser code at b515a3c, run as
  `target/release/nlmeasure`), same tab set, protocol and display (private headless
  Weston on the AMD iGPU), started the same way:

  ```sh
  GLIBC_TUNABLES=glibc.malloc.arena_max=2 node tools/bench/memory.mjs \
    --tabset tools/bench/tabsets/mixed-20.txt --label arena2-mixed20-<n> \
    --settle 120 --idle 30 --binary target/release/nlmeasure
  ```

  The variable was set for the harness, Weston and the browser alike; only the browser's
  allocations matter here.
- The browser accepts the variable: `guard` warns only about `LD_PRELOAD` and
  `LD_AUDIT`. It reaches every process: on a throwaway run, the browser, GPU, network,
  storage and renderer processes each had one 64 MiB-aligned arena mapping (two in one
  renderer) instead of 9-15 without the variable. `/proc/<pid>/environ` cannot show it,
  because Chromium writes its process titles over the original environment block; the
  arena count in `/proc/<pid>/maps` is the evidence. In the measured runs the browser
  process had 1 arena mapping (15 in the baseline) and the web renderers 10 in total
  (121).
- Machine: as in the baseline README (Arch Linux, kernel 7.1.9-arch1-2, Ryzen AI 7 350,
  30 GiB, zram zstd), on AC with the `performance` governor, quiet gate as in the
  baseline (load under 4, no compile, browser, Weston or benchmark job). Runs between
  19:19 and 19:30 local time; load average 1.28-2.98 before and 1.5-2.65 after (1 min);
  a DisplayLink driver process used 136 % of a core before the third run.
- `environment.commit` in `run.json` is read at the end of a run: 7386acc for the first
  run, cabb9c1 for the others, because a harness change (`--switch-probe`, not used here)
  was committed while the series ran. Neither changes the browser.
- n = 3 per group; medians and [min-max]; no percentiles or confidence intervals.

## Results

### Headline (MiB)

| Group | Honest total | Governed | SwapPss | Live (frozen) / discarded | Idle CPU % | Anonymous refaults (pages) |
|---|---|---|---|---|---|---|
| baseline | 925 [868-936] | 897 [852-917] | 45 [37-67] | 5 (4) / 15 | 2.5 [1.1-3.4] | 12474 [11742-15905] |
| arena_max=2 | 892 [849-934] | 879 [828-912] | 49 [31-52] | 5 (4) / 15 | 1.4 [1.2-2.2] | 8901 [7426-20259] |

### Governed per role (MiB, median [min-max])

| Role | Baseline | arena_max=2 |
|---|---|---|
| web renderers | 540 [496-562] | 527 [480-561] |
| browser process | 149 [149-149] | 149 [144-149] |
| GPU process | 100 [98-100] | 96 [95-97] |
| network service | 40 [40-40] | 40 [40-40] |
| UI renderer | 35 [34-35] | 34 [33-34] |
| audio service | 16 | 16 |
| zygotes | 11 | 11 |
| storage service | 6 | 6 |

### glibc heaps (MiB, median): in use / `[heap]` plus arenas resident / arena mappings

| Role | Baseline | arena_max=2 |
|---|---|---|
| browser process | 55.9 / 81.7 / 15 | 56.9 / 87.4 / 1 |
| GPU process | 84.9 / 78.2 / 14 | 82.5 / 75.8 / 1 |
| network service | 12.8 / 22.8 / 16 | 11.9 / 22.5 / 2 |
| UI renderer | 9.4 / 6.7 / 15 | 9.4 / 6.1 / 1 |
| web renderers (sum) | 132.2 / 110.3 / 121 | 134.8 / 105.2 / 10 |

Web renderers hosting frozen tabs and subframes were 11 and 23 MiB lower in the median,
within their spread (frozen 234-237 against 225-235; subframes 166-230 against
160-244), and the same five tabs stayed live in every run.

## Side effects

- None seen in these runs: same live tabs, idle CPU not higher. Two arenas make threads
  share heap locks; the CPU cost under load (page loads, benchmarks) was not measured.
- The variable is read by glibc in every process, including the GTK image loaders the
  browser starts; it is not a browser setting and would have to be set by a launcher.

## Reproduce

```sh
node results/arena2-mixed20-2026-12-01/scripts/compare.mjs \
  baseline=results/ram-breakdown-2026-12-01/runs:a-gov-mixed20 \
  arena2=results/arena2-mixed20-2026-12-01/runs
```
