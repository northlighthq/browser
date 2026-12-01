# off-mixed20-4 (2026-12-01)

One control run without the switch; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 3.02 / 2.94 / 2.88, after 2.57 / 2.81 / 2.85; processes above 20 % of a core before: DisplayLinkMana 134 %.
- Result: governed 900 MiB, `SwapPss` 55 MiB, honest total 923 MiB; 5 live tabs (4 frozen), 15 discarded; 18 processes; idle CPU 3.3 %; 19718 anonymous refaults.
- Governed per role (MiB): renderer:web 544, browser 150, gpu-process 96, utility:network 42, renderer:ui 35, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: discord.com 66 ms, 292 pages; medium.com 44 ms, 549 pages; www.reddit.com 56 ms, 1506 pages.
