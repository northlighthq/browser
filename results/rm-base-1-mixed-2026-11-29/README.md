# rm runs: forced reduced motion on the mixed-20 set

Four runs made on 2026-11-29, interleaved: `rm-base-1`, `rm-force-1`, `rm-base-2`,
`rm-force-2`. Debug build of commit `c5d252f`.

- `rm-base-*`: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt
  --label rm-base-<n>-mixed -- --memory-budget-mb=100000`
- `rm-force-*`: the same plus `--force-prefers-reduced-motion`, which makes every
  frame and every request report `prefers-reduced-motion: reduce`.

The budget switch keeps the governor from compressing or discarding. Background tabs
are still frozen after 30 s. Default settle and idle windows, one run per row. The
harness ran under a CPU quota of 1.5 CPUs with other programs active, so CPU figures
are indicative only.

| Run | Governed (MiB) | PSS (MiB) | Renderer PSS (MiB) | Idle CPU |
|---|---|---|---|---|
| `rm-base-1` | 2035 | 2289 | 1773 | 8.1 % |
| `rm-force-1` | 2033 | 2290 | 1774 | 6.2 % |
| `rm-base-2` | 2025 | 2283 | 1763 | 6.6 % |
| `rm-force-2` | 2019 | 2278 | 1764 | 5.9 % |

No measurable difference in memory. Measured per site with the tab visible, reduced
motion lowered renderer memory on Figma and Discord (`capability-signals-2026-11-29`).
In this set those two tabs are in the background and frozen.
