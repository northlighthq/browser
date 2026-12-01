# arena2-mixed20-2 (2026-12-01)

One run with `GLIBC_TUNABLES=glibc.malloc.arena_max=2`; method, environment and the
comparison with the baseline are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample; release build
  of the browser code at b515a3c as `target/release/nlmeasure`, private headless
  Weston, AC power, `performance` governor.
- Load average before 1.83 / 1.86 / 2.17, after 2.31 / 2 / 2.16; processes above 20 % of a core before: none.
- Result: governed 879 MiB, `SwapPss` 31 MiB, honest total 892 MiB; 5 live tabs (4 frozen), 15 discarded; 17 processes; idle CPU 1.2 %.
- Governed per role (MiB): renderer:web 527, browser 149, gpu-process 96, utility:network 40, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
