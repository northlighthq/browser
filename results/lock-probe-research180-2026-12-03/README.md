# Freezing tabs of sites open in several tabs, research-180 (2026-12-03)

Before 0989114 the governor never froze a background tab whose origin was open in
another tab, because a frozen page keeps its Web Locks and IndexedDB connections and can
stall the other tab. In the research tab set that is 101 of 180 tabs. 0989114 freezes
such a tab right after its page reported holding no Web Lock and no IndexedDB database
(`crates/app/src/memory/locks.rs`). This series compares the build before (base,
6de650d) with 0989114 (probe) on `research-180`, with a 4 GiB budget and without one.

**Result: 154 instead of 79 frozen tabs in every run. Without a budget the honest total
fell by about 1 GiB (6741 to 5733 MiB median, -15 %), for half again as many pages read
back from zram. With a 4 GiB budget the governor kept both arms near the budget, and the
probe arm ended further over it (4186 against 4000 MiB), with lower idle CPU (11.1
against 15.9 %).** Kept, with the caveats under "Side effects" and "Not explained".

## Method

- Twelve runs, `runs/base-*` and `runs/probe-*`, interleaved and alternating which arm
  goes first: `b4096` with `--memory-budget-mb=4096`, `nobudget` with
  `--memory-budget-mb=100000` (no budget ever reached). The browser's own memory
  monitor still compresses each tab's renderers once after it is frozen
  (`governor::compress_after_freeze`), so `nobudget` measures freezing plus that
  compression, without the budget's reclaim.
- Binaries: release builds of 6de650d (`target/release/nlmeasure`, base) and 0989114
  (`target/release/nlprobe`, probe), renamed because a service on this machine regroups
  executables named "browser" (`../ram-breakdown-2026-12-01/README.md`).
  `environment.commit` in every `run.json` is the repository's HEAD (0989114), not the
  base binary's commit.
- Harness: `tools/bench/memory.mjs`, `research-180`, settle 120 s, idle 30 s, tab gap
  1.5 s, switch probe of five tabs, throwaway profile, own systemd scope with one cgroup
  per renderer; loading the tabs took 271-272 s.

  ```sh
  weston --backend=headless --renderer=gl --width=1920 --height=1080 --refresh-rate=60000 \
    --socket=browser-bench-<label> --idle-time=0 --no-config &
  __EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json \
  WAYLAND_DISPLAY=browser-bench-<label> DISPLAY= \
    node tools/bench/memory.mjs --tabset tools/bench/tabsets/research-180.txt \
    --label <label> --settle 120 --idle 30 --gap 1500 --switch-probe 5 \
    --binary target/release/<nlmeasure|nlprobe> -- --memory-budget-mb=<4096|100000>
  ```

- Display: a private headless Weston 15.0.1 per run, GL renderer on the AMD Radeon 860M
  (radeonsi, Mesa).
- Quiet gate before every run: 1-minute load under 4, no `cargo`, `rustc`, `cc1plus`,
  `ninja`, `clang`, browser or Weston running; CPU governor `performance` and AC power
  checked at every gate. `base-b4096-3` waited 150 s for the load. Two `tokensave`
  processes (a code indexer of another program) used 50-51 % of a core each before every
  run; they were not stopped. The load average one minute after `probe-nobudget-2` was
  21.9 (cause not recorded; it was after the samples, before the next gate).
- Machine: AMD Ryzen AI 7 350, 30 GiB, Arch Linux, kernel 7.1.9-arch1-2, zram 15.2 GiB
  (zstd, 7.6-7.7 GiB used by other programs before each run), zswap off, MGLRU on
  (`0x0007`); CEF 158 (Chromium 158.0.8127.89). Runs between 02:47 and 04:28 local
  time (`date` in `run.json` is UTC).
- n = 3 per group; medians and [min-max]; no percentiles or confidence intervals.
- Not measured: the default budget (1 GiB), which a user with 180 tabs runs unless they
  change it; with it the governor is over budget the whole time.

## Results

### Headline (MiB, median [min-max])

| Group | Honest total | Governed | SwapPss | Live (frozen) / discarded | Idle CPU % | Anonymous refaults (pages) |
|---|---|---|---|---|---|---|
| base, no budget | 6741 [6730-6781] | 5969 [5942-6006] | 2483 [2471-2536] | 180 (78) / 0 | 4.3 [3.6-4.6] | 229025 [186961-231111] |
| probe, no budget | 5733 [5614-5743] | 4446 [4265-4450] | 4350 [4310-4558] | 180 (154) / 0 | 3.9 [3.4-5.8] | 347046 [298413-347581] |
| base, 4 GiB | 4000 [3993-4011] | 2038 [2035-2076] | 6367 [6313-6392] | 180 (79) / 0 | 15.9 [14.8-18.1] | 598298 [518306-635941] |
| probe, 4 GiB | 4186 [4160-4242] | 2188 [2153-2256] | 6455 [6388-6503] | 180 (154) / 0 | 11.1 [9.3-11.5] | 694593 [663722-710463] |

The ranges of the two arms do not overlap for the honest total in either budget, or for
idle CPU with the 4 GiB budget. No tab was discarded: the discard limits (12 hours
unused, 100 tabs open) were never met.

### Governed per role (MiB, median [min-max]) / SwapPss

| Role | base, no budget | probe, no budget | base, 4 GiB | probe, 4 GiB |
|---|---|---|---|---|
| web renderers | 5228 [5193-5246] / 2483 | 3698 [3508-3707] / 4350 | 1287 [1273-1341] / 6367 | 1431 [1390-1497] / 6455 |
| browser process | 390 / 0 | 394 / 0 | 389 / 0 | 394 / 0 |
| GPU process | 163 / 0 | 162 / 0 | 162 / 0 | 163 / 0 |
| UI renderer | 82 / 0 | 78 / 0 | 89 / 0 | 90 / 0 |
| network service | 70 / 0 | 64 / 0 | 68 / 0 | 69 / 0 |
| storage, audio, zygotes | 43 | 44 | 44 | 44 |

The difference is in the web renderers; the browser process holds 4-5 MiB more with
the probe (not examined).

### Showing a frozen tab again (switch probe)

The probe activates the first five frozen tabs in tab order, which differ between the
arms (with the probe, tabs of sites open in several tabs are frozen too). Per page,
three runs each, milliseconds to draw two frames / pages read back meanwhile:

| Page | base, no budget | probe, no budget | base, 4 GiB | probe, 4 GiB |
|---|---|---|---|---|
| docs.python.org (asyncio) | 21-29 / 173-223 | 22-28 / 191-217 | 21-28 / 190-202 | 25-32 / 474-1218 |
| stackoverflow.com (question) | 99-104 / 2466-2749 | 82-104 / 348-2816 | 99-110 / 2803-2994 | 104-159 / 2686-11243 |
| en.wikipedia.org (Transformer) | not frozen | 22-27 / 668-731 | not frozen | 23-59 / 1316-6791 |
| arxiv.org (abs page) | not frozen | 25-28 / 303-365 | not frozen | 22-36 / 585-1454 |

Tabs that were never frozen before now come back in 22-59 ms. With the 4 GiB budget,
the same page took longer to show and read more back in the probe arm (Stack Overflow
104-159 ms against 99-110 ms); that more of each frozen renderer was compressed there
is likely but not measured per renderer. Drawing two frames does not mean the page's
memory is back; scrolling reads more, which these figures do not cover.

## Side effects

- More pages are read back from zram: +118000 pages (about 460 MiB) over a run without a
  budget, +96000 with the 4 GiB budget. Frozen renderers keep touching part of what was
  compressed from them (see `../compress-frozen-mixed20-2026-12-01/README.md`), and
  here about twice as many tabs are frozen and compressed.
- Asking a page wakes it for a moment; a page that holds a lock or a database is asked
  again every 10 minutes. Over a 30 s idle window this did not show in CPU without a
  budget.
- The exploratory run `../policy-research180-b4096-1-2026-12-02/README.md` attributes
  21.3 % idle CPU to timers in the tabs that were not frozen. The pairs without a budget
  do not support that: there, 75 more frozen tabs changed idle CPU by less than one point
  (4.3 against 3.9 %, overlapping). The CPU difference with a budget (15.9 against
  11.1 %) is in the budget's reclaim and what it causes; how it splits is not measured.

## Not explained

- With the 4 GiB budget the probe arm ends 186 MiB further over the budget. The extra
  memory is in the web renderers (1431 against 1287 MiB governed). The renderers with
  the most resident memory in both arms are those of YouTube tabs, of which four of the
  five watch pages stay awake, and of pages embedding YouTube players. The run does not
  record why those tabs stay awake: a tab that started an audio stream is protected
  until it navigates, and the audio service ran in every run, but in the probe arm
  their IndexedDB databases would keep them awake too. One
  possible cause: once 75 more tabs are compressed after their freeze, the budget's
  reclaim finds less cold memory in the renderers it may target, frees less than a
  quarter of what it asks for and backs off for 60 s (`shell/tab_governor.rs`,
  `can_compress`) while over budget. The governor logs no backoff, so this is not
  confirmed.

## Same comparison on the desktop session (`runs-desktop/`)

The same twelve runs were made first, between 00:15 and 02:22 local time, with the
browser on the desktop's Wayland session (Hyprland) instead of a private Weston, by
mistake. Their headline figures agree with the series above:

| Group | Honest total | Live (frozen) | Idle CPU % | Anonymous refaults |
|---|---|---|---|---|
| base, no budget | 6802 [6801-6921] | 180 (78) | 3.6 [3.0-4.0] | 234258 [220899-264860] |
| probe, no budget | 5785 [5674-5816] | 180 (154) | 3.9 [3.4-4.6] | 359598 [324506-371896] |
| base, 4 GiB | 3957 [3929-4044] | 180 (79) | 19.9 [19.5-20.2] | 595523 [554384-625942] |
| probe, 4 GiB | 4197 [4171-4276] | 180 (154) | 13.0 [11.5-14.0] | 723729 [636147-726995] |

Pairs 1 and 2 with the budget ran before the no-budget runs; the third pair with the
budget and the three no-budget pairs ran later. Every switch probe from about 01:00 on
(`probe-b4096-3` and all no-budget runs, both arms) failed with "two animation frames did
not finish within 30 s"; the desktop's idle daemon had switched the monitors off by then
(`dpmsStatus 0` at 02:40). The probes before worked. Two runs made afterwards to find
the cause, still on the desktop session with the monitors off, are kept:
`switchcheck-base-b4096` (base, 4 GiB, research-180: every probe failed again) and
`switchcheck-mixed5` (base, default budget, `mixed-5`: every probe worked). Why the
small tab set could draw and the large one could not is not known; under the private
Weston every probe of every run worked. The exploratory run named above was most likely
also run on the desktop session, although its README says private headless Weston; this
series could not confirm which.

## Reproduce

```sh
node results/arena2-mixed20-2026-12-01/scripts/compare.mjs \
  base=results/lock-probe-research180-2026-12-03/runs:base-nobudget \
  probe=results/lock-probe-research180-2026-12-03/runs:probe-nobudget
node results/arena2-mixed20-2026-12-01/scripts/compare.mjs \
  base=results/lock-probe-research180-2026-12-03/runs:base-b4096 \
  probe=results/lock-probe-research180-2026-12-03/runs:probe-b4096
```
