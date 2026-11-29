# alloc-hook runs: trimming glibc heaps from inside `free`

Runs made on 2026-11-29 for the trimming hook in `crates/app/src/heap.rs`.

The base build trims glibc's heaps every 5 s from a thread in the browser process and
in renderers only. The GPU, network, storage and audio processes get no callback from
CEF, and the zygote they are forked from must stay single-threaded, so they never
trimmed. libcef's allocator shim frees every block through glibc's `__libc_free`
(`nm -D --undefined-only libcef.so`), and that import binds to a definition in the
executable first (checked with `LD_DEBUG=bindings`). The hook build defines
`__libc_free` in the executable: it calls glibc's `__libc_free` and, every 4096 frees
on a thread, checks the clock and runs `malloc_trim(0)` on that thread if the process
has not trimmed for 5 s. The browser process and renderers, which have the trimming
thread, switch the hook off, so their trimming is unchanged.

- `base`: debug build of commit `c5d252f`.
- `hook`: the same plus the hook.
- `hookt`: the hook build with temporary instrumentation that printed every
  `malloc_trim` call from the hook that took longer than 1 ms (`trim-durations.txt` in
  `alloc-hookt-mixed20-2026-11-29/`; that run's `run.json` carries the label
  `hookt-mixed20`).

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/<set>.txt --label
alloc-<variant>-<n>-<set> --binary target/debug/browser-<variant> --
--memory-budget-mb=100000` (the governor neither compresses nor discards), default
settle (45 s) and idle (30 s) windows, base and hook interleaved. The `hookt` run used
a copy of the harness that also saved the browser's full stderr.

## Results

Governed memory (`Pss_Anon + Pss_Shmem`, MiB). Every run kept all tabs live, the same
process count (37 with twenty tabs, 17 with five) and no crash or error lines in
stderr; `SwapPss` was 0 in all of them.

mixed-20 (twenty live tabs):

| Run | Governed | Browser | GPU | Network | Storage | Audio | Renderers | Idle CPU |
|---|---|---|---|---|---|---|---|---|
| `base-1` | 2016 | 154 | 114 | 104 | 6 | 16 | 1612 | 8.6 % |
| `base-2` | 2038 | 153 | 112 | 109 | 6 | 16 | 1632 | 6.8 % |
| `hook-1` | 1949 | 153 | 109 | 41 | 6 | 16 | 1615 | 6.9 % |
| `hook-2` | 1970 | 153 | 112 | 41 | 6 | 16 | 1632 | 7.2 % |

mixed-5 (five live tabs; `base3` is the base build, labelled apart from the earlier
`base` runs of the mimalloc series):

| Run | Governed | Browser | GPU | Network | Storage | Audio | Renderers | Idle CPU |
|---|---|---|---|---|---|---|---|---|
| `base3-1` | 811 | 108 | 72 | 37 | 6 | 16 | 563 | 4.1 % |
| `base3-2` | 812 | 108 | 70 | 39 | 6 | 16 | 563 | 4.2 % |
| `hook-1` | 791 | 108 | 69 | 28 | 5 | 16 | 555 | 4.5 % |
| `hook-2` | 786 | 107 | 70 | 30 | 6 | 16 | 548 | 4.3 % |

Zygotes (9-10 MiB together) are omitted from the per-type columns.

- The network service went from 104 / 109 to 41 / 41 MiB with twenty tabs and from
  37 / 39 to 28 / 30 MiB with five; the totals fell by 67-68 MiB (3 %) with twenty
  tabs. GPU, storage and audio did not change measurably: their memory is not in free
  glibc heap pages.
- Browser and renderer figures stayed within run-to-run noise, as expected, since the
  hook is off there.
- Cost: in the `hookt` run (twenty tabs, about 3 minutes from launch to the end of the
  idle window), two trims from the hook took longer than 1 ms, 2.2 ms and 1.4 ms. The
  instrumentation did not record which process they ran in. A trim blocks the thread
  that happened to free, which in the network service can be its IO thread.
- Idle CPU differences are within the noise of this shared machine.

## Environment

Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350 (Radeon 860M, Mesa 26.2.1),
30 GiB RAM, glibc 2.44, zram swap 15.2 GiB (zstd), nearly full before the runs
(`environment.swapsBefore`), zswap off, MGLRU on (0x0007), CPU governor `performance`,
AC power. CEF 158.0.6 (Chromium 158). The harness ran under a CPU quota of 1.5 CPUs on
a machine shared with other workloads, including another memory
benchmark at times; memory figures are little affected by that, CPU figures are
indicative only. One run per row; no confidence intervals.
