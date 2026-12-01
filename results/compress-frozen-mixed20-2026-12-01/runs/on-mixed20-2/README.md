# on-mixed20-2 (2026-12-01)

One run with `--compress-frozen-tabs`; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 2.2 / 2.31 / 3, after 0.98 / 1.83 / 2.69; processes above 20 % of a core before: DisplayLinkMana 72 %.
- Result: governed 846 MiB, `SwapPss` 94 MiB, honest total 887 MiB; 6 live tabs (5 frozen), 14 discarded; 19 processes; idle CPU 1.5 %; 113953 anonymous refaults.
- Governed per role (MiB): renderer:web 491, browser 151, gpu-process 98, utility:network 41, renderer:ui 34, utility:audio 16, utility:storage 6, zygote(unsandboxed) 6, zygote 3.
- Switch probe: www.bbc.com 42 ms, 3476 pages; www.figma.com 59 ms, 10155 pages; discord.com skipped.
