//! Experiment, not for merge: runs the browser process in a user namespace of its own
//! with a private mount namespace, and mounts a size-limited tmpfs over one container's
//! profile directory (`<root>/container-<id>`), so that CEF gets a real child directory
//! of `root_cache_path` whose files never reach the disk.
//!
//! Enabled only by `--spike-private-mount=<container id>`, which `guard` refuses on the
//! real profile. The namespaces must be entered while the process has a single thread
//! (`unshare(CLONE_NEWUSER)` fails otherwise) and before CEF starts any process, so that
//! the zygotes, renderers, GPU and utility processes inherit them instead of entering
//! them again (they are started with `--type=` and never call this).

use std::path::Path;

/// Size limit of the container's tmpfs.
const TMPFS_SIZE: &str = "256m";

/// Enters a new user namespace (the process's own uid and gid mapped to themselves,
/// `setgroups` denied) and a new mount namespace whose mounts are all made private, then
/// mounts a tmpfs (mode 0700) at `<root>/container-<id>` and drops every capability the
/// new user namespace gave the process.
///
/// # Errors
/// A step the kernel refused, named with the OS error; the browser must not start then.
#[cfg(target_os = "linux")]
pub fn enter(root: &Path, id: u32) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_ulong, c_void};
    unsafe extern "C" {
        fn unshare(flags: c_int) -> c_int;
        fn mount(
            source: *const c_char,
            target: *const c_char,
            fstype: *const c_char,
            flags: c_ulong,
            data: *const c_void,
        ) -> c_int;
        fn getuid() -> u32;
        fn getgid() -> u32;
        fn capset(header: *const c_void, data: *const c_void) -> c_int;
    }
    const CLONE_NEWNS: c_int = 0x0002_0000;
    const CLONE_NEWUSER: c_int = 0x1000_0000;
    const MS_NOSUID: c_ulong = 2;
    const MS_NODEV: c_ulong = 4;
    const MS_NOEXEC: c_ulong = 8;
    const MS_REC: c_ulong = 16384;
    const MS_PRIVATE: c_ulong = 1 << 18;
    const LINUX_CAPABILITY_VERSION_3: u32 = 0x2008_0522;

    let threads = std::fs::read_dir("/proc/self/task")
        .map_err(|e| format!("cannot read /proc/self/task: {e}"))?
        .count();
    if threads != 1 {
        return Err(format!(
            "cannot enter a private mount namespace: the process has {threads} threads, not 1"
        ));
    }
    let target = root.join(format!("container-{id}"));
    match std::fs::create_dir(&target) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("cannot create {}: {e}", target.display())),
    }
    // SAFETY: getuid and getgid take no arguments and cannot fail.
    let (uid, gid) = unsafe { (getuid(), getgid()) };
    // SAFETY: unshare takes flags only; the process is single-threaded (checked above),
    // as CLONE_NEWUSER requires.
    if unsafe { unshare(CLONE_NEWUSER | CLONE_NEWNS) } != 0 {
        return Err(format!(
            "cannot enter a new user and mount namespace: {}",
            std::io::Error::last_os_error()
        ));
    }
    let write = |path: &str, value: String| {
        std::fs::write(path, &value).map_err(|e| format!("cannot write {value:?} to {path}: {e}"))
    };
    write("/proc/self/setgroups", "deny".into())?;
    write("/proc/self/uid_map", format!("{uid} {uid} 1"))?;
    write("/proc/self/gid_map", format!("{gid} {gid} 1"))?;
    let root_dir = CString::new("/").map_err(|e| e.to_string())?;
    // SAFETY: valid NUL-terminated path; null source, type and data are allowed when
    // only changing propagation.
    if unsafe {
        mount(
            std::ptr::null(),
            root_dir.as_ptr(),
            std::ptr::null(),
            MS_REC | MS_PRIVATE,
            std::ptr::null(),
        )
    } != 0
    {
        return Err(format!(
            "cannot make the mounts private: {}",
            std::io::Error::last_os_error()
        ));
    }
    let target_c = CString::new(target.as_os_str().as_encoded_bytes())
        .map_err(|_| format!("{} contains a NUL byte", target.display()))?;
    let source = CString::new("tmpfs").map_err(|e| e.to_string())?;
    let options =
        CString::new(format!("mode=0700,size={TMPFS_SIZE}")).map_err(|e| e.to_string())?;
    // SAFETY: all pointers are valid NUL-terminated strings that outlive the call.
    if unsafe {
        mount(
            source.as_ptr(),
            target_c.as_ptr(),
            source.as_ptr(),
            MS_NOSUID | MS_NODEV | MS_NOEXEC,
            options.as_ptr().cast(),
        )
    } != 0
    {
        return Err(format!(
            "cannot mount a tmpfs at {}: {}",
            target.display(),
            std::io::Error::last_os_error()
        ));
    }
    #[repr(C)]
    struct CapHeader {
        version: u32,
        pid: c_int,
    }
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct CapData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    let header = CapHeader {
        version: LINUX_CAPABILITY_VERSION_3,
        pid: 0,
    };
    let data = [CapData::default(); 2];
    // SAFETY: capset reads one header and two data structs (version 3), both valid for
    // the call; empty sets only ever lower the process's capabilities.
    if unsafe { capset((&header as *const CapHeader).cast(), data.as_ptr().cast()) } != 0 {
        return Err(format!(
            "cannot drop the capabilities of the new user namespace: {}",
            std::io::Error::last_os_error()
        ));
    }
    eprintln!(
        "warning: spike: in a private user and mount namespace, tmpfs at {}",
        target.display()
    );
    Ok(())
}

/// Private mount namespaces exist only on Linux.
#[cfg(not(target_os = "linux"))]
pub fn enter(_root: &Path, _id: u32) -> Result<(), String> {
    Err(format!(
        "a private mount namespace is not supported on {}",
        std::env::consts::OS
    ))
}
