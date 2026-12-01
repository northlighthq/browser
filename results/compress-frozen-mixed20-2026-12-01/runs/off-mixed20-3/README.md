# off-mixed20-3 (2026-12-01)

One control run without the switch; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 1.08 / 1.77 / 2.64, after 3.31 / 2.32 / 2.68; processes above 20 % of a core before: DisplayLinkMana 85 %.
- Result: governed 916 MiB, `SwapPss` 56 MiB, honest total 940 MiB; 5 live tabs (4 frozen), 15 discarded; 18 processes; idle CPU 1.4 %; 18586 anonymous refaults.
- Governed per role (MiB): renderer:web 564, browser 149, gpu-process 97, utility:network 41, renderer:ui 34, utility:audio 16, utility:storage 6, zygote(unsandboxed) 6, zygote 3.
- Switch probe: discord.com 43 ms, 915 pages; medium.com 43 ms, 1931 pages; www.reddit.com 87 ms, 7242 pages.
