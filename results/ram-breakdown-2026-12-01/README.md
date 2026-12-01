# Memory breakdown per process role, release build (2026-12-01)

Where the memory goes, and what would have to shrink to reach an honest total of 450 MiB
with `mixed-20`. Nothing was optimised for these runs; every reduction below is an
estimate derived from the breakdown and marked UNVERIFIED.

Four configurations, three runs each, interleaved (a, b, c, d, a, b, ...), in
`runs/<label>/run.json`:

| Set | Tab set | Switches | Runs |
|---|---|---|---|
| (a) | `mixed-20` | none: default budget (1 GiB, the governor acts at 95 %) | `a-gov-mixed20-2` to `-4` |
| (b) | `mixed-20` | `--memory-budget-mb=100000`: tabs are frozen after 30 s but never compressed or discarded | `b-nogov-mixed20-2` to `-4` |
| (c) | `blank-1` | none: one `about:blank` tab, the fixed overhead | `c-blank-1` to `-3` |
| (d) | `mixed-5` | none | `d-mixed5-1` to `-3` |

`a-gov-mixed20-1` (on battery, `powersave`) and `b-nogov-mixed20-1` (overlapped by a
compile) are kept for the record and left out of every figure here; see their READMEs.

## Method

- `node tools/bench/memory.mjs --tabset <set> --label <label> --settle 120 --idle 30
  --binary target/release/nlmeasure [-- --memory-budget-mb=100000]`; one sample per run
  after the 30 s idle window. The detail pass (process roles, mappings, memory-infra,
  GPU DRM memory; see `../README.md`) runs after that sample and does not change it.
- Binary: release build of the browser code at b515a3c (CEF 158.0.6, Chromium
  158.0.8127.89), copied to `target/release/nlmeasure`. A service on this machine moves
  every process whose executable name contains "browser" into a cgroup of its own with
  nice 7, which takes the browser out of its own systemd scope; under the other name the
  browser kept its scope and one cgroup per renderer, as for users.
- Harness: the runs record `environment.commit` 77cd247; that commit was later amended
  to b48a5fa, which only drops the download directory from the stored UI state
  (`finalState.settings.downloadDir` was still stored by 77cd247 and was replaced with
  `<redacted: local path>` in every `run.json` before committing; nothing else was
  edited).
- Display: a private headless Weston 15.0.1 per run (`--backend=headless --renderer=gl`,
  1920x1080 at 60 Hz) on the AMD Radeon 860M through Mesa 26.2.1
  (`__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json`). Earlier
  `mixed-20` runs (`v9-*`, `tp-*`) used the Wayland desktop session, so their GPU and
  browser figures are not directly comparable.
- Environment: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350, 30 GiB RAM, zram
  swap 15.2 GiB (zstd, 2.8-2.9 GiB in use before each run, measured ratio 2.3), zswap
  off, MGLRU on (0x0007). AC power (battery charging from 79 to 91 % during the series),
  CPU governor `performance` (checked before every run), platform profile `performance`
  (checked after the series). The machine had rebooted
  at 16:54 local time; runs were made between 18:06 and 18:48.
- Quiet machine: each run started only on AC, with the `performance` governor, a
  1-minute load average under 4 and no cargo, rustc, other browser, Weston or benchmark
  process. Load average at the start of the runs was 0.13-3.34 (1 min); the first run
  (`a-gov-mixed20-2`) started while the 5- and 15-minute averages were still 11 and 14
  from the reboot and build. Load after each run was 0.2-2.2. Background activity: the
  user watched one YouTube video in Firefox during the series (Firefox at up to 119 %
  of a core before `b-nogov-mixed20-2`), and a chat client and an indexer ran.
- Statistics: n = 3 per set. Tables give the median and [min-max]; no percentiles or
  confidence intervals are possible with three samples. A sum of per-role medians is
  not the median of the totals.
- "Governed" is `Pss_Anon + Pss_Shmem`; the honest total adds `SwapPss / zram ratio`
  (the governor's formula). File-backed PSS (the mapped CEF library) is reported
  separately and excluded.

## Results

### Headline (MiB)

| Set | Honest total | Governed | SwapPss | Live (frozen) / discarded tabs | Processes | Idle CPU |
|---|---|---|---|---|---|---|
| (a) mixed-20, default governor | **925** [868-936] | 897 [852-917] | 45 [37-67] | 5 (4) / 15 | 17-18 | 1.1-3.4 % |
| (b) mixed-20, no discarding | **1943** [1940-1966] | 1943 [1940-1966] | 0 | 20 (19) / 0 | 37 | 3.5-5.6 % |
| (c) one blank tab | **196** [196-196] | 196 [196-196] | 0 | 1 (0) / 0 | 9 | 0.1-0.3 % |
| (d) mixed-5 | **729** [666-732] | 726 [666-732] | 0 [0-6] | 3-4 (2-3) / 1-2 | 15-16 | 1.0-2.0 % |

In (d) the governor discarded one or two of the five tabs although the final figure
was 666-732 MiB, below the 973 MiB at which it acts; the likeliest cause is a peak while
five heavy pages loaded at once (UNVERIFIED: the harness records no figure during
loading).

### Governed memory per role (MiB, median [min-max])

| Role | Count a/b/c/d | (a) | (b) | (c) | (d) | (a) SwapPss | (a) file PSS | (c) file PSS |
|---|---|---|---|---|---|---|---|---|
| web renderers | 8/28/1/7 | 540 [496-562] | 1565 [1564-1589] | 11 | 457 [398-463] | 45 [37-67] | 109 | 30 |
| browser process | 1 | 149 [149-149] | 167 [165-167] | 86 | 118 [117-118] | 0 | 75 | 89 |
| GPU process | 1 | 100 [98-100] | 103 [102-105] | 40 [39-40] | 64 [64-65] | 0 | 27 | 30 |
| network service | 1 | 40 | 42 [41-42] | 17 | 28 | 0 | 16 | 16 |
| UI renderer (UI page, surface, top bar, dock) | 1 | 35 [34-35] | 34 [34-35] | 24 | 25 | 0 | 11 | 41 |
| audio service | 1/1/0/1 | 16 | 16 | - | 16 | 0 | 8 | - |
| unsandboxed zygote | 1 | 8 | 8 | 8 | 8 | 0 | 7 | 10 |
| sandboxed zygote (2 processes) | 2 | 3 | 2 | 7 | 3 [3-4] | 0 | 7 | 10 |
| storage service | 1 | 6 | 6 [6-7] | 4 | 6 | 0 | 3 | 4 |
| **total** | | 897 [852-917] | 1943 [1940-1966] | 196 | 726 [666-732] | 45 [37-67] | | |

The surface, top bar and dock are windows the UI page opens with `window.open`; they
run in the UI page's renderer and cannot be separated from it per process.

### Web renderers by what they host (MiB honest: governed + SwapPss / ratio)

| Set | Renderer hosts | Renderers per run | Per renderer | Sum per run (mean) |
|---|---|---|---|---|
| (a) | the active tab (YouTube) | 1 | 114 [113-116] | 114 |
| (a) | a frozen tab | 4 | 57 [35-86] | 236 |
| (a) | only subframes of other sites | 3.3 | 48 [8-121] | 204 |
| (b) | the active tab | 1 | 131 [129-137] | 132 |
| (b) | a frozen tab | 19 | 60 [23-118] | 1192 |
| (b) | only subframes | 8 | 12 [8-126] | 248 |
| (d) | the active tab | 1 | 134 [133-136] | 134 |
| (d) | a frozen tab | 2.7 | 92 [71-122] | 254 |
| (d) | only subframes | 3 | 9 [9-51] | 52 |

In (a) the live tabs were the five most recently opened: YouTube (active), Figma,
Discord, Medium and Reddit. Renderers that host only subframes of other sites (site
isolation) made up a third of the web-renderer memory: Figma's home page embeds 17
Vimeo players, one renderer of 101-120 MiB governed, and Reddit and Medium load a
reCAPTCHA Enterprise frame in a renderer of 40-90 MiB. The governor compresses these
renderers too (10-24 MiB `SwapPss` each). Per-site costs in (b), where every tab stays
live, ranged from 23 MiB (MDN) to 131 MiB (YouTube); the full table is printed by
`scripts/summarize.mjs`.

### Fixed overhead against cost per tab

- Fixed overhead, one blank tab (c): 196 MiB, of which 185 MiB outside web renderers
  (browser 86, GPU 40, UI renderer 24, network 17, zygotes 15, storage 4).
- The same processes after twenty sites (a): 357 MiB (sum of medians: browser 149, GPU
  100, network 40, UI renderer 35, audio 16, zygotes 11, storage 6). Visiting sites adds
  172 MiB that discarding tabs does not give back.
- Cost per live web tab: the active tab 114-134 MiB; a frozen tab 57 MiB median in (a)
  and 60 in (b) (range 23-118); plus its subframe renderers, 48 MiB median each where
  present.

### Inside the browser process (MiB, governed estimate per mapping kind, median)

| Mapping kind | (a) | (b) | (c) | (d) |
|---|---|---|---|---|
| `[heap]` (glibc main arena) | 42.5 | 53.6 | 16.9 | 27.9 |
| unnamed anonymous, other | 42.4 | 54.8 | 42.5 | 43.8 |
| glibc arenas (64 MiB-aligned) | 39.2 | 30.8 | 6.4 | 24.2 |
| `libcef.so` copy-on-write pages (relro, data) and bss | 13.2 | 13.2 | 13.2 | 13.2 |
| memfd shared memory | 2.2 | 5.4 | 0.7 | 1.8 |
| residual against `smaps_rollup` | -2.3 | -1.5 | -0.4 | 0.6 |

glibc malloc (memory-infra; `uordblks` in use against `[heap]` plus arenas resident):

| Role | Set | In use | Heap + arenas resident | Retained free | `virtual_size` minus heap/arena size | Unnamed anonymous |
|---|---|---|---|---|---|---|
| browser | (a) | 55.9 | 81.7 | 25.8 | 42.9 | 42.4 |
| browser | (c) | 21.5 | 23.1 | 1.7 | 40.8 | 42.5 |
| network | (a) | 12.8 | 22.8 | 10.0 | 1.0 | 1.4 |
| GPU | (a) | 84.9 | 78.2 | -7.0 | 6.9 | 5.7 |

- About 42 MiB of unnamed anonymous memory in the browser process is present with one
  blank tab and barely changes with twenty. It matches `virtual_size` minus the heaps
  (glibc's `hblkhd`: chunks of 128 KiB or more served by `mmap`) within 2 MiB in every
  set, so it is most likely large malloc blocks allocated at startup. Which code holds
  them is UNVERIFIED; the ad-blocking engine, built from the filter lists on every
  fresh profile and kept in the browser process's malloc, is the main suspect.
- After twenty sites with discarding (a), the browser's heaps hold 26 MiB more than is
  in use (fragmentation the 5 s `malloc_trim` cannot return); without discarding (b)
  only 3 MiB. The network service retains 10 MiB the same way.
- The UI renderer grows from 24 to 35 MiB, mostly V8 and Oilpan (`blink_gc` 2.7 to 10.9
  MiB in memory-infra).
- GPU process: malloc in use 85 MiB in (a) against 22 in (c); memory-infra `cc` 40 MiB
  (11 in (c)). Which allocations are Mesa's and which Chromium's is not known.
- Outside the governed figure: the GPU process's DRM buffers in GTT (system RAM on this
  integrated GPU) were 218 MiB in (a), 224 in (b), 125 in (c) and 137 in (d), plus
  8-24 MiB of carve-out VRAM. Under headless Weston this includes the compositor's
  buffers; the share that is the browser's own is UNVERIFIED.

Per-mapping and per-allocator tables for the UI renderer, GPU and network processes are
printed by `scripts/summarize.mjs`.

## Gap to 450 MiB (mixed-20)

- (a) honest total 925 MiB median: **475 MiB over** 450. The governor keeps the total
  near its 973 MiB trigger by design, so the gap is set by the budget, not by the tab
  set; the question is what 450 MiB would hold.
- Non-renderer floor after twenty sites: 357 MiB. That leaves 93 MiB for web renderers,
  less than the active YouTube tab alone (114 MiB). With today's floor, a 450 MiB budget
  cannot keep even one heavy live tab: the governor would discard every background tab
  and still sit above budget.
- With the blank-tab floor (185 MiB), 450 MiB would hold the active tab (114 MiB) plus
  about two frozen tabs at the median of 57 MiB each, without their subframe renderers.
- Reaching 450 MiB with tabs alive therefore needs both: the floor's growth after
  browsing (172 MiB) cut back, and background renderers compressed or discarded much
  earlier than now.

## Candidate reductions, ranked by expected saving on (a)

Every saving here is an estimate from the breakdown above, not a measurement
(UNVERIFIED). Excluded because they weaken a sandbox or isolation: running the network,
audio or GPU service in process, `--single-process`, merging subframe renderers across
sites (site isolation), and dropping the zygotes (11 MiB).

| # | Candidate | Expected saving (estimate) | Security | Experiment that would confirm it |
|---|---|---|---|---|
| 1 | Compress frozen tabs' and subframe renderers proactively (for example once frozen), not only above 95 % of the budget. In (a) background renderers hold about 430 MiB honest, of which only 45 MiB is in zram. | 150-240 MiB at a zram ratio of 2.3, before refault costs | none | Governor variant that compresses a renderer once its tab is frozen; three (a) runs, comparing honest total, live tabs, `refaultAnon` and tab-switch latency |
| 2 | Lazy-load off-screen embedded frames: Chromium's `AutomaticLazyFrameLoadingToEmbeds` and `AutomaticLazyFrameLoadingToAds` features (Figma's 17 Vimeo players: 101-120 MiB) | up to about 110 MiB when such a page is live; 0 otherwise | none | (a) and (b) with `--enable-features=AutomaticLazyFrameLoadingToEmbeds,AutomaticLazyFrameLoadingToAds`, compared per site (`subframes of www.figma.com`); check that the features exist in CEF 158 first |
| 3 | Find and shrink the 42 MiB of large startup malloc blocks in the browser process (suspect: the ad-blocking engine; if so, keep it in a file mapping or a more compact form) | up to 42 MiB, in every set | none if blocking stays on | Blank runs with a profile whose filter lists are empty against the default; a heap profile of the browser process at startup |
| 4 | Limit glibc arenas (`GLIBC_TUNABLES=glibc.malloc.arena_max=2`, or `mallopt(M_ARENA_MAX)` in `heap.rs`) to cut retained free memory in the browser (26 MiB) and network service (10 MiB) | 10-36 MiB | none | Three (a) runs with the tunable in the environment (no code change), comparing retained free memory and idle CPU |
| 5 | GPU process growth after browsing (+60 MiB over blank: malloc 22 to 85 MiB, `cc` 11 to 40 MiB) | 20-40 MiB if hidden tabs' compositor resources are kept | none | Memory-infra sub-dumps of `cc` and `gpu` in the GPU process in (a), and after closing all background tabs. Skia cache limits and `--force-gpu-mem-available-mb` changed nothing before, so those are not candidates |
| 6 | `--js-flags=--memory-saver-mode` (V8 trades CPU for a smaller heap) | 14-37 MiB measured with five live tabs (`../jsflags-saver-1-mixed5-2026-11-29`); its CPU cost under load is unmeasured | none | Speedometer and JetStream with and without the flag, then (a) |
| 7 | Let the audio service quit when nothing plays (it stayed at 16 MiB in every set with YouTube) | up to 16 MiB | none: the service stays out of process | Check `strings libcef.so` for `audio-service-quit-timeout-ms`, then (d) with it and the YouTube tab paused or closed |
| 8 | Lighter UI page state with many tabs (V8 and Oilpan 24 to 35 MiB) | up to about 10 MiB | none | Heap snapshot of the UI page in (b) |

Even if candidates 3-8 all reached their upper estimates, the floor in (a) would drop
from 357 to about 220 MiB; holding 450 MiB with five live tabs would still need
candidate 1 or fewer live tabs. All of this is UNVERIFIED.

## Reproduce

```sh
node results/ram-breakdown-2026-12-01/scripts/summarize.mjs
```

prints every table above from `runs/` (plus the per-run table, per-site costs and the
mapping and allocator tables for the UI renderer, GPU and network processes).
