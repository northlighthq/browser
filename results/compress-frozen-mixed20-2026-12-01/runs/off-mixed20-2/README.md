# off-mixed20-2 (2026-12-01)

One control run without the switch; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 0.92 / 2.48 / 3.23, after 2.14 / 2.32 / 3.02; processes above 20 % of a core before: DisplayLinkMana 75 %.
- Result: governed 871 MiB, `SwapPss` 56 MiB, honest total 895 MiB; 5 live tabs (4 frozen), 15 discarded; 18 processes; idle CPU 1.4 %; 15886 anonymous refaults.
- Governed per role (MiB): renderer:web 517, browser 150, gpu-process 97, utility:network 40, renderer:ui 33, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: not recorded: No target with given id found.
