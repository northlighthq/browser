# JavaScript plugin host: system calls after the seccomp filter (2026-12-02)

Evidence for the allowlist of the JavaScript host's seccomp filter
(`crates/host/src/sandbox/filter.rs`, `ALLOWED_JS`; `docs/plugins/process-model.md`,
section 4). Nothing here is a timing measurement; the run does not depend on power
state or load.

**Result.** Over the 38 integration tests that start the real `plugin-host-js`
executable (75 host processes), the host made 9 distinct system calls after installing
its filter: `read`, `write`, `futex`, `exit_group`, `brk`, `mmap`, `munmap`, `mremap`
and `getrandom`. All nine are in the WebAssembly host's list (`ALLOWED`,
`results/plugin-host-syscalls-2026-12-02/`), so `ALLOWED_JS` is empty: the JavaScript
host's filter allows exactly what the WebAssembly host's does. No host made a call the
filter refuses: strace reports a call on entry, before seccomp decides, so a refused
call would be in the lists.

| Call | Traces | Calls | Why the JavaScript host makes it |
|---|---|---|---|
| `read`, `write` | 67, 68 | 419, 214 | The protocol socket; `write` also for stderr. |
| `futex` | 44 | 225 | The scheduler's lock and condition variable between the reader and the worker. |
| `brk` | 32 | 562 | glibc's main heap (one arena, `M_ARENA_MAX` 1), which QuickJS allocates from through `js::memory::Limited`. |
| `mmap`, `munmap`, `mremap` | 4, 4, 1 | 6, 6, 9 | Blocks over glibc's mmap threshold: a 1 MiB typed array, a 1 MiB source, deep parser nesting. |
| `getrandom` | 32 | 124 | 8-byte reads, a few per load: the seeds of the hash tables the engine bindings create per runtime and context (hashbrown's default hasher). Inferred from the call sizes and `rquickjs-core`'s sources, not traced to a frame. |
| `exit_group` | 35 | 35 | Exit. |

`clock_gettime` (the deadline, `Date.now()`, `nl.monotonicMs`) is answered by the vDSO
on this machine (clock source `tsc`) and so does not appear; it stays allowed for other
clock sources.

## Method

From the repository root, with the host crate as committed in
`feat(host): run JavaScript plugins in QuickJS-ng` (on top of `4766a48`):

```sh
mkdir -p /tmp/host-traces
HOST_STRACE_DIR=/tmp/host-traces cargo test --no-fail-fast -p host --test host --test js
python3 -I results/plugin-host-syscalls-2026-12-02/calls_after_filter.py \
  /tmp/host-traces/plugin-host-js results/plugin-host-js-syscalls-2026-12-02/calls.json
```

The script is the WebAssembly host's measurement script, unchanged, so the two runs
count the same way: it reads each trace from the host's
`seccomp(SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_TSYNC, ...)` line on, across all
threads, and counts every call that starts after it. With `HOST_STRACE_DIR` set, the
test harness (`crates/host/tests/common/mod.rs`) starts every host under
`strace -f -qq` and writes its trace to `<dir>/<executable>/<test name>-<n>.trace`.

`tests/host.rs` covers the protocol loop of both executables (init, ping, shutdown,
malformed frames, the browser closing the socket, refused command lines);
`tests/js.rs` covers the JavaScript runtime: loads, requests, a response body,
promise jobs, the clocks and `nl.random`, local time, the missing web globals and
`Atomics.wait`, refused `eval`, `Function` and imports, bytecode and hostile sources, the deadline, the memory limit (also inside
promise jobs and when the plugin catches the error), stack overflows, an unload after
an invocation that allocates and frees a few MiB, and exits with a live instance.

`is_non_dumpable_once_ready` fails under strace by design (it checks the dumpable flag
of strace, the process it started); every other test passed. Traces without calls
after the filter (`args`, `not-a-socket`) are hosts that refuse to start before
building their sandbox.

## Environment

- Arch Linux, kernel 7.1.9-arch1-2, glibc 2.44, strace 7.0, rustc 1.99.1, debug build.
- rquickjs 0.15.0 (`default-features = false`, feature `std`) with the QuickJS-ng 0.18.0
  it bundles.
- Clock source `tsc`.

## Files

- `calls.json`: per call, the number of traces that made it and the total count; per
  trace, the host name and its calls after the filter.

## What the numbers do not show

- Calls the tests did not reach. Two were taken out of the host's way before the
  filter rather than allowed:
  - glibc reads the time zone (`/etc/localtime`, with `openat`) the first time a date
    needs local time; the host calls `tzset` before its sandbox (`js::Js::new`).
  - QuickJS's own memory limit is not used; `js::memory::Limited` allocates with
    glibc's `malloc`, so QuickJS's heap is the same single arena as the rest of the
    host's.
- Another libc, architectures other than x86-64, and clock sources other than `tsc`.
