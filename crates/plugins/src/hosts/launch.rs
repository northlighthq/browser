//! Starting one plugin host process (`docs/plugins/process-model.md`, section 2).
//!
//! The host is placed in its cgroup before it executes, so that every page it allocates
//! is charged there: cgroup v2 charges memory to the cgroup a process was in when it
//! allocated it, and moving it later leaves that memory behind. `clone3` with
//! `CLONE_INTO_CGROUP` (Linux 5.7) creates the child inside the cgroup; where the kernel
//! refuses the flag, the child moves itself by writing to the cgroup's `cgroup.procs`
//! through a descriptor the parent opened, still before it executes the host.
//!
//! The child of a multi-threaded process (the browser) may only make async-signal-safe
//! calls between the clone and `execve`: everything it needs (paths, arguments, the
//! empty environment, descriptors) is prepared before the clone, and the child makes
//! system calls only. `CLONE_PIDFD` gives a process descriptor, so the host is signalled
//! and waited for through it and its PID is never reused under the browser's feet.
//! `execve` makes the host dumpable again even though the browser process is not
//! (`PR_SET_DUMPABLE` is reset for an executable that changes no credentials), which the
//! host needs to write its own user namespace's ID maps.

use std::ffi::CString;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;

const CLONE_PIDFD: u64 = 0x1000;
const CLONE_INTO_CGROUP: u64 = 0x2_0000_0000;
/// The lowest descriptor number the child's sources are moved to, so that none of them
/// is one of the four the host receives (0 to 3) and `dup2` never overwrites a source.
const HIGH_FD: libc::c_int = 10;

/// A started host.
#[derive(Debug)]
pub struct Child {
    pub pid: libc::pid_t,
    /// The process descriptor (`CLONE_PIDFD`): readable when the host exits.
    pub pidfd: OwnedFd,
    /// The browser's end of the host's socket, non-blocking.
    pub socket: UnixStream,
    /// The read end of the host's stderr, non-blocking.
    pub stderr: File,
    /// How the host was placed in its cgroup, if at all.
    pub placement: Placement,
}

/// How a host was placed in its cgroup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Created inside it (`clone3` with `CLONE_INTO_CGROUP`).
    Cloned,
    /// Moved itself before executing the host (the kernel refused the flag).
    Moved,
    /// Not placed: no cgroup was given.
    None,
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

fn os_error(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// A descriptor of `fd` at [`HIGH_FD`] or above, close-on-exec; `fd` is closed.
fn high(fd: OwnedFd) -> Result<OwnedFd, String> {
    // SAFETY: duplicating a descriptor this function owns; the result is checked.
    let new = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, HIGH_FD) };
    if new < 0 {
        return Err(os_error("cannot duplicate a descriptor"));
    }
    // SAFETY: `new` is a fresh descriptor owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(new) })
}

fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors `pipe2` writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(os_error("cannot create a pipe"));
    }
    // SAFETY: both descriptors were just created and are owned by nothing else.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn open(path: &Path, flags: libc::c_int) -> Result<OwnedFd, String> {
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("{} contains a NUL byte", path.display()))?;
    // SAFETY: `c` is a valid NUL-terminated path; the result is checked.
    let fd = unsafe { libc::open(c.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(os_error(&format!("cannot open {}", path.display())));
    }
    // SAFETY: a fresh descriptor owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn set_nonblocking(fd: RawFd) -> Result<(), String> {
    // SAFETY: reading and setting the status flags of a descriptor the caller owns.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(os_error("cannot make a descriptor non-blocking"));
        }
    }
    Ok(())
}

/// What the child needs, all prepared before the clone.
struct Plan {
    executable: CString,
    argv: Vec<CString>,
    null: OwnedFd,
    stderr: OwnedFd,
    socket: OwnedFd,
    /// The write end of the pipe on which the child reports a failure (an errno) before
    /// the host runs; closed by a successful `execve`.
    report: OwnedFd,
    /// `cgroup.procs` of the cgroup, for a child that must move itself.
    procs: Option<OwnedFd>,
}

/// Starts `executable` with `args` as a plugin host: an empty environment, stdin and
/// stdout on `/dev/null`, stderr on a pipe the caller reads, the socket as descriptor
/// 3, and every other descriptor closed. With `cgroup`, the host starts inside that
/// cgroup directory. Blocks until the host executed or failed to: call it from a worker
/// thread, never from a CEF thread.
pub fn launch(executable: &Path, args: &[String], cgroup: Option<&Path>) -> Result<Child, String> {
    let (ours, theirs) =
        UnixStream::pair().map_err(|e| format!("cannot create a socket pair: {e}"))?;
    let (stderr_read, stderr_write) = pipe()?;
    let (report_read, report_write) = pipe()?;
    let mut argv = vec![
        CString::new(executable.as_os_str().as_bytes())
            .map_err(|_| format!("{} contains a NUL byte", executable.display()))?,
    ];
    for arg in args {
        argv.push(
            CString::new(arg.as_str())
                .map_err(|_| "an argument contains a NUL byte".to_string())?,
        );
    }
    let plan = Plan {
        executable: argv[0].clone(),
        argv,
        null: high(open(Path::new("/dev/null"), libc::O_RDWR)?)?,
        stderr: high(stderr_write)?,
        socket: high(OwnedFd::from(theirs))?,
        report: high(report_write)?,
        procs: None,
    };
    let dir = match cgroup {
        Some(path) => Some(open(path, libc::O_RDONLY | libc::O_DIRECTORY)?),
        None => None,
    };
    let (pid, pidfd, placement) = match &dir {
        Some(dir) => match clone(&plan, Some(dir.as_raw_fd()))? {
            Ok((pid, pidfd)) => (pid, pidfd, Placement::Cloned),
            // The kernel does not know `CLONE_INTO_CGROUP` (before 5.7) or refuses it
            // for this cgroup: the child moves itself before executing.
            Err(libc::EINVAL | libc::E2BIG | libc::EOPNOTSUPP) => {
                let path = cgroup.map(|c| c.join("cgroup.procs")).unwrap_or_default();
                let plan = Plan {
                    procs: Some(high(open(&path, libc::O_WRONLY)?)?),
                    ..plan
                };
                let started = clone(&plan, None)?.map_err(|errno| {
                    format!(
                        "cannot start a process: {}",
                        std::io::Error::from_raw_os_error(errno)
                    )
                })?;
                return finish(
                    started,
                    plan,
                    ours,
                    stderr_read,
                    report_read,
                    Placement::Moved,
                );
            }
            Err(errno) => {
                return Err(format!(
                    "cannot start a process in {}: {}",
                    cgroup.map(|c| c.display().to_string()).unwrap_or_default(),
                    std::io::Error::from_raw_os_error(errno)
                ));
            }
        },
        None => {
            let (pid, pidfd) = clone(&plan, None)?.map_err(|errno| {
                format!(
                    "cannot start a process: {}",
                    std::io::Error::from_raw_os_error(errno)
                )
            })?;
            (pid, pidfd, Placement::None)
        }
    };
    finish(
        (pid, pidfd),
        plan,
        ours,
        stderr_read,
        report_read,
        placement,
    )
}

/// The parent's side after the clone: closes the child's descriptors, waits for the
/// child to execute the host or report why it could not.
fn finish(
    (pid, pidfd): (libc::pid_t, OwnedFd),
    plan: Plan,
    ours: UnixStream,
    stderr: OwnedFd,
    report: OwnedFd,
    placement: Placement,
) -> Result<Child, String> {
    drop(plan);
    let mut errno = [0u8; 4];
    let mut report = File::from(report);
    let mut read = 0;
    while read < errno.len() {
        match report.read(&mut errno[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("cannot read the start report: {e}")),
        }
    }
    if read > 0 {
        let mut status = 0;
        // SAFETY: reaping our own child, which exits right after its report.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        let error = std::io::Error::from_raw_os_error(i32::from_ne_bytes(errno));
        return Err(format!("cannot execute the plugin host: {error}"));
    }
    set_nonblocking(ours.as_raw_fd())?;
    set_nonblocking(stderr.as_raw_fd())?;
    Ok(Child {
        pid,
        pidfd,
        socket: ours,
        stderr: File::from(stderr),
        placement,
    })
}

/// `clone3` with a process descriptor and, with `cgroup`, into that cgroup. The outer
/// `Err` is a failure to even try; the inner one the kernel's errno.
#[allow(clippy::type_complexity)]
fn clone(
    plan: &Plan,
    cgroup: Option<RawFd>,
) -> Result<Result<(libc::pid_t, OwnedFd), i32>, String> {
    let mut argv: Vec<*const libc::c_char> = plan.argv.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    let envp: [*const libc::c_char; 1] = [std::ptr::null()];
    let mut pidfd: libc::c_int = -1;
    let mut args = CloneArgs {
        flags: CLONE_PIDFD,
        pidfd: &mut pidfd as *mut libc::c_int as u64,
        exit_signal: libc::SIGCHLD as u64,
        ..Default::default()
    };
    if let Some(fd) = cgroup {
        args.flags |= CLONE_INTO_CGROUP;
        args.cgroup = fd as u64;
    }
    let null = plan.null.as_raw_fd();
    let stderr = plan.stderr.as_raw_fd();
    let socket = plan.socket.as_raw_fd();
    let report = plan.report.as_raw_fd();
    let procs = plan.procs.as_ref().map(|p| p.as_raw_fd());
    // SAFETY: `clone3` without `CLONE_VM` gives the child a copy of this address space,
    // as `fork` does. The child runs `child`, which only makes system calls on memory
    // prepared above and never returns; the parent checks the result.
    let pid = unsafe {
        libc::syscall(
            libc::SYS_clone3,
            &mut args as *mut CloneArgs,
            std::mem::size_of::<CloneArgs>(),
        )
    };
    if pid == 0 {
        // SAFETY: in the child; see `child`.
        unsafe {
            child(
                &plan.executable,
                &argv,
                &envp,
                null,
                stderr,
                socket,
                report,
                procs,
            )
        }
    }
    if pid < 0 {
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if errno == libc::ENOSYS {
            return Err("plugin hosts need Linux 5.3 or later (clone3 is missing)".to_string());
        }
        return Ok(Err(errno));
    }
    // SAFETY: the kernel stored a fresh process descriptor for the child in `pidfd`.
    let pidfd = unsafe { OwnedFd::from_raw_fd(pidfd) };
    Ok(Ok((pid as libc::pid_t, pidfd)))
}

/// The child between the clone and `execve`: system calls only, on prepared memory.
/// Reports an errno on `report` and exits with 127 if anything fails.
///
/// # Safety
/// Must only be called in the child of `clone`, with pointers into memory prepared
/// before the clone.
#[allow(clippy::too_many_arguments)]
unsafe fn child(
    executable: &CString,
    argv: &[*const libc::c_char],
    envp: &[*const libc::c_char; 1],
    null: RawFd,
    stderr: RawFd,
    socket: RawFd,
    report: RawFd,
    procs: Option<RawFd>,
) -> ! {
    // SAFETY: only async-signal-safe system calls follow, on descriptors and memory
    // prepared before the clone.
    unsafe {
        let fail = || -> ! {
            let errno = *libc::__errno_location();
            let bytes = errno.to_ne_bytes();
            libc::write(report, bytes.as_ptr().cast(), bytes.len());
            libc::_exit(127)
        };
        // The browser's signal mask and ignored signals would otherwise be inherited.
        let empty: libc::sigset_t = std::mem::zeroed();
        if libc::syscall(
            libc::SYS_rt_sigprocmask,
            libc::SIG_SETMASK,
            &empty as *const libc::sigset_t,
            0usize,
            8usize,
        ) != 0
        {
            fail();
        }
        let mut default: libc::sigaction = std::mem::zeroed();
        default.sa_sigaction = libc::SIG_DFL;
        if libc::sigaction(libc::SIGPIPE, &default, std::ptr::null_mut()) != 0 {
            fail();
        }
        if let Some(procs) = procs
            && libc::write(procs, b"0".as_ptr().cast(), 1) != 1
        {
            fail();
        }
        for (from, to) in [(null, 0), (null, 1), (stderr, 2), (socket, 3)] {
            if libc::dup2(from, to) < 0 {
                fail();
            }
        }
        // Every other inherited descriptor is closed, except the report pipe, which
        // `execve` closes (close-on-exec). The host closes them again itself; a kernel
        // without `close_range` (before 5.9) leaves that to the host.
        libc::syscall(libc::SYS_close_range, 4u32, (report - 1) as u32, 0u32);
        libc::syscall(libc::SYS_close_range, (report + 1) as u32, u32::MAX, 0u32);
        libc::execve(executable.as_ptr(), argv.as_ptr(), envp.as_ptr());
        fail()
    }
}

/// Where Yama's ptrace setting is (`Documentation/admin-guide/LSM/Yama.rst`).
pub const PTRACE_SCOPE: &str = "/proc/sys/kernel/yama/ptrace_scope";

/// The process tracing the one whose `/proc/<pid>/status` text is `status` (its
/// `TracerPid`), or `None` when nothing traces it.
///
/// # Errors
/// No `TracerPid` line, or one that is not a number: the caller cannot tell, and must
/// treat the process as traced.
pub fn tracer_pid(status: &str) -> Result<Option<u32>, String> {
    let value = status
        .lines()
        .find_map(|line| line.strip_prefix("TracerPid:"))
        .ok_or_else(|| "its status has no TracerPid".to_string())?;
    match value.trim().parse::<u32>() {
        Ok(0) => Ok(None),
        Ok(pid) => Ok(Some(pid)),
        Err(_) => Err(format!(
            "its status has an unreadable TracerPid {:?}",
            value.trim()
        )),
    }
}

/// Why the host `pid` cannot be trusted with a plugin, or `None` when nothing traces it.
/// Asked when the host says `ready`, which it sends only after sealing its sandbox
/// (non-dumpable from then on): until then another process of the user may have
/// attached to it, and a tracer that is still attached keeps control of it.
/// `read_status` reads `/proc/<pid>/status`; the host is an unreaped child, so its pid
/// cannot name another process. A status that cannot be read or understood counts as
/// traced.
pub fn traced(
    pid: libc::pid_t,
    read_status: impl Fn(&Path) -> std::io::Result<String>,
) -> Option<String> {
    let path = format!("/proc/{pid}/status");
    let status = match read_status(Path::new(&path)) {
        Ok(status) => status,
        Err(e) => {
            return Some(format!(
                "whether it is traced cannot be told: cannot read {path}: {e}"
            ));
        }
    };
    match tracer_pid(&status) {
        Ok(None) => None,
        Ok(Some(tracer)) => Some(format!("process {tracer} was tracing it")),
        Err(e) => Some(format!("whether it is traced cannot be told: {e}")),
    }
}

/// The warning for Yama's setting `value` (the text of [`PTRACE_SCOPE`], `None` when the
/// file does not exist): with 0, or without Yama, any process of the user may attach
/// to a plugin host in the moment between its start and its sandbox, and take over its
/// connection to the browser with the plugin's grants.
pub fn ptrace_scope_warning(value: Option<&str>) -> Option<String> {
    let risk = "any program of yours can attach to a plugin host before its sandbox is in place and act with the plugin's permissions; the browser kills a host it finds traced, but not one that was let go in time";
    match value.map(str::trim) {
        None => Some(format!(
            "the kernel has no Yama ptrace restrictions ({PTRACE_SCOPE} is missing): {risk}"
        )),
        Some("0") => Some(format!("kernel.yama.ptrace_scope is 0: {risk}")),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "Name:\tplugin-host\nUmask:\t0022\nState:\tS (sleeping)\nTgid:\t4242\nPid:\t4242\nPPid:\t100\nTracerPid:\t0\nUid:\t1000\t1000\t1000\t1000\n";

    #[test]
    fn an_untraced_host_is_trusted_and_a_traced_one_names_its_tracer() {
        assert_eq!(tracer_pid(STATUS), Ok(None));
        let traced_status = STATUS.replace("TracerPid:\t0", "TracerPid:\t31337");
        assert_eq!(tracer_pid(&traced_status), Ok(Some(31337)));
        assert_eq!(traced(4242, |_| Ok(STATUS.to_string())), None);
        let reason = traced(4242, |_| Ok(traced_status.clone())).unwrap();
        assert!(reason.contains("process 31337"), "{reason}");
    }

    #[test]
    fn a_status_that_cannot_be_read_or_understood_counts_as_traced() {
        for status in [
            "",
            "Name:\tplugin-host\nPid:\t4242\n",
            "TracerPid:\t\n",
            "TracerPid:\t-1\n",
            "TracerPid:\tabc\n",
            "TracerPid:\t99999999999\n",
            // Only a line that starts with the field counts.
            "XTracerPid:\t0\n",
            " TracerPid:\t0\n",
        ] {
            assert!(tracer_pid(status).is_err(), "{status:?}");
            let reason = traced(4242, |_| Ok(status.to_string())).unwrap();
            assert!(reason.contains("cannot be told"), "{status:?}: {reason}");
        }
        let reason = traced(4242, |path| {
            assert_eq!(path, Path::new("/proc/4242/status"));
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        })
        .unwrap();
        assert!(reason.contains("cannot read /proc/4242/status"), "{reason}");
    }

    #[test]
    fn the_first_tracer_line_counts() {
        let status = "TracerPid:\t0\nTracerPid:\t5\n";
        assert_eq!(tracer_pid(status), Ok(None));
        let status = "TracerPid:\t5\nTracerPid:\t0\n";
        assert_eq!(tracer_pid(status), Ok(Some(5)));
    }

    #[test]
    fn a_ptrace_scope_of_zero_or_no_yama_is_warned_about() {
        assert!(
            ptrace_scope_warning(Some("0\n"))
                .unwrap()
                .contains("ptrace_scope is 0")
        );
        assert!(ptrace_scope_warning(None).unwrap().contains("no Yama"));
        for value in ["1\n", "2", "3\n"] {
            assert_eq!(ptrace_scope_warning(Some(value)), None, "{value}");
        }
    }

    #[test]
    fn a_real_child_reads_as_untraced() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let pid = child.id() as libc::pid_t;
        let result = traced(pid, |p| std::fs::read_to_string(p));
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(result, None);
    }

    #[test]
    fn a_missing_executable_is_reported_not_run() {
        let error = launch(Path::new("/nonexistent/plugin-host"), &[], None).unwrap_err();
        assert!(error.contains("cannot execute the plugin host"), "{error}");
        assert!(error.contains("No such file"), "{error}");
    }

    #[test]
    fn the_child_gets_only_its_four_descriptors_and_an_empty_environment() {
        // A shell that reports what it got on the socket: descriptors and environment.
        let script = "ls /proc/self/fd >&3; env >&3";
        let child = launch(
            Path::new("/bin/sh"),
            &["-c".to_string(), script.to_string()],
            None,
        )
        .unwrap();
        assert_eq!(child.placement, Placement::None);
        let mut socket = child.socket;
        socket.set_nonblocking(false).unwrap();
        let mut out = String::new();
        socket.read_to_string(&mut out).unwrap();
        let mut status = 0;
        // SAFETY: reaping this test's own child.
        unsafe { libc::waitpid(child.pid, &mut status, 0) };
        let lines: Vec<&str> = out.lines().collect();
        // `ls` sees 0 to 3 and the directory it reads; the environment is the shell's
        // own few variables at most (`PWD`, `SHLVL`, `_`), nothing of ours.
        let fds: Vec<u32> = lines.iter().filter_map(|l| l.parse().ok()).collect();
        assert!(fds.starts_with(&[0, 1, 2, 3]), "{out}");
        assert!(fds.len() <= 5, "{out}");
        assert!(!out.contains("HOME="), "{out}");
        assert!(!out.contains("PATH=/usr"), "{out}");
    }
}
