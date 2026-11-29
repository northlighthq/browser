# alloc runs: replacing glibc malloc with mimalloc (rejected)

Runs made on 2026-11-29 to test whether a modern allocator interposed from the
executable returns more memory than the tuned glibc malloc of `crates/app/src/heap.rs`
(fixed 128 KiB `mmap` threshold in every process, `malloc_trim(0)` every 5 s in the
browser process and renderers). It does not: every mimalloc build held more memory.
This README covers all `alloc-*-mixed5` runs listed below; the `alloc-hook-*` runs have
their own README in `alloc-hook-1-mixed20-2026-11-29/`.

## How the allocator was interposed

- `libcef.so` imports no `malloc` or `free`. Its allocator shim calls glibc through
  `__libc_malloc`, `__libc_free`, `__libc_calloc`, `__libc_realloc` and
  `__libc_memalign` (`nm -D --undefined-only libcef.so`). Defining those names (and the
  plain C allocation functions) in the executable makes libcef, glibc's internal
  allocations and every system library use the executable's allocator in every process
  type, because the executable comes first in the dynamic linker's search order
  (checked with `LD_DEBUG=bindings`).
- The `mimalloc` crate 0.1.52 (`libmimalloc-sys` 0.1.49, MIT) with its `override`
  feature does that: mimalloc's `alloc-override.c` defines the `__libc_*` names on
  Linux. Bundled mimalloc versions: 3.3.2 (default) and 2.3.2 (`v2` feature).
- That alone crashed the browser process at startup (SIGSEGV in glibc's
  `malloc_usable_size` called from `sqlite3Malloc`): libcef's shim resolves
  `malloc_usable_size` with `dlsym(RTLD_NEXT, ...)`, which skips the executable and
  returns glibc's version, which reads a glibc chunk header that mimalloc memory does
  not have. The test builds therefore also defined `dlsym` in the executable (a naked
  x86-64 function that answers allocator names with mimalloc's functions and jumps to
  glibc's `dlsym` for everything else, keeping the caller's return address so
  `RTLD_NEXT` still resolves relative to the caller).
- Wrong-allocator check: a build with mimalloc's debug checks (`debug` feature,
  `MI_DEBUG=3`, errors printed) ran the mixed-5 set and printed no mimalloc error. The
  same debug archive printed `mimalloc: error: mi_free: invalid pointer` for a
  deliberately foreign pointer in a small C test, so the check was live. How the
  release builds react to such a free was not checked.
- Sandbox: no seccomp policy was changed. All process types (browser, zygotes, GPU,
  network, storage, audio, renderers) ran with mimalloc mappings (`[anon:mimalloc]`,
  named by mimalloc with `prctl(PR_SET_VMA)`), every run kept 5 live tabs and 17
  processes, and `tools/e2e/smoke.mjs` passed with the default build (one of four
  attempts failed "new tab is not active", the same timing-dependent check that failed
  once with the hook build; three base attempts passed).

## Runs

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-5.txt --label
alloc-<variant>-<n>-mixed5 --binary target/debug/browser-<variant> --
--memory-budget-mb=100000` (the governor neither compresses nor discards), default
settle (45 s) and idle (30 s) windows, debug builds of commit `c5d252f` plus the
variant's change; mimalloc compiled with `opt-level = 3`. Variants ran interleaved.

| Variant | Change against `base` |
|---|---|
| `base`, `base2` | none: glibc with `heap.rs` tuning (`base2` is a later pair) |
| `arena` | plus `mallopt(M_ARENA_MAX, 2)` in every process |
| `mi3`, `mi2` | mimalloc 3.3.2 / 2.3.2 override, default options |
| `mi3sec` | mimalloc 3.3.2 with `secure` (`MI_SECURE=4`: guard pages, encoded free lists, double-free checks) |
| `mi3n`, `mi2n`, `mi3nsec` | as above, built with `no_thp` (`MI_NO_THP`) |
| `mi3npd0` | `mi3n` with `MIMALLOC_PURGE_DELAY=0` (purge freed memory immediately) |

With mimalloc, glibc's `mallopt` and `malloc_trim` in `heap.rs` act on an unused
glibc heap, so the variants ran without effective trimming; mimalloc purges freed
pages itself (default delay 1 s, `MADV_DONTNEED`).

Governed memory (`Pss_Anon + Pss_Shmem`, MiB) per run and per process type:

| Run | Governed | Browser | GPU | Network | Storage | Audio | Renderers | Idle CPU |
|---|---|---|---|---|---|---|---|---|
| `base-1` | 805 | 108 | 71 | 37 | 5 | 16 | 558 | 4.4 % |
| `base-2` | 788 | 105 | 70 | 41 | 5 | 16 | 540 | 5.8 % |
| `base2-1` | 803 | 107 | 70 | 39 | 5 | 16 | 555 | 4.0 % |
| `base2-2` | 804 | 108 | 69 | 39 | 6 | 16 | 557 | 4.6 % |
| `arena-1` | 798 | 106 | 69 | 36 | 5 | 16 | 556 | 4.4 % |
| `arena-2` | 792 | 105 | 67 | 39 | 5 | 16 | 549 | 7.7 % |
| `mi3-1` | 1125 | 156 | 93 | 36 | 25 | 19 | 783 | 4.0 % |
| `mi3-2` | 1010 | 144 | 83 | 36 | 21 | 17 | 700 | 4.8 % |
| `mi2-1` | 1031 | 137 | 94 | 38 | 19 | 23 | 706 | 6.5 % |
| `mi2-2` | 971 | 137 | 89 | 25 | 17 | 18 | 674 | 5.2 % |
| `mi3sec-1` | 1342 | 207 | 137 | 50 | 31 | 20 | 886 | 6.0 % |
| `mi3sec-2` | 1318 | 201 | 144 | 49 | 33 | 20 | 860 | 5.5 % |
| `mi3n-1` | 1023 | 135 | 83 | 35 | 23 | 17 | 719 | 4.7 % |
| `mi3n-2` | 1018 | 132 | 84 | 37 | 21 | 17 | 717 | 4.4 % |
| `mi2n-1` | 1037 | 137 | 88 | 34 | 18 | 18 | 733 | 4.3 % |
| `mi2n-2` | 984 | 136 | 87 | 34 | 16 | 18 | 683 | 4.3 % |
| `mi3nsec-1` | 1283 | 168 | 134 | 46 | 27 | 20 | 878 | 5.0 % |
| `mi3nsec-2` | 1290 | 175 | 134 | 43 | 27 | 20 | 881 | 5.1 % |
| `mi3npd0-2` | 914 | 124 | 77 | 32 | 12 | 17 | 642 | 4.5 % |

Zygotes (10 MiB together) are omitted from the per-type columns. `SwapPss` was at most
31 MiB in any run, so the honest total equals the governed figure within that.

## Findings

- Every mimalloc build held more than tuned glibc: +27 % (`mi3n`, `mi2n`), +14 % with
  immediate purging (`mi3npd0`, one run) and +60 % with `secure`. It was larger in the
  GPU and storage processes too, which glibc does not trim at all in these builds.
- Under `transparent_hugepage=madvise` mimalloc advises its arenas with
  `MADV_HUGEPAGE` unless built with `MI_NO_THP`; with one blank tab its mappings were
  mostly huge pages (`blank-smaps-check.txt`). `no_thp` removed that but not the gap
  with five tabs.
- `M_ARENA_MAX=2` made no difference against `base` (798 / 792 against 788-805).
- Why mimalloc loses is not measured. Plausible causes: it returns memory in whole
  64 KiB pages while `malloc_trim` releases any free 4 KiB page inside glibc's heaps;
  it keeps per-thread pages for each size class in processes with dozens of threads;
  and its delayed purge runs only on later allocator activity, which frozen renderers
  do not have.
- The `alloc-mi3npd0-1` run did not complete: the harness exited 6 s after launch
  while opening tabs, without a result. Another benchmark using the same random
  DevTools port range ran at the same time; a port collision is the likely cause.
- Idle CPU differences are within the noise of this shared machine.

## Environment

Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350 (Radeon 860M, Mesa 26.2.1),
30 GiB RAM, glibc 2.44, zram swap 15.2 GiB (zstd) that was nearly full before the runs
(`environment.swapsBefore`), zswap off, MGLRU on (0x0007), CPU governor `performance`,
AC power, transparent huge pages `madvise`. CEF 158.0.6 (Chromium 158). The harness ran
under a CPU quota of 1.5 CPUs on a machine shared with other workloads, including
another memory benchmark from the `mi3sec-2` run on (every later run in this table). Memory figures are little affected by that; CPU figures are indicative
only. One run per row; no confidence intervals.
