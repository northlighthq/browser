# ntp runs: ten new tabs, before and after serving the new tab photo once

Six runs made on 2026-12-01, interleaved: `ntp-before-1`, `ntp-after-1`, `ntp-before-2`,
`ntp-after-2`, `ntp-before-3`, `ntp-after-3` (all `-newtab10`).

- `ntp-before-*`: debug build of commit `da6e1e2`, the commit before the change: each
  new tab page is a base64 `data:` URL of about 450 KB that embeds the photo as a second
  base64 `data:` URL.
- `ntp-after-*`: debug build of commit `0dc2ef6`: the page refers to
  `https://new-tab.invalid/photo.jpg`, which the browser answers from the executable
  (commit `10daf24`). It also contains `0dc2ef6` itself (the link under the pointer sent
  apart from the UI state), which does not change what this tab set does.

`run.json` records the checked-out commit (`f2ca45d`), not the binaries'.

All: `node tools/bench/memory.mjs --tabset tools/bench/tabsets/newtab-10.txt --label
<label> --binary <binary> -- --ozone-platform=x11 --memory-budget-mb=100000`, on a
private Xvfb display, default settle (45 s) and idle (30 s) windows. The budget keeps the
governor from discarding or compressing, so all ten tabs stay live (nine of them frozen
in the background). Every target in `run.json` is a "New tab" `data:` page, plus the UI
page and its two helper pages. No swap was used by the browser in any run.

Machine: AMD Ryzen AI 7 350 (16 CPUs), 30 GiB RAM, Arch Linux, kernel 7.1.9-arch1-2,
zram swap 15.2 GiB (zstd, about 9.5 GiB in use by other programs), zswap off, MGLRU
0x0007, governor `performance`, on mains power. CEF 158.0.6. The machine was shared with
other builds: load average (1 min) between 6.8 and 10.0 during the series.

| Run | Honest total (MiB) | Browser process PSS (MiB) | Renderers PSS (MiB, 12) | PSS total (MiB) | Idle CPU |
|---|---|---|---|---|---|
| `ntp-before-1` | 661 | 407 | 343 | 894 | 3.4 % |
| `ntp-after-1` | 438 | 219 | 309 | 672 | 2.8 % |
| `ntp-before-2` | 656 | 408 | 342 | 904 | 2.8 % |
| `ntp-after-2` | 451 | 217 | 322 | 680 | 2.8 % |
| `ntp-before-3` | 655 | 403 | 342 | 889 | 2.9 % |
| `ntp-after-3` | 457 | 218 | 329 | 690 | 2.8 % |

With ten new tabs the honest total fell from 655-661 MiB to 438-457 MiB, about 205 MiB,
far more than the spread between runs of one build (6 and 19 MiB). Most of it is in the
browser process (403-408 MiB to 217-219 MiB, about 19 MiB per new tab); renderers fell by
13 to 34 MiB. The per-tab URL alone is about 450 KB, so the browser process evidently
keeps many copies of it (navigation entries, CEF's and DevTools' records of each page,
UTF-16 conversions); which ones was not profiled. The harness queries DevTools, whose
target list carries each page's full URL, so part of the browser-process figure may come
from that path, which a user without DevTools does not take (UNVERIFIED).
