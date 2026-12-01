# d-mixed5-2 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `mixed-5`, default memory budget; settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 0.27 / 1.08 / 3.88, after 0.22 / 0.77 / 3.31; processes above 20 % of a core before: vesktop 38 %.
- Result: governed 666 MiB, `SwapPss` 0 MiB, honest total 666 MiB; 3 live tabs (2 frozen), 2 discarded; 15 processes; idle CPU 2.0 %.
- Governed per role (MiB): renderer:web 398, browser 117, gpu-process 64, utility:network 28, renderer:ui 25, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 4.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
