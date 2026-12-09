//! Whether the source browser is running on its profile.
//!
//! The importer reads only closed profiles: a running browser keeps changes in memory
//! and in its databases' logs, and removing secrets from a profile it has open would be
//! undone or corrupt it. Both families leave a symbolic link while they run:
//! - Chromium: `SingletonLock` in the user data directory, pointing at
//!   `<hostname>-<pid>` (`chrome/browser/process_singleton_posix.cc`).
//! - Firefox: `lock` in the profile directory, pointing at `<address>:+<pid>`
//!   (`profile/dirserviceprovider/nsProfileLock.cpp`).
//!
//! A link left behind by a crash names a process that no longer exists, which is not a
//! running browser. Whether a process exists and the host name are passed in.

use crate::sources::{Family, Profile};
use std::path::Path;

/// Who holds a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    Nobody,
    /// A running process of this machine.
    Process(u32),
    /// A process of another machine (the profile is on a shared disk).
    OtherHost(String),
    /// A lock this module cannot read; treated as held.
    Unreadable,
}

impl Holder {
    pub fn is_free(&self) -> bool {
        *self == Holder::Nobody
    }
}

/// Who holds `profile`, given whether a process id is alive and this machine's name.
pub fn holder(profile: &Profile, alive: &dyn Fn(u32) -> bool, hostname: &str) -> Holder {
    match profile.browser.family {
        Family::Chromium => chromium(&profile.root.join("SingletonLock"), alive, hostname),
        Family::Firefox => firefox(&profile.dir.join("lock"), alive),
    }
}

fn link_target(path: &Path) -> Option<Result<String, ()>> {
    match std::fs::read_link(path) {
        Ok(target) => Some(target.into_os_string().into_string().map_err(|_| ())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        // Something else than a link (or unreadable) where the lock should be.
        Err(_) => Some(Err(())),
    }
}

fn chromium(path: &Path, alive: &dyn Fn(u32) -> bool, hostname: &str) -> Holder {
    let target = match link_target(path) {
        None => return Holder::Nobody,
        Some(Err(())) => return Holder::Unreadable,
        Some(Ok(t)) => t,
    };
    let Some((host, pid)) = target.rsplit_once('-') else {
        return Holder::Unreadable;
    };
    let Ok(pid) = pid.parse::<u32>() else {
        return Holder::Unreadable;
    };
    if host != hostname {
        return Holder::OtherHost(host.chars().filter(|c| !c.is_control()).take(64).collect());
    }
    if pid > 0 && alive(pid) {
        Holder::Process(pid)
    } else {
        Holder::Nobody
    }
}

fn firefox(path: &Path, alive: &dyn Fn(u32) -> bool) -> Holder {
    let target = match link_target(path) {
        None => return Holder::Nobody,
        Some(Err(())) => return Holder::Unreadable,
        Some(Ok(t)) => t,
    };
    let Some((_, pid)) = target.rsplit_once(':') else {
        return Holder::Unreadable;
    };
    let Ok(pid) = pid.trim_start_matches('+').parse::<u32>() else {
        return Holder::Unreadable;
    };
    if pid > 0 && alive(pid) {
        Holder::Process(pid)
    } else {
        Holder::Nobody
    }
}

/// Whether process `pid` exists on this machine (Linux: `/proc/<pid>`).
pub fn process_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// This machine's host name, as Chromium writes it into its lock.
pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is valid for `buf.len()` bytes; gethostname writes at most that
    // many and the result is read only up to the first NUL inside the buffer.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return String::new();
    }
    let name = std::ffi::CStr::from_bytes_until_nul(&buf).map_or(buf.as_slice(), |c| c.to_bytes());
    String::from_utf8_lossy(name).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::temp_dir;
    use crate::sources::{BROWSERS, Install};
    use std::os::unix::fs::symlink;

    fn profile(family: Family, root: &Path) -> Profile {
        let browser = BROWSERS.iter().find(|b| b.family == family).unwrap();
        Profile {
            browser,
            install: Install::System,
            root: root.to_path_buf(),
            dir: root.join("p"),
            name: String::new(),
        }
    }

    #[test]
    fn a_chromium_lock_names_host_and_process() {
        let root = temp_dir("lock-c");
        std::fs::create_dir_all(root.join("p")).unwrap();
        let p = profile(Family::Chromium, &root);
        let alive = |pid| pid == 42;
        assert_eq!(holder(&p, &alive, "box"), Holder::Nobody);
        symlink("box-42", root.join("SingletonLock")).unwrap();
        assert_eq!(holder(&p, &alive, "box"), Holder::Process(42));
        // A stale lock after a crash.
        assert_eq!(holder(&p, &|_| false, "box"), Holder::Nobody);
        // Host names may contain dashes; the pid is after the last one.
        std::fs::remove_file(root.join("SingletonLock")).unwrap();
        symlink("my-box-42", root.join("SingletonLock")).unwrap();
        assert_eq!(holder(&p, &alive, "my-box"), Holder::Process(42));
        assert_eq!(
            holder(&p, &alive, "other"),
            Holder::OtherHost("my-box".into())
        );
        for bad in ["nopid", "box-", "box-x", "box-4 2"] {
            std::fs::remove_file(root.join("SingletonLock")).unwrap();
            symlink(bad, root.join("SingletonLock")).unwrap();
            assert_eq!(holder(&p, &alive, "box"), Holder::Unreadable, "{bad}");
        }
        std::fs::remove_file(root.join("SingletonLock")).unwrap();
        std::fs::write(root.join("SingletonLock"), "file").unwrap();
        assert_eq!(holder(&p, &alive, "box"), Holder::Unreadable);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_firefox_lock_names_the_process() {
        let root = temp_dir("lock-f");
        std::fs::create_dir_all(root.join("p")).unwrap();
        let p = profile(Family::Firefox, &root);
        let alive = |pid| pid == 7;
        assert!(holder(&p, &alive, "h").is_free());
        symlink("127.0.1.1:+7", root.join("p/lock")).unwrap();
        assert_eq!(holder(&p, &alive, "h"), Holder::Process(7));
        assert_eq!(holder(&p, &|_| false, "h"), Holder::Nobody);
        std::fs::remove_file(root.join("p/lock")).unwrap();
        symlink("garbage", root.join("p/lock")).unwrap();
        assert_eq!(holder(&p, &alive, "h"), Holder::Unreadable);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn this_process_is_alive() {
        assert!(process_alive(std::process::id()));
        assert!(!hostname().is_empty());
    }
}
