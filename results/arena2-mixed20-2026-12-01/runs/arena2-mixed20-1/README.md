# arena2-mixed20-1 (2026-12-01)

One run with `GLIBC_TUNABLES=glibc.malloc.arena_max=2`; method, environment and the
comparison with the baseline are in `../../README.md`.

- `mixed-20`, default memory budget, settle 120 s, idle 30 s, one sample; release build
  of the browser code at b515a3c as `target/release/nlmeasure`, private headless
  Weston, AC power, `performance` governor.
- Load average before 1.28 / 2.01 / 2.29, after 1.5 / 1.81 / 2.16; processes above 20 % of a core before: none.
- Result: governed 828 MiB, `SwapPss` 49 MiB, honest total 849 MiB; 5 live tabs (4 frozen), 15 discarded; 17 processes; idle CPU 1.4 %.
- Governed per role (MiB): renderer:web 480, browser 144, gpu-process 97, utility:network 40, renderer:ui 33, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.
