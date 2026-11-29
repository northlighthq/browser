# sw-discard-fixture: a discarded tab whose service worker is still running

Controlled check of what a running service worker does to a discarded tab's renderer,
before and after the change that stops it. Ad hoc DevTools probe with local pages,
not the `memory.mjs` protocol.

## Setup

- Builds: `before` is a debug build of commit `c5d252f` (`target/debug/browser-before`);
  `after` adds the service worker change (`target/debug/browser`). `afterIntermediate`
  is an earlier version of the change that stopped the worker when the discard was
  issued (the final one waits until the tab has closed).
- Three tabs from three local origins. Each page allocates 60 MiB of typed arrays.
  Page A registers a worker and fetches `/ping` through it every 3 s; B and C have no
  worker. A opens first, then B and C; C stays active.
- Every second: renderer processes and their `Pss_Anon + Pss_Shmem` from `/proc`, the
  honest total (adding `SwapPss` / zram ratio), the worker's state from the
  `ServiceWorker` domain on the UI page, and discards (tab sleeping and without a page
  target). 70 s per run, fresh throwaway profile, shared machine with a 1.5 CPU quota
  on the harness. Machine details in `environment` in `run.json`.

## Results

`--memory-budget-mb=128` (below the fixed cost, so every background tab is discarded
even while memory compression is available; zram had room, so A was compressed before
its discard):

| Run | A discarded (s) | Worker stopped (s) | A's renderer exited (s) | Renderer alive after discard | Honest total just before B's discard |
|---|---|---|---|---|---|
| `before-1` | 14.8 | 39.8 | 40.5 | 25.7 s | 282 MiB |
| `before-2` | 15.3 | 39.9 | 40.0 | 24.7 s | 285 MiB |
| `after-1` | 15.0 | 16.2 | 17.1 | 2.1 s | 246 MiB |
| `after-2` | 15.0 | 16.2 | 17.1 | 2.1 s | 246 MiB |

Without the change, A's renderer outlived the discard until Chromium's 30 s idle
timeout stopped the worker; B was discarded 5-6 s after A in both builds (all
background tabs are over this budget). The lingering renderer added about 37 MiB to the
honest total at B's discard (282-285 against 246 MiB; part of it compressed in zram).

`--memory-budget-mb=340`, zram swap full (the governor discards instead of
compressing), before and intermediate build:

| Run | A discarded (s) | A's renderer exited (s) | B discarded (s) | Honest total |
|---|---|---|---|---|
| `before` | 13.0 | 40.9 | 17.1 | 361 MiB from A's discard until B's |
| `afterIntermediate` | 13.1 | 13.1 | not discarded | 285-288 MiB after A's discard |

With zram full, A's renderer kept the discarded page's 79 MiB until its garbage was
collected about 18 s later, and the renderer itself until the worker stopped 28 s after
the discard. The governor saw no memory freed and discarded B 4 s later (its cooldown);
the threshold was 323 MiB, so A's discard alone would have brought the browser under
it (285 MiB). The final build was not measured in this condition: by the time it was
built zram had room again, and `budget340ZramRoom` (the same setup with the final
build) discarded no tab in either build because the governor compressed instead. That
the final build avoids the second discard with zram full is therefore UNVERIFIED; the
budget-128 runs above show its renderer exiting 2.1 s after the discard, and
`sw-discard-probe-2026-11-29` shows it on real sites.

The behaviour is covered by `tools/e2e/governor.mjs` ("discarding a tab stops its
running service worker" and "a reloaded tab is served by its restarted service
worker"). Its worker page also sends a `keepalive` fetch in `pagehide`. The first check
fails on the `before` build (run before the `pagehide` request was added) and on the
intermediate build, and passes on the final one.
