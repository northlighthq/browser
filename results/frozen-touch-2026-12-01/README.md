# What frozen renderers keep touching (2026-12-01)

Compressing a frozen tab's renderers right away (`--compress-frozen-tabs`,
`../compress-frozen-mixed20-2026-12-01/`) read six times as many pages back from zram
and saved only about 7 MiB per frozen tab. This directory finds out what touches that
memory, and measures a fix.

**What touches it.** Almost all of it is a full garbage collection that Chromium itself
starts in every background renderer at a random time 1 to 4 minutes after its tab was
hidden: Blink's `MemoryPurgeManager` sends the renderer a critical memory-pressure
signal, and V8 and Oilpan then mark the whole heap. The governor freezes a tab after
30 s and `--compress-frozen-tabs` compressed it right then, so the purge came later and
read the JavaScript heap back: 70 % of the compressed memory within 150 s in the
diagnostics below. Two smaller sources: our own heap-trimming thread (`heap.rs`), which
reads every free chunk's header every 5 s, and a few one-shot Blink timers that fire
5 minutes after a page loaded. Freezing itself works: cross-site iframes are frozen with
their tab, and the compositor, the GPU channel and PartitionAlloc stay quiet.

**Fix.** Let Chromium's purge run before the freeze instead of after it (the
`MemoryPurgeInBackground` feature's delay parameters, 15-20 s after hiding), and trim
the heaps only after something was freed (`--trim-only-after-frees`, new, off by
default). Neither changes a sandbox, site isolation or any other protection. In the
diagnostics (one probe each), frozen renderers then read back 2-4 % of their compressed
memory within 150 s, and 10-13 % once Blink's 5-minute timers had run, against 70 %
without. The purge timing does nearly all of that; the trim switch removes a one-time
read-back of a few MiB of heap metadata and cannot be separated from it at n = 1.
**Series.** `tools/bench/memory.mjs` on mixed-20 (`runs/`, section "Series" below). The
machine was rarely quiet that night: of ten runs, one is excluded, two ran before
compiles were logged and one partly before, four overlapped a compile in another
worktree, and two are clean (both `fix-nobudget`), so these are indicative, not a
settled before/after. Without a memory budget (all 20 tabs alive,
`--compress-frozen-tabs`), the fix lowered the honest total from 1504 MiB [1459-1550]
to 1201 [1172-1230] and anonymous refaults from about 229 000 to 84 000 pages
(n = 2 each). With the default budget it changed nothing measurable (938 against
909 MiB, one more tab alive, as many refaults): over budget the governor freezes after
10 s and compresses right away, before the purge. The late-sample pair and the third
round never ran.

## Contents

- `diagnostics/*.json`: output of `scripts/probe.mjs` (what frozen renderers do, per
  thread) and `scripts/oopif.mjs` (whether a cross-site iframe is frozen with its tab).
  These are diagnostics taken on a machine that was not quiet (see below); they are not
  memory figures and none of them is quoted as one.
- `runs/<label>/run.json`: the measurement series (`tools/bench/memory.mjs`, protocol of
  `../README.md`).
- `scripts/`: `probe.mjs` and `oopif.mjs`; `report.mjs` prints every table of one probe;
  `table.mjs` prints the diagnostic tables below; `live-6.txt` is the diagnostic tab set.

## Diagnostics

### Method

`scripts/probe.mjs` launches the browser like `memory.mjs` (own systemd scope, throwaway
profile, `--allow-ptrace` so `/proc` stays readable, renamed binary, private headless
Weston), opens `live-6.txt` (YouTube active; BBC News, Figma, Discord, Medium and Reddit
in the background, the six tabs that stayed alive in `mixed-20`) with
`--memory-budget-mb=100000`, so the governor freezes the background tabs after 30 s and
neither compresses nor discards anything itself. Then:

- t = 0 is when the first tab is activated and the others are hidden. Right away, before
  the freeze, it maps renderers to frames (a 100 ms trace per page target), so no
  DevTools work touches a frozen page later.
- From t = 0, every 5 s: CPU ticks and minor and major faults of each renderer's
  threads from `/proc/<pid>/task/*/stat` (`series`). A major fault in a renderer is a
  page read back from zram (the cgroups' `pgmajfault` and `workingset_refault_anon`
  agree with the per-thread sum within 3 % in every probe).
- Window A (60 s, from t = 60 s, all background tabs frozen, nothing compressed): the
  referenced bits of every renderer are cleared (`echo 1 > /proc/<pid>/clear_refs`,
  allowed for the user's own processes with `--allow-ptrace`), then per mapping kind
  `Referenced` against `Rss` from `smaps` at the end, and CPU and faults per thread.
- Window B (180 s, from t = 122 s): `memory.reclaim` (`swappiness=max`, as the browser
  writes it) takes all anonymous memory of every renderer that hosts only frames of
  frozen tabs; then CPU and major faults per thread, swap per renderer every 30 s
  (`smaps_rollup`), swap per mapping kind at the start and end. A trace on the browser
  target (scheduler, V8, Blink GC, cc, IPC and Mojo categories) runs in the last 20 s
  of B, which itself wakes the renderers; figures "at 150 s" are from before it.
- With `--cgfreeze`, the compressed renderers' cgroups are also frozen
  (`cgroup.freeze`) for window B and thawed after it.
- Finally the BBC News tab is shown again and the time until it ran two animation
  frames is recorded.

No tool needed root. `perf` and `bpftrace` are not installed, so faults were attributed
per thread from `/proc` instead of per call stack; the trace's task annotations
(`src_file`, `src_func`) name what the main thread ran.

Machine: as in `../ram-breakdown-2026-12-01/README.md` (Ryzen AI 7 350, 30 GiB, zram
zstd, kernel 7.1.9-arch1-2, MGLRU on), on AC. **Not quiet:** 1-minute load 2.2-7.0
before the probes, another developer's browser and its test runs were active part of
the time, and two end-to-end tests ran during `fix.json`. CPU figures in the
diagnostics are therefore indicative only; fault counts and swap are per process and
not affected by other load.

Builds: `v1-*.json` used the release build of `4331e32` (main) and an earlier
`probe.mjs` (renderers mapped right before window A, which woke the frozen pages; 60 s
windows; reclaim without `swappiness=max`). The other probes used the final `probe.mjs`
and a release build of this branch: `fix.json` the code of `0c53957`; `control.json`,
`early-purge-*.json` the same code except that the browser handed
`--trim-only-after-frees` to renderers through its app object instead of CEF's global
command line (same behaviour; the switch reached the renderers in both).

| Probe | Switches besides `--memory-budget-mb=100000` |
|---|---|
| `control.json`, `v1-control-a.json`, `v1-control-b.json` | none |
| `early-purge-10-20s.json`, `v1-early-purge-10-20s.json` | `--enable-features=MemoryPurgeInBackground:memory_purge_background_min_delay/10s/memory_purge_background_max_delay/20s` |
| `early-purge-10-20s-trim.json` | the same and `--trim-only-after-frees` |
| `early-purge-10-20s-cgroup-freeze.json` | the same as `early-purge-10-20s` (probe option `--cgfreeze`) |
| `fix.json` | `--enable-features=MemoryPurgeInBackground:memory_purge_background_min_delay/15s/memory_purge_background_max_delay/20s --trim-only-after-frees` |

### Summary over the 8 renderers that host only frames of frozen tabs

```sh
node scripts/table.mjs control=diagnostics/control.json early-purge=diagnostics/early-purge-10-20s.json \
  early-purge+trim=diagnostics/early-purge-10-20s-trim.json fix=diagnostics/fix.json \
  early-purge+cgroup-freeze=diagnostics/early-purge-10-20s-cgroup-freeze.json
```

| Probe | Referenced in A / resident (MiB) | Swap at start / 150 s / end of B (MiB) | Read back by 150 s / by the end | Major faults in B: thread pool / main / heap-trim / tracing / other | Show BBC (ms) |
|---|---|---|---|---|---|
| control | 63 / 465 | 418 / 125 / 120 | 70 % / 71 % | 48089 / 25100 / 440 / 130 / 881 | 46 |
| early purge | 39 / 458 | 414 / 398 / 371 | 4 % / 10 % | 0 / 5168 / 1893 / 257 / 3402 | 22 |
| early purge + trim switch | 34 / 458 | 414 / 361 / 359 | 13 % / 13 % | 0 / 6889 / 11 / 64 / 6886 | 44 |
| fix (purge 15-20 s + trim switch) | 36 / 456 | 413 / 405 / 373 | 2 % / 10 % | 0 / 5120 / 938 / 268 / 3875 | 29 |
| early purge + cgroup freeze | 39 / 456 | 418 / 418 / 418 | 0 % / 0 % | 0 / 0 / 0 / 0 / 0 | 29 |

- Read back between 150 s and the end of B is mostly the probe's own trace, and the
  5-minute timers (below), which fell before 150 s in the trim probe and after it in the
  others.
- "Other" is mostly the `MemoryInfra` thread (2425-6021 faults with the early purge),
  which answered memory dumps requested during the probe's trace
  (`memory_instrumentation.mojom.ClientProcess` messages in it); nothing outside the
  trace windows read swap back in that thread.
- The trim switch's 938 faults in `fix.json` all fell into the trace window (t = 295-300 s),
  after the trace's work freed blocks; before it, 1-2 per renderer (`series`).

### 1. What runs in a frozen renderer

Per thread, summed over the 8 frozen-only renderers (`node scripts/table.mjs --threads
control=diagnostics/control.json fix=diagnostics/fix.json`). The renderer's main thread
carries the executable's name (`nlprobe`) in `/proc`; the trace calls it
`CrRendererMain`.

| Thread | What it does while the tab is frozen | Control: A CPU ms / B major faults | Fix: A CPU ms / B major faults |
|---|---|---|---|
| Thread pool (`ThreadPoolForegroundWorker`) | V8's concurrent marking, sweeping and evacuation (`V8.GC_MC_BACKGROUND_MARKING`, `..._SWEEPING`, `..._EVACUATE_UPDATE_POINTERS` in the trace) of the full GC after Chromium's background purge; nothing else | 80 / 48086 | 20 / 0 |
| Main thread | The main-thread part of that GC (`V8.GCMarkTransitiveClosureFixpoint`, Oilpan's `GCReachTransitiveClosureWithEmbedder`); one-shot tasks 5 minutes after the page loaded (`ParkableStringManager::RecordStatisticsAfter5Minutes`, `ParkableImageManager::RecordStatisticsAfter5Minutes`, `MemoryCache::PruneStrongReferences`, `RendererNavigationMetricsManager`); reactions to tracing. Blink's `MemoryUsageMonitor` (a 1 s timer) was also seen, but only in trace windows, which can start it | 0 / 25100 | 20 / 5120 |
| `heap-trim` (ours, `heap.rs`) | `malloc_trim(0)` every 5 s, which walks every free chunk of every glibc heap | 0 / 440 | 0 / 938 (all during the trace; 1-2 per renderer before) |
| `Chrome_ChildIOThread` | Mojo IPC (about 50 epoll events per 20 s, mostly the trace) | 0 / 243 | 0 / 444 |
| `Compositor` | nothing outside traces: no CPU in A | 0 / 159 | 0 / 243 |
| `MemoryInfra` | memory dumps, only when requested (here by the trace; in `memory.mjs` by the detail pass) | 0 / 321 | 0 / 2906 |
| `HangWatcher`, `Media`, `VideoFrameCompositor`, `DedicatedWorker` | under 150 faults each | | |

In window A (resident) the same split shows as touched memory: in renderers where the
purge GC ran during A, up to 98.5 of 122.3 MiB were referenced within 60 s (Figma's
Vimeo players, `v1-control-a.json`); with the purge moved before the freeze, frozen
renderers referenced 0.3-4.2 MiB each (`v1-early-purge-10-20s.json`). The time series
puts the thread-pool bursts at 60-240 s after hiding without the change and at 10-30 s
with it, in every renderer (`node scripts/report.mjs <probe>`, section "series").

After the GC and the first minute, nothing reads compressed memory back until the
5-minute timers: in `early-purge-10-20s.json` and `fix.json` the swap of every frozen
renderer stayed the same to 0.1 MiB from 60 to 150 s into window B (`swapSeries`), and
with frozen cgroups it did not move at all.

### 2. Is a cross-site iframe's renderer frozen?

Yes. `Page.setWebLifecycleState` "frozen" calls `WebContentsImpl::SetPageFrozen`, which
freezes every `RenderViewHost` of the page (`primary_frame_tree_.ForEachRenderViewHost`,
`content/browser/web_contents/web_contents_impl.cc` at 158.0.8127.89), one per renderer
that hosts a frame of it.

`scripts/oopif.mjs` checks it: a top page on 127.0.0.1 embeds a frame from localhost
(another site, another renderer: `sameProcess: false`). Both report to a local server
every second from a timer, the frame also from a dedicated worker.

- After the governor froze the tab (30.7 s after hiding), neither the top page, the
  frame nor the frame's worker reported anything for 60 s; the frame got the `freeze`
  event, and `resume` when shown again (`oopif-*.json`, `frozenWindow.ticks` empty).
- Media: a muted, looping `<audio>` in the frame played before the tab was hidden and
  was paused by Chromium as soon as the tab was hidden, before the freeze
  (`oopif-2-autoplay.json`: `0.66p`), and played again when shown.
- WebRTC: **UNVERIFIED.** The fixture's local call (two peer connections, an
  oscillator track and a data channel) never connected, with or without mDNS host
  candidates (`oopif-2`, `oopif-3`), so whether media and data keep flowing in a frozen
  frame was not tested. Its `WebRTC_W_and_N` thread still used 80-100 ms of CPU per
  60 s in the frozen frame.
- In the probes, the renderers that host only Vimeo, consent-manager or reCAPTCHA
  frames of frozen tabs ran 0-30 ms on their main thread in window A.
- Not frozen: a renderer that also hosts a frame of a tab in use. Chromium freezes
  pages, not processes; such a renderer keeps running for the live tab, and the
  governor does not compress it either.

### 3. Chromium, CEF or ours?

- Chromium: the purge (`MemoryPurgeManager::OnRendererBackgrounded` with a random delay
  between `memory_purge_background_min_delay` (1 min) and `_max_delay` (4 min), then
  `MEMORY_PRESSURE_LEVEL_CRITICAL`; `third_party/blink/renderer/platform/scheduler/main_thread/memory_purge_manager.cc`),
  the GC it starts, and the 5-minute timers. Nothing in it is specific to CEF. On
  Android Chromium also tells V8 that all pages are frozen (`isolate()->Freeze`); on
  Linux it does not (`main_thread_scheduler_impl.cc`).
- This also explains why `MemoryPurgeOnFreeze` made no difference before (see
  `CLAUDE.md`): a freeze asks for a purge 1 s later through
  `RequestMemoryPurgeWithDelay`, which does nothing while a timer is pending, and the
  background purge's timer is pending from the moment the tab was hidden. The purge
  therefore still came 1-4 minutes after hiding.
- Ours: the trimming thread. The trimming from inside `free` in the GPU, network and
  other utility processes is not involved (those are not compressed).
- Quiet: the compositor (no CPU in window A, a few hundred faults in B only during
  traces), the GPU channel (the GPU process used 0-20 ms of CPU per 60 s), PartitionAlloc (its
  `MemoryReclaimer` runs only in the foreground, `base/allocator/partition_alloc_support.cc`;
  the `partition_alloc` mappings kept all their swap in B, for example 12.9 of 12.9 MiB
  in Figma's Vimeo renderer in `v1-control-a.json`), and V8 outside the purge GC (no
  thread-pool faults in 180 s of window B with the early purge).
- Memory-infra dumps touch allocator metadata, but run only when requested. In
  `memory.mjs` the detail pass requests one after the samples, before the switch probe,
  so the probe's "pages read back" undercounts by what the dump already read back.

### 4. Fixes

| Cause | Fix | Protections | Status |
|---|---|---|---|
| Chromium's background purge runs after the governor compressed the tab | Schedule it before the freeze: `MemoryPurgeInBackground` with `memory_purge_background_min_delay/15s` and `max_delay/20s`, so the GC is done when the tab is frozen at 30 s and compressed | unchanged; a Chromium feature parameter | measured below (section "Series"); passed with `--enable-features`, which only a throwaway profile accepts |
| `malloc_trim` every 5 s reads free-chunk headers | `--trim-only-after-frees`: trim only after some thread freed another 4096 blocks | unchanged | code at `0c53957`, off by default, tested; measured below |
| Blink's one-shot timers 5 min after load | none implemented; compressing tabs only once they are 5 minutes old would avoid most of it | unchanged | not measured |
| everything a frozen renderer does | freeze its cgroup (`cgroup.freeze`) while it hosts only frames of frozen tabs, thaw before showing, discarding or closing it | sandbox and site isolation unchanged | diagnostic only: 0 pages read back in 180 s, BBC shown 29 ms after thawing; not implemented (see below) |
| frozen iframes | not needed: they are frozen | | |
| compositing hidden frames | not needed: the compositor is idle | | |

The cgroup freezer stops every thread, so nothing is read back and nothing else runs:
no GC, no timers, no IPC. It is not a safe default without more work:

- Chromium can commit a new frame of a live tab into an existing renderer of the same
  site; the reCAPTCHA renderer in these probes hosted frames of both Reddit and Medium.
  A navigation that lands in a frozen process hangs until the governor thaws it.
- A discarded tab's renderer must be thawed, or it never exits and keeps its memory;
  the same holds for closing a tab.
- DevTools, tracing and memory-infra dumps wait for frozen processes (the probe skips
  its trace with `--cgfreeze` for that reason).
- Work Chromium deferred (the purge, the 5-minute timers) runs on the first thaw, when
  the user returns.

## Series

### Method

`tools/bench/memory.mjs` with the protocol of `../README.md`: renamed release binary,
private headless Weston (GL renderer on the AMD iGPU), mixed-20, settle 120 s, idle
30 s, tab gap 1.5 s, `--switch-probe 3`. Each run started only through a quiet gate
(AC power, `performance` CPU governor, 1-minute load below 4, no `cargo`, `rustc`,
other benchmark, probe, browser or end-to-end test running). A watcher logged every 2 s
whether a compile, another browser or an end-to-end test was running; its log starts at
about 23:21, so earlier runs are unmonitored. All runs used a release build of
`0c53957` (both switches present, off by default); the groups differ only in switches:

| Group | Switches |
|---|---|
| `off` | none |
| `on` | `--compress-frozen-tabs` |
| `fix` | `--compress-frozen-tabs --trim-only-after-frees --enable-features=MemoryPurgeInBackground:memory_purge_background_min_delay/15s/memory_purge_background_max_delay/20s` |
| `on-nobudget`, `fix-nobudget` | as `on` and `fix`, plus `--memory-budget-mb=100000` |

`0c53957` and its parent `67a52d6` were never published; the parts adopted later are in
`../purge-before-compress-2026-12-02/`.

### Runs and flags

| Run | Time | Flag |
|---|---|---|
| `off-mixed20-1` | 23:01-23:05 | excluded: its end overlapped a short compile in another worktree, before the watcher ran; its replacement never ran |
| `on-mixed20-1` | 23:05-23:09 | unmonitored |
| `fix-mixed20-1` | 23:14-23:18 | unmonitored |
| `on-nobudget-mixed20-1` | 23:20-23:23 | unmonitored until the watcher started, between 23:21 and 23:23; nothing logged after |
| `fix-nobudget-mixed20-1` | 23:24-23:28 | clean |
| `off-mixed20-2` | 00:03-00:07 | **overlapped** a compile (3 samples, 00:03:54-00:05:56); load 13 the minute before |
| `on-mixed20-2` | 00:56-01:00 | **overlapped** a compile for about 30 s (00:58:31-00:58:59, during the samples) |
| `fix-mixed20-2` | 01:38-01:42 | **overlapped** a compile (1 sample, 01:38:48) |
| `on-nobudget-mixed20-2` | 02:04-02:08 | **overlapped** a compile for about 16 s (02:05:06-02:05:16, 02:07:38-02:07:40) |
| `fix-nobudget-mixed20-2` | 02:12-02:16 | clean |

Only `fix-nobudget` has clean runs (both); the other groups have none. The tables
below include every run except `off-mixed20-1` and are indicative only.

### Results

```sh
node scripts/compare.mjs off=runs:off-mixed20 on=runs:on-mixed20 fix=runs:fix-mixed20 \
  on-nobudget=runs:on-nobudget-mixed20 fix-nobudget=runs:fix-nobudget-mixed20
```

MiB, median [min-max]:

| Group | Runs | Honest total | Governed | SwapPss | Live (frozen) / discarded | Idle CPU % | Anonymous refaults (pages) |
|---|---|---|---|---|---|---|---|
| off | 1 | 930 | 906 | 66 | 5 (4) / 15 | 1.6 | 10315 |
| on | 2 | 909 [905-913] | 848 [841-855] | 177 [171-183] | 6 (5) / 14 | 2.2 [1.9-2.5] | 118149 [117200-119097] |
| fix | 2 | 938 [937-939] | 908 [907-909] | 83 [83-84] | 7 (6) / 13 | 0.9 [0.9-1.0] | 134143 [134098-134187] |
| on-nobudget | 2 | 1504 [1459-1550] | 1292 [1212-1372] | 648 [574-721] | 20 (19) / 0 | 3.0 [2.8-3.2] | 229402 [214513-244290] |
| fix-nobudget | 2 | 1201 [1172-1230] | 854 [851-858] | 1091 [1089-1093] | 20 (19) / 0 | 1.5 [1.3-1.7] | 84328 [83535-85120] |

Web renderers by what they host (MiB honest, sum per run, median):

| Renderer hosts | off | on | fix | on-nobudget | fix-nobudget |
|---|---|---|---|---|---|
| active tab | 115 (1) | 114 (1) | 115 (1) | 132 (1) | 104 (1) |
| frozen tab | 226 (4) | 245 (5) | 299 (6) | 829 (19) | 601 (19) |
| subframes only | 218 (3) | 194 (5) | 167 (4) | 167 (8) | 119 (8) |

Switch probe (activating a frozen tab, median [min-max] over all probes):

| Group | Probes | Time to draw (ms) | Pages read back from swap |
|---|---|---|---|
| off | 3 | 46 [43-57] | 1182 [1051-1432] |
| on | 4 | 51 [39-59] | 3742 [1009-11621] |
| fix | 4 | 36 [26-52] | 1068 [549-5244] |
| on-nobudget | 6 | 42 [23-116] | 813 [379-1446] |
| fix-nobudget | 6 | 36 [20-42] | 1460 [661-3244] |

### Reading

- **Without a budget** the fix does what the diagnostics predicted: frozen renderers
  keep their memory in zram (SwapPss 1091 against 648 MiB) instead of reading it back,
  web renderers hold 477 instead of 916 MiB resident, and the anonymous refaults drop
  to about a third. Against the no-compression baseline of
  `../ram-breakdown-2026-12-01/` (set (b), 1943 MiB) the fix's 1201 MiB is 38 % less;
  that baseline ran on another day and without these switches.
- **With the default budget** the browser is over 95 % of its budget while the tabs
  load, so the governor freezes tabs after 10 s and compresses them right away, before
  the purge at 15-20 s; the refaults are as high as with `on`. Waiting with compression
  until the purge is over is the remaining fix (`../purge-before-compress-2026-12-02/`).
- **The trim switch** cannot be separated from the purge timing in this series.
- Switching to a frozen tab stayed below 60 ms in every group but one probe
  (116 ms, `on-nobudget-mixed20-2`, which overlapped a compile).
