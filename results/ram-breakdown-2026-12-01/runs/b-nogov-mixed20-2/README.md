# b-nogov-mixed20-2 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `mixed-20`, `--memory-budget-mb=100000` (frozen after 30 s, never compressed or discarded); settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 1.16 / 6.13 / 11.38, after 0.79 / 3.79 / 9.48; processes above 20 % of a core before: Isolated Web Co 119 %, firefox 87 %, WebExtensions 29 %.
- Result: governed 1943 MiB, `SwapPss` 0 MiB, honest total 1943 MiB; 20 live tabs (19 frozen), 0 discarded; 37 processes; idle CPU 4.5 %.
- Governed per role (MiB): renderer:web 1564, browser 167, gpu-process 105, utility:network 42, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 7, zygote 2.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
