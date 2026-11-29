# capability-signals: do sites use less memory when the browser reports a weaker device?

Question: if a tab reports a low-end device (Save-Data, little memory, few cores,
reduced motion), do sites serve lighter pages, and how much renderer memory does that
save? Measured per site, before building any per-site policy.

Result: no. Save-Data, `deviceMemory` and `hardwareConcurrency` changed renderer memory
on none of the 30 usable sites (of 33 tried). `prefers-reduced-motion` cut it on two marketing home pages
(Figma, Discord) while they were the visible tab. It made no difference on the
`mixed-20` tab set, where 19 of 20 tabs are in the background (`rm-*-mixed-2026-11-29`).

## Environment

Recorded in `run.json` (`environment`, `browserVersion`):

- Machine: Arch Linux, kernel 7.1.9, AMD Ryzen AI 7 350, 30 GiB RAM, integrated AMD
  and discrete NVIDIA GPUs.
- Swap and memory management: zram swap of 15.2 GiB, zstd. It was almost full during
  the runs (`swaps`), because of other programs on the machine. Zswap off, MGLRU on.
- Power: CPU governor `performance`, on mains power.
- Browser: CEF 158.0.6 (Chromium 158.0.8127.89), debug build of commit `c5d252f`, run
  with `--memory-budget-mb=100000` so the governor neither compresses nor discards.
- Load: the harness ran under a CPU quota of 1.5 CPUs (`cpuMax`), alongside other
  workloads. Up to six browsers ran at once: the A/A pass overlapped repetition 1, and
  the decompositions overlapped repetition 2. Load times are therefore not comparable
  and are not reported. Memory is.

## Protocol

The harness drove the browser over DevTools with ad hoc scripts that are not in the
repository, so this section describes them in full.

1. **Two browsers per pass.** Each pass starts two browsers at the same time, one per
   condition, each with a fresh throwaway profile. Each profile is seeded with the same
   compiled filter-list cache, so ad blocking is identical and active from the first
   page.
2. **Each site in both at once.** For every site, both browsers open a new tab on
   `about:blank` through the UI command channel, so the tab is the visible, active one.
   The harness then attaches to the tab target and applies the condition's signals.
   It auto-attaches to iframes and workers with `waitForDebuggerOnStart` and applies
   the signals there too, before they run. Then it navigates. Both browsers load the
   same site in parallel, so they see the same live version of the page.
3. **Wait and sample.** The harness waits for the load event (at most 45 s), then
   25 s, and takes a sample. It takes a second sample 10 s later.
   - **The second sample is the metric.** The first sample is often about a third
     higher, because the renderer's heap trimmer (`heap.rs`, every 5 s) and V8 have
     not run yet.
   - `firstSampleMiB` records the first sample. A site is flagged "growing" when the
     second sample is more than 5 % above the first.
4. **Renderer memory.** `rendererMiB` is `Pss_Anon + Pss_Shmem + SwapPss` summed over
   the renderer processes that did not exist before the tab was opened. That covers the
   page and its cross-site iframes, including the leftover `about:blank` renderer, which
   is the same in both conditions. Browser, GPU and network processes are excluded.
   `SwapPss` is counted in full, not divided by the zram ratio, because it is near zero
   for a visible tab.
5. **Page weight and quality proxies.**
   - `weightKiB` is the sum of `encodedDataLength` over `Network.loadingFinished` for
     the page and every auto-attached target.
   - The quality proxies are read from the main frame: DOM node count, image count, sum
     of image natural pixels (`imagePixelsM`), `videoHeight` of each `video` element,
     and the main frame's V8 heap.
6. **Close.** The tab is closed, and the harness waits until its renderers exit
   (at most 15 s).

Passes, 33 sites each (`mixed-20` plus video, search, social, news, shopping and maps
pages):

| Pass | Side A | Side B | Order |
|---|---|---|---|
| `aa` | base | base | list order |
| `rep1` | base | lite | list order |
| `rep2` | lite | base | reversed |

Decompositions: two loads per site in one browser pair. Figma: base against `motion`,
base against `savedata`. Discord and Reddit: base against `motion`, base against
`savedata,dm,hwc`.

**Response rule.** Fixed before the lite data was seen: a site responds when, in both
repetitions, `|lite - base| > max(10 % of base, |A/A difference| of that site)`, with
the same sign.

### Signals and how they were applied

`lite` contains only signals that can be applied to one tab. The values are those of a
real low-end x86 machine: 2 GiB rounded memory, 2 cores.

| Signal | Mechanism | Reaches |
|---|---|---|
| `Save-Data: on` | `Network.setExtraHTTPHeaders` | every request of the frame, iframes and dedicated workers |
| `navigator.connection.saveData` | `Emulation.setDataSaverOverride` | main frame and iframes, not workers |
| `hardwareConcurrency` 2 | `Emulation.setHardwareConcurrencyOverride` | main frame and iframes, not workers |
| `deviceMemory` 2 | getter replaced on `Navigator.prototype` by `Page.addScriptToEvaluateOnNewDocument`; `Device-Memory` and `Sec-CH-Device-Memory: 2` as extra headers | main frame and iframes, not workers |
| `prefers-reduced-motion: reduce` | `Emulation.setEmulatedMedia` | CSS and `matchMedia` of main frame and iframes |

Not part of `lite`:

- **ECT, Downlink, RTT.** The only clean switch, `--force-effective-connection-type`,
  applies to the whole browser process, so it cannot be applied per site. The per-tab
  DevTools path, `Network.overrideNetworkState`, changes JavaScript and subresource
  hints but not navigation hints (`reachability.cdp-per-tab`). ECT was therefore not
  measured per site. A pilot with the global switch showed Blink fetching slightly more
  images on Wikipedia, which matches Blink's wider lazy-loading distance on slow
  connections.
- **`prefers-reduced-data`.** Not supported in CEF 158: it does not match even when
  emulated.

## Results

Renderer memory in MiB (second sample). The A/A column is the base-against-base
difference.

| Site | A/A | base 1 | lite 1 | base 2 | lite 2 | mean change | responds |
|---|---|---|---|---|---|---|---|
| youtube.com | 0.7 | 143.0 | 142.8 | 135.7 | 133.5 | -0.9 % | no |
| github.com/torvalds/linux | 0.3 | 62.8 | 60.5 | 63.3 | 60.2 | -4.3 % | no |
| en.wikipedia.org (United States) | 0.3 | 102.3 | 109.1 | 101.6 | 108.6 | +6.8 % | no (consistent increase) |
| nytimes.com | 1.3 | 203.4 | 202.1 | 190.9 | 184.6 | -2.0 % | no |
| theverge.com | 0.2 | 127.4 | 124.5 | 97.5 | 99.2 | -0.3 % | no |
| edition.cnn.com | 0.5 | 180.5 | 182.3 | 184.2 | 177.2 | -1.4 % | no |
| amazon.com | 0.9 | 121.0 | 208.1 | 222.7 | 88.2 | +5.8 % | no (page variants, opposite signs) |
| stackoverflow.com/questions | 0.1 | 53.8 | 54.8 | 54.9 | 54.0 | +0.1 % | no |
| developer.mozilla.org | 0.1 | 27.7 | 27.7 | 27.7 | 29.1 | +2.5 % | no |
| google.com/maps | - | - | - | - | - | - | excluded: consent wall; no new renderer in rep2 |
| vscode.dev | 2.2 | 265.7 | 260.4 | 260.9 | 260.7 | -1.0 % | no |
| excalidraw.com | 0.2 | 47.5 | 47.6 | 47.2 | 47.3 | +0.2 % | no |
| app.diagrams.net | 0.0 | 122.4 | 120.8 | 122.3 | 122.0 | -0.8 % | no |
| twitch.tv | 0.7 | 107.3 | 105.0 | 104.8 | 103.6 | -1.6 % | no |
| imdb.com | 1.4 | 99.6 | 97.3 | 140.6 | 114.0 | -10.6 % | no (one repetition only) |
| bbc.com/news | 0.4 | 67.6 | 67.6 | 66.6 | 66.7 | +0.1 % | no |
| **figma.com** | 55.1 | 419.3 | 277.5 | 343.2 | 265.4 | **-28.2 %** | **yes (reduced motion)** |
| **discord.com** | 5.3 | 296.2 | 150.5 | 281.7 | 143.2 | **-49.2 %** | **yes (reduced motion)** |
| medium.com | 0.3 | 81.6 | 81.4 | 53.6 | 53.0 | -0.7 % | no |
| reddit.com/r/programming | 0.1 | 59.6 | 131.2 | 25.3 | 100.8 | - | excluded: bot gate (see below) |
| youtube.com/watch (video) | 13.2 | 168.3 | 179.6 | 202.0 | 201.3 | +3.2 % | no |
| google.com/search | 0.4 | 39.4 | 39.5 | 39.9 | 39.6 | -0.2 % | no |
| instagram.com | 1.5 | 63.0 | 62.1 | 62.2 | 62.1 | -0.8 % | no (login page) |
| x.com/NASA | 8.6 | 92.5 | 90.3 | 93.9 | 91.2 | -2.6 % | no |
| facebook.com | 0.7 | 60.7 | 62.5 | 61.7 | 62.5 | +2.1 % | no (login page) |
| pinterest.com/ideas | 0.3 | 135.7 | 134.8 | 136.0 | 137.9 | +0.4 % | no |
| tiktok.com/explore | 17.1 | 194.1 | 206.2 | 206.5 | 219.4 | +6.2 % | no (login wall) |
| theguardian.com | 0.5 | 60.4 | 64.4 | 65.0 | 65.4 | +3.6 % | no |
| elpais.com | 0.6 | 66.5 | 67.5 | 70.4 | 70.9 | +1.1 % | no |
| news.google.com | - | - | - | - | - | - | excluded: consent wall; no new renderer in A/A and rep1 |
| booking.com | 1.1 | 98.3 | 114.1 | 108.8 | 112.7 | +9.8 % | no |
| aliexpress.com | 0.2 | 132.8 | 100.1 | 109.6 | 109.3 | -12.4 % | no (one repetition only) |
| openstreetmap.org | 0.1 | 39.5 | 38.4 | 40.0 | 39.4 | -2.1 % | no |

Page weight (KiB) changed beyond noise only on Figma: 24 495 and 24 550 for base,
15 233 and 15 236 for lite.

### Which signal: decompositions

| Site | Condition | Base MiB / KiB | Condition MiB / KiB |
|---|---|---|---|
| Figma | `motion`, load 1 | 382.0 / 24 551 | 266.3 / 15 232 |
| Figma | `motion`, load 2 | 341.2 / 21 026 | 271.1 / 11 766 |
| Figma | `savedata`, load 1 | 349.4 / 24 492 | 354.8 / 24 496 |
| Figma | `savedata`, load 2 | 431.8 / 21 029 | 357.1 / 21 028 |
| Discord | `motion`, load 1 | 286.2 / 16 126 | 123.6 / 10 355 |
| Discord | `motion`, load 2 | 279.0 / 58 | 143.3 / 5 932 |
| Discord | `savedata,dm,hwc`, load 1 | 294.1 / 16 130 | 285.5 / 12 924 |
| Discord | `savedata,dm,hwc`, load 2 | 281.2 / 56 | 283.8 / 3 261 |

Both responses come from `prefers-reduced-motion`. Save-Data, `deviceMemory` and
`hardwareConcurrency` had no effect there either. The Figma `savedata` load 2 gap is
within Figma's A/A noise (55 MiB), and its page weight did not change. Second loads
partly come from the HTTP cache, so their weight is lower.

### Quality impact (proxies only; pages were not inspected visually)

- **Figma with reduced motion:** 9.3 MB less transferred. Image pixels unchanged
  (3.34 MP), DOM nodes 1 708 against 1 687.
- **Discord with reduced motion:**
  - the two 720p videos still report `videoHeight` 720;
  - image natural pixels doubled (3.91 against 7.82 MP);
  - the main-frame V8 heap was smaller (17 against 23-25 MiB).
- **Everywhere else** the proxies matched between conditions, within A/A noise.

### Whole tab set

`rm-base-{1,2}-mixed` and `rm-force-{1,2}-mixed` ran `tools/bench/memory.mjs` on
`mixed-20` (interleaved, `-- --memory-budget-mb=100000`), with and without
`--force-prefers-reduced-motion`. Governed totals:

| | Run 1 | Run 2 |
|---|---|---|
| base | 2035 MiB | 2025 MiB |
| forced reduced motion | 2033 MiB | 2019 MiB |

No difference. In that set only the first tab is visible, and the 19 background tabs
are frozen after 30 s. Discord and Figma spend the memory while visible.

## Fingerprinting and anti-bot observations

Measured with a local page that compares the main frame, a blob and a URL dedicated
worker, a cross-origin iframe and a service worker (`coherence`), and with a header
echo page (`reachability`):

- **Worker values differ from the main frame.** With the per-tab DevTools overrides,
  the main frame and cross-origin iframe report `hardwareConcurrency` 2 and `saveData`
  true. Dedicated workers report 16 and false. Comparing worker and window values is a
  common bot check. CEF exposes no hook to change worker values short of running code
  in each worker.
- **The `deviceMemory` override is detectable.** A replaced getter shows its source
  (`get() { return 2; }`) instead of `[native code]`. There is no DevTools override and
  no switch for `deviceMemory` in CEF 158.
- **Extra headers go out without opt-in.** `Device-Memory` set as an extra header is
  sent from the first request, without the site's `Accept-CH` opt-in. Chromium itself
  sends it only after opt-in.
- **Reduced-motion emulation disagrees with itself.** `Emulation.setEmulatedMedia`
  makes JavaScript and the navigation request report `reduce`, while subresource
  requests still send `Sec-CH-Prefers-Reduced-Motion: no-preference`. The global
  switch `--force-prefers-reduced-motion` is consistent in JavaScript and every
  request (`reachability.switch-reduced-motion`).
- **Service workers: UNVERIFIED.** The service-worker probe returned no result in the
  harness, so whether service-worker fetches carry the signals is not established.
- **Baseline reports the real memory.** Unmodified, the browser reports
  `deviceMemory` 32 and `Device-Memory: 32`, the machine's real (rounded) memory.
- **Reddit's bot gate** ("Prove your humanity") on the first visit with a fresh
  profile:
  - base and `motion`: blocked 7 times out of 7;
  - conditions that included `savedata,dm,hwc` (lite or the decomposition): passed 3
    times out of 3;
  - second visits: passed every time (4 of 4).

  The sample is small and the cause is not isolated. This shows that these signals
  change anti-bot outcomes. It does not show that they help.

## Decision

Do not ship capability spoofing, static or per site:

- Save-Data, `deviceMemory` and `hardwareConcurrency` saved no memory on any of the
  30 usable sites (33 minus two consent walls without a measurement and Reddit).
  Wikipedia used about 7 MiB (7 %) more with the lite bundle, in both repetitions,
  against 0.3 MiB of A/A noise.
- The per-tab mechanisms available on prebuilt CEF are inconsistent between window,
  workers and request headers, which is exactly what fingerprinting and anti-bot
  scripts check.
- `prefers-reduced-motion` helps on animation-heavy pages while they are visible.
  Per-tab emulation of it is inconsistent, though, and a per-site policy would only
  apply from the next visit, while both responding sites are home pages usually
  visited once. A global opt-in through `--force-prefers-reduced-motion` would be
  consistent. That is a product decision outside this measurement.
