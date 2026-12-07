# DuckDuckGo's results page in a tab: HTML endpoint against main page (2026-12-06)

Which of DuckDuckGo's results pages the "Search" engine opens (ADR 0070): the HTML
endpoint (`html.duckduckgo.com/html/`) or the main page (`duckduckgo.com/`). Measured
with `tools/spike-metasearch/ddg-page.mjs`, which loads each page in an ordinary tab and
reads the Navigation Timing entry, the resource entries and the results from the page.

- Machine: Arch Linux, kernel 7.3.7-2-cachyos, AMD Ryzen AI 7 350, 30 GiB RAM with swap
  full from other jobs during the run (timings are noisy). Network: one wired
  residential connection (the address is not recorded). No proxy, no VPN.
- Browser: `target/debug/browser` built at commit 5f7a6851, CEF 158.0.0 crate, on a
  throwaway profile with empty filter lists, on Xvfb (1400x900).
- Queries: "rust programming language", "eiffel tower height", "sqlite foreign key";
  one load each per variant, six seconds apart: nine searches in all, plus one load
  of the first query in a run that stopped on a screenshot timeout.
- Variants: `html` (no parameter); `html-params` and `main-params` with `kae=d`
  (dark theme), `k7=#203040` (background) and `kd=-1` (redirect off), documented at
  https://duckduckgo.com/duckduckgo-help-pages/settings/params.
- `run.json` fields: times in ms from navigation start (`responseStart`,
  `domContentLoaded`, `load`); `documentBytes` transferred for the document;
  `requests` and `resourceBytes` for subresources (0 bytes means served from cache or
  cross-origin without timing); `scripts` in the document; `results` and `ads` found;
  the first five results' link host and whether it is DuckDuckGo's `/l/` redirect;
  the body's colours. First paint (`fcp`) and screenshots were not recorded: on this
  loaded machine `Page.captureScreenshot` timed out and no paint entry appeared.

## Results

| Variant | Document ready (DOMContentLoaded) | Load | Requests | Scripts | Links through `/l/` | Theme parameters applied |
|---|---|---|---|---|---|---|
| html | 685-775 ms | 782-1021 ms | 10-14 | 0 | 5 of 5 | - |
| html-params | 662-787 ms | 719-989 ms | 13-14 | 0 | 0 of 5 | no (white, `kae` and `k7` ignored) |
| main-params | 349-863 ms | 1080-1565 ms | 79-85 | 29 | 0 of 5 | yes (`k7` background) |

Each variant found 10 results per page and no ad on these three queries.

- The HTML endpoint sends the whole page, results included, in one document of about
  5 KB with no script: when the document is parsed the results are there, so a skin
  can style them before the first paint and report that page as painted. The main
  page builds its results with 29 scripts after the document and loads about 80
  resources (1.8 MB on the first, uncached load).
- The HTML endpoint ignores the theme and colour parameters but honours `kd=-1`, which
  links results straight to their targets instead of through DuckDuckGo's `/l/`
  redirect.

Decision taken from it (ADR 0070): Search opens the HTML endpoint with `kd=-1` and
takes its look from the skin.

Not measured: first paint, behaviour under many users, second pages.
