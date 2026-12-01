# b-nogov-mixed20-3 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `mixed-20`, `--memory-budget-mb=100000` (frozen after 30 s, never compressed or discarded); settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 0.65 / 1.46 / 5.42, after 2.23 / 1.97 / 4.86; processes above 20 % of a core before: none.
- Result: governed 1940 MiB, `SwapPss` 0 MiB, honest total 1940 MiB; 20 live tabs (19 frozen), 0 discarded; 37 processes; idle CPU 3.5 %.
- Governed per role (MiB): renderer:web 1565, browser 165, gpu-process 102, utility:network 42, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 2.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
