# on-mixed20-3 (2026-12-01)

One run with `--compress-frozen-tabs`; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 3.94 / 2.84 / 2.83, after 2.46 / 2.73 / 2.8; processes above 20 % of a core before: DisplayLinkMana 157 %, rustc 99 %, Isolated Web Co 22 %.
- Result: governed 849 MiB, `SwapPss` 138 MiB, honest total 909 MiB; 6 live tabs (5 frozen), 14 discarded; 19 processes; idle CPU 2.1 %; 107171 anonymous refaults.
- Governed per role (MiB): renderer:web 494, browser 151, gpu-process 97, utility:network 40, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: www.figma.com 56 ms, 2755 pages; discord.com skipped; medium.com 43 ms, 1768 pages.
