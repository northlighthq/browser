# a-gov-mixed20-2 (2026-12-01)

One run of the memory breakdown series; method, environment, statistics and the
summary across runs are in `../../README.md`.

- Set: `mixed-20`, default memory budget (1 GiB); settle 120 s, idle 30 s, one sample.
- Release build of the browser code at b515a3c, run as `target/release/nlmeasure` on a
  private headless Weston, on AC with the `performance` governor.
- Load average before 3.34 / 11.21 / 14.01, after 1.51 / 6.71 / 11.73; processes above 20 % of a core before: none.
- Result: governed 897 MiB, `SwapPss` 67 MiB, honest total 925 MiB; 5 live tabs (4 frozen), 15 discarded; 18 processes; idle CPU 1.1 %.
- Governed per role (MiB): renderer:web 540, browser 149, gpu-process 100, utility:network 40, renderer:ui 35, utility:audio 16, zygote(unsandboxed) 8, utility:storage 6, zygote 3.

`finalState.settings.downloadDir` held the local download directory, which contains the
user name; it was replaced with `<redacted: local path>` before the run was committed.
Nothing else was changed.
