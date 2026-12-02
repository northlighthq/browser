# Purge before compressing, mixed-20 (2026-12-02)

Measures the defaults that follow from `../frozen-touch-2026-12-01/`: Chromium's
background purge runs 15-20 s after a tab is hidden (`MemoryPurgeInBackground`
parameters in the browser's feature list), the governor compresses a tab only 35 s
after it was hidden (20 s plus 15 s for the purge's garbage collection), on every path,
and a frozen tab's renderers are compressed once that wait is over, also under budget.

**Result: adopted.** With the default 1 GiB budget, the honest total fell from
914 MiB [865-930] to 780 [773-791] (-15 %) while nine tabs stayed alive instead of five
(11 discarded instead of 15). Without a budget (all 20 tabs alive) it fell from 1972
[1954-1974] to 1170 [1161-1171] MiB (-41 %). The price: the browser reads more pages
back from zram (30073 against 12806 anonymous refaults with the budget, about 117
against 50 MiB per run; 75168 against none without), and showing a compressed tab
read 2-36 MiB back (`main`: 0-22 MiB). Sampled at 330 s, after every tab's purge in
both builds and after Blink's 5-minute timers, the difference held (1938 against
1183 MiB, n = 1 each) and `new` had read back no more than at 120 s. Trimming heaps
only after frees (`--trim-only-after-frees` from that experiment) was neutral, with no
heap growth, and is adopted as the default without a switch.

## Method

- Groups, interleaved per round (main, new, main without budget, new without budget),
  n = 3 each, then one late pair without budget sampled after 330 s instead of 120 s
  (`main-nobudget-late-mixed20-1`, `new-nobudget-late-mixed20-1`) and two runs of `new`
  plus the trim switch without budget (`trim-nobudget-mixed20-1`, `-2`: a release build
  of `2b4f21b` with the switch of the earlier experiment ported but not committed, run
  as `target/release/nltrim`; the switch made the browser and every renderer trim only
  after frees, which is what the branch now does without it):
  - `main`: release build of `9ba0a26` (origin/main), run as `target/release/nlmain`;
  - `new`: release build of `2b4f21b` (this branch before trimming only after frees;
    no switches), run as `target/release/nlmeasure`;
  - `-nobudget` groups add `--memory-budget-mb=100000`, so nothing is discarded and
    only `new` compresses (frozen tabs, under budget).
- `tools/bench/memory.mjs`, protocol of `../README.md`: mixed-20, settle 120 s, idle
  30 s, tab gap 1.5 s, `--switch-probe 3`, private headless Weston (GL renderer on the
  AMD iGPU), throwaway profile, own systemd scope with one cgroup per renderer (the
  binaries are renamed because a service on this machine regroups executables named
  "browser", see `../ram-breakdown-2026-12-01/README.md`):

  ```sh
  node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --label new-nobudget-mixed20-<n> \
    --settle 120 --idle 30 --gap 1500 --switch-probe 3 --binary target/release/nlmeasure \
    -- --memory-budget-mb=100000
  ```

- Quiet gate before every run: AC power, `performance` CPU governor, 1-minute load
  below 4, no `cargo`, `rustc`, other benchmark, browser, Weston or end-to-end test.
  A watcher logged every 2 s whether a compile, a browser named `browser`, an
  end-to-end test or a second Weston was running. It started 14 s after the first run
  (`main-mixed20-1`) began, during its tab loading, and logged nothing during any of the
  16 runs. It writes only when it sees something, so the empty log is the whole record.
- `environment.commit` in `run.json` is the repository's HEAD when the run ended
  (`2b4f21b` for every run); the `main` runs used the `9ba0a26` binary all the same
  (`binary` in `run.json`).
- Machine: AMD Ryzen AI 7 350 (Radeon 860M), 30 GiB, Arch Linux, kernel 7.1.9-arch1-2,
  zram 15.2 GiB (zstd, about 7.2 GiB already used by other programs), zswap off, MGLRU
  on (`0x0007`), CEF 158 (Chromium 158.0.8127.89), on AC; runs between 02:39 and
  03:48 local time, 1-minute load 0.2-1.6 before and 0.3-1.4 after.
- Medians and [min-max]; no percentiles or confidence intervals at n = 3.

## Results

### Main against new, settle 120 s

```sh
node scripts/compare.mjs main=runs:main-mixed20 new=runs:new-mixed20 \
  main-nobudget=runs:main-nobudget-mixed20 new-nobudget=runs:new-nobudget-mixed20
```

#### Headline (MiB, median [min-max])

| Group | Runs | Honest total | Governed | SwapPss | Live (frozen) / discarded | Idle CPU % | Anonymous refaults (pages) |
|---|---|---|---|---|---|---|---|
| main | 3 | 914 [865-930] | 898 [854-920] | 39 [36-61] | 5 [5-5] (4 [4-4]) / 15 [15-15] | 2.8 [2.7-2.9] | 12806 [12070-19563] |
| new | 3 | 780 [773-791] | 641 [632-651] | 518 [516-526] | 9 [9-9] (8 [8-8]) / 11 [11-11] | 2.3 [2.2-2.4] | 30073 [25785-30538] |
| main-nobudget | 3 | 1972 [1954-1974] | 1972 [1954-1974] | 0 [0-0] | 20 [20-20] (19 [19-19]) / 0 [0-0] | 4.9 [3.4-5.4] | 0 [0-0] |
| new-nobudget | 3 | 1170 [1161-1171] | 871 [869-882] | 1072 [1065-1096] | 20 [20-20] (19 [19-19]) / 0 [0-0] | 2.6 [2.6-2.9] | 75168 [74494-75867] |

#### Governed per role (MiB, median [min-max]); SwapPss in brackets after the slash

| Role | main | new | main-nobudget | new-nobudget |
|---|---|---|---|---|
| renderer:web | 542 [496-559] / 39 | 284 [269-287] / 518 | 1589 [1573-1590] / 0 | 489 [487-498] / 1072 |
| browser | 152 [152-152] / 0 | 154 [152-155] / 0 | 169 [168-169] / 0 | 169 [168-169] / 0 |
| gpu-process | 97 [95-101] / 0 | 99 [97-100] / 0 | 103 [102-103] / 0 | 103 [102-104] / 0 |
| utility:network | 42 [42-42] / 0 | 42 [42-43] / 0 | 43 [42-43] / 0 | 43 [42-43] / 0 |
| renderer:ui | 34 [34-35] / 0 | 34 [34-34] / 0 | 36 [36-37] / 0 | 37 [36-37] / 0 |
| utility:audio | 16 [16-16] / 0 | 16 [16-16] / 0 | 16 [16-16] / 0 | 16 [16-16] / 0 |
| zygote(unsandboxed) | 8 [8-8] / 0 | 8 [8-8] / 0 | 8 [8-8] / 0 | 8 [8-8] / 0 |
| utility:storage | 6 [6-6] / 0 | 6 [6-6] / 0 | 7 [6-7] / 0 | 7 [6-7] / 0 |
| zygote | 3 [3-3] / 0 | 3 [3-3] / 0 | 2 [2-2] / 0 | 2 [2-2] / 0 |

#### glibc heaps (MiB, median): in use, `[heap]` + arenas resident, arena mappings

| Role | main | new | main-nobudget | new-nobudget |
|---|---|---|---|---|
| browser | 56.2 / 82.5 / 15 | 61.3 / 83.7 / 15 | 81.7 / 94.3 / 14 | 81.3 / 94.4 / 15 |
| gpu-process | 82.1 / 76.3 / 14 | 82.3 / 75.9 / 14 | 85.9 / 78.0 / 13 | 86.8 / 76.6 / 14 |
| utility:network | 13.5 / 24.7 / 16 | 14.3 / 24.4 / 16 | 15.0 / 24.5 / 16 | 15.0 / 25.0 / 16 |
| renderer:ui | 9.6 / 6.9 / 15 | 9.6 / 7.0 / 15 | 10.3 / 6.8 / 15 | 10.2 / 6.8 / 15 |
| renderer:web | 124.8 / 104.4 / 121 | 186.7 / 102.8 / 195 | 378.7 / 326.5 / 420 | 368.7 / 187.0 / 422 |

#### Web renderers by what they host (MiB honest, sum per run, median)

| Renderer hosts | main | new | main-nobudget | new-nobudget |
|---|---|---|---|---|
| active tab | 117 [112-122] (1 renderers) | 114 [113-115] (1 renderers) | 130 [126-133] (1 renderers) | 109 [105-110] (1 renderers) |
| frozen tab | 229 [228-237] (4 renderers) | 219 [219-224] (8 renderers) | 1211 [1173-1213] (19 renderers) | 566 [563-567] (19 renderers) |
| subframes only | 211 [156-219] (3 renderers) | 88 [78-89] (4 renderers) | 250 [249-267] (8 renderers) | 113 [108-114] (8 renderers) |

#### Switch probe: activating a frozen tab (median [min-max] over all probes)

| Group | Probes | Time to draw (ms) | Pages read back from swap | Errors |
|---|---|---|---|---|
| main | 7 | 43 [32-56] | 1660 [483-5695] | - |
| new | 6 | 82 [48-115] | 7540 [5114-9210] | - |
| main-nobudget | 9 | 31 [21-104] | 0 [0-0] | - |
| new-nobudget | 9 | 38 [22-48] | 1453 [583-3783] | - |

| Group | Run | Page | ms | Pages read back |
|---|---|---|---|---|
| main | `main-mixed20-1` | https://www.figma.com/ | 43 | 1132 |
| main | `main-mixed20-1` | https://discord.com/ | discarded before it was shown | - |
| main | `main-mixed20-1` | https://medium.com/ | 47 | 5695 |
| main | `main-mixed20-2` | https://www.figma.com/ | 32 | 2438 |
| main | `main-mixed20-2` | https://discord.com/ | discarded before it was shown | - |
| main | `main-mixed20-2` | https://medium.com/ | 33 | 1660 |
| main | `main-mixed20-3` | https://discord.com/ | 49 | 483 |
| main | `main-mixed20-3` | https://medium.com/ | 39 | 721 |
| main | `main-mixed20-3` | https://www.reddit.com/r/programming/ | 56 | 2434 |
| new | `new-mixed20-1` | https://app.diagrams.net/ | 54 | 6150 |
| new | `new-mixed20-1` | https://www.twitch.tv/ | discarded before it was shown | - |
| new | `new-mixed20-1` | https://www.imdb.com/ | 109 | 8958 |
| new | `new-mixed20-2` | https://app.diagrams.net/ | 53 | 6152 |
| new | `new-mixed20-2` | https://www.twitch.tv/ | discarded before it was shown | - |
| new | `new-mixed20-2` | https://www.imdb.com/ | 113 | 9210 |
| new | `new-mixed20-3` | https://app.diagrams.net/ | 48 | 5114 |
| new | `new-mixed20-3` | https://www.twitch.tv/ | discarded before it was shown | - |
| new | `new-mixed20-3` | https://www.imdb.com/ | 115 | 8927 |
| main-nobudget | `main-nobudget-mixed20-1` | https://github.com/torvalds/linux | 29 | 0 |
| main-nobudget | `main-nobudget-mixed20-1` | https://en.wikipedia.org/wiki/United_States | 21 | 0 |
| main-nobudget | `main-nobudget-mixed20-1` | https://www.nytimes.com/ | 44 | 0 |
| main-nobudget | `main-nobudget-mixed20-2` | https://github.com/torvalds/linux | 31 | 0 |
| main-nobudget | `main-nobudget-mixed20-2` | https://en.wikipedia.org/wiki/United_States | 26 | 0 |
| main-nobudget | `main-nobudget-mixed20-2` | https://www.nytimes.com/ | 38 | 0 |
| main-nobudget | `main-nobudget-mixed20-3` | https://github.com/torvalds/linux | 29 | 0 |
| main-nobudget | `main-nobudget-mixed20-3` | https://en.wikipedia.org/wiki/United_States | 104 | 0 |
| main-nobudget | `main-nobudget-mixed20-3` | https://www.nytimes.com/ | 40 | 0 |
| new-nobudget | `new-nobudget-mixed20-1` | https://github.com/torvalds/linux | 38 | 1453 |
| new-nobudget | `new-nobudget-mixed20-1` | https://en.wikipedia.org/wiki/United_States | 41 | 651 |
| new-nobudget | `new-nobudget-mixed20-1` | https://www.nytimes.com/ | 32 | 2672 |
| new-nobudget | `new-nobudget-mixed20-2` | https://github.com/torvalds/linux | 22 | 1610 |
| new-nobudget | `new-nobudget-mixed20-2` | https://en.wikipedia.org/wiki/United_States | 40 | 583 |
| new-nobudget | `new-nobudget-mixed20-2` | https://www.nytimes.com/ | 48 | 3707 |
| new-nobudget | `new-nobudget-mixed20-3` | https://github.com/torvalds/linux | 37 | 1342 |
| new-nobudget | `new-nobudget-mixed20-3` | https://en.wikipedia.org/wiki/United_States | 32 | 643 |
| new-nobudget | `new-nobudget-mixed20-3` | https://www.nytimes.com/ | 48 | 3783 |

#### Runs

| Group | Run | Load before / after (1 min) | Honest | Live / discarded | Errors |
|---|---|---|---|---|---|
| main | `main-mixed20-1` | 1.62 / 0.81 | 865 | 5 / 15 | - |
| main | `main-mixed20-2` | 0.22 / 0.51 | 914 | 5 / 15 | - |
| main | `main-mixed20-3` | 0.51 / 0.5 | 930 | 5 / 15 | - |
| new | `new-mixed20-1` | 0.68 / 1.44 | 791 | 9 / 11 | - |
| new | `new-mixed20-2` | 0.37 / 0.36 | 773 | 9 / 11 | - |
| new | `new-mixed20-3` | 0.28 / 0.54 | 780 | 9 / 11 | - |
| main-nobudget | `main-nobudget-mixed20-1` | 1 / 0.68 | 1972 | 20 / 0 | - |
| main-nobudget | `main-nobudget-mixed20-2` | 0.39 / 0.25 | 1954 | 20 / 0 | - |
| main-nobudget | `main-nobudget-mixed20-3` | 0.3 / 0.34 | 1974 | 20 / 0 | - |
| new-nobudget | `new-nobudget-mixed20-1` | 0.38 / 0.36 | 1161 | 20 / 0 | - |
| new-nobudget | `new-nobudget-mixed20-2` | 0.21 / 0.77 | 1170 | 20 / 0 | - |
| new-nobudget | `new-nobudget-mixed20-3` | 0.21 / 0.44 | 1171 | 20 / 0 | - |

### Late samples (settle 330 s) and the trim switch, without budget

```sh
node scripts/compare.mjs main-nobudget-late=runs:main-nobudget-late-mixed20 \
  new-nobudget-late=runs:new-nobudget-late-mixed20 new-nobudget=runs:new-nobudget-mixed20 \
  trim-nobudget=runs:trim-nobudget-mixed20
```

#### Headline (MiB, median [min-max])

| Group | Runs | Honest total | Governed | SwapPss | Live (frozen) / discarded | Idle CPU % | Anonymous refaults (pages) |
|---|---|---|---|---|---|---|---|
| main-nobudget-late | 1 | 1938 [1938-1938] | 1938 [1938-1938] | 0 [0-0] | 20 [20-20] (19 [19-19]) / 0 [0-0] | 2.5 [2.5-2.5] | 0 [0-0] |
| new-nobudget-late | 1 | 1183 [1183-1183] | 889 [889-889] | 1085 [1085-1085] | 20 [20-20] (19 [19-19]) / 0 [0-0] | 2.6 [2.6-2.6] | 74420 [74420-74420] |
| new-nobudget | 3 | 1170 [1161-1171] | 871 [869-882] | 1072 [1065-1096] | 20 [20-20] (19 [19-19]) / 0 [0-0] | 2.6 [2.6-2.9] | 75168 [74494-75867] |
| trim-nobudget | 2 | 1168 [1162-1174] | 879 [879-880] | 1064 [1048-1081] | 20 [20-20] (19 [19-19]) / 0 [0-0] | 2.7 [2.5-2.8] | 74272 [74171-74372] |

#### glibc heaps (MiB, median): in use, `[heap]` + arenas resident, arena mappings

| Role | main-nobudget-late | new-nobudget-late | new-nobudget | trim-nobudget |
|---|---|---|---|---|
| browser | 82.8 / 94.5 / 15 | 80.4 / 94.5 / 15 | 81.3 / 94.4 / 15 | 81.3 / 94.6 / 15 |
| gpu-process | 87.3 / 78.3 / 14 | 86.3 / 77.2 / 14 | 86.8 / 76.6 / 14 | 85.4 / 74.3 / 13 |
| utility:network | 13.7 / 23.9 / 16 | 13.8 / 24.1 / 16 | 15.0 / 25.0 / 16 | 14.9 / 24.8 / 16 |
| renderer:ui | 10.3 / 6.8 / 15 | 10.2 / 6.8 / 15 | 10.2 / 6.8 / 15 | 10.3 / 6.9 / 15 |
| renderer:web | 364.9 / 314.1 / 421 | 385.2 / 185.8 / 423 | 368.7 / 187.0 / 422 | 371.7 / 187.9 / 423.5 |

#### Switch probe: activating a frozen tab (median [min-max] over all probes)

| Group | Probes | Time to draw (ms) | Pages read back from swap | Errors |
|---|---|---|---|---|
| main-nobudget-late | 3 | 37 [36-117] | 0 [0-0] | - |
| new-nobudget-late | 3 | 34 [32-47] | 1436 [603-3945] | - |
| new-nobudget | 9 | 38 [22-48] | 1453 [583-3783] | - |
| trim-nobudget | 6 | 31 [18-51] | 1368 [573-3875] | - |

## Reading

- **Default budget.** The browser goes over 95 % of its budget while mixed-20 loads.
  `main` ends with 15 tabs discarded and little compressed (SwapPss 39 MiB). `new`
  compresses every frozen tab once its purge is over, and ends with four more tabs
  alive at a lower total; web renderers hold 284 instead of 542 MiB resident. When
  each discard happened was not recorded.
- **No budget.** All 20 tabs stay alive in both groups. `main` compresses nothing
  (no budget pressure); `new` compresses the 19 frozen tabs' renderers once their purge
  is over: web renderers 489 MiB resident plus 1072 MiB in zram (about 290 MiB of RAM at
  the measured ratio of 3.7) against 1589 MiB resident.
- **Read-back.** `new` reads 74-76 thousand pages (about 290 MiB) back from zram per
  run without budget. In `../frozen-touch-2026-12-01/`, compressing at the freeze read
  back 84-85 thousand pages with the purge moved to 15-20 s and 215-244 thousand
  without. The counter is read with the samples, before the detail pass and the
  switch probe, and these runs end before Blink's 5-minute timers, so neither explains
  it. What reads it back was not measured here; a likely source is the part of each
  renderer that keeps running while frozen (IO thread, memory-infra, heap trimming,
  see the diagnostics there), whose pages `memory.reclaim` takes along with the cold
  ones. **UNVERIFIED.**
- **Switching to a frozen tab.** Without budget the same three tabs are probed in both
  groups: 38 ms [22-48] to draw with 1453 [583-3783] pages read back, against 31 ms
  [21-104] and none. With the budget the groups keep different tabs alive and probe
  different pages (`main`: Figma, Discord, Medium, Reddit; `new`: diagrams.net, IMDb),
  so their times are not comparable; IMDb took 109-115 ms and read back about 9000 pages
  (35 MiB).
- **Over budget, tabs younger than 35 s are discarded rather than compressed**, as
  before whenever compression is unavailable. In these runs `new` discarded fewer tabs
  than `main`, not more.
- **Late samples.** At 330 s `main`'s background purges have all run (1-4 min after
  hiding) and its total is 34 MiB below its 120 s median; `new` is where it was at
  120 s (1183 MiB). `new`'s refault counter stood at 74420 pages, just below the three
  120 s runs (74494-75867): nothing measurable was read back between about 3 and
  7 minutes after loading, Blink's 5-minute timers included.
  n = 1 per group.
- **Trimming only after frees, adopted.** With `--trim-only-after-frees` the honest
  total (1168 [1162-1174] MiB), the read-back (74272 [74171-74372] pages) and the heaps
  of every process (in use, resident, arena count) stayed within the spread of `new`
  without it (n = 2 against 3): neutral, and no heap grew. It is now the default, with
  no switch. The few hundred faults per renderer it removed in the diagnostics do not
  show in these totals. A trim now also waits for frees through libcef in the browser
  process, which frees through libcef all the time; frees that bypass libcef (Rust
  code, system libraries) do not count, and a session longer than these runs was not
  measured.

## Contents

- `runs/<label>/run.json`: one run each (`tools/bench/memory.mjs`).
- `scripts/compare.mjs`: prints the tables above.
