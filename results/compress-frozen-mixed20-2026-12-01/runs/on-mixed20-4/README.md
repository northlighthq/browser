# on-mixed20-4 (2026-12-01)

One run with `--compress-frozen-tabs`; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 3.45 / 2.98 / 2.9, after 3.26 / 3.06 / 2.95; processes above 20 % of a core before: DisplayLinkMana 133 %.
- Result: governed 851 MiB, `SwapPss` 90 MiB, honest total 891 MiB; 6 live tabs (5 frozen), 14 discarded; 19 processes; idle CPU 1.5 %; 116211 anonymous refaults.
- Governed per role (MiB): renderer:web 494, browser 151, gpu-process 99, utility:network 41, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: www.bbc.com 19 ms, 3050 pages; www.figma.com 55 ms, 9665 pages; discord.com 58 ms, 6558 pages.
