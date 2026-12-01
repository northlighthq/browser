# off-mixed20-5 (2026-12-01)

One control run without the switch; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 3.41 / 3.13 / 2.98, after 3.19 / 3.43 / 3.17; processes above 20 % of a core before: DisplayLinkMana 98 %, firefox 73 %, Isolated Web Co 34 %.
- Result: governed 875 MiB, `SwapPss` 77 MiB, honest total 907 MiB; 5 live tabs (4 frozen), 15 discarded; 17 processes; idle CPU 1.6 %; 5204 anonymous refaults.
- Governed per role (MiB): renderer:web 521, browser 149, gpu-process 95, utility:network 42, renderer:ui 35, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: www.figma.com 42 ms, 5456 pages; discord.com skipped; medium.com 52 ms, 2606 pages.
