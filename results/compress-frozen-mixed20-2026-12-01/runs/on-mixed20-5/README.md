# on-mixed20-5 (2026-12-01)

One run with `--compress-frozen-tabs`; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 2.85 / 3.36 / 3.21, after 2.6 / 3.11 / 3.15; processes above 20 % of a core before: DisplayLinkMana 149 %, vesktop 23 %.
- Result: governed 841 MiB, `SwapPss` 166 MiB, honest total 912 MiB; 6 live tabs (5 frozen), 14 discarded; 19 processes; idle CPU 2.3 %; 79582 anonymous refaults.
- Governed per role (MiB): renderer:web 492, browser 151, gpu-process 91, utility:network 41, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: www.bbc.com 51 ms, 605 pages; www.figma.com skipped; discord.com 69 ms, 1401 pages.
