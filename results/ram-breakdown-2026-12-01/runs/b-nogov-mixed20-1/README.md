# b-nogov-mixed20-1 (2026-12-01): invalid, overlapped a compile

Second run of the interrupted series described in `../a-gov-mixed20-1/README.md`, with
the same binary, display, environment and power conditions (on battery, `powersave`,
`low-power`), and `--memory-budget-mb=100000`, so the governor freezes background tabs
after 30 s but neither compresses nor discards:

```sh
node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --label b-nogov-mixed20-1 \
  --settle 120 --idle 30 --binary target/release/nlmeasure -- --memory-budget-mb=100000
```

**Do not use this run.** Load average was 3.36 / 4.66 / 4.65 before and 35.48 / 19.19 /
10.20 after: another session started a large compile during the settle or idle window.
The kernel then swapped processes the governor never compresses (`SwapPss` of the
browser 68 MiB, GPU 54 MiB, network 15 MiB, audio 15 MiB), so governed figures per
process are too low and swap too high. It is kept for the record and must be replaced
by a run on a quiet machine.

Figures as recorded: governed 1509 MiB, `SwapPss` 442 MiB, honest total 1661 MiB, 20
live tabs (19 frozen), 37 processes, idle CPU 9.1 %.

`finalState.downloadDir` held the local download directory, which contains the user name;
it was replaced with `<redacted: local path>` before the run was committed. Nothing else
was changed.

**Replaced** by `../b-nogov-mixed20-2` to `-4` (on AC, quiet machine); the summary in
`../../README.md` does not use this run.
