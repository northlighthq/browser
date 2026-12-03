# Plugin host sandbox: system calls, seccomp, namespaces, Landlock (2026-12-02)

Evidence for the plugin host's sandbox (`docs/plugins/process-model.md`, section 3) from
the spike in `spikes/plugin-runtime/` at commit `30bdada`. Nothing here is a timing
measurement; the run does not depend on power state or load.

**Result.** Every runtime option runs a full plugin life cycle under a seccomp filter
that kills the process on any other call, inside user, network, IPC and mount
namespaces with an empty read-only root and a Landlock ruleset that grants nothing.
Once started, the wasmi and native QuickJS hosts need 8 distinct system calls in this
exercise and the wasmtime hosts 12 (14 with the JIT's trap signal path). Only wasmtime
with Cranelift compiling after the sandbox is in place needs `PROT_EXEC`. No option starts
a thread after the sandbox point, so `clone` and `clone3` can be refused outright.

## Method

`node spikes/plugin-runtime/syscalls.mjs --name plugin-runtime-sandbox` (with `TMPDIR`
outside the repository), binaries built by `spikes/plugin-runtime/build.sh`:

1. For each option and guest, `strace -f -qq` of `rtbench exercise`. The exercise does
   the following:
   - marks the sandbox point with `prctl(PR_SET_NAME, "sandbox-point")`;
   - compiles the module, loads it five times, delivers 200 messages (clicks for the
     widgets, event batches for `logic`, replies with an attachment for `agent`), checks
     every message the guest sends with `ipc::request::GuestCall::validate` and
     `plugins::components` validation, then unloads;
   - then takes the failure paths: memory growth within and past the limit, an
     out-of-bounds load, fuel exhaustion (Rust widget), an endless JavaScript loop and
     a JavaScript heap blow-up (`js` guests).

   `traces` counts the calls made after the marker, and the threads seen after it.
2. The same exercise with `--sandbox kill`: the host enters the sandbox at the marker in
   the order below and installs the filter from `host/src/sandbox.rs` with
   `SECCOMP_RET_KILL_PROCESS`. `filtered` holds each run's exit status and the outcome
   of every path.
3. `rtbench probe` inside a delegated systemd user scope (`Delegate=yes`): ordering and
   availability checks, and `clone3(CLONE_INTO_CGROUP)` into a leaf cgroup of that
   scope.

`wasmtime-aot` compiles both modules before the marker, the way a host would load an
engine module compiled when the browser is built. Its strace therefore shows the
`PROT_EXEC` calls of that compilation after the marker. The filtered run, which installs
the filter after the compilation, shows that nothing after it needs `PROT_EXEC`.

Machine: Arch Linux, kernel `7.1.9-arch1-2`, LSMs
`capability,landlock,lockdown,yama,apparmor,bpf`, Yama `ptrace_scope` 1, strace 7.0,
`kernel.unprivileged_userns_clone` 1, `user.max_user_namespaces` 124283, no AppArmor
restriction on unprivileged user namespaces. Runtimes:
- wasmi 2.0.5;
- wasmtime 51.0.0 (Cranelift, and Pulley as `pulley64`);
- rquickjs 0.15.0, which bundles QuickJS-ng; the `js` guest is QuickJS-ng built for
  `wasm32-unknown-unknown` and `native` is the same engine linked into the host.

## System calls after the sandbox point

| Option / guest | Calls (count) | `PROT_EXEC` | Threads |
|---|---|---|---|
| wasmi / widget | brk 14, mmap 8, munmap 7, mremap 5, rt_sigprocmask 2, getrandom 1, write 1, exit_group 1 | 0 | 1 |
| wasmi / js | brk 45, mmap 11, munmap 10, mremap 8, rt_sigprocmask 2, getrandom 1, write 1, exit_group 1 | 0 | 1 |
| wasmi / logic | brk 7, mmap 6, munmap 6, mremap 5, write 1, exit_group 1 | 0 | 1 |
| wasmi / agent | brk 5, mmap 6, munmap 7, mremap 5, write 1, exit_group 1 | 0 | 1 |
| wasmi lazy / widget | as wasmi / widget (brk 13) | 0 | 1 |
| wasmtime / widget | brk 32, mmap 26, mprotect 21, munmap 21, sigaltstack 3, mremap 2, write 2, memfd_create 1, fcntl 1, close 1, rt_sigreturn 1, exit_group 1 | 2 | 1 |
| wasmtime / js | as above with brk 94, mmap 35, mprotect 1055, munmap 29, mremap 5 | 2 | 1 |
| wasmtime-aot | as wasmtime (compilation before the filter, see Method) | 2 | 1 |
| pulley / widget, js | as wasmtime without rt_sigreturn | 0 | 1 |
| native QuickJS / js | brk 774, getrandom 15, rt_sigprocmask 2, mmap 2, futex 1, write 1, exit_group 1 | 0 | 1 |

`rt_sigreturn` in the wasmtime runs is the out-of-bounds trap: wasmtime turns the
SIGSEGV of a guard page into a trap. The many `mprotect` calls of `wasmtime/js` are
linear-memory growth, which makes pages of the reservation accessible. QuickJS-ng natively grows its heap
through `brk` in small steps.

## The filter

The filter is classic BPF with no library:
- it checks the architecture and refuses x32 calls;
- `clone3` returns `ENOSYS`, and `clone` is allowed only with `CLONE_THREAD`; no option
  needed either after the sandbox point, so both can be refused once the host is
  single-threaded at entry;
- `mmap`, `mprotect` and `pkey_mprotect` are refused when they ask for `PROT_EXEC`,
  except for `wasmtime` (Cranelift JIT);
- it allows the list below and kills the process on any other call.

The program is 57 instructions for wasmi and native QuickJS and 65 for the wasmtime
options.

| Call | Who | Why |
|---|---|---|
| read, write | all | socket input and output, log lines |
| mmap, munmap, mremap, mprotect | all | allocator and runtime memory (`PROT_EXEC` checked) |
| brk | all | glibc main heap |
| madvise | all | trimming freed memory (not seen in this exercise; the browser's hosts trim) |
| futex | all | locks (native QuickJS) |
| getrandom | all | `nl_random`, hash seeds |
| rt_sigprocmask | all | glibc around internal operations |
| rt_sigreturn | all | return from a signal handler (wasmtime traps) |
| exit_group, exit | all | exit |
| clock_gettime | all | vDSO fallback (not seen in this exercise) |
| sigaltstack | wasmtime, Pulley | trap handling on an alternate stack per call into WebAssembly |
| memfd_create, fcntl, close | wasmtime, Pulley | a module's copy-on-write memory image: created, sealed (`F_ADD_SEALS`), closed |
| pread64 | benchmark only | re-reading `/proc/self/smaps_rollup` opened before the sandbox |

All 12 filtered runs exit 0 with every path taken (`filtered`):
- wasmi reports `growth operation limited`, `out of bounds memory access` and
  `all fuel consumed by WebAssembly`;
- wasmtime and Pulley report the same traps with a wasm backtrace;
- native QuickJS raises a QuickJS exception for the endless loop (interrupt handler)
  and for the heap limit.

In the wasm builds QuickJS's own heap limit did not stop the heap blow-up before the
linear-memory limit trapped (`JavaScript heap limit` reports `growth operation limited`).
The memory limit of the instance is what bounds it there.

The file-size limit: wasmtime and Pulley write the module's memory image into a memfd.
`RLIMIT_FSIZE` 0 killed them with SIGXFSZ, so the spike sets 64 MiB for them and 0 for
the others.

## Probe and ordering

| Check | Result |
|---|---|
| user, net, IPC and mount namespaces, empty read-only root (`pivot_root` onto a tmpfs) | ok |
| Landlock | ABI 9; a ruleset granting nothing: reading `/etc/hostname` fails with `EACCES` |
| Landlock without `PR_SET_NO_NEW_PRIVS` | `EPERM` |
| seccomp filter without `PR_SET_NO_NEW_PRIVS` | `EACCES` |
| `unshare(CLONE_NEWUSER)` after a second thread exists | `EINVAL` |
| writing `setgroups`/`uid_map` after `PR_SET_DUMPABLE` 0 | `EACCES` |
| `clone3(CLONE_INTO_CGROUP)` into a leaf of a delegated user scope | ok: the child starts in `leaf-b` |

Orderings that work, from these results:
1. `PR_SET_NO_NEW_PRIVS` first: Landlock and seccomp both refuse to install without it.
2. Create the namespaces while the process is still single-threaded and before it
   becomes non-dumpable: `unshare(CLONE_NEWUSER)` fails once a thread exists. The
   process cannot write its own ID maps after `PR_SET_DUMPABLE` 0.
3. Then `PR_SET_DUMPABLE` 0, Landlock, rlimits, and the seccomp filter last.

Close inherited descriptors (`close_range`) before entering the sandbox, keeping only
the ones the host needs. The spike's order:
1. no-new-privs;
2. `close_range`;
3. namespaces;
4. non-dumpable;
5. Landlock;
6. rlimits (`RLIMIT_CORE` 0, `RLIMIT_NOFILE` 16, `RLIMIT_FSIZE`);
7. seccomp with `SECCOMP_FILTER_FLAG_TSYNC`.

It takes 1.4-1.9 ms in total (`filtered.*.sandbox.setup_ms`, one sample each; a
diagnostic, not a measurement).

## Not covered

- A real Unix socket to the browser. The host here reads nothing after the sandbox
  point, so `read`, `recvmsg` and `sendmsg` were not exercised: the production host's
  framing over `SOCK_SEQPACKET` may need `recvmsg`/`sendmsg` instead of `read`/`write`.
- aarch64 and other architectures: the filter refuses them.
- A host compiled against musl, or allocator settings other than glibc's defaults.
