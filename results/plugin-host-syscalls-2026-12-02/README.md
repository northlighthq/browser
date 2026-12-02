# Plugin host: system calls after the seccomp filter (2026-12-02)

Evidence for the allowlist of the plugin host's seccomp filter
(`crates/host/src/sandbox/filter.rs`, `ALLOWED`; `docs/plugins/process-model.md`,
section 3). Nothing here is a timing measurement; the run does not depend on power
state or load.

**Result.** Over the 26 integration tests of the real `plugin-host` executable (69 host
processes), the host made 9 distinct system calls after installing its filter: `read`,
`write`, `futex`, `exit_group`, `brk`, `mmap`, `munmap`, `mremap` and `getrandom`. The
filter allows these and one more, `clock_gettime`, which the vDSO answers on this
machine (clock source `tsc`) but which other clock sources send to the kernel. No host
made a call the filter refuses: strace reports a call on entry, before seccomp decides,
so a refused call would be in the lists, and every call there is allowed. (The
script's `killed` field looks for `SIGSYS` lines, which `-qq` may suppress; it is not
the evidence.)

## Method

From the repository root, with the host crate as committed in
`feat(host): run plugins in wasmi with the scheduler and the plugin ABI` (on top of
`f110e44`):

```sh
mkdir -p /tmp/host-traces
HOST_STRACE_DIR=/tmp/host-traces cargo test --no-fail-fast -p host --test host --test runtime
python3 -I results/plugin-host-syscalls-2026-12-02/calls_after_filter.py /tmp/host-traces \
  results/plugin-host-syscalls-2026-12-02/calls.json
```

With `HOST_STRACE_DIR` set, the test harness (`crates/host/tests/common/mod.rs`) starts
every host under `strace -f -qq -o <dir>/<host>-<test pid>-<n>.trace`. The script reads
each trace from the host's `seccomp(SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_TSYNC,
...)` line on, across all threads, and counts every call that starts after it.

`tests/host.rs` covers the protocol loop (init, ping, shutdown, malformed frames, the
browser closing the socket, refused command lines); `tests/runtime.rs` covers the
runtime (loads, requests, replies with a 4 MiB body, a 256 KiB data segment, traps,
fuel, memory growth, 32 outstanding calls, busy inboxes, two workers at once,
`nl_random` and the clocks, unloads).

`is_non_dumpable_once_ready` fails under strace by design: it checks the dumpable flag
of the process it started, which is then strace, not the host. Every other test passed.
Hosts that start no trace lines after the filter (`args`, `not-a-socket`) are the tests
in which the host refuses to start before building its sandbox.

## Environment

- Arch Linux, kernel 7.1.9-arch1-2, glibc 2.44, strace 7.0, rustc 1.99.1, debug build.
- wasmi 2.0.5 (`default-features = false`, features `stable`, `std`, `validate`,
  `auto-dispatch`), lazy translation.
- Clock source `tsc` (`/sys/devices/system/clocksource/clocksource0/current_clocksource`).

## Files

- `calls.json`: per call, the number of traces that made it and the total count; per
  trace, the host name and its calls after the filter.
- `calls_after_filter.py`: the script above.

## What the numbers do not show

- Calls the tests did not reach. Changes made while measuring, so that the host needs
  fewer calls:
  - glibc's `getrandom` (2.41 and later) sets up per-thread vDSO state with
    `rt_sigprocmask` first; `nl_random` makes the system call directly.
  - A worker's first hash map draws its seeds through that `getrandom`: workers create
    one before the filter.
  - glibc gives each thread an arena of its own; creating one asks `sched_getaffinity`,
    and shrinking one reads `/proc/sys/vm/overcommit_memory` with `openat`, which the
    filter answers by killing the process (`tests/sandbox.rs`,
    `a_worker_can_free_memory_under_the_filter`, failed with `SIGSYS` before the
    change). The host limits malloc to one arena (`mallopt(M_ARENA_MAX, 1)`), so every
    thread uses the main heap, which grows and shrinks with `brk`; with it, `mprotect`
    and `madvise` disappeared from the traces and are refused.
- Another libc. Only glibc 2.44 was measured; musl or an older glibc may use other calls
  for the same work.
- Architectures other than x86-64, which have no filter yet: the host refuses to run
  there.
