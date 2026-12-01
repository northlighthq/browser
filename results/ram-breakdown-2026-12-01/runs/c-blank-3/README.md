# c-blank-3 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `blank-1` (one `about:blank` tab); settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 2.09 / 1.16 / 2.46, after 0.61 / 0.92 / 2.16; processes above 20 % of a core before: node-MainThread 29 %.
- Result: governed 196 MiB, `SwapPss` 0 MiB, honest total 196 MiB; 1 live tabs (0 frozen), 0 discarded; 9 processes; idle CPU 0.1 %.
- Governed per role (MiB): browser 86, gpu-process 40, renderer:ui 24, utility:network 17, renderer:web 11, zygote(unsandboxed) 8, zygote 7, utility:storage 4.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
