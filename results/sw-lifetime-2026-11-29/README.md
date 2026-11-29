# sw-lifetime: which workers real sites start, and how long service workers run

How many service, shared and dedicated workers twenty worker-heavy sites start, how long
service workers keep running in this build, and what stopping all of them saves once
the tabs are idle. Diagnostic run with an ad hoc DevTools probe, not the
`memory.mjs` protocol.

## Setup

- Build: debug build of the commit below without the service worker change
  (`target/debug/browser-before`), CEF 158.0.6 (Chromium 158.0.8127.89).
- Tab set: `tools/bench/tabsets/sw-20.txt` (web mail, chat, social, media, offline web
  apps, news; sites behind a login show their sign-in page), one tab every 2.5 s,
  first tab activated at the end. Fresh throwaway profile.
- `--memory-budget-mb=20000`, so nothing was discarded or compressed; background tabs
  were frozen after 30 s as usual.
- The probe connected to the browser's DevTools endpoint, used
  `Target.setDiscoverTargets` (all target types) and `ServiceWorker.enable` on the UI
  page, and never attached to a worker before the end (an attached DevTools session
  disables the idle timeout, see `sw-capabilities-2026-11-29`). Processes sampled every
  10 s from `/proc` (`Pss_Anon + Pss_Shmem` plus `SwapPss` / zram ratio, as in
  `memory.mjs`).
- At the end: V8 heap of each remaining shared worker (`Runtime.getHeapUsage`, attached
  briefly), then `ServiceWorker.stopAllWorkers` and a sample 15 s later.
- `perSiteStop`: each of nine sites alone in a fresh browser; sampled 6 s after its
  worker started, then `stopAllWorkers`, then sampled again 6 s after it stopped.
- Machine: see `environment` in `run.json` (Ryzen AI 7 350, 30 GiB, zram zstd, kernel
  7.1.9, MGLRU on, zswap off, governor `performance`, on AC). zram was nearly full
  (about 13.4 of 15.2 GiB used) at the time. One run, shared machine with a 1.5 CPU
  quota on the harness.

## Results

Service worker registrations: 9 of 20 sites (WhatsApp, YouTube, Telegram, Spotify,
Excalidraw, Squoosh, vscode.dev, Twitch, New York Times). The others registered none
on a first visit without login.

| Worker | Running from (s) | Stopped at (s) | Ran for (s) |
|---|---|---|---|
| youtube.com/sw.js | 3.2 | 33.2 | 30.0 |
| web.telegram.org/k/sw-*.js | 3.8 | 36.7 | 32.9 |
| open.spotify.com/service-worker.js | 13.6 | 46.0 | 32.4 |
| excalidraw.com/sw.js | 16.1 | 48.2 | 32.1 |
| squoosh.app/serviceworker.js | 21.0 | 51.2 | 30.2 |
| web.whatsapp.com/sw.js | 1.6 | 64.1 | 62.5 |
| vscode.dev/sw.js | 44.1 | 77.1 | 33.0 |
| twitch.tv/service-worker.js | 47.4 | 77.5 | 30.1 |
| nytimes.com/.../sw.js | 50.2 | 86.0 | 35.8 |

- Every service worker stopped by itself about 30 s after its last event (WhatsApp's
  page kept its worker busy for longer). From 88 s on no service worker was running,
  with all twenty tabs still open.
- `stopAllWorkers` at the end therefore found nothing to stop: honest total 1964 →
  1962 MiB, 34 → 34 processes, 27 → 27 renderers.
- Shared workers: 6 (5 from Telegram, 1 from x.com), alive for the whole run because
  their pages stayed open (frozen pages included). V8 heap used: 14.7 MB for
  Telegram's five, 0.3 MB for x.com's. Dedicated workers: 10, inside their pages'
  renderers.
- Per site, stopping the running worker left the renderer count unchanged on 8 of 9
  sites (the worker ran in its page's renderer); on vscode.dev a renderer exited. The
  memory differences (−7 to +72 MiB) are confounded with the pages still settling
  during the 12 s window and are not a measure of worker cost.

This is why `/json/list` in the `memory.mjs` runs showed no `service_worker` targets:
the harness lists targets after a 40-120 s settle, and a worker is a target only while
it runs.
