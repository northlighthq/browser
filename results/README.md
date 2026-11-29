# Measurements

Every run directory (`<label>-<date>/`) contains `run.json`, written by
`tools/bench/memory.mjs`. Runs are never edited; a bad run is replaced by a new one.

## Protocol

1. The browser is launched on a fresh throwaway profile inside its own systemd user scope,
   with a DevTools port so the harness can drive the UI.
2. The tab set (`tools/bench/tabsets/*.txt`) is opened through the UI command channel,
   one tab every 1.5 s. Each new tab becomes active; at the end the first tab is
   activated, so the others are background tabs.
3. The harness waits until no tab is loading, then `settleSec` seconds more.
4. It samples all descendants of the launched process, waits `idleSec` seconds and
   samples again.

## Fields in `run.json`

| Field | Meaning |
|---|---|
| `cgroup.memoryCurrent` | Sum of `memory.current` over every cgroup holding a browser process. Chromium moves its browser process into its own `app-org.chromium.Chromium-*.scope`, so there can be two. Includes page cache of the CEF binaries (`file`), which is shared and reclaimable. |
| `cgroup.anon` / `file` / `kernel` | Split from `memory.stat`. `anon` is the memory the browser actually owns. |
| `pssTotal` | Sum of PSS over all browser processes; shared pages are divided between the processes that map them. |
| `governedTotal` | Sum of `Pss_Anon + Pss_Shmem` over all browser processes: the browser's own memory without clean file cache. This is the figure the tab governor keeps under its budget. |
| `honestTotal` | `governedTotal + swapPssTotal / zramRatio`: memory the browser occupies including the compressed size of what it swapped to zram. Same formula as the governor. |
| `systemDelta` | `MemTotal - MemAvailable` at measurement minus the same value before launch. Noisy: it includes every other program on the machine. |
| `byKind` | PSS and process count per process type. Renderers forked from the zygote keep the zygote's command line and are classified by their parent. |
| `idleCpuPercent` | CPU time used by all browser processes during the idle window, as a percentage of one core. |
| `environment` | Kernel, CPU, RAM, swap devices, zswap and MGLRU state, commit. |

## Notes

- The tab sets use public pages without login, so content changes over time; compare runs
  made close together.
- Results depend on the machine's memory pressure: when the system swaps, `swapCurrent`
  grows and resident figures shrink. Check `cgroup.swapCurrent` before comparing runs.

## Summary (2026-11-29)

Machine: AMD Ryzen AI 7 350, 30 GiB RAM, zram swap (zstd, about 2.5:1), kernel 7.1,
MGLRU on. Two tab sets of twenty heavy pages: `mixed-20` (different public sites) and
`same-20` (one heavy single-page application twenty times). Settle 120 s for the final
runs, 40-60 s for earlier ones. Figures in MiB.

"Governed" is `Pss_Anon + Pss_Shmem`; the honest total adds the zram share of swapped
memory. Runs from `v8-shield-governor-same` on record it directly (`honestTotal` =
governed + `SwapPss` / measured zram ratio, the governor's own formula); earlier rows
estimate it as `cgroup.swapCurrent` / 2.5, which overstates it because `Swap` counts
shared pages in full.

| Run | Set | Total PSS | Governed | In zram | Honest total | Processes | Idle CPU | Live / discarded |
|---|---|---|---|---|---|---|---|---|
| `baseline-mixed` | mixed | 2976 | 2786 | 377 | ~2940 | 43 | 10.1 % | 20 / 0 |
| `e4-same-baseline` | same | 5366 | 5039 | 293 | ~5160 | 33 | 13.0 % | 20 / 0 |
| `v3-governor-mixed` | mixed | 1190 | 916 | 0 | 916 | 15 | 2.5 % | 3 / 17 |
| `v3-governor-same` | same | 1031 | 787 | 0 | 787 | 10 | 1.4 % | 1 / 19 |
| `v6-compress-mixed` | mixed | 1120 | 849 | 492 | ~1046 | 16 | 2.7 % | 4 / 16 |
| `v6-compress-same` | same | 980 | 733 | 675 | ~1003 | 12 | 2.4 % | 3 / 17 |
| `v8-shield-nodiscard` | mixed | 2962 | 2683 | 0 | 2683 | 37 | 7.7 % | 20 / 0 |
| `v8-shield-governor` | mixed | 1112 | 845 | 288 | ~960 | 15 | 2.3 % | 4 / 16 |
| `v8-shield-governor-same` | same | 887 | 632 | 1248 | 1067 (measured) | 13 | 2.1 % | 4 / 16 |
| `v9-threshold-same` | same | 780 | 524 | 1280 | **965** (measured) | 13 | 2.8 % | 4 / 16 |
| `v9-threshold-mixed` | mixed | 1064 | 800 | 352 | **901** (measured) | 15 | 2.8 % | 4 / 16 |

From `v9` the governor acts at 95 % of the budget, so the measured total stays under it.

Ad blocking (`v8-shield-nodiscard` against `e8-tuned-nodiscard`, both without
discarding) saves about 400 MiB of PSS, four processes and a quarter of idle CPU on
the mixed set.

The governor keeps the honest total at the 1 GiB budget by design. Compression into zram
keeps more tabs alive with their state at the same budget (mixed 3 → 4, same 1 → 3).
The rest of the tabs stay in the tab strip and reload when activated.

Fixed cost with one blank tab (`fixed-blank-noext`): 141 MiB anonymous memory, 9
processes. After visiting twenty sites the browser, network service and GPU processes
grow to about 400 MiB governed, which bounds how many tabs can stay alive under 1 GiB.

### Experiments without benefit (mixed set, no discarding)

| Run | Change | Total PSS vs ~3370 baseline |
|---|---|---|
| `e1-no-spare-no-bfcache` | spare renderer and back/forward cache off | 3278 (kept) |
| `e2-low-end-device` | `--enable-low-end-device-mode` | 3336 |
| `e3-v8-optimize-for-size` | `--js-flags=--optimize-for-size` | 3424 |
| `e6-gc-freeze` | full GC before freezing | 3431 |
| `e7-pps-nospare-nobfcache` | `--process-per-site` | 3340 |
| `e8-tuned-nodiscard` | `MemoryPurgeOnFreeze` feature | 3358 |
| `e13-governor-noquic` / `e14-governor-gpumem` | `--disable-quic` / GPU memory cap | no difference |

`e5-same-process-per-site` halved memory with twenty live same-site tabs (5366 → 2698),
but `e10-same-tuned-governor` showed that the shared renderer keeps the memory of
discarded tabs, so `--process-per-site` is not used.

Runs before `v3` measured total PSS for the budget, and early runs (`governor-mixed`,
`e9`, `e10`) used a governor without discard cooldown; they are kept for the record.
