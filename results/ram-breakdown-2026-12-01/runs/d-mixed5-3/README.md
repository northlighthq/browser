# d-mixed5-3 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `mixed-5`, default memory budget; settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 1.23 / 1.04 / 2.16, after 1.41 / 1.06 / 1.97; processes above 20 % of a core before: none.
- Result: governed 732 MiB, `SwapPss` 0 MiB, honest total 732 MiB; 4 live tabs (3 frozen), 1 discarded; 16 processes; idle CPU 2.0 %.
- Governed per role (MiB): renderer:web 463, browser 118, gpu-process 65, utility:network 28, renderer:ui 25, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
