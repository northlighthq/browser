# Memory profile: where the memory goes (2026-11-29)

Raw data for an allocator-level memory profile of the browser, compared with stock
Chromium on the same pages. Each run is one invocation of `scripts/profile.mjs`; the
raw per-run dumps (37 MB) are not published, the tables below summarize them.

## Environment

- Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350 (Radeon 860M iGPU, Mesa 26.2.1),
  30 GiB RAM, zram swap 15.2 GiB (zstd), zswap off, MGLRU on (0x0007), CPU governor
  `performance`, AC power.
- The machine was shared: other programs were running and compiling, about 5.5 GB of
  zram was in use and `MemAvailable` varied between 5.9 and 12.5 GB (recorded per run as
  `memAvailable` and `zram`).
- Ours: debug build at commit 602a89d (CEF 158.0.6, Chromium
  158.0.8127.89), Wayland (CEF's default here). `target/exp` runs used the same commit
  plus a temporary patch that calls `malloc_trim(0)` every `BROWSER_EXP_TRIM_MS`
  milliseconds in renderers and on every memory sample in the browser process; without
  that variable it behaves like the base build.
- Stock Chromium: Arch `chromium` 146.0.7680.164 (12 milestones older than CEF's
  Chromium), Wayland. "matched" runs add our switches: `--disable-extensions
  --disable-features=SpareRendererForSitePerProcess,BackForwardCache`.
- Chrome for Testing 156.0.8078.4 was run once for reference (`blank-cft156-*`).

## Method

`scripts/profile.mjs` launches the browser on a throwaway profile with a DevTools port,
opens the pages (one every 2.5-3 s), activates the first tab, waits `settle` seconds and
then records, per process: `smaps_rollup` (PSS, `Pss_Anon`, `Pss_Shmem`, `SwapPss`),
every `smaps` mapping grouped by kind (glibc `[heap]`, unnamed anonymous memory,
`[anon:partition_alloc]`, `[anon:v8*]`, the engine binary, fonts, ...), the GPU driver
memory from DRM `fdinfo`, and a Chromium memory-infra dump (`Tracing.requestMemoryDump`,
`detailed`, `deterministic: false`, so no forced GC) with the allocator totals (malloc,
PartitionAlloc, V8, Oilpan, cc, Skia, GPU, discardable). Renderer processes are matched
to tabs by their V8 heap size (`Runtime.getHeapUsage` per page target). The governor was
kept from discarding with `--memory-budget-mb=100000`; background tabs are still frozen
after 30 s in our browser.

The ad-blocking engine was seeded into the profile (`filter-lists/engine.dat`, built
by `scripts/adblock-heap.rs` with the same adblock version) so runs do not compile the
lists at startup; "noblock" runs seed an engine built from empty lists, so nothing is
blocked and the pages match Chromium's.

"gov" in the summaries is `Pss_Anon + Pss_Shmem`, the governed figure without swap.

## Key results (MB, mean of the runs named)

| Set | Ours | Chromium 146 (matched) | Runs |
|---|---|---|---|
| Blank tab, gov | 154.8 | 128.3 | `blank-ours-seed-nocomp-*`, `blank-chromium-matched-*` |
| mixed-5 (5 live tabs), gov | 1185.2 | 789.2 | `mixed5-ours-noblock-*`, `mixed5-chromium-matched-*` |
| mixed-20 (20 live tabs), private footprint | 3553 | 2531 | `mixed20-ours-noblock-2`, `mixed20-chromium-matched-2` |
| One YouTube tab, gov | 472.3 | 311.3 | `yt-ours-base-*`, `yt-chromium-matched-*` |

Most of the difference is glibc malloc keeping freed memory: CEF's libcef uses glibc
malloc (the memory-infra malloc dump has no PartitionAlloc partitions, `[heap]` and
unnamed arenas hold the memory), while Chromium routes malloc to PartitionAlloc.

| mixed-5, gov | Base | `malloc_trim(0)` every 5 s | + `mmap_threshold=131072` | `mmap_threshold` only |
|---|---|---|---|---|
| Total (2 runs each) | 1018.4 | 832.6 | 780.1 | 970.9 |

`mixed20-ours-noblock-trimmmap-1`: 3078 → 2201 gov, 3553 → 2731 private footprint
against `mixed20-ours-noblock-2`.

## Notes

- Most comparisons are one or two runs; live pages change between runs. The baseline
  repeated within 4 MB on the mixed-5 set (1031.7 and 1027.6 MB), but per-candidate
  differences under about 30 MB on that set are within run-to-run noise.
- Both 20-tab Chromium runs had much of their memory in zram (`SwapPss` 1.4 GB in run 1,
  1.0 GB in run 2, although run 2 started with 14.8 GB available), while our runs under
  the same conditions had almost none. The cause is unexplained. The 20-tab comparison
  therefore uses memory-infra private footprint (resident plus swapped, uncompressed)
  and is a single run per browser.
- The process-model and GPU candidate runs (`cand-netinproc`, `cand-audioinproc`,
  `cand-rpl1`, `cand-disablegpu`, `candblank-*`) overlapped a compile job; compare them
  by the per-process deltas, not by totals.
- The raw files and scripts contain absolute local paths (binary path, command lines).
- `mixed20-ours-block-1` has no memory-infra dump (the trace returned no dump events).
- The scripts contain absolute local paths and were run from a scratch directory.
