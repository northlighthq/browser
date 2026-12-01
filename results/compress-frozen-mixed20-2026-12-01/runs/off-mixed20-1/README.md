# off-mixed20-1 (2026-12-01)

One control run without the switch; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 3.36 / 5.36 / 4.07, after 2.7 / 4.04 / 3.8; processes above 20 % of a core before: DisplayLinkMana 135 %.
- Result: governed 858 MiB, `SwapPss` 37 MiB, honest total 874 MiB; 5 live tabs (4 frozen), 15 discarded; 18 processes; idle CPU 2.4 %; 20291 anonymous refaults.
- Governed per role (MiB): renderer:web 504, browser 149, gpu-process 98, utility:network 40, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: not recorded: No target with given id found.
