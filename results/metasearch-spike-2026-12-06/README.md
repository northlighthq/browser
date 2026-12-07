# Metasearch spike, 2026-12-06

Which search engines answer a search the browser makes itself, through Chromium's
network stack, from this machine; how fast; how good the first page is on a fixed query
list; and how parseable the answers are. Discussion and verdict:
`docs/spikes/metasearch.md`. Terms of use and robots.txt: `docs/spikes/metasearch-terms.md`.

This is not a memory or speed benchmark, so most of the fields `results/README.md`
lists for those runs do not apply; the ones that do are below.

## Setup

- Machine: Arch Linux, kernel 7.3.7-2-cachyos, AMD Ryzen AI 7 350. Network: one wired
  residential connection (the address is not recorded). No proxy, no VPN.
- Browser: `target/debug/browser` at commit f46c52bb with
  `tools/spike-metasearch/fetch-runner.patch` applied (never merged), CEF 158.0.6
  (Chromium 158). Throwaway profile, Xvfb display, empty filter lists.
- Requests: `navigation::fetch::stream`, the browser's cookieless request context
  (empty `cache_path`: memory only; no cookies, no credentials, no referrer, no cache,
  no redirect followed), GET only, bodies capped at 4 MiB.
- `Accept-Language: en-US,en;q=0.9` came from the machine's locale (`LANG=en_US.UTF-8`);
  it was not configured.
- Driver: `tools/spike-metasearch/run.mjs`; analysis: `tools/spike-metasearch/analyze.py`
  (Python standard library only).

## Volume and politeness

13 ordinary queries (`QUERIES` in `run.mjs`). Each engine's requests were at least 9 s
apart, with up to 2.5 s of random extra delay; the engines ran side by side. The driver
refuses a plan with more than 20 requests for one engine over both passes. Requests in
all, including the two extra rows of `summary.json` `other_requests`:

| Engine | Requests |
|---|---|
| DuckDuckGo (html. 15, lite. 2, two unintended loads of `duckduckgo.com/api`) | 19 |
| Brave Search | 16 |
| Wikipedia (Action API) | 15 |
| Marginalia (`api.marginalia.nu`, `public` key) | 13 |
| Mwmbl (`api.mwmbl.org`) | 13 |
| Mojeek (6 fetches, 1 tab navigation) | 7 |
| Startpage | 6 |
| Qwant (API 2, lite 2) | 4 |
| Wiby, Alexandria (not resolvable) | 4 each |
| Yandex, Ecosia | 2 each |

Google and Bing were not queried. Pass 1 sent queries 0-5 with two header sets in turn;
pass 2 sent queries 6-12, two second pages and one news query to the engines that had
answered, and probed Wiby and Alexandria.

## Header sets

`headers.json` holds what a local echo server received:

- `/echo-navigation`: a tab opening the start address. It carries `sec-ch-ua*`, `Sec-GPC: 1`,
  `Upgrade-Insecure-Requests`, `Sec-Fetch-Site: none`, `Mode: navigate`, `User: ?1`,
  `Dest: document`.
- `/echo-fetch-A`: the fetch path as it is. No client hints and **no `Sec-GPC`**;
  `Sec-Fetch-Site: same-origin`, `Mode: no-cors`, `Dest: empty`.
- `/echo-fetch-B`: set A plus the client hints, `Sec-GPC` and `Upgrade-Insecure-Requests`
  set on the request. An earlier dry run showed that Chromium keeps a `Sec-Fetch-Mode`
  set this way but replaces `Sec-Fetch-Site` and `Sec-Fetch-Dest` and drops
  `Sec-Fetch-User`, so set B leaves the `Sec-Fetch-*` headers alone.

Every engine gave the same outcome to A and B.

## Results (`summary.json`)

| Engine | Outcome | Latency median / max (ms) | Links | hit@10 | Unique per query (median) |
|---|---|---|---|---|---|
| DuckDuckGo html | 15 of 15 results pages | 685 / 1014 | 150 wrapped in `//duckduckgo.com/l/?uddg=`, all recoverable; 1 ad removed | 13/13 | 9 |
| DuckDuckGo lite | 2 of 2 | 629 / 682 | same wrapper | 2/2 | - |
| Brave Search | 15 of 15 web pages; news page not parsed | 693 / 1719 | 150 of 150 opaque `/go/v1/...` redirects; the target is not in the page | 12/13 (host only) | - |
| Mwmbl | 13 of 13 JSON | 814 / 3445 | direct | 9/13 | 9 |
| Wikipedia | 15 of 15 JSON | 276 / 441 | direct (built from titles) | 5/13 | 9 |
| Marginalia | 2 of 13 JSON; 10 HTTP 504 after about 60 s; 1 without an answer in the run's window (over 40 s) | 334 / 354 (answered ones) | direct | 1/2 | - |
| Wiby | 4 of 4 JSON | 316 / 516 | direct | 0/4 | - |
| Mojeek | 6 of 6 challenge pages ("Captcha"); a tab navigation got the same | - | - | - | - |
| Startpage | 6 of 6 challenge pages (Anubis proof of work) | - | - | - | - |
| Qwant | API: HTTP 403; lite: 302 to the full site | - | - | - | - |
| Yandex | 302 to `showcaptchafast` | - | - | - | - |
| Ecosia | HTTP 403 (Cloudflare "Just a moment") | - | - | - | - |
| Alexandria | DNS failure (`ERR_NAME_NOT_RESOLVED`) | - | - | - | - |

How the columns were computed:

- Latency is from starting the request to the end of the body, over the answers that
  held results (`ms_total` in `outcomes.json`).
- hit@10: a query counts when one of its first ten results is one of the addresses
  written by hand before the run (`EXPECTED` in `analyze.py`: exact host, a path at or
  below the expected one). Brave's addresses are hidden, so its results are matched by
  the host the page shows, which favours it.
- Unique per query: first-page results whose address no other engine returned for the
  same query, Brave excluded (its addresses are hidden). The figure mostly shows that the
  indexes barely overlap on these queries (Wikipedia returns only its own articles), not
  that one engine covers another's omissions.

Bodies were kept outside the repository: they are third parties' pages, up to 365 KB
each. `outcomes.json` keeps status, MIME type, size and timing of every request; the
captcha redirect tokens of Yandex are removed.
