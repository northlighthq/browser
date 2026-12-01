# a-gov-mixed20-1 (2026-12-01)

First run of an interrupted series meant to break down memory per process role (three
runs each of mixed-20 with the default governor, mixed-20 without discarding, one blank
tab and mixed-5). The series stopped after two runs: the machine was on battery (19 %
and falling) and another session compiled continuously from 15:16 local time, so the
machine never became quiet again. One run is a sample, not a result: no medians,
percentiles or confidence intervals can be computed.

Command, run on a private headless Weston 15.0.1 (`--backend=headless --renderer=gl`,
1920x1080 at 60 Hz, GL renderer AMD Radeon 860M through Mesa 26.2.1,
`__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json`), not on
the desktop session the `tp-*` and `v9-*` runs used:

```sh
node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --label a-gov-mixed20-1 \
  --settle 120 --idle 30 --binary target/release/nlmeasure
```

- Binary: release build of b515a3c (CEF 158.0.6, Chromium 158.0.8127.89), copied to
  `target/release/nlmeasure`. A service on this machine moves every process whose
  executable name contains "browser" into a cgroup of its own with nice 7, which takes
  the browser out of its own systemd scope; under the other name the browser kept its
  scope and per-renderer cgroups. `environment.commit` (d47c351) is the harness
  commit; no browser code changed after b515a3c.
- Default memory budget (1 GiB; the governor acts at 95 %), one sample after a 30 s
  idle window.
- Environment: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350, 30 GiB RAM, zram
  swap 15.2 GiB (zstd, 2.2 GiB used at the start of the series), zswap off, MGLRU on
  (0x0007). **On battery** (about 78 % at 15:15), CPU governor `powersave`, energy
  preference `power`, platform profile `low-power`. Memory figures are not expected to
  depend on CPU speed; idle CPU does.
- Load average before 3.54 / 6.00 / 4.96 (a build had just ended), after 3.14 / 4.73 /
  4.67; busy before: a background indexer at 100 % of one core (nice 19). No cargo,
  rustc, other browser or benchmark process ran.

Result: governed 869 MiB, `SwapPss` 43 MiB, honest total 884 MiB, 5 live tabs (4
frozen), 15 discarded, 18 processes, idle CPU 2.8 %. Governed per role (MiB): web
renderers 519 (9 processes, 4 of which host only subframes of other sites' pages), browser
153, GPU 90, network 41, UI renderer 33, audio 16, unsandboxed zygote 8, storage 6,
zygote 3.

`finalState.downloadDir` held the local download directory, which contains the user name;
it was replaced with `<redacted: local path>` before the run was committed. Nothing else
was changed.

**Superseded.** This run was made on battery with the `powersave` governor and the
`low-power` platform profile; the series was redone on AC with `performance`
(`../a-gov-mixed20-2` to `-4`), and the summary in `../../README.md` uses only those.
The data of this run is unchanged.
