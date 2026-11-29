# jsflags runs: V8 flags available in CEF 158

Runs made on 2026-11-29 with the build of the `alloc-hook` runs (commit `c5d252f` plus
the `__libc_free` trimming hook). The run directories were renamed from `v8-*` before
publishing, so the `label` inside each `run.json` still reads `v8-<variant>-<n>-mixed5`.

## Which flags exist

V8 158 inside `libcef.so` was checked two ways: flag names in the binary's strings
(V8 keeps them with underscores, plus `FLAGDEFAULT_<name>` symbols) and launches with
`--js-flags=...`, watching stderr. V8 stops parsing at the first flag it does not know
(`Error: unrecognized flag ...`, then `The remaining arguments were ignored: ...`), so
one bad flag silently drops every flag after it.

- Accepted: `--memory-saver-mode` ("keep memory footprint low at the expense of extra
  cpu cycles"), `--bytecode-old-time`, `--heap-growing-percent`,
  `--memory-reducer-gc-count`, `--gc-memory-reducer-start-delay-ms`,
  `--lazy-new-space-shrinking`.
- Rejected by this V8: `--bytecode-old-age` and `--flush-code-based-on-time`. Chromium's
  own `V8FlushBytecode` feature (parameter `V8FlushBytecodeOldAge`) and
  `V8FlushCodeBasedOnTime` feature still emit these two flags (`--bytecode-old-age=%i`
  and `--flush-code-based-on-time` are in the binary), so enabling those features or
  parameters would make V8 ignore every flag that follows them.

## Runs

`--memory-saver-mode` against the same build without it, interleaved, two runs each:
`memory.mjs --tabset tools/bench/tabsets/mixed-5.txt --binary <hook build> --
--memory-budget-mb=100000 [--js-flags=--memory-saver-mode]`, default settle and idle
windows. A copy of the harness that also saved the browser's full stderr was used; no
`unrecognized flag` line appeared in any run.

| Run | Governed (MiB) | Renderers | Browser | GPU | Network | Idle CPU |
|---|---|---|---|---|---|---|
| `jsflags-plain-1` | 795 | 559 | 107 | 69 | 28 | 4.4 % |
| `jsflags-plain-2` | 800 | 562 | 107 | 70 | 29 | 4.5 % |
| `jsflags-saver-1` | 761 | 525 | 107 | 69 | 29 | 4.5 % |
| `jsflags-saver-2` | 782 | 545 | 107 | 69 | 29 | 4.7 % |

All runs kept 5 live tabs and 17 processes. `--memory-saver-mode` lowered renderer
memory by 14-37 MiB (2-4 % of the total) with five tabs; idle CPU did not change
measurably. Its CPU cost while pages run (more frequent garbage collection) was not
measured, so the flag is not enabled; a Speedometer comparison on a quiet machine is
needed first.

## Environment

As in `alloc-hook-1-mixed20-2026-11-29/README.md`: Arch Linux, kernel 7.1.9-arch1-2,
AMD Ryzen AI 7 350, 30 GiB RAM, zram swap (zstd) nearly full before the runs, zswap
off, MGLRU on, governor `performance`, AC power, CEF 158.0.6. CPU quota of 1.5 CPUs on
a shared machine; CPU figures are indicative only. One run per row.
