//! Memory for long-lived key material: a page of its own, locked in RAM, left out of
//! core dumps and wiped in forked children.
//!
//! A keyring's master secret stays in memory for as long as the keyring is unlocked,
//! possibly hours. Ordinary heap memory can be written to swap (where it outlives the
//! process), lands in core dumps, and is copied into a child between `fork` and `exec`.
//! On Linux each [`LockedArray`] therefore gets its own anonymous mapping: `mlock` keeps
//! it out of swap, `MADV_DONTDUMP` out of core dumps, and `MADV_WIPEONFORK` reads as
//! zeroes in a forked child. One page per secret, because `mlock` does not nest: two
//! secrets on one page would unlock each other's page when the first is dropped.
//!
//! Locking can fail (the `RLIMIT_MEMLOCK` limit, usually 8 MiB, or a kernel without
//! one of the advice flags); the secret then still works and [`LockedArray::protected`]
//! says it is not protected, so the browser can say so.
//!
//! On Windows each secret gets committed pages of its own from `VirtualAlloc`, locked
//! with `VirtualLock`, which keeps them out of the page file; locking fails beyond the
//! process's minimum working set (about 200 KiB by default, a few dozen secrets). Windows
//! has no equivalent of `MADV_DONTDUMP` for every kind of dump and no `fork`, so there
//! `protected` means locked. Writing a full dump of the process needs `PROCESS_VM_READ`
//! on it (`MiniDumpWriteDump`), the same access that reads the secret directly, and
//! Windows Error Reporting keeps full local dumps only when an administrator configured
//! them (`LocalDumps` under `HKEY_LOCAL_MACHINE`).
//!
//! On other platforms the secret lives on the heap and is never reported as protected.
//!
//! Swap encrypted with a per-boot key, or none at all, makes the `mlock` part moot; it
//! matters with swap on disk or with zram written back to disk.

#![allow(unsafe_code)]

use std::fmt;
use std::ops::{Deref, DerefMut};

use zeroize::Zeroize;

/// `N` bytes of key material on a page of their own (see the module documentation).
/// Zeroed when dropped; not `Clone`.
pub(crate) struct LockedArray<const N: usize> {
    storage: Storage<N>,
}

enum Storage<const N: usize> {
    #[cfg(target_os = "linux")]
    Page(linux::Page),
    #[cfg(windows)]
    Page(windows::Page),
    Heap(Box<[u8; N]>),
}

impl<const N: usize> LockedArray<N> {
    /// A zeroed array, on a locked page when the platform allows it.
    pub(crate) fn new() -> Self {
        #[cfg(target_os = "linux")]
        if let Some(page) = linux::Page::new(N) {
            return Self {
                storage: Storage::Page(page),
            };
        }
        #[cfg(windows)]
        if let Some(page) = windows::Page::new(N) {
            return Self {
                storage: Storage::Page(page),
            };
        }
        Self {
            storage: Storage::Heap(Box::new([0u8; N])),
        }
    }

    /// Whether the bytes are locked in RAM and left out of core dumps.
    pub(crate) fn protected(&self) -> bool {
        match &self.storage {
            #[cfg(target_os = "linux")]
            Storage::Page(page) => page.locked && page.dont_dump,
            #[cfg(windows)]
            Storage::Page(page) => page.locked,
            Storage::Heap(_) => false,
        }
    }
}

impl<const N: usize> Deref for LockedArray<N> {
    type Target = [u8; N];

    fn deref(&self) -> &[u8; N] {
        match &self.storage {
            #[cfg(any(target_os = "linux", windows))]
            // SAFETY: the mapping is at least N bytes (`Page::new(N)`), page-aligned, owned
            // exclusively by this value and alive until it is dropped; `[u8; N]` has
            // alignment 1 and every bit pattern is valid.
            Storage::Page(page) => unsafe { &*page.ptr.cast::<[u8; N]>() },
            Storage::Heap(bytes) => bytes,
        }
    }
}

impl<const N: usize> DerefMut for LockedArray<N> {
    fn deref_mut(&mut self) -> &mut [u8; N] {
        match &mut self.storage {
            #[cfg(any(target_os = "linux", windows))]
            // SAFETY: as in `deref`; `&mut self` guarantees exclusive access.
            Storage::Page(page) => unsafe { &mut *page.ptr.cast::<[u8; N]>() },
            Storage::Heap(bytes) => bytes,
        }
    }
}

impl<const N: usize> Drop for LockedArray<N> {
    fn drop(&mut self) {
        // Volatile writes, so the wipe is not optimized away; the page itself is
        // unmapped by `Page`'s own drop afterwards.
        self.deref_mut().zeroize();
    }
}

impl<const N: usize> fmt::Debug for LockedArray<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LockedArray([redacted])")
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::raw::{c_int, c_long, c_void};
    use std::ptr;

    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
        fn mlock(addr: *const c_void, len: usize) -> c_int;
        fn munlock(addr: *const c_void, len: usize) -> c_int;
        fn madvise(addr: *mut c_void, len: usize, advice: c_int) -> c_int;
        fn sysconf(name: c_int) -> c_long;
    }

    // Values from the Linux UAPI headers (asm-generic/mman-common.h, mman.h) and glibc's
    // unistd.h; identical on every architecture Linux and the browser support.
    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_PRIVATE: c_int = 0x02;
    const MAP_ANONYMOUS: c_int = 0x20;
    const MADV_DONTDUMP: c_int = 16;
    const MADV_WIPEONFORK: c_int = 18;
    const SC_PAGESIZE: c_int = 30;

    /// An anonymous private mapping of whole pages.
    pub(super) struct Page {
        pub(super) ptr: *mut u8,
        len: usize,
        pub(super) locked: bool,
        pub(super) dont_dump: bool,
    }

    // SAFETY: the mapping is owned by exactly one `Page` and accessed only through it
    // (`LockedArray` hands out references bound to its own borrow), so moving it to
    // another thread moves the only access path with it.
    unsafe impl Send for Page {}
    // SAFETY: shared references only read the bytes; writes need `&mut`.
    unsafe impl Sync for Page {}

    impl Page {
        /// Maps whole pages for at least `size` bytes and protects them; `None` if the
        /// mapping itself fails (the caller falls back to the heap).
        pub(super) fn new(size: usize) -> Option<Page> {
            // SAFETY: sysconf only reads a system value.
            let page = unsafe { sysconf(SC_PAGESIZE) };
            let page = usize::try_from(page).ok().filter(|&p| p > 0)?;
            let len = size.div_ceil(page).max(1) * page;
            // SAFETY: an anonymous private mapping at an address the kernel chooses
            // touches no existing memory; failure is MAP_FAILED, checked below.
            let ptr = unsafe {
                mmap(
                    ptr::null_mut(),
                    len,
                    PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if ptr as isize == -1 || ptr.is_null() {
                return None;
            }
            // SAFETY: `ptr..ptr + len` is the mapping just created and owned here.
            let locked = unsafe { mlock(ptr, len) } == 0;
            // SAFETY: as above; advice only changes how the kernel treats the range.
            let dont_dump = unsafe { madvise(ptr, len, MADV_DONTDUMP) } == 0;
            // SAFETY: as above. Best effort: kernels before 4.14 do not know it, and it
            // only matters between a fork and the exec that follows.
            let _ = unsafe { madvise(ptr, len, MADV_WIPEONFORK) };
            Some(Page {
                ptr: ptr.cast(),
                len,
                locked,
                dont_dump,
            })
        }
    }

    impl Drop for Page {
        fn drop(&mut self) {
            // SAFETY: the range is this page's own mapping, no reference to it outlives
            // `self` (the owning `LockedArray` zeroed it before this drop runs), and it is
            // unmapped exactly once.
            unsafe {
                if self.locked {
                    munlock(self.ptr.cast(), self.len);
                }
                munmap(self.ptr.cast(), self.len);
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::ptr;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(address: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
        fn VirtualFree(address: *mut c_void, size: usize, kind: u32) -> i32;
        fn VirtualLock(address: *mut c_void, size: usize) -> i32;
        fn VirtualUnlock(address: *mut c_void, size: usize) -> i32;
    }

    // Values from the Windows SDK (winnt.h).
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_RELEASE: u32 = 0x8000;
    const PAGE_READWRITE: u32 = 0x04;
    /// The page size of every architecture Windows runs on that the browser supports
    /// (x86-64 and ARM64); `VirtualAlloc` rounds up to whole pages anyway.
    const PAGE_LEN: usize = 4096;

    /// Committed pages of their own, from `VirtualAlloc`.
    pub(super) struct Page {
        pub(super) ptr: *mut u8,
        len: usize,
        pub(super) locked: bool,
    }

    // SAFETY: as for the Linux page: the allocation is owned by exactly one `Page` and
    // accessed only through it.
    unsafe impl Send for Page {}
    // SAFETY: shared references only read the bytes; writes need `&mut`.
    unsafe impl Sync for Page {}

    impl Page {
        /// Commits whole pages for at least `size` bytes and locks them; `None` if the
        /// allocation itself fails (the caller falls back to the heap).
        pub(super) fn new(size: usize) -> Option<Page> {
            let len = size.div_ceil(PAGE_LEN).max(1) * PAGE_LEN;
            // SAFETY: a new reservation at an address the system chooses touches no
            // existing memory; failure is null, checked below.
            let ptr = unsafe {
                VirtualAlloc(
                    ptr::null_mut(),
                    len,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            };
            if ptr.is_null() {
                return None;
            }
            // SAFETY: `ptr..ptr + len` is the allocation just made and owned here.
            let locked = unsafe { VirtualLock(ptr, len) } != 0;
            Some(Page {
                ptr: ptr.cast(),
                len,
                locked,
            })
        }
    }

    impl Drop for Page {
        fn drop(&mut self) {
            // SAFETY: the range is this page's own allocation, no reference to it
            // outlives `self` (the owning `LockedArray` zeroed it before this drop runs),
            // and it is released exactly once; MEM_RELEASE takes size 0.
            unsafe {
                if self.locked {
                    VirtualUnlock(self.ptr.cast(), self.len);
                }
                VirtualFree(self.ptr.cast(), 0, MEM_RELEASE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_and_changes_its_bytes() {
        let mut array = LockedArray::<64>::new();
        assert_eq!(*array, [0u8; 64]);
        array.copy_from_slice(&[7u8; 64]);
        assert_eq!(array[63], 7);
        let moved = std::thread::spawn(move || array[0]).join().unwrap();
        assert_eq!(moved, 7);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn each_secret_gets_a_page_of_its_own_that_is_locked_and_left_out_of_dumps() {
        let first = LockedArray::<32>::new();
        let second = LockedArray::<32>::new();
        let (a, b) = (first.as_ptr() as usize, second.as_ptr() as usize);
        assert_eq!(a % 4096, 0, "page-aligned");
        assert!(a.abs_diff(b) >= 4096, "separate pages");
        // The default RLIMIT_MEMLOCK (8 MiB on systemd systems) allows a few pages.
        assert!(
            first.protected(),
            "mlock and MADV_DONTDUMP succeed for one page"
        );
        let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap();
        // The kernel merges adjacent mappings with the same flags (other tests lock pages
        // too), so look for the entry whose range contains the page, not one starting at
        // it. VmFlags closes each entry, so the first one after the header is this page's.
        let contains_page = |line: &str| {
            let range = line.split_whitespace().next().unwrap_or_default();
            let Some((start, end)) = range.split_once('-') else {
                return false;
            };
            match (
                usize::from_str_radix(start, 16),
                usize::from_str_radix(end, 16),
            ) {
                (Ok(start), Ok(end)) => (start..end).contains(&a),
                _ => false,
            }
        };
        let flags = smaps
            .lines()
            .skip_while(|line| !contains_page(line))
            .find(|line| line.starts_with("VmFlags"))
            .unwrap_or_default();
        assert!(flags.contains(" lo"), "locked: {flags}");
        assert!(flags.contains(" dd"), "do not dump: {flags}");
    }

    #[cfg(windows)]
    #[test]
    fn each_secret_gets_locked_pages_of_its_own() {
        let first = LockedArray::<32>::new();
        let second = LockedArray::<32>::new();
        let (a, b) = (first.as_ptr() as usize, second.as_ptr() as usize);
        assert_eq!(a % 4096, 0, "page-aligned");
        assert!(a.abs_diff(b) >= 4096, "separate pages");
        // The default minimum working set allows locking a few dozen pages.
        assert!(first.protected(), "VirtualLock succeeds for one page");
    }
}
