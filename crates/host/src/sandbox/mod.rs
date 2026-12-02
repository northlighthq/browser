//! The plugin host's sandbox (`docs/plugins/process-model.md`, section 3).
//!
//! Chromium's sandbox covers only the processes Chromium launches, so the host builds its
//! own from kernel facilities, before it reads a byte from the browser. The order is
//! forced by what the kernel refuses (`results/plugin-runtime-sandbox-2026-12-02/`):
//!
//! 1. `PR_SET_NO_NEW_PRIVS`: Landlock (`EPERM`) and seccomp (`EACCES`) refuse to
//!    install without it.
//! 2. Close every inherited descriptor but stdin, stdout, stderr and the socket.
//! 3. User, network, IPC, UTS and mount namespaces and an empty read-only root.
//!    `unshare(CLONE_NEWUSER)` fails with `EINVAL` once a second thread exists, and a
//!    process that is already non-dumpable cannot write its own ID maps (`EACCES`).
//!    Then every capability is dropped: the new user namespace made the host root
//!    there, with every capability over its own namespaces, which mounting the empty
//!    root needed and nothing after it does.
//! 4. `PR_SET_DUMPABLE` 0.
//! 5. A Landlock ruleset that handles every access right and grants none. It applies to
//!    the calling thread and the threads it creates later.
//! 6. Resource limits, and one malloc arena: glibc's arenas for other threads need
//!    calls the filter refuses when they are created and when they shrink.
//! 7. Worker threads: no thread can be created once the filter is in place.
//! 8. The seccomp filter ([`filter`]), with `SECCOMP_FILTER_FLAG_TSYNC` so that it also
//!    covers the threads of step 7.
//!
//! Steps 1, 2, 4, 6, 7 and 8 and dropping the capabilities are required: [`enter`]
//! fails without them and the host exits. Namespaces and Landlock are defence in depth:
//! without them the host runs, says why on stderr and reports the missing layer in
//! `ready`.
//!
//! [`prepare`] takes steps 1 to 6 and [`Prepared::seal`] steps 7 and 8, so that tests can
//! look at the layers before the filter makes that impossible. The host always takes
//! both, through [`enter`] (or [`enter_for`], which names the runtime whose system calls
//! the filter allows: each host executable has its own list).

#[cfg(target_arch = "x86_64")]
pub mod filter;

use std::ffi::CStr;
use std::io;
use std::os::fd::RawFd;

/// The defence-in-depth layers that are in place, and why the others are not.
#[derive(Debug)]
pub struct Layers {
    /// User, network, IPC, UTS and mount namespaces with an empty read-only root.
    pub namespaces: Result<(), String>,
    /// A Landlock ruleset that grants nothing, with the kernel's Landlock ABI.
    pub landlock: Result<i32, String>,
}

/// Which runtime the filter is for: each allows the calls its runtime was measured to
/// make (`filter::allowed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// wasmi, in `plugin-host`.
    Wasm,
    /// QuickJS-ng, in `plugin-host-js`.
    JavaScript,
}

/// The process after steps 1 to 6 (see the module documentation).
#[derive(Debug)]
#[must_use = "the sandbox is not complete until `seal` installs the filter"]
pub struct Prepared {
    pub layers: Layers,
}

/// `RLIMIT_NOFILE`: the host holds stdin, stdout, stderr and the socket, and opens
/// nothing. A few spare descriptors cover nothing the host does today but keep the
/// limit from being the first thing a future change trips over.
pub const MAX_FILES: u64 = 16;

fn errno() -> io::Error {
    io::Error::last_os_error()
}

/// Steps 1 to 6. `keep` is the socket to the browser; every other descriptor above
/// stderr is closed. Must run while the process has one thread.
pub fn prepare(keep: RawFd) -> Result<Prepared, String> {
    no_new_privs()?;
    close_inherited(keep)?;
    let namespaces = namespaces();
    drop_capabilities()?;
    non_dumpable()?;
    let landlock = landlock();
    limits()?;
    one_arena()?;
    Ok(Prepared {
        layers: Layers {
            namespaces,
            landlock,
        },
    })
}

impl Prepared {
    /// Steps 7 and 8 with the WebAssembly host's filter: runs `start_threads`, then
    /// installs the filter for every thread.
    pub fn seal<T>(
        self,
        start_threads: impl FnOnce() -> Result<T, String>,
    ) -> Result<(Layers, T), String> {
        self.seal_for(Profile::Wasm, start_threads)
    }

    /// Steps 7 and 8 with the filter of `profile`.
    pub fn seal_for<T>(
        self,
        profile: Profile,
        start_threads: impl FnOnce() -> Result<T, String>,
    ) -> Result<(Layers, T), String> {
        let threads = start_threads()?;
        install_filter(profile)?;
        Ok((self.layers, threads))
    }
}

#[cfg(target_arch = "x86_64")]
fn install_filter(profile: Profile) -> Result<(), String> {
    filter::install(&filter::program_for(&filter::allowed(profile)))
}

/// The filter checks system call numbers and the architecture, both of which differ per
/// architecture; none but x86-64 has a filter yet, so the host refuses to run.
#[cfg(not(target_arch = "x86_64"))]
fn install_filter(_profile: Profile) -> Result<(), String> {
    Err(format!(
        "the plugin host has no seccomp filter for {}",
        std::env::consts::ARCH
    ))
}

/// Every step, in order, with the WebAssembly host's filter (see the module
/// documentation).
pub fn enter<T>(
    keep: RawFd,
    start_threads: impl FnOnce() -> Result<T, String>,
) -> Result<(Layers, T), String> {
    enter_for(keep, Profile::Wasm, start_threads)
}

/// Every step, in order, with the filter of `profile`.
pub fn enter_for<T>(
    keep: RawFd,
    profile: Profile,
    start_threads: impl FnOnce() -> Result<T, String>,
) -> Result<(Layers, T), String> {
    prepare(keep)?.seal_for(profile, start_threads)
}

/// Step 1.
pub fn no_new_privs() -> Result<(), String> {
    // SAFETY: prctl with integer arguments only; touches no memory of ours.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(format!("cannot set no_new_privs: {}", errno()));
    }
    Ok(())
}

/// Step 2: closes every descriptor above 2 except `keep`.
fn close_inherited(keep: RawFd) -> Result<(), String> {
    let keep = u32::try_from(keep).map_err(|_| format!("invalid descriptor {keep}"))?;
    let close = |first: u32, last: u32| -> Result<(), String> {
        if first > last {
            return Ok(());
        }
        // SAFETY: close_range on descriptors of this process; nothing in this process
        // uses them (the host has not opened anything but `keep`).
        if unsafe { libc::syscall(libc::SYS_close_range, first, last, 0u32) } != 0 {
            return Err(format!("cannot close inherited descriptors: {}", errno()));
        }
        Ok(())
    };
    if keep > 2 {
        close(3, keep - 1)?;
    }
    close(keep.max(2) + 1, u32::MAX)
}

fn path(s: &'static CStr) -> *const libc::c_char {
    s.as_ptr()
}

/// Step 3: new user, network, IPC, UTS and mount namespaces, the caller's user and
/// group mapped to root inside, and an empty read-only tmpfs as the root directory.
/// Public, like the other steps, so that tests can check each layer on its own; the host
/// takes every step through [`enter`].
pub fn namespaces() -> Result<(), String> {
    // SAFETY: getuid and getgid cannot fail and take no arguments.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // SAFETY: unshare with constant flags.
    if unsafe {
        libc::unshare(
            libc::CLONE_NEWUSER
                | libc::CLONE_NEWNET
                | libc::CLONE_NEWIPC
                | libc::CLONE_NEWUTS
                | libc::CLONE_NEWNS,
        )
    } != 0
    {
        return Err(format!("cannot create namespaces: {}", errno()));
    }
    let write = |file: &str, text: String| {
        std::fs::write(file, text).map_err(|e| format!("cannot write {file}: {e}"))
    };
    write("/proc/self/setgroups", "deny".to_string())?;
    write("/proc/self/uid_map", format!("0 {uid} 1"))?;
    write("/proc/self/gid_map", format!("0 {gid} 1"))?;
    empty_root()
}

/// Replaces the root directory with an empty tmpfs, mounted read-only, and drops every
/// other mount from this mount namespace.
fn empty_root() -> Result<(), String> {
    let step = |what: &str, rc: libc::c_int| {
        if rc != 0 {
            Err(format!("cannot {what}: {}", errno()))
        } else {
            Ok(())
        }
    };
    // SAFETY: for every call below, the paths are NUL-terminated constants, the data
    // argument is null or a NUL-terminated constant, and the calls change only this
    // process's private mount namespace and working directory.
    unsafe {
        step(
            "make mounts private",
            libc::mount(
                std::ptr::null(),
                path(c"/"),
                std::ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                std::ptr::null(),
            ),
        )?;
        // Any directory that exists will do as the mount point; the tmpfs hides it.
        step(
            "mount the empty root",
            libc::mount(
                path(c"none"),
                path(c"/tmp"),
                path(c"tmpfs"),
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                path(c"size=4k,mode=0555").cast(),
            ),
        )?;
        step("enter the empty root", libc::chdir(path(c"/tmp")))?;
        // pivot_root(".", ".") stacks the old root on top of the new one at "/"; the
        // detaching unmount then removes the old root, leaving the tmpfs.
        step(
            "pivot to the empty root",
            libc::syscall(libc::SYS_pivot_root, path(c"."), path(c".")) as libc::c_int,
        )?;
        step(
            "detach the old root",
            libc::umount2(path(c"."), libc::MNT_DETACH),
        )?;
        step("enter the new root", libc::chdir(path(c"/")))?;
        step(
            "make the root read-only",
            libc::mount(
                std::ptr::null(),
                path(c"/"),
                std::ptr::null(),
                libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY,
                std::ptr::null(),
            ),
        )?;
    }
    Ok(())
}

/// The capability sets of the calling thread, one bit per capability number
/// (`capabilities(7)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub effective: u64,
    pub permitted: u64,
    pub inheritable: u64,
    pub bounding: u64,
    pub ambient: u64,
}

impl Capabilities {
    /// No capability in any set.
    pub fn is_empty(&self) -> bool {
        *self
            == Self {
                effective: 0,
                permitted: 0,
                inheritable: 0,
                bounding: 0,
                ambient: 0,
            }
    }
}

/// `_LINUX_CAPABILITY_VERSION_3`: two 32-bit words per set.
const CAPABILITY_VERSION_3: u32 = 0x2008_0522;
/// `CAP_SETPCAP`: needed to drop capabilities from the bounding set.
const CAP_SETPCAP: u32 = 8;
/// Capability numbers fit in 64 bits (`CAP_LAST_CAP` is 40 on kernel 7.1); the loops
/// below stop at the first number the kernel does not know.
const MAX_CAPABILITY: u32 = 64;

/// `struct __user_cap_header_struct`.
#[repr(C)]
struct CapHeader {
    version: u32,
    pid: libc::c_int,
}

/// `struct __user_cap_data_struct`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

fn join(data: &[CapData; 2], field: fn(&CapData) -> u32) -> u64 {
    u64::from(field(&data[0])) | (u64::from(field(&data[1])) << 32)
}

/// The calling thread's capability sets: `capget` for the effective, permitted and
/// inheritable sets, `prctl` for the bounding and ambient sets.
pub fn capabilities() -> Result<Capabilities, String> {
    let mut header = CapHeader {
        version: CAPABILITY_VERSION_3,
        pid: 0,
    };
    let mut data = [CapData::default(); 2];
    // SAFETY: `header` and `data` are the version 3 header and its two data structs, valid
    // for the kernel to read and write.
    if unsafe { libc::syscall(libc::SYS_capget, &mut header, data.as_mut_ptr()) } != 0 {
        return Err(format!("cannot read the capabilities: {}", errno()));
    }
    let mut bounding = 0u64;
    let mut ambient = 0u64;
    for cap in 0..MAX_CAPABILITY {
        // SAFETY: prctl with integer arguments only.
        let in_bounding = unsafe { libc::prctl(libc::PR_CAPBSET_READ, cap, 0, 0, 0) };
        if in_bounding < 0 {
            // EINVAL: past the last capability this kernel knows.
            break;
        }
        // SAFETY: as above.
        let in_ambient =
            unsafe { libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_IS_SET, cap, 0, 0) };
        bounding |= u64::from(in_bounding == 1) << cap;
        ambient |= u64::from(in_ambient == 1) << cap;
    }
    Ok(Capabilities {
        effective: join(&data, |d| d.effective),
        permitted: join(&data, |d| d.permitted),
        inheritable: join(&data, |d| d.inheritable),
        bounding,
        ambient,
    })
}

/// Step 3, last part: empties the ambient, bounding, effective, permitted and
/// inheritable sets, and checks that they are empty.
///
/// Inside the new user namespace the host is root with every capability over that
/// namespace and the ones it created. Nothing after the empty root needs one, and a
/// capability left there would widen what a compromised host can try against the kernel
/// (`CAP_SYS_ADMIN` reaches mount and namespace code). The bounding set is emptied so
/// that even an `execve` (which the filter refuses) could not give root's capabilities
/// back. Dropping from the bounding set needs `CAP_SETPCAP`: without a user namespace
/// the host runs as an ordinary user, holds none, and its bounding set cannot give it
/// any, since no-new-privileges stops `execve` from raising what it holds; the bounding
/// set is then left as it is and the other four are still emptied and checked.
pub fn drop_capabilities() -> Result<(), String> {
    let before = capabilities()?;
    // SAFETY: prctl with integer arguments only; clearing the ambient set needs no
    // privilege.
    if unsafe {
        libc::prctl(
            libc::PR_CAP_AMBIENT,
            libc::PR_CAP_AMBIENT_CLEAR_ALL,
            0,
            0,
            0,
        )
    } != 0
    {
        return Err(format!(
            "cannot clear the ambient capabilities: {}",
            errno()
        ));
    }
    if before.effective & (1 << CAP_SETPCAP) != 0 {
        for cap in 0..MAX_CAPABILITY {
            if before.bounding & (1 << cap) == 0 {
                continue;
            }
            // SAFETY: prctl with integer arguments only.
            if unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0) } != 0 {
                return Err(format!(
                    "cannot drop capability {cap} from the bounding set: {}",
                    errno()
                ));
            }
        }
    }
    let mut header = CapHeader {
        version: CAPABILITY_VERSION_3,
        pid: 0,
    };
    let data = [CapData::default(); 2];
    // SAFETY: the version 3 header and two zeroed data structs, read by the kernel;
    // lowering every set needs no privilege.
    if unsafe { libc::syscall(libc::SYS_capset, &mut header, data.as_ptr()) } != 0 {
        return Err(format!("cannot drop the capabilities: {}", errno()));
    }
    let after = capabilities()?;
    let held = Capabilities {
        bounding: if before.effective & (1 << CAP_SETPCAP) != 0 {
            after.bounding
        } else {
            0
        },
        ..after
    };
    if !held.is_empty() {
        return Err(format!(
            "capabilities remain after dropping them: {after:?}"
        ));
    }
    Ok(())
}

/// Step 4.
pub fn non_dumpable() -> Result<(), String> {
    // SAFETY: prctl with integer arguments only.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(format!("cannot make the host non-dumpable: {}", errno()));
    }
    Ok(())
}

/// Step 5: a ruleset that handles every file system and network access right and both
/// scopes the `landlock` crate knows, with no rule, so nothing is reachable. Rights the
/// kernel does not know are left out (the crate's best-effort mode); the result is the
/// kernel's ABI. `Err` when Landlock is unavailable or the ruleset is not enforced.
pub fn landlock() -> Result<i32, String> {
    use landlock::{ABI, Access, AccessFs, AccessNet, RulesetAttr, RulesetStatus, Scope};
    // The newest ABI the crate knows: every right it can name.
    let all = ABI::V10;
    let status = landlock::Ruleset::default()
        .handle_access(AccessFs::from_all(all))
        .and_then(|r| r.handle_access(AccessNet::from_all(all)))
        .and_then(|r| r.scope(Scope::from_all(all)))
        .and_then(|r| r.create())
        .and_then(|r| r.restrict_self())
        .map_err(|e| format!("cannot apply the landlock ruleset: {e}"))?;
    match status.ruleset {
        RulesetStatus::NotEnforced => Err("landlock is not available in this kernel".into()),
        RulesetStatus::FullyEnforced | RulesetStatus::PartiallyEnforced => Ok(landlock_abi()),
    }
}

/// The kernel's Landlock ABI version, 0 or less when Landlock is unavailable.
fn landlock_abi() -> i32 {
    // SAFETY: LANDLOCK_CREATE_RULESET_VERSION with a null attribute and size 0 only
    // returns the ABI version.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            1u32, // LANDLOCK_CREATE_RULESET_VERSION
        )
    };
    i32::try_from(abi).unwrap_or(0)
}

/// Step 6: no core files, at most [`MAX_FILES`] descriptors, no file may grow.
fn limits() -> Result<(), String> {
    for (resource, name, value) in [
        (libc::RLIMIT_CORE, "RLIMIT_CORE", 0),
        (libc::RLIMIT_NOFILE, "RLIMIT_NOFILE", MAX_FILES),
        (libc::RLIMIT_FSIZE, "RLIMIT_FSIZE", 0),
    ] {
        let limit = libc::rlimit {
            rlim_cur: value,
            rlim_max: value,
        };
        // SAFETY: `limit` is a valid rlimit for the duration of the call.
        if unsafe { libc::setrlimit(resource, &limit) } != 0 {
            return Err(format!("cannot set {name} to {value}: {}", errno()));
        }
    }
    Ok(())
}

/// Step 6: one malloc arena for every thread. glibc gives other threads arenas of their
/// own, and the first time it shrinks one (`shrink_heap`) it reads
/// `/proc/sys/vm/overcommit_memory` (`check_may_shrink_heap`): an `openat` the filter
/// answers by killing the process. Creating an arena also asks `sched_getaffinity`.
/// With one arena every thread allocates from the main heap, which grows and shrinks
/// with `brk`; each thread still keeps small blocks in its own cache (tcache).
#[cfg(target_env = "gnu")]
fn one_arena() -> Result<(), String> {
    // SAFETY: mallopt only sets a parameter of the allocator; the process has one
    // thread, so no arena exists yet besides the main one.
    if unsafe { libc::mallopt(libc::M_ARENA_MAX, 1) } != 1 {
        return Err("cannot limit malloc to one arena".into());
    }
    Ok(())
}

/// musl's allocator has no per-thread arenas.
#[cfg(not(target_env = "gnu"))]
fn one_arena() -> Result<(), String> {
    Ok(())
}
