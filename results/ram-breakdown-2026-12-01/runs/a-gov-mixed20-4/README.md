# a-gov-mixed20-4 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `mixed-20`, default memory budget (1 GiB); settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 0.13 / 0.7 / 3.21, after 0.67 / 0.92 / 2.84; processes above 20 % of a core before: none.
- Result: governed 852 MiB, `SwapPss` 37 MiB, honest total 868 MiB; 5 live tabs (4 frozen), 15 discarded; 17 processes; idle CPU 3.4 %.
- Governed per role (MiB): renderer:web 496, browser 149, gpu-process 100, utility:network 40, renderer:ui 34, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
