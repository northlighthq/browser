# sw-discard-probe: discarded tabs whose service worker was still running

How often the governor discards a tab while its service worker is still running on
real sites, and how long the worker then keeps running, before and after the change
that stops it. Diagnostic runs with an ad hoc DevTools probe, not the `memory.mjs`
protocol.

## Setup

- Builds: `before` is a debug build of the commit below (`target/debug/browser-before`);
  `after` is the same with the service worker change (`target/debug/browser`).
  `mixed-intermediate` used an earlier version of the change that stopped the worker
  when the discard was issued instead of once the tab had closed (replaced, see below).
- Tab sets `tools/bench/tabsets/mixed-20.txt` and `sw-20.txt`, one tab every 1.5 s, first
  tab activated at the end, default 1024 MiB budget, fresh throwaway profile.
- Every 2 s: tab state from the UI, DevTools targets (a discarded tab has no page
  target), renderer processes from `/proc`. Worker state from `ServiceWorker` domain
  events on the UI page (no session attached to any worker). 150 s after the last
  tab opened.
- One run per row, on a shared machine with a 1.5 CPU quota on the harness. The probe
  did not record swap use; the `memory.mjs` runs made just before and after these
  probes found 10.3-10.6 GiB of the 15.2 GiB zram device in use, so compression was
  available. `sw20-before` ran while the `after` binary was being compiled. Machine
  details in `environment` in `run.json`.

## Results

"Worker ran on" is the time from the discard (as seen by the 2 s sampling) until the
worker stopped.

| Run | Discards | Discards with a running worker | Worker ran on after the discard | Live tabs at the end |
|---|---|---|---|---|
| `mixed-before-1` | 16 | 3 | nytimes 17.3 s, theverge 29.0 s, amazon 28.7 s | 4 |
| `mixed-before-2` | 15 | 3 | nytimes 17.8 s, theverge 29.0 s, amazon 28.6 s | 5 |
| `mixed-after` | 15 | 2 | theverge 0.9 s, amazon 0.6 s | 5 |
| `mixed-intermediate` | 15 | 2 | theverge 28.9 s, amazon 28.5 s | 5 |
| `sw20-before` | 16 | 3 | whatsapp 19.0 s, telegram 6.2 s, spotify 0.7 s | 4 |
| `sw20-after` | 16 | 1 | spotify 0.6 s | 4 |

- On these sets, 2 to 3 of 15-16 discards hit a tab whose worker was still running:
  tabs are discarded from 29 s on, within the 30 s idle window of workers started
  while the tabs loaded.
- Before the change, such a worker ran on for up to 29 s after the discard. The
  renderer that exited right after it (within 1.2 s) held 51-69 MiB at its last sample
  in `mixed-before-2`; several renderers exited in the same seconds, so this
  attribution by timing is an estimate.
- With the change, the worker stopped within a second of the discard.
- `mixed-intermediate`: stopping the worker as the discard was issued did not work on
  real sites: the worker stopped, then restarted at once (its last client went from 1
  to 0 as it restarted), for a request from the page while it closed: a `keepalive`
  fetch in `pagehide` reproduces it in `tools/e2e/governor.mjs`, where the intermediate
  build fails. The final version stops the worker on the governor's next pass after the
  tab has closed.
- The number of discards and of live tabs did not change: in these runs the browser was
  far over budget while the tabs loaded, and the discards continued for other tabs at
  the governor's 4 s cooldown either way. `sw20-after` had fewer discards with a
  running worker only because of timing (WhatsApp's and Telegram's workers had stopped
  by themselves before their discards).
- No service worker was running at the end of any run.
