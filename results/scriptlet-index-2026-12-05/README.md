# Scriptlet index: size and memory per tab (2026-12-05)

What does the scriptlet index (`shield::scriptlets::index`, ADR 0054) cost? Every tab's
browser carries one copy in its `extra_info`, which CEF copies into each browser and
hands to each renderer process that gets the tab's frames.

**Result.** With the four lists the shield enables for scriptlets and uBlock Origin
1.77.4's code, the index is 87,433 bytes compressed (287,834 raw). The browser process
grew by a median 56 KiB per tab (27-90 KiB over three rounds) more with the index than
without; the expected cost is one copy, 85 KiB. Renderers held a median 172 KiB more
each (78-233 KiB), which includes the compressed copy and what is left in the heap
after decoding it once. Decoding the index and matching one URL took 18-22 ms in a
debug build, for a site with no scriptlets too; the release figure is UNVERIFIED.

## Index size and decoding time

- Method: `measure.rs` in this directory, a test placed in the crate for the
  measurement and removed afterwards (its header says how it was run). It checks every
  uBlock Origin file against the reviewed hashes, builds the index with
  `index::build` from the lists below, decodes it and compares the script it gives with
  the browser's engine for four URLs (lengths equal for all four).
- Lists, downloaded on 2026-12-05 from the catalog's addresses: uBlock filters
  (455,158 bytes), uBlock Quick fixes (79,116), EasyList (2,125,475), EasyPrivacy
  (1,527,515). uBlock Origin code: 1.77.4, the pinned release (107 resources).
- Output (debug build, one run):

  ```
  resources loaded 107; index: 2604 rules, 54 resources, 287834 bytes raw, 87433 bytes compressed; built in 459.19164ms
  https://www.youtube.com/watch?v=x: decode and match 21.955996ms, script 60750 bytes
  https://m.youtube.com/: decode and match 19.917353ms, script 56013 bytes
  https://www.twitch.tv/: decode and match 18.156892ms, script 0 bytes
  https://example.org/: decode and match 18.05501ms, script 0 bytes
  ```

  The 2,604 rule lines are the lines containing `+js(` (scriptlet rules and their
  exceptions); 54 of the 107 resources are named by them or are their dependencies.
  The times are a debug build's on a loaded machine (below) and an upper bound for a
  release build, which was not measured.

## Memory per tab

- Method: `tools/bench/scriptlet-index.mjs`, debug build run as `target/debug/nldev`,
  on its own Xvfb display with `--ozone-platform=x11 --allow-ptrace`. `run.json`
  records commit 8d86db19: the browser code and bench of `a9796935` before the branch
  was rebased onto a newer main, whose changes (password cards, windows, the tab
  list) do not touch the shield or tab creation.
  Command:

  ```sh
  node tools/bench/scriptlet-index.mjs --lists <dir> --label scriptlet-index \
    --binary target/debug/nldev --tabs 10,40 --rounds 3
  ```

  Each launch uses a fresh throwaway profile with the four lists above stored and
  scriptlets off or on. With scriptlets on it waits until the code is in use, then
  3 s. It opens 10 or 40 tabs of one small page, each on a site of its own
  (127.0.0.2, 127.0.0.3, ...; no scriptlet rule names them, so no scriptlet runs), waits
  until none is loading, then 20 s, and reads `/proc/<pid>/smaps_rollup` of the browser
  process and of every renderer.
- Samples: three rounds of off/on at 10 and 40 tabs, 12 launches. `run.json` holds every
  process's split.
- Figure: `Pss_Anon + Pss_Shmem + SwapPss` of the browser process;
  `Pss_Anon + SwapPss` of the renderers. Scriptlets on also loads the code into the
  browser's engine, a cost that does not grow with tabs. So the per-tab cost is
  `((on - off) at 40 tabs - (on - off) at 10 tabs) / 30`, per round. For renderers
  it is `on - off` of the figure per renderer at 40 tabs (42 renderers in every
  launch: one per tab and two more).
- Per round (KiB): browser per tab 89.9, 55.7, 26.7 (median 55.7); renderer per
  process 78.3, 232.6, 171.8 (median 171.8). The spread is as large as the effect: three
  rounds bound the cost, they do not measure it to the kilobyte.

## Machine and conditions

- Arch Linux, kernel 7.3.7-2-cachyos, AMD Ryzen AI 7 350 (16 threads), 30 GiB RAM.
  GPUs: NVIDIA GeForce RTX 5060 Max-Q and AMD Radeon 860M (Xvfb, software rendering).
- Swap: zram0, 15.2 GiB, zstd; 9.6 GiB used before the bench and 9.9 GiB after; it was
  full earlier in the day. zswap off, MGLRU on (0x0007), governor `powersave`, on AC.
- CEF 158.0.6+g23f1736 (Chromium 158.0.8127.89), cef crate 158.0.0, stock libcef.
- Shared machine: other jobs were compiling. Load average (1/5/15 min) 8.82/12.15/19.69
  before the bench and 9.65/14.44/18.64 after; 20-70 while `measure.rs` ran.
- Debug build: absolute figures are not those of a release build. The per-tab
  difference is data (the index's bytes), which a release build holds the same way.
