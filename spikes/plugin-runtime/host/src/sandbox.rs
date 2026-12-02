//! The plugin host's sandbox in the order of `docs/plugins/process-model.md`, section 3,
//! and the probes that answer the spike's sandbox questions. Linux x86-64 only.
//!
//! The seccomp filter is a hand-written classic BPF program (no dependency): an
//! architecture check, then one allow rule per system call in the option's list, with
//! `mmap`/`mprotect`/`pkey_mprotect` refused when they ask for `PROT_EXEC` (unless the
//! option is a JIT), `clone` only with `CLONE_THREAD`, `clone3` answered `ENOSYS`.

use crate::rt::{self, Instance, Runtime};
use serde_json::{Value, json};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    /// `SECCOMP_RET_KILL_PROCESS` for anything not allowed: the production setting.
    Kill,
    /// `SECCOMP_RET_TRAP`: a SIGSYS handler prints the call's number and exits 99
    /// (used to find missing entries).
    Trap,
}

/// System calls every option needs once started (from `strace -f` of `exercise` after
/// the sandbox point, `results/plugin-runtime-sandbox-2026-12-02`). Each entry says why.
pub const BASE: &[(i64, &str)] = &[
    (
        libc::SYS_read,
        "socket input (fd 3); here unused but the host's only input",
    ),
    (
        libc::SYS_write,
        "socket output, stderr log lines, the benchmark's stdout",
    ),
    (
        libc::SYS_mmap,
        "allocator for large blocks; runtime memory reservations (PROT_EXEC checked)",
    ),
    (
        libc::SYS_munmap,
        "freeing large blocks and instance memories",
    ),
    (
        libc::SYS_mremap,
        "growing large allocations (Vec, linear memory in wasmi)",
    ),
    (
        libc::SYS_madvise,
        "glibc trimming freed memory; wasmtime resetting linear memory",
    ),
    (
        libc::SYS_mprotect,
        "glibc heap growth and guard pages (PROT_EXEC checked)",
    ),
    (libc::SYS_brk, "glibc main heap"),
    (libc::SYS_futex, "locks in std and the runtimes"),
    (libc::SYS_exit_group, "normal exit"),
    (libc::SYS_exit, "thread exit"),
    (libc::SYS_rt_sigreturn, "return from a signal handler"),
    (libc::SYS_getrandom, "nl_random; std HashMap seeds"),
    (
        libc::SYS_clock_gettime,
        "Instant/SystemTime when the vDSO falls back to the system call",
    ),
    (
        libc::SYS_rt_sigprocmask,
        "glibc blocks signals around internal operations",
    ),
    (
        libc::SYS_pread64,
        "benchmark only: re-reading /proc/self/smaps_rollup opened before the sandbox",
    ),
];

/// Extra calls per option, kept separate so the list of each option stays visible.
pub fn extra(rt: &str) -> &'static [(i64, &'static str)] {
    match rt {
        // wasmtime installs a SIGSEGV/SIGILL/SIGFPE/SIGBUS handler at engine creation and
        // turns faults into traps: the handler runs on an alternate stack per thread.
        "wasmtime" | "wasmtime-aot" | "pulley" => &[
            (
                libc::SYS_sigaltstack,
                "trap handling on an alternate signal stack, set per call into WebAssembly",
            ),
            // The module's memory image (copy-on-write initialisation of linear memory):
            // created when a module is compiled or deserialized, sealed, mapped, closed.
            (
                libc::SYS_memfd_create,
                "memory image of a module (memory_init_cow)",
            ),
            (libc::SYS_fcntl, "F_ADD_SEALS on the memory image"),
            (libc::SYS_close, "closing the memory image's descriptor"),
        ],
        _ => &[],
    }
}

/// Whether the option needs memory that becomes executable (a JIT).
pub fn needs_exec(rt: &str) -> bool {
    rt == "wasmtime"
}

static REPORT: OnceLock<Value> = OnceLock::new();

pub fn report() -> Option<&'static Value> {
    REPORT.get()
}

// ---- seccomp-bpf ----

#[repr(C)]
#[derive(Clone, Copy)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

const LD_W_ABS: u16 = 0x20;
const JEQ_K: u16 = 0x15;
const JGE_K: u16 = 0x35;
const JSET_K: u16 = 0x45;
const RET_K: u16 = 0x06;
const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;
const RET_KILL_PROCESS: u32 = 0x8000_0000;
const RET_TRAP: u32 = 0x0003_0000;
const RET_ERRNO: u32 = 0x0005_0000;
const RET_ALLOW: u32 = 0x7fff_0000;
const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;
const fn off_arg(i: u32) -> u32 {
    16 + 8 * i // low 32 bits on little-endian
}

fn ins(code: u16, jt: u8, jf: u8, k: u32) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

fn program(rt: &str, action: Action) -> Vec<SockFilter> {
    let deny = match action {
        Action::Kill => RET_KILL_PROCESS,
        Action::Trap => RET_TRAP,
    };
    let mut p = vec![
        ins(LD_W_ABS, 0, 0, OFF_ARCH),
        ins(JEQ_K, 1, 0, AUDIT_ARCH_X86_64),
        ins(RET_K, 0, 0, RET_KILL_PROCESS),
        ins(LD_W_ABS, 0, 0, OFF_NR),
        ins(JGE_K, 0, 1, X32_SYSCALL_BIT),
        ins(RET_K, 0, 0, RET_KILL_PROCESS),
        // clone3 passes its flags through a pointer seccomp cannot read: ENOSYS makes
        // glibc fall back to clone, whose flags are checked below.
        ins(JEQ_K, 0, 1, libc::SYS_clone3 as u32),
        ins(RET_K, 0, 0, RET_ERRNO | libc::ENOSYS as u32),
        // clone only for threads.
        ins(JEQ_K, 0, 4, libc::SYS_clone as u32),
        ins(LD_W_ABS, 0, 0, off_arg(0)),
        ins(JSET_K, 1, 0, libc::CLONE_THREAD as u32),
        ins(RET_K, 0, 0, deny),
        ins(RET_K, 0, 0, RET_ALLOW),
    ];
    let exec = if needs_exec(rt) { RET_ALLOW } else { deny };
    for nr in [libc::SYS_mmap, libc::SYS_mprotect, libc::SYS_pkey_mprotect] {
        p.extend([
            ins(JEQ_K, 0, 4, nr as u32),
            ins(LD_W_ABS, 0, 0, off_arg(2)),
            ins(JSET_K, 0, 1, libc::PROT_EXEC as u32),
            ins(RET_K, 0, 0, exec),
            ins(RET_K, 0, 0, RET_ALLOW),
        ]);
    }
    for (nr, _) in BASE.iter().chain(extra(rt)) {
        if *nr == libc::SYS_mmap || *nr == libc::SYS_mprotect {
            continue;
        }
        p.extend([ins(JEQ_K, 0, 1, *nr as u32), ins(RET_K, 0, 0, RET_ALLOW)]);
    }
    p.push(ins(RET_K, 0, 0, deny));
    p
}

extern "C" fn on_sigsys(_sig: libc::c_int, info: *mut libc::siginfo_t, _ctx: *mut libc::c_void) {
    // SAFETY: the kernel passes a valid siginfo for SIGSYS; `_syscall` is the int at
    // byte 24 of `struct siginfo` on x86-64 (after signo, errno, code, padding, call_addr).
    let nr = unsafe { *(info as *const u8).add(24).cast::<i32>() };
    let mut buf = *b"error: seccomp refused system call 000\n";
    let digits = [(nr / 100) % 10, (nr / 10) % 10, nr % 10];
    for (i, d) in digits.iter().enumerate() {
        buf[35 + i] = b'0' + *d as u8;
    }
    // SAFETY: write and _exit are async-signal-safe and allowed by every filter.
    unsafe {
        libc::write(2, buf.as_ptr().cast(), buf.len());
        libc::_exit(99);
    }
}

fn install_seccomp(rt: &str, action: Action) -> Result<usize, String> {
    if let Action::Trap = action {
        // SAFETY: installs a handler with a valid function pointer and empty mask.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_sigsys as *const () as usize;
            sa.sa_flags = libc::SA_SIGINFO;
            libc::sigaction(libc::SIGSYS, &sa, std::ptr::null_mut());
        }
    }
    let prog = program(rt, action);
    let fprog = SockFprog {
        len: prog.len() as u16,
        filter: prog.as_ptr(),
    };
    // SAFETY: `fprog` points to `prog`, alive for the call; TSYNC applies the filter to
    // every thread of the process.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            1, /* SET_MODE_FILTER */
            1, /* FLAG_TSYNC */
            &fprog as *const SockFprog,
        )
    };
    if rc != 0 {
        return Err(format!("seccomp: {}", std::io::Error::last_os_error()));
    }
    Ok(prog.len())
}

// ---- namespaces and Landlock ----

fn errno() -> std::io::Error {
    std::io::Error::last_os_error()
}

fn write_file(path: &str, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))
}

/// New user, network, IPC and mount namespaces, then an empty root (a tmpfs with
/// nothing in it). Must run while the process has one thread.
fn namespaces() -> Result<(), String> {
    // SAFETY: getuid/getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // SAFETY: plain system call with flags.
    if unsafe {
        libc::unshare(
            libc::CLONE_NEWUSER | libc::CLONE_NEWNET | libc::CLONE_NEWIPC | libc::CLONE_NEWNS,
        )
    } != 0
    {
        return Err(format!("unshare: {}", errno()));
    }
    write_file("/proc/self/setgroups", "deny")?;
    write_file("/proc/self/uid_map", &format!("0 {uid} 1"))?;
    write_file("/proc/self/gid_map", &format!("0 {gid} 1"))?;
    let c = |s: &str| std::ffi::CString::new(s).unwrap_or_default();
    // SAFETY: the strings are valid NUL-terminated paths; the calls only change this
    // process's mount namespace.
    unsafe {
        if libc::mount(
            std::ptr::null(),
            c("/").as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        ) != 0
        {
            return Err(format!("mount private: {}", errno()));
        }
        if libc::mount(
            c("none").as_ptr(),
            c("/tmp").as_ptr(),
            c("tmpfs").as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
            c("size=16k,mode=0700").as_ptr().cast(),
        ) != 0
        {
            return Err(format!("mount tmpfs: {}", errno()));
        }
        if libc::mkdir(c("/tmp/old").as_ptr(), 0o700) != 0 {
            return Err(format!("mkdir: {}", errno()));
        }
        if libc::syscall(
            libc::SYS_pivot_root,
            c("/tmp").as_ptr(),
            c("/tmp/old").as_ptr(),
        ) != 0
        {
            return Err(format!("pivot_root: {}", errno()));
        }
        if libc::chdir(c("/").as_ptr()) != 0 {
            return Err(format!("chdir: {}", errno()));
        }
        if libc::umount2(c("/old").as_ptr(), libc::MNT_DETACH) != 0 {
            return Err(format!("umount old root: {}", errno()));
        }
        libc::rmdir(c("/old").as_ptr());
        // Read-only from now on: remount the empty root read-only.
        if libc::mount(
            std::ptr::null(),
            c("/").as_ptr(),
            std::ptr::null(),
            libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY,
            std::ptr::null(),
        ) != 0
        {
            return Err(format!("remount read-only: {}", errno()));
        }
    }
    Ok(())
}

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

pub fn landlock_abi() -> i64 {
    // SAFETY: LANDLOCK_CREATE_RULESET_VERSION with a null attribute only returns the ABI.
    unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            1u32,
        )
    }
}

/// A ruleset that handles every access right the kernel knows and allows none.
fn landlock() -> Result<i64, String> {
    let abi = landlock_abi();
    if abi < 1 {
        return Err(format!("landlock unavailable: {}", errno()));
    }
    // Filesystem rights per ABI: 13 bits in v1, REFER (v2), TRUNCATE (v3), IOCTL_DEV (v5).
    let fs_bits = match abi {
        1 => 13,
        2 => 14,
        3 | 4 => 15,
        _ => 16,
    };
    let attr = RulesetAttr {
        handled_access_fs: (1u64 << fs_bits) - 1,
        handled_access_net: if abi >= 4 { 0b11 } else { 0 },
        // ABSTRACT_UNIX_SOCKET and SIGNAL scoping (v6).
        scoped: if abi >= 6 { 0b11 } else { 0 },
    };
    let size = if abi >= 6 {
        24
    } else if abi >= 4 {
        16
    } else {
        8
    };
    // SAFETY: `attr` is valid for `size` bytes, a prefix of the kernel's struct.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr as *const RulesetAttr,
            size as usize,
            0u32,
        )
    };
    if fd < 0 {
        return Err(format!("landlock_create_ruleset: {}", errno()));
    }
    // SAFETY: `fd` is the ruleset just created; no_new_privs is already set.
    let rc = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, fd as i32, 0u32) };
    // SAFETY: closing our own descriptor.
    unsafe { libc::close(fd as i32) };
    if rc != 0 {
        return Err(format!("landlock_restrict_self: {}", errno()));
    }
    Ok(abi)
}

/// RLIMIT_FSIZE: 0, except for wasmtime, which writes each module's memory image into a
/// memfd (copy-on-write initialisation of linear memory); a limit of 0 kills it with
/// SIGXFSZ. Bounded by the largest linear memory an instance may have.
fn fsize_limit(rt: &str) -> u64 {
    if matches!(rt, "wasmtime" | "wasmtime-aot" | "pulley") {
        crate::rt::MEMORY_LIMIT_JS as u64
    } else {
        0
    }
}

fn threads() -> usize {
    std::fs::read_dir("/proc/self/task")
        .map(|d| d.count())
        .unwrap_or(0)
}

/// Enters the sandbox: the required layers fail the host, the optional ones are
/// recorded. Records what happened for the output (`report`).
pub fn enter(action: Action, rt: &str) -> Result<(), String> {
    let t = std::time::Instant::now();
    let threads_before = threads();
    // SAFETY: prctl and setrlimit with constant arguments; close_range on our own fds.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(format!("PR_SET_NO_NEW_PRIVS: {}", errno()));
        }
        // Everything but stdio and the benchmark's /proc descriptors (`mem::fds`).
        let mut from = 3u32;
        let mut keep = crate::mem::fds();
        keep.sort_unstable();
        for fd in keep.into_iter().map(|f| f as u32).chain([u32::MAX]) {
            if fd > from && libc::syscall(libc::SYS_close_range, from, fd - 1, 0u32) != 0 {
                return Err(format!("close_range: {}", errno()));
            }
            from = fd.saturating_add(1);
        }
    }
    // Namespaces before PR_SET_DUMPABLE: a non-dumpable process's /proc/self files belong
    // to root, so it can no longer write its own uid_map and gid_map.
    let ns = namespaces();
    // SAFETY: prctl with constant arguments.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(format!("PR_SET_DUMPABLE: {}", errno()));
    }
    let ll = landlock();
    for (res, value) in [
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_NOFILE, 16),
        (libc::RLIMIT_FSIZE, fsize_limit(rt)),
    ] {
        let lim = libc::rlimit {
            rlim_cur: value,
            rlim_max: value,
        };
        // SAFETY: valid rlimit structure.
        if unsafe { libc::setrlimit(res, &lim) } != 0 {
            return Err(format!("setrlimit {res}: {}", errno()));
        }
    }
    let filter_len = install_seccomp(rt, action)?;
    let _ = REPORT.set(json!({
        "threads_at_entry": threads_before,
        "namespaces": ns.map(|()| "on".to_string()).unwrap_or_else(|e| e),
        "landlock": ll.map(|abi| format!("on, ABI {abi}")).unwrap_or_else(|e| e),
        "seccomp": format!("{:?}, {filter_len} instructions, exec {}", action, if needs_exec(rt) { "allowed" } else { "refused" }),
        "setup_ms": t.elapsed().as_secs_f64() * 1000.0,
    }));
    Ok(())
}

// ---- exercise: every path a host takes, for strace and for the filter's proof ----

/// A hand-assembled module: one page of memory, `grow(pages)` and `oob(_)` (a load at
/// address 0xFFFF_FFF0), and `nl_alloc` (bound to `grow`, never called).
pub const RAW_MODULE: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x06, 0x01, 0x60, 0x01, 0x7f, 0x01, 0x7f, // type: (i32) -> i32
    0x03, 0x03, 0x02, 0x00, 0x00, // two functions of type 0
    0x05, 0x03, 0x01, 0x00, 0x01, // one memory, min 1 page
    0x07, 0x22, 0x04, // four exports
    0x06, b'm', b'e', b'm', b'o', b'r', b'y', 0x02, 0x00, 0x04, b'g', b'r', b'o', b'w', 0x00, 0x00,
    0x03, b'o', b'o', b'b', 0x00, 0x01, 0x08, b'n', b'l', b'_', b'a', b'l', b'l', b'o', b'c', 0x00,
    0x00, 0x0a, 0x10, 0x02, // code: two bodies
    0x06, 0x00, 0x20, 0x00, 0x40, 0x00, 0x0b, // local.get 0; memory.grow
    0x07, 0x00, 0x41, 0x70, 0x28, 0x02, 0x00, 0x0b, // i32.const -16; i32.load
];

const EXERCISE_JS: &[u8] = br#"
globalThis.__bench = (n) => {
  if (n === 1) { for (;;) {} }
  if (n === 2) { const a = []; for (;;) a.push(new Array(1000).fill(n)); }
  return 7;
};
"#;

fn expect_err(name: &str, r: Result<u32, String>) -> Value {
    match r {
        Ok(v) => json!({"path": name, "trapped": false, "value": v}),
        Err(e) => {
            json!({"path": name, "trapped": true, "error": e.chars().take(120).collect::<String>()})
        }
    }
}

pub fn exercise<R: Runtime>(r: &R, a: &crate::Args, inp: &crate::Inputs) -> Result<Value, String> {
    // The marker strace looks for; with --sandbox the filter is installed here.
    let name = std::ffi::CString::new("sandbox-point").unwrap_or_default();
    // SAFETY: PR_SET_NAME with a valid NUL-terminated string of under 16 bytes.
    unsafe { libc::prctl(libc::PR_SET_NAME, name.as_ptr(), 0, 0, 0) };
    // `wasmtime-aot`: the modules are compiled before the sandbox (as a host would load
    // an engine module compiled when the browser was built), so the filter can refuse
    // PROT_EXEC; every other option compiles what arrives after the sandbox is in place.
    let aot = a.rt == "wasmtime-aot";
    let early = if aot {
        Some((r.compile(&inp.wasm)?, r.compile(RAW_MODULE)?))
    } else {
        None
    };
    if let Some(action) = a.sandbox {
        enter(action, &a.rt)?;
    }
    let mut paths = Vec::new();
    let native = a.rt == "native";
    let (m, raw) = match early {
        Some(pair) => pair,
        None => (r.compile(&inp.wasm)?, r.compile(RAW_MODULE)?),
    };
    // Plugin loads, many deliveries, unloads.
    let mut keep = Vec::new();
    for _ in 0..5 {
        let (mut inst, _) = crate::load(r, &m, inp)?;
        crate::first(&mut inst, &a.guest)?;
        keep.push(inst);
    }
    for i in 0..200u32 {
        let inst = &mut keep[(i % 5) as usize];
        let sent = match a.guest.as_str() {
            "logic" => inst.deliver(&crate::payload::events(u64::from(i) + 2)?, &[])?,
            "agent" => {
                let (msg, data) = crate::payload::agent_reply(i + 2)?;
                inst.deliver(&msg, &data)?
            }
            _ => inst.deliver(&crate::payload::click(i % 32)?, &[])?,
        };
        for s in &sent {
            crate::payload::check(&s.0)?;
        }
    }
    drop(keep);
    paths.push(json!({"path": "5 loads, 200 deliveries, unload", "ok": true}));
    if !native {
        // Memory growth within the limit, then past it; an out-of-bounds load.
        let mut inst = r.instantiate(&raw, inp.memory_limit)?;
        paths.push(expect_err("grow 100 pages", inst.bench("grow", 100)));
        paths.push(expect_err("grow past the limit", inst.bench("grow", 2000)));
        let mut inst = r.instantiate(&raw, inp.memory_limit)?;
        paths.push(expect_err("out-of-bounds load", inst.bench("oob", 0)));
        drop(inst);
    }
    // Fuel or time budget exhaustion, and the JavaScript heap limit.
    if a.guest == "widget" {
        let (mut inst, _) = crate::load(r, &m, inp)?;
        rt::set_fuel(100_000);
        paths.push(expect_err(
            "fuel exhaustion",
            inst.bench("bench_compute", 1_000_000),
        ));
        rt::set_fuel(rt::FUEL);
    }
    if a.guest.starts_with("js") {
        let js = crate::Inputs {
            wasm: inp.wasm.clone(),
            script: Some((EXERCISE_JS.to_vec(), false)),
            memory_limit: inp.memory_limit,
        };
        let (mut inst, _) = crate::load(r, &m, &js)?;
        rt::set_fuel(50_000_000);
        rt::set_budget_ms(50);
        paths.push(expect_err(
            "endless loop (fuel or interrupt)",
            inst.bench("bench_js", 1),
        ));
        rt::set_fuel(rt::FUEL);
        let (mut inst, _) = crate::load(r, &m, &js)?;
        paths.push(expect_err(
            "JavaScript heap limit",
            inst.bench("bench_js", 2),
        ));
        rt::set_budget_ms(60_000);
    }
    Ok(json!({"paths": paths, "sandbox": report()}))
}

// ---- probe: what this machine offers, and the ordering constraints ----

fn in_child(f: impl FnOnce() -> Result<String, String>) -> String {
    let mut fds = [0i32; 2];
    // SAFETY: pipe with a valid array; fork in a single-threaded caller; the child only
    // runs `f`, writes its result and exits.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return format!("pipe: {}", errno());
        }
        let pid = libc::fork();
        if pid == 0 {
            libc::close(fds[0]);
            let out = match f() {
                Ok(s) => format!("ok: {s}"),
                Err(e) => format!("failed: {e}"),
            };
            libc::write(fds[1], out.as_ptr().cast(), out.len());
            libc::_exit(0);
        }
        libc::close(fds[1]);
        let mut buf = vec![0u8; 4096];
        let n = libc::read(fds[0], buf.as_mut_ptr().cast(), buf.len());
        libc::close(fds[0]);
        let mut status = 0;
        libc::waitpid(pid, &mut status, 0);
        String::from_utf8_lossy(&buf[..n.max(0) as usize]).into_owned()
    }
}

fn sysctl(path: &str) -> Value {
    std::fs::read_to_string(path)
        .map(|s| json!(s.trim()))
        .unwrap_or(Value::Null)
}

pub fn probe(root: &std::path::Path) -> Result<Value, String> {
    let _ = root;
    let userns = in_child(|| {
        namespaces()
            .map(|()| "user, net, ipc and mount namespaces with an empty read-only root".into())
    });
    let after_thread = in_child(|| {
        let t = std::thread::spawn(|| std::thread::sleep(std::time::Duration::from_millis(200)));
        // SAFETY: plain system call.
        let rc = unsafe { libc::unshare(libc::CLONE_NEWUSER) };
        let r = if rc == 0 {
            Ok("unshare(CLONE_NEWUSER) succeeded with two threads".into())
        } else {
            Err(format!(
                "unshare(CLONE_NEWUSER) with two threads: {}",
                errno()
            ))
        };
        let _ = t.join();
        r
    });
    let landlock_check = in_child(|| {
        // SAFETY: prctl with constant arguments.
        unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
        let abi = landlock()?;
        match std::fs::read("/etc/hostname") {
            Ok(_) => Err(format!("ABI {abi}: /etc/hostname still readable")),
            Err(e) => Ok(format!("ABI {abi}: reading /etc/hostname fails with {e}")),
        }
    });
    let uid_map_after_dumpable = in_child(|| {
        // SAFETY: prctl and unshare with constant arguments.
        unsafe {
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
            if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                return Err(format!("unshare: {}", errno()));
            }
        }
        write_file("/proc/self/setgroups", "deny")
            .map(|()| "setgroups written while non-dumpable".to_string())
    });
    let landlock_without_nnp =
        in_child(|| landlock().map(|abi| format!("ABI {abi} restricted without no_new_privs")));
    let seccomp_without_nnp = in_child(|| {
        install_seccomp("wasmi", Action::Kill)
            .map(|n| format!("{n} instructions installed without no_new_privs"))
    });
    let cgroup = std::env::var("PROBE_CGROUP")
        .ok()
        .map(|dir| clone_into_cgroup(&dir));
    Ok(json!({
        "kernel": sysctl("/proc/sys/kernel/osrelease"),
        "max_user_namespaces": sysctl("/proc/sys/user/max_user_namespaces"),
        "unprivileged_userns_clone": sysctl("/proc/sys/kernel/unprivileged_userns_clone"),
        "apparmor_restrict_unprivileged_userns": sysctl("/proc/sys/kernel/apparmor_restrict_unprivileged_userns"),
        "lsm": std::fs::read_to_string("/sys/kernel/security/lsm").ok(),
        "landlock_abi": landlock_abi(),
        "namespaces_and_empty_root": userns,
        "unshare_user_after_a_thread": after_thread,
        "id_maps_after_pr_set_dumpable_0": uid_map_after_dumpable,
        "landlock_ruleset": landlock_check,
        "landlock_without_no_new_privs": landlock_without_nnp,
        "seccomp_without_no_new_privs": seccomp_without_nnp,
        "clone_into_cgroup": cgroup,
    }))
}

#[repr(C)]
#[derive(Default)]
struct CloneArgs {
    flags: u64,
    pidfd: u64,
    child_tid: u64,
    parent_tid: u64,
    exit_signal: u64,
    stack: u64,
    stack_size: u64,
    tls: u64,
    set_tid: u64,
    set_tid_size: u64,
    cgroup: u64,
}

/// Starts a child with `clone3(CLONE_INTO_CGROUP)` into `dir` (a cgroup directory the
/// caller may write, such as a leaf of a delegated scope) and reports where it ran.
fn clone_into_cgroup(dir: &str) -> Value {
    let path = std::ffi::CString::new(dir).unwrap_or_default();
    // SAFETY: opening a directory read-only; checked below.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return json!({"error": format!("open {dir}: {}", errno())});
    }
    let mut fds = [0i32; 2];
    // SAFETY: as in `in_child`; the child reads its own cgroup file and exits.
    unsafe {
        libc::pipe(fds.as_mut_ptr());
        let args = CloneArgs {
            flags: 0x2_0000_0000, /* CLONE_INTO_CGROUP */
            exit_signal: libc::SIGCHLD as u64,
            cgroup: fd as u64,
            ..Default::default()
        };
        let pid = libc::syscall(
            libc::SYS_clone3,
            &args as *const CloneArgs,
            std::mem::size_of::<CloneArgs>(),
        );
        if pid == 0 {
            let cg = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
            libc::write(fds[1], cg.as_ptr().cast(), cg.len());
            libc::_exit(0);
        }
        if pid < 0 {
            return json!({"error": format!("clone3: {}", errno())});
        }
        libc::close(fds[1]);
        let mut buf = vec![0u8; 1024];
        let n = libc::read(fds[0], buf.as_mut_ptr().cast(), buf.len());
        let mut status = 0;
        libc::waitpid(pid as i32, &mut status, 0);
        json!({"child_cgroup": String::from_utf8_lossy(&buf[..n.max(0) as usize]).trim(), "target": dir})
    }
}
