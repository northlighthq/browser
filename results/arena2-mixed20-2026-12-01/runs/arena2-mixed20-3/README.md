# arena2-mixed20-3 (2026-12-01)

One run with `GLIBC_TUNABLES=glibc.malloc.arena_max=2`; method, environment and the
comparison with the baseline are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample; release build
  of the browser code at b515a3c as `target/release/nlmeasure`, private headless
  Weston, AC power, `performance` governor.
- Load average before 2.98 / 2.18 / 2.22, after 2.65 / 2.57 / 2.38; processes above 20 % of a core before: DisplayLinkMana 136 %.
- Result: governed 912 MiB, `SwapPss` 52 MiB, honest total 934 MiB; 5 live tabs (4 frozen), 15 discarded; 18 processes; idle CPU 2.2 %.
- Governed per role (MiB): renderer:web 561, browser 149, gpu-process 95, utility:network 40, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
