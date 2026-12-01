# on-mixed20-1 (2026-12-01)

One run with `--compress-frozen-tabs`; method, environment and the comparison
are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample, switch probe
  of three tabs; release build of the browser code at d918e5d as
  `target/release/nlmeasure`, private headless Weston, AC power, `performance`
  governor.
- Load average before 2.21 / 3.79 / 3.72, after 1.13 / 2.71 / 3.32; processes above 20 % of a core before: DisplayLinkMana 77 %.
- Result: governed 834 MiB, `SwapPss` 177 MiB, honest total 910 MiB; 6 live tabs (5 frozen), 14 discarded; 19 processes; idle CPU 1.9 %; 110771 anonymous refaults.
- Governed per role (MiB): renderer:web 479, browser 150, gpu-process 97, utility:network 40, renderer:ui 35, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
- Switch probe: not recorded: No target with given id found.
