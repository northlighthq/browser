# heap runs: glibc malloc tuning against the build before it (mixed-5)

Four runs made on 2026-11-29, interleaved: `heap-before-1`, `heap-tuned-1`,
`heap-before-2`, `heap-tuned-2`.

- `heap-before-*`: debug build with the browser-owned scope and per-renderer cgroups,
  without heap tuning.
- `heap-tuned-*`: the same plus a fixed 128 KiB `mmap` threshold in every process and
  `malloc_trim(0)` every 5 s in the browser process and in renderers
  (`crates/app/src/heap.rs`).

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-5.txt
--binary <binary> -- --memory-budget-mb=100000`, so the governor neither compresses
nor discards and the figures show allocator behaviour only. Default settle and idle
windows. One run per row. The harness ran under a CPU quota of 1.5 CPUs on 8 of 16
CPUs, with other programs active; memory figures are little affected by that, CPU
figures are indicative only.

| Run | Governed (MiB) | PSS (MiB) | Idle CPU |
|---|---|---|---|
| `heap-before-1` | 1041 | 1353 | 4.9 % |
| `heap-before-2` | 1058 | 1370 | 4.2 % |
| `heap-tuned-1` | 797 | 1108 | 4.2 % |
| `heap-tuned-2` | 803 | 1114 | 4.3 % |

Heap tuning lowered governed memory by 250 MiB (24 %) with five live tabs, with no
measurable change in idle CPU. This matches the allocator profile in
`memprofile-2026-11-29`.
