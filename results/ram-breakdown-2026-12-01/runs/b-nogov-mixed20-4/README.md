# b-nogov-mixed20-4 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `mixed-20`, `--memory-budget-mb=100000` (frozen after 30 s, never compressed or discarded); settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 0.53 / 0.86 / 2.76, after 1.11 / 0.93 / 2.43; processes above 20 % of a core before: none.
- Result: governed 1966 MiB, `SwapPss` 0 MiB, honest total 1966 MiB; 20 live tabs (19 frozen), 0 discarded; 37 processes; idle CPU 5.6 %.
- Governed per role (MiB): renderer:web 1589, browser 167, gpu-process 103, utility:network 41, renderer:ui 35, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 2.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
