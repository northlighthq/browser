# privacy-dsp: does disabling Chromium's default search engine stop the preconnections?

Question: Chromium preconnects to its default search engine (Google) at start and after
each navigation. `net.network_prediction_options` = 2 stops that but also turns off
preconnection and prefetching for pages. Does the narrower preference
`default_search_provider.enabled` = false stop the Google preconnections on its own?

Result: no. With only that preference, the browser still preconnected to
`www.google.com` 8 times at start, once after the navigation and once at close, and
every other background request of the baseline (component updates, network time,
spelling dictionary, AI mode check) was still made. `net.network_prediction_options`
= 2 stays the control (`results/privacy-netlog-2026-12-01`, `attributionB`).

## Run

`tools/privacy/netaudit.mjs --idle-before 60 --idle-after 60 --prefs <file>` with the
preferences file `{"default_search_provider": {"enabled": false}}` seeded into a fresh
throwaway profile, page `https://example.org/`; `run.json` is the output of
`tools/privacy/summarize.mjs` (protocol in `results/README.md`). One run.

## Environment

As `results/privacy-netlog-2026-12-01`: Arch Linux, kernel 7.1.9, AMD Ryzen AI 7 350,
30 GiB RAM, zram swap (zstd), CEF 158.0.6 (Chromium 158.0.8127.89), debug build of
commit `2ac0bbd` (main merged, before the privacy defaults were wired in), Xvfb,
`--ozone-platform=x11`. Other browsers ran on the machine at the same time.
