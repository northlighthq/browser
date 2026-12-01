# uistate runs: UI state traffic before and after splitting the pushes

Six runs made on 2026-12-01, interleaved: `uistate-base-1`, `uistate-new-1`,
`uistate-base-2`, `uistate-new-2`, `uistate-base-3`, `uistate-new-3`.

- `uistate-base-*`: debug build of commit `7da00d3`, saved as
  `target/debug/browser-7da00d3` before the changes (its `run.json` records the
  checked-out commit, `0dc2ef6`, not the binary's).
- `uistate-new-*`: debug build of commit `0dc2ef6`: pushes coalesced per UI-thread turn
  and skipped when unchanged, favicons in their own message when they change, the link
  under the pointer in its own message.

All: `node tools/bench/ui-state.mjs --label <label> --binary <binary>`, default
`--tabs 20 --phase 10`, on a private Xvfb display (X11). The harness opens 20 local pages
with a 32x32 favicon each (re-encoded data URL of 1,665 characters; the favicons of the
mixed-20 sites measured 358 to 5,162, median about 1,450), then records each message the
UI page parses during three 10 s phases: idle; 60 pointer moves a second over a grid of
links, each move onto another link; a 13 MiB download streamed over 10 s (64 KiB pieces, 20 a second). "Characters"
are the JSON text's length. "CPU" is the user plus system time of every browser process
in the phase (debug build; the hover phase includes the page's own input handling).

Machine: AMD Ryzen AI 7 350 (16 CPUs), 30 GiB RAM, Arch Linux, kernel 7.1.9-arch1-2,
zram swap 15.2 GiB (zstd, 9.5 GiB in use), zswap off, MGLRU 0x0007, governor
`performance`, on mains power, GPU unused (Xvfb). CEF 158.0.6. The machine was shared
with other builds: load average (1 min) between 6.3 and 9.0 during the series.

| Run | Hover: messages | Hover: characters | Hover CPU (s) | Download: states | Download: characters | Download CPU (s) | Idle CPU (s) |
|---|---|---|---|---|---|---|---|
| `uistate-base-1` | 562 | 23,796,106 | 4.02 | 28 | 1,187,514 | 1.01 | 0.12 |
| `uistate-new-1` | 563 | 37,620 | 2.86 | 24 | 211,392 | 0.93 | 0.09 |
| `uistate-base-2` | 558 | 23,626,734 | 4.01 | 28 | 1,187,514 | 1.05 | 0.10 |
| `uistate-new-2` | 546 | 36,486 | 3.06 | 24 | 211,392 | 0.86 | 0.11 |
| `uistate-base-3` | 557 | 23,584,391 | 3.85 | 28 | 1,187,514 | 0.92 | 0.10 |
| `uistate-new-3` | 574 | 38,368 | 2.58 | 24 | 211,392 | 0.86 | 0.08 |

A state with 20 tabs was 42,418 characters before, 33,296 of them favicons; it is 8,813
now (`finalChars`; `finalCharsWithoutFavicons` adds a `"favicon":null` to each tab, so it
reads higher than the state itself in the new runs). Moving over links sent a full state
for every link crossed (about 56 a second, 2.3 MB/s of JSON); it now sends a status
message of about 67 characters instead (4 KB/s). Each download progress update still
sends a state, now without favicons, and slightly fewer of them (24 instead of 28).

CPU during the hover phase fell from 3.85-4.02 s to 2.58-3.06 s per 10 s in these runs.
Three pairs on a loaded machine: indicative, not a measured effect size.
