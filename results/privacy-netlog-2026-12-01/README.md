# privacy-netlog: what the browser sends on its own

Question: which requests does the browser make that the user did not cause, at idle and
around one page load, and which control stops each one?

Result: at start the browser contacts Google for component updates, network time, a
spelling dictionary, the "AI mode" eligibility check and preconnections to Google as
search engine; Safe Browsing follows a few minutes later and is refused with HTTP 400.
Our own filter-list download goes to `easylist.to`. With the proposed controls the
NetLog showed only the page's own two requests in 7 minutes (`defaults`), and `strace`
showed only two names resolved besides the page: `easylist.to`, for the filter lists
(`defaultsStrace`). Interpretation and
the design: `docs/privacy.md`.

## Runs

All with `tools/privacy/netaudit.mjs` and `tools/privacy/summarize.mjs` (protocol in
`results/README.md`), each on a fresh throwaway profile, page `https://example.org/`.

| Key in `run.json` | Idle before / after the page | Configuration |
|---|---|---|
| `baseline` | 120 s / 300 s | The browser as it is at commit `8908920` |
| `defaults` | 120 s / 300 s | The proposed defaults: `privacy::startup` switches and features, and `privacy::context_preferences` for the default session seeded into `Default/Preferences` (`settings.prefs`) |
| `strace` | 120 s / 60 s | As `baseline`, under `strace` |
| `defaultsStrace` | 120 s / 60 s | As `defaults`, under `strace`; run alone, after the others |
| `attributionA` | 100 s / 150 s | `--disable-component-update`, features `AimEnabled` and `NetworkTimeServiceQuerying` disabled, `browser.enable_spellchecking` and `safebrowsing.enabled` false |
| `attributionB` | 100 s / 150 s | `attributionA` plus `net.network_prediction_options` = 2 |

`probes.baseline` and `probes.defaults` are the output of `tools/privacy/probe.mjs`,
without and with the same defaults (features on the command line, preferences seeded).

`baseline`, `defaults` and `strace` ran at the same time, as did the two attribution
runs; each browser has its own profile, so they share nothing but the machine and its
DNS cache.

## Results

| Run | Requests (NetLog, incl. preconnections) | Not caused by the page |
|---|---|---|
| `baseline` | 62 | 58: 44 component updater (23 checks, 21 downloads over http), 10 preconnections to `www.google.com`, network time, spelling dictionary, AI mode check, Safe Browsing (at 298 s, HTTP 400) |
| `defaults` | 2 | none in the NetLog (the filter-list download is outside it) |
| `defaultsStrace` | 2 | none in the NetLog; `strace`: `easylist.to` resolved twice (filter lists) |
| `attributionA` | 14 | 10 preconnections to `www.google.com` |
| `attributionB` | 2 | none |

- `strace` names resolved: `easylist.to` (twice, not in the NetLog: the filter lists,
  downloaded by the browser process with its own HTTP client) and the hosts of the
  NetLog. Connections to port 0 are address-selection probes of `getaddrinfo` and
  Chromium's IPv6 reachability check, which send nothing.
- Probe, `baseline`: no `Sec-GPC`, no `DNT`; `navigator.globalPrivacyControl`
  undefined; third-party cookies kept and sent; `document.browsingTopics`,
  `attributionSrc` and `HTMLFencedFrameElement` present; WebRTC host candidates as mDNS
  names.
- Probe, `defaults`: `Sec-GPC: 1` on the navigation, the cross-site frame, every
  subresource and the worker script; `navigator.globalPrivacyControl` true in the page,
  the frame and the worker; no `DNT`; no third-party cookie stored or sent; the three
  Privacy Sandbox APIs absent; no WebRTC candidates (no STUN server is configured, so
  only host candidates could appear, and the policy allows none).

- Chromium's history database (`Default/History`, read with `sqlite3` after the run):
  3 rows in `baseline` (the two `data:` pages of the browser's own new-tab page and
  `https://example.org/`), 0 in `defaults` (`history.saving_disabled`). Not part of
  `run.json`.

## Limits

- One page with no forms, foreign language or misspelled text: translate, autofill
  queries and the spelling service were not triggered and are not covered.
- Safe Browsing's first update came 298 s after start in `baseline`; the attribution
  runs (250 s) cannot show that the preference alone stops it. `defaults` (both the
  preference and `--disable-background-networking`, 426 s) can.
- The probe's WebRTC and worker checks wait 1.5 s and 2 s; under load a worker can miss
  that window (`workerGpc` is then `timeout`). The recorded probes did not.
- Preferences were seeded into the profile, not set with `set_preference`; see
  `docs/privacy.md` for the one-off check that the two match.
- Earlier runs and probes of the same day, with ad hoc versions of these scripts, gave
  the same requests; they are not stored and no figure here comes from them.

## Environment

- Machine: Arch Linux, kernel 7.1.9, AMD Ryzen AI 7 350, 30 GiB RAM.
- Swap: zram 15.2 GiB (zstd), about two-thirds used by other programs; zswap off;
  MGLRU on. CPU governor `performance`, on mains power. Not relevant to request
  counts; recorded per protocol.
- Browser: CEF 158.0.6 (Chromium 158.0.8127.89), debug build of commit `8908920`
  (the `privacy` module is not called by it), Xvfb display, `--ozone-platform=x11`,
  DevTools port on loopback.
- Network: IPv6 and IPv4, names resolved by systemd-resolved. Google's download
  redirect picks a cache node near the client; its name is removed from `run.json`.
- Tools: Node 26.8.0, strace 7.0.
