# sw-capabilities: service worker features in this browser

Which service worker features work, what a stopped worker costs on restart, and how
long an idle worker runs. Functional check with an ad hoc DevTools probe and a local
fixture, not a benchmark.

## Setup

- Build: debug build with the service worker change (`target/debug/browser`), CEF
  158.0.6 (Chromium 158.0.8127.89), fresh throwaway profile.
- Fixture: one page on `127.0.0.1` that registers a worker. The worker answers
  `/intercepted` with its own response (the server would answer `from-network`) and
  records `sync`, `periodicsync` and `push` events in Cache Storage.
- The probe drove the page over DevTools (`Runtime.evaluate`) and followed the worker
  through the `ServiceWorker` domain. Times are `performance.now()` around `fetch()`
  in the page; one run, on a shared machine with a 1.5 CPU quota, so timings are
  indicative only.

## Results

| Feature | Result |
|---|---|
| Registration, fetch interception | works |
| `Notification.requestPermission()` | `denied` (no permission prompt; the permission handler fails closed) |
| `pushManager.subscribe()` | `NotAllowedError: Registration failed - permission denied` |
| `sync.register()` (background sync) | works; the `sync` event fired at once (online) |
| `sync.register()` while the worker is stopped | the event restarted the worker and fired |
| `periodicSync.register()` | `NotAllowedError: Permission denied.` |
| Permission states | notifications, push, periodic-background-sync: denied; background-sync: granted |

Whether CEF 158 could deliver push messages if the notification permission were
granted is UNVERIFIED: it was not tested.

Fetch interception, worker running (5 fetches): 1.3, 0.9, 0.5, 0.6, 0.6 ms. After
`ServiceWorker.stopWorker`, the first fetch restarts the worker (3 times): 6.7, 4.1,
3.6 ms. The fixture worker is tiny; real workers with large scripts take longer to
start.

Stopping the running fixture worker left the process count (9) and the renderer count
(2) unchanged: it ran in its page's renderer, and governed memory changed by 1 MiB
(156 → 155).

Idle timeout: after its last event the worker stopped after 30.1 s. With a DevTools
session attached to the worker target it was still running 60 s later; after
detaching it stopped 29.9 s later. The browser's own `ServiceWorker.enable` on its UI
page (which the change adds) does not keep workers alive: the 30.1 s figure was
measured with it.
