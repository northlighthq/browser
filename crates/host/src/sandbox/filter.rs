//! The plugin host's seccomp filter: a hand-written classic BPF program.
//!
//! Written by hand rather than with a filter compiler: the program is short (an
//! architecture check, two argument checks and one rule per allowed call), every rule is
//! visible here, and `seccompiler`, the maintained-looking compiler, had no release in
//! the twelve months the dependency policy asks for. The unit tests run the program in a
//! small interpreter over every system call number, so the list and the program cannot
//! drift apart; `tests/sandbox.rs` checks the kernel agrees.
//!
//! What the filter does, in order:
//! - a system call of any architecture other than x86-64 kills the process (a 64-bit
//!   process can still enter the kernel through the i386 `int 0x80` gate);
//! - an x32 system call (number with bit 30 set) kills the process;
//! - `clone3` fails with `ENOSYS`: it takes its flags through a pointer that seccomp
//!   cannot read, and glibc falls back to `clone` on `ENOSYS`, which is refused;
//! - `mmap` is allowed only without `PROT_EXEC`: the runtime is an interpreter and
//!   never needs executable memory;
//! - the calls in [`ALLOWED`] are allowed;
//! - everything else (`clone`, `mprotect`, `pkey_mprotect`, `open`, `socket`,
//!   `execve`, ...) kills the process (`SECCOMP_RET_KILL_PROCESS`).

/// One classic BPF instruction (`struct sock_filter`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// The system calls the host may make once the filter is installed, and why. Measured
/// with `strace -f` over every integration test of the host
/// (`results/plugin-host-syscalls-2026-12-02/`); the one entry no test reached,
/// `clock_gettime`, depends on the machine's clock source and says so.
///
/// Not allowed, although a process usually needs them: `exit` (worker threads never
/// end, and a thread that ends by panicking takes the host with it, which the browser
/// sees as a crash), `rt_sigprocmask` and `sigaltstack` (thread exit and `abort`),
/// `rt_sigreturn` (the host installs no signal handler that returns), `mprotect` and
/// `madvise` (glibc needs them only for the per-thread arenas the host does without),
/// `close` and `fcntl` (the socket is never closed), and `recvmsg`/`sendmsg` (frames
/// carry their attachments in-band; no descriptor is ever passed).
pub const ALLOWED: &[(i64, &str)] = &[
    (
        libc::SYS_read,
        "the socket to the browser (fd 3): every frame arrives through it",
    ),
    (
        libc::SYS_write,
        "frames to the browser on the socket, and error lines on stderr (fd 2)",
    ),
    (
        libc::SYS_mmap,
        "glibc malloc for large blocks (linear memories, module bytes, response bodies); \
         PROT_EXEC refused",
    ),
    (
        libc::SYS_munmap,
        "freeing those large blocks when an instance, module or body is dropped",
    ),
    (
        libc::SYS_mremap,
        "glibc realloc of a large block: growing vectors and linear memories",
    ),
    (
        libc::SYS_brk,
        "glibc's one heap, shared by every thread (`sandbox::one_arena`), grows and \
         shrinks",
    ),
    (
        libc::SYS_futex,
        "locks and condition variables between the socket thread and the workers",
    ),
    (libc::SYS_getrandom, "nl_random"),
    (
        libc::SYS_clock_gettime,
        "not reached by the tests: Instant and SystemTime when the vDSO falls back to \
         the system call (clock sources it cannot read, as on some virtual machines)",
    ),
    (libc::SYS_exit_group, "the host exits"),
];

/// What the JavaScript host needs beyond [`ALLOWED`], and why. Measured like
/// [`ALLOWED`], with `strace -f` over every integration test of `plugin-host-js`
/// (`results/plugin-host-js-syscalls-2026-12-02/`): it made no call outside
/// [`ALLOWED`], so the list is empty. An entry needs a trace that shows the call.
pub const ALLOWED_JS: &[(i64, &str)] = &[];

/// The calls the filter of `profile` allows.
pub fn allowed(profile: super::Profile) -> Vec<(i64, &'static str)> {
    let mut calls = ALLOWED.to_vec();
    if profile == super::Profile::JavaScript {
        calls.extend_from_slice(ALLOWED_JS);
    }
    calls
}

/// `struct seccomp_data` offsets.
const OFFSET_NR: u32 = 0;
const OFFSET_ARCH: u32 = 4;
/// Low 32 bits of argument `i` (little-endian).
const fn offset_arg(i: u32) -> u32 {
    16 + 8 * i
}

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JGE_K: u16 = 0x35;
const BPF_JMP_JSET_K: u16 = 0x45;
const BPF_RET_K: u16 = 0x06;

/// `AUDIT_ARCH_X86_64`: `EM_X86_64 | __AUDIT_ARCH_64BIT | __AUDIT_ARCH_LE`.
pub const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
/// `__X32_SYSCALL_BIT`.
pub const X32_SYSCALL_BIT: u32 = 0x4000_0000;

pub const RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const RET_ERRNO: u32 = 0x0005_0000;
pub const RET_ALLOW: u32 = 0x7fff_0000;

/// Calls whose third argument (`prot`) is checked for `PROT_EXEC`. Each must also be in
/// [`ALLOWED`]: the check allows the call when the bit is clear.
const PROT_CHECKED: [i64; 1] = [libc::SYS_mmap];

fn ins(code: u16, jt: u8, jf: u8, k: u32) -> Instruction {
    Instruction { code, jt, jf, k }
}

/// The filter program for [`ALLOWED`], the WebAssembly host's calls.
pub fn program() -> Vec<Instruction> {
    program_for(ALLOWED)
}

/// The filter program that allows `allowed`. Each call listed in `PROT_CHECKED` is
/// allowed only without `PROT_EXEC`, whether or not `allowed` lists it.
pub fn program_for(allowed: &[(i64, &str)]) -> Vec<Instruction> {
    let mut p = vec![
        ins(BPF_LD_W_ABS, 0, 0, OFFSET_ARCH),
        ins(BPF_JMP_JEQ_K, 1, 0, AUDIT_ARCH_X86_64),
        ins(BPF_RET_K, 0, 0, RET_KILL_PROCESS),
        ins(BPF_LD_W_ABS, 0, 0, OFFSET_NR),
        ins(BPF_JMP_JGE_K, 0, 1, X32_SYSCALL_BIT),
        ins(BPF_RET_K, 0, 0, RET_KILL_PROCESS),
        ins(BPF_JMP_JEQ_K, 0, 1, libc::SYS_clone3 as u32),
        ins(BPF_RET_K, 0, 0, RET_ERRNO | libc::ENOSYS as u32),
    ];
    for nr in PROT_CHECKED {
        // Each block returns on both paths, so the accumulator still holds the call
        // number for the next rule when the first comparison fails.
        p.extend([
            ins(BPF_JMP_JEQ_K, 0, 4, nr as u32),
            ins(BPF_LD_W_ABS, 0, 0, offset_arg(2)),
            ins(BPF_JMP_JSET_K, 0, 1, libc::PROT_EXEC as u32),
            ins(BPF_RET_K, 0, 0, RET_KILL_PROCESS),
            ins(BPF_RET_K, 0, 0, RET_ALLOW),
        ]);
    }
    for (nr, _) in allowed {
        if PROT_CHECKED.contains(nr) {
            continue;
        }
        p.extend([
            ins(BPF_JMP_JEQ_K, 0, 1, *nr as u32),
            ins(BPF_RET_K, 0, 0, RET_ALLOW),
        ]);
    }
    p.push(ins(BPF_RET_K, 0, 0, RET_KILL_PROCESS));
    p
}

/// `struct sock_fprog`.
#[repr(C)]
struct Program {
    len: u16,
    filter: *const Instruction,
}

/// Installs `program` for every thread of the process (`SECCOMP_FILTER_FLAG_TSYNC`).
/// Needs `PR_SET_NO_NEW_PRIVS` (the kernel answers `EACCES` without it).
pub fn install(program: &[Instruction]) -> Result<(), String> {
    let len = u16::try_from(program.len()).map_err(|_| {
        format!(
            "seccomp filter of {} instructions is too long",
            program.len()
        )
    })?;
    let fprog = Program {
        len,
        filter: program.as_ptr(),
    };
    // SAFETY: `fprog` points to `program`, which outlives the call; the kernel copies the
    // program before returning. The flags and operation are constants from
    // `linux/seccomp.h`.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_TSYNC,
            &fprog as *const Program,
        )
    };
    match rc {
        0 => Ok(()),
        // With TSYNC, a positive result is the id of a thread that could not be
        // synchronized; nothing was installed.
        tid if tid > 0 => Err(format!(
            "cannot install the seccomp filter: thread {tid} could not be synchronized"
        )),
        _ => Err(format!(
            "cannot install the seccomp filter: {}",
            std::io::Error::last_os_error()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the kernel hands the filter (`struct seccomp_data`).
    struct Data {
        nr: u32,
        arch: u32,
        args: [u64; 6],
    }

    impl Data {
        fn call(nr: i64) -> Self {
            Self {
                nr: nr as u32,
                arch: AUDIT_ARCH_X86_64,
                args: [0; 6],
            }
        }

        fn word(&self, offset: u32) -> u32 {
            match offset {
                OFFSET_NR => self.nr,
                OFFSET_ARCH => self.arch,
                o if (16..64).contains(&o) && o % 4 == 0 => {
                    let arg = self.args[((o - 16) / 8) as usize];
                    if (o - 16) % 8 == 0 {
                        arg as u32
                    } else {
                        (arg >> 32) as u32
                    }
                }
                o => panic!("load from offset {o}"),
            }
        }
    }

    /// A classic BPF interpreter for the instructions the filter uses; any other
    /// instruction fails the test.
    fn run(program: &[Instruction], data: &Data) -> u32 {
        let mut pc = 0usize;
        let mut a = 0u32;
        loop {
            let i = program[pc];
            pc += 1;
            match i.code {
                BPF_LD_W_ABS => a = data.word(i.k),
                BPF_RET_K => return i.k,
                BPF_JMP_JEQ_K | BPF_JMP_JGE_K | BPF_JMP_JSET_K => {
                    let taken = match i.code {
                        BPF_JMP_JEQ_K => a == i.k,
                        BPF_JMP_JGE_K => a >= i.k,
                        _ => a & i.k != 0,
                    };
                    pc += usize::from(if taken { i.jt } else { i.jf });
                }
                code => panic!("instruction {code:#x}"),
            }
        }
    }

    fn allowed(nr: i64) -> bool {
        ALLOWED.iter().any(|(n, _)| *n == nr)
    }

    #[test]
    fn every_jump_lands_inside_the_program_and_it_ends_with_a_return() {
        let p = program();
        assert!(p.len() <= 4096, "BPF_MAXINSNS");
        for (pc, i) in p.iter().enumerate() {
            if matches!(i.code, BPF_JMP_JEQ_K | BPF_JMP_JGE_K | BPF_JMP_JSET_K) {
                assert!(pc + 1 + usize::from(i.jt.max(i.jf)) < p.len(), "{pc}");
            }
        }
        assert_eq!(p.last().map(|i| i.code), Some(BPF_RET_K));
    }

    #[test]
    fn only_the_listed_calls_are_allowed_and_everything_else_kills() {
        let p = program();
        // Beyond the highest x86-64 call number, so new calls are covered too.
        for nr in 0..2048 {
            let verdict = run(&p, &Data::call(nr));
            if nr == libc::SYS_clone3 {
                assert_eq!(verdict, RET_ERRNO | libc::ENOSYS as u32);
            } else if allowed(nr) {
                assert_eq!(verdict, RET_ALLOW, "call {nr}");
            } else {
                assert_eq!(verdict, RET_KILL_PROCESS, "call {nr}");
            }
        }
    }

    #[test]
    fn the_list_has_no_duplicates_and_no_call_that_creates_processes_or_opens_files() {
        let mut seen = std::collections::BTreeSet::new();
        for (nr, why) in ALLOWED {
            assert!(seen.insert(*nr), "{nr} listed twice");
            assert!(!why.is_empty());
        }
        for forbidden in [
            libc::SYS_clone,
            libc::SYS_clone3,
            libc::SYS_fork,
            libc::SYS_vfork,
            libc::SYS_execve,
            libc::SYS_execveat,
            libc::SYS_open,
            libc::SYS_openat,
            libc::SYS_openat2,
            libc::SYS_socket,
            libc::SYS_socketpair,
            libc::SYS_connect,
            libc::SYS_accept4,
            libc::SYS_recvmsg,
            libc::SYS_sendmsg,
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_bpf,
            libc::SYS_io_uring_setup,
            libc::SYS_userfaultfd,
            libc::SYS_perf_event_open,
            libc::SYS_mprotect,
            libc::SYS_pkey_mprotect,
            libc::SYS_memfd_create,
            libc::SYS_prctl,
            libc::SYS_seccomp,
            libc::SYS_unshare,
            libc::SYS_setns,
            libc::SYS_mount,
            libc::SYS_kill,
            libc::SYS_tgkill,
        ] {
            assert!(!allowed(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn executable_memory_kills_whatever_else_the_protection_asks_for() {
        let p = program();
        for nr in PROT_CHECKED {
            for prot in [0, libc::PROT_READ, libc::PROT_READ | libc::PROT_WRITE] {
                let mut data = Data::call(nr);
                data.args[2] = prot as u64;
                assert_eq!(run(&p, &data), RET_ALLOW, "{nr} {prot}");
                data.args[2] = (prot | libc::PROT_EXEC) as u64;
                assert_eq!(run(&p, &data), RET_KILL_PROCESS, "{nr} {prot}");
                // Bits above the 32 the kernel reads as `int prot` do not hide it.
                data.args[2] |= 0xffff_ffff_0000_0000;
                assert_eq!(run(&p, &data), RET_KILL_PROCESS, "{nr} {prot}");
            }
            // Other arguments carrying PROT_EXEC's bit do not matter.
            let mut data = Data::call(nr);
            data.args = [4, 4, libc::PROT_READ as u64, 4, 4, 4];
            assert_eq!(run(&p, &data), RET_ALLOW, "{nr}");
        }
        // Protections never change after the filter, with or without PROT_EXEC.
        for nr in [libc::SYS_mprotect, libc::SYS_pkey_mprotect] {
            let mut data = Data::call(nr);
            data.args[2] = libc::PROT_READ as u64;
            assert_eq!(run(&p, &data), RET_KILL_PROCESS, "{nr}");
        }
    }

    #[test]
    fn x32_and_foreign_architectures_are_refused_for_every_call() {
        let p = program();
        for nr in 0..1024 {
            let mut data = Data::call(nr);
            data.nr = nr as u32 | X32_SYSCALL_BIT;
            assert_eq!(run(&p, &data), RET_KILL_PROCESS, "x32 {nr}");
            for arch in [
                0x4000_0003, // AUDIT_ARCH_I386
                0xC000_00B7, // AUDIT_ARCH_AARCH64
                0x4000_0028, // AUDIT_ARCH_ARM
                0xC000_00F3, // AUDIT_ARCH_RISCV64
            ] {
                let mut data = Data::call(nr);
                data.arch = arch;
                assert_eq!(run(&p, &data), RET_KILL_PROCESS, "{arch:#x} {nr}");
            }
        }
    }
}
