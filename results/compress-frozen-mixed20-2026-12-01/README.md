# Compressing frozen tabs right away, mixed-20 (2026-12-01)

Candidate 1 of `../ram-breakdown-2026-12-01/README.md`: compress a tab's renderers into
zram as soon as the tab is frozen, instead of only when the browser is over 95 % of its
budget. Implemented behind `--compress-frozen-tabs` (default off); renderers that host
only subframes of the frozen tab are included, renderers shared with a tab in use or
the UI page are not.

**Result: one more live tab at the same budget, for six times as many pages read back
from zram; not adopted as a default.** With the default 1 GiB budget the governor keeps
the honest total near its trigger either way (909 against 907 MiB median), so the
saving shows as tabs kept alive: 6 live and 14 discarded in every run with the switch,
5 and 15 in every run without. The price is churn: the browser's cgroups read back
110771 anonymous pages (about 430 MiB) during a run, against 18586 without, because
frozen renderers keep touching part of the memory compressed from them (why a frozen
page's renderer touches that memory is not known: its compositor, IO and garbage
collector threads keep running). Showing a
frozen tab again took about as long (55 against 48 ms median to draw two frames).
The estimate in the breakdown (150-240 MiB saved) did not hold: frozen-tab renderers
held 50 MiB each with the switch against 57 MiB without.

## Method

- Ten runs, interleaved: `runs/off-mixed20-1` to `-5` (the new build without the
  switch, the control) and `runs/on-mixed20-1` to `-5` (with
  `--compress-frozen-tabs`). Same protocol as the baseline
  (`../ram-breakdown-2026-12-01/runs/a-gov-mixed20-2` to `-4`): `mixed-20`, default
  budget, settle 120 s, idle 30 s, release build run as `target/release/nlmeasure` on a
  private headless Weston, AC power, `performance` governor, quiet gate (load under 4,
  no compile, browser, Weston or benchmark job):

  ```sh
  node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --label on-mixed20-<n> \
    --settle 120 --idle 30 --switch-probe 3 --binary target/release/nlmeasure -- --compress-frozen-tabs
  ```

- Build: the browser code of d918e5d (built before `cargo fmt` reformatted that
  change; the code is the same). `environment.commit` in `run.json` (4627109) is the
  repository's HEAD when each run ended and includes only results added since.
- Switch probe (`--switch-probe 3`, see `../README.md`): after the samples and the
  detail pass, up to three frozen tabs are shown one after another; recorded are the
  time from the activate command until the page ran two animation frames, and the pages
  its renderers' cgroups read back from swap meanwhile. The first two control runs and
  the first variant run hit a harness bug (a tab discarded during the probe stopped it:
  "No target with given id found"); the harness was fixed before the other runs, which
  record such a tab as skipped. Their memory figures are unaffected.
- Machine as in the baseline README; runs between 19:36 and 20:21 local time. Load
  average before 0.92-3.94 and after 0.98-3.31 (1 min). A DisplayLink driver process
  used 72-157 % of a core before every run. **`on-mixed20-3`**: a compile from another
  worktree started as it began (rustc at 99 % of a core in the 2 s sample after the
  gate opened); its figures are in line with the other variant runs and it is kept;
  without it the variant's median honest total is 901 MiB.
- n = 5 per group (baseline n = 3); medians and [min-max]; no percentiles or confidence
  intervals.

## Results

### Headline (MiB)

| Group | Honest total | Governed | SwapPss | Live (frozen) / discarded | Idle CPU % | Anonymous refaults (pages) |
|---|---|---|---|---|---|---|
| baseline (b515a3c) | 925 [868-936] | 897 [852-917] | 45 [37-67] | 5 (4) / 15 | 2.5 [1.1-3.4] | 12474 [11742-15905] |
| off (control) | 907 [874-940] | 875 [858-916] | 56 [37-77] | 5 (4) / 15 | 1.6 [1.4-3.3] | 18586 [5204-20291] |
| on (`--compress-frozen-tabs`) | 909 [887-912] | 846 [834-851] | 138 [90-177] | 6 (5) / 14 | 1.9 [1.5-2.3] | 110771 [79582-116211] |

### Governed per role (MiB, median [min-max]) / SwapPss

| Role | Baseline | Off | On |
|---|---|---|---|
| web renderers | 540 [496-562] / 45 | 521 [504-564] / 56 | 492 [479-494] / 138 |
| browser process | 149 / 0 | 149 [149-150] / 0 | 151 [150-151] / 0 |
| GPU process | 100 [98-100] / 0 | 97 [95-98] / 0 | 97 [91-99] / 0 |
| network service | 40 / 0 | 41 [40-42] / 0 | 41 [40-41] / 0 |
| UI renderer | 35 [34-35] / 0 | 34 [33-35] / 0 | 34 [34-35] / 0 |
| audio, zygotes, storage | 33 | 33 | 33 |

### Web renderers by what they host (MiB honest, sum per run, median [min-max])

| Renderer hosts | Baseline | Off | On |
|---|---|---|---|
| the active tab | 114 [113-116] (1) | 115 [113-117] (1) | 116 [113-116] (1) |
| frozen tabs | 236 [234-237] (4) | 228 [221-237] (4) | 249 [249-252] (5) |
| only subframes | 216 [166-230] (3) | 215 [179-246] (4) | 186 [167-198] (4) |

With the switch the sixth live tab was BBC News in every run. Figma's renderer of Vimeo
players, which only hosts subframes of a frozen tab, stayed at 105-125 MiB governed with
0-20 MiB of `SwapPss` (98-116 and 9-24 without): what was compressed from it came back,
which is where much of the extra read-back goes. Other renderers that host only
subframes held up to 101 MiB of `SwapPss` with the switch.

### Showing a frozen tab again (switch probe)

| Group | Probes | Time to draw two frames (ms) | Pages read back meanwhile |
|---|---|---|---|
| off | 8 | 48 [42-87] | 1719 [292-7242] |
| on | 9 | 55 [19-69] | 3050 [605-10155] |

Figma with the switch read back 2755-10155 pages (11-40 MiB) and drew in 55-59 ms;
without it, 5456 pages and 42 ms (one probe). A tab was discarded during the probe
before its turn in four runs (Discord in `off-mixed20-5`, `on-mixed20-2` and `-3`;
Figma in `on-mixed20-5`) and is recorded as skipped. Drawing two
frames does not mean the page's memory is back: a page reads the rest back as it runs
and scrolls, which these figures do not cover.

## Side effects

- Pages read back from zram rose sixfold over a run (`refaultAnon` 110771 against
  18586; `pswpin` 78309-114647 against 5204-20036): memory compressed from frozen
  renderers is touched again, so compression and decompression keep running. Idle CPU
  over the 30 s window did not rise measurably (1.9 against 1.6 %), but the CPU and
  battery cost over longer periods is unmeasured.
- The budget logic is unchanged and still decides how many tabs stay alive, so under the
  default budget the honest total is not lower; the switch keeps more tabs alive
  instead. Whether it helps at a 450 MiB budget, where the floor of the other processes
  (about 357 MiB) leaves little to compress, is not measured.

## Reproduce

```sh
node results/arena2-mixed20-2026-12-01/scripts/compare.mjs \
  baseline=results/ram-breakdown-2026-12-01/runs:a-gov-mixed20 \
  off=results/compress-frozen-mixed20-2026-12-01/runs:off \
  on=results/compress-frozen-mixed20-2026-12-01/runs:on
```
