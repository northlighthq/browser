//! glibc malloc tuning for every browser process.
//!
//! Chrome routes `malloc` to PartitionAlloc, which returns freed pages to the system.
//! `libcef.so` does not, so CEF's processes use glibc malloc, which keeps freed memory
//! in its heaps: a renderer that had 16 MB of malloc memory in use held 162 MB
//! (`results/memprofile-2026-11-29`). Two measures return that memory:
//!
//! - A fixed `mmap` threshold of 128 KiB serves large allocations from their own
//!   mappings, which go back to the system when freed. glibc otherwise raises the
//!   threshold as large blocks are freed, up to 32 MiB, so they end up in the heaps.
//! - `malloc_trim(0)` returns the free pages inside the heaps: every few seconds from
//!   a thread in the browser process and in renderers, and from inside `free` in every
//!   other process (GPU, network, storage, audio), which we get no callback in and whose
//!   zygote parent must stay single-threaded.
//!
//! The trimming inside `free` relies on how libcef reaches glibc: its allocator shim
//! calls `__libc_free` (an undocumented glibc alias) instead of `free`, and that import
//! binds to the executable's definition first. Our `__libc_free` calls glibc's and, at
//! most once per interval and process, trims on the freeing thread. A CEF update that
//! stops importing `__libc_free` (`nm -D --undefined-only libcef.so`) silently ends it.
//!
//! The memory freed this way is also memory the governor no longer compresses into zram.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
use std::time::Duration;

/// Allocations of at least this size get a mapping of their own.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const MMAP_THRESHOLD: i32 = 128 * 1024;
/// How often free heap pages are returned to the system.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const TRIM_INTERVAL: Duration = Duration::from_secs(5);

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod glibc {
    use std::ffi::c_int;

    /// `M_MMAP_THRESHOLD` from glibc's `malloc.h`.
    pub const M_MMAP_THRESHOLD: c_int = -3;

    unsafe extern "C" {
        pub fn mallopt(param: c_int, value: c_int) -> c_int;
        pub fn malloc_trim(pad: usize) -> c_int;
    }
}

/// Checks the clock only every this many frees on a thread, to keep `free` cheap.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const FREES_PER_CHECK: u32 = 4096;

/// Whether a trim is due at `now`, given the time of the last one (both in seconds).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_due(now: u64, last: u64) -> bool {
    now >= last.saturating_add(TRIM_INTERVAL.as_secs())
}

/// Trimming from inside libcef's `free` (see the module docs).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod free_hook {
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
    use std::time::Instant;

    unsafe extern "C" {
        pub(super) fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
    }

    /// glibc's `RTLD_NEXT` pseudo-handle.
    const RTLD_NEXT: *mut c_void = -1isize as *mut c_void;

    /// Set where a trimming thread runs or where blocking a freeing thread is not
    /// acceptable; `free` then only frees.
    pub static DISABLED: AtomicBool = AtomicBool::new(false);
    static GLIBC_FREE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static START: OnceLock<Instant> = OnceLock::new();
    /// Seconds after `START` of the last trim.
    static LAST_TRIM: AtomicU64 = AtomicU64::new(0);

    thread_local! {
        static FREES: Cell<u32> = const { Cell::new(0) };
    }

    /// glibc's `__libc_free`, looked up once. glibc never calls `__libc_free` through
    /// the dynamic linker, so frees inside the lookup cannot recurse into this hook.
    fn glibc_free() -> unsafe extern "C" fn(*mut c_void) {
        let mut found = GLIBC_FREE.load(Ordering::Relaxed);
        if found.is_null() {
            // SAFETY: RTLD_NEXT is a valid handle and the name is NUL-terminated.
            found = unsafe { dlsym(RTLD_NEXT, c"__libc_free".as_ptr()) };
            if found.is_null() {
                // Memory cannot be freed at all without it; stop at once.
                eprintln!("error: cannot find glibc's __libc_free");
                std::process::abort();
            }
            GLIBC_FREE.store(found, Ordering::Relaxed);
        }
        // SAFETY: the symbol is glibc's `void __libc_free(void *)`.
        unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(found) }
    }

    /// Replaces glibc's `__libc_free` for libcef, whose allocator shim frees every block
    /// through it.
    ///
    /// # Safety
    ///
    /// Same contract as `free`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __libc_free(p: *mut c_void) {
        // SAFETY: forwarded unchanged under the caller's guarantee.
        unsafe { glibc_free()(p) };
        if DISABLED.load(Ordering::Relaxed) {
            return;
        }
        let check = FREES
            .try_with(|n| {
                n.set(n.get().wrapping_add(1));
                n.get() % super::FREES_PER_CHECK == 0
            })
            .unwrap_or(false);
        if !check {
            return;
        }
        let now = START.get_or_init(Instant::now).elapsed().as_secs();
        let last = LAST_TRIM.load(Ordering::Relaxed);
        // One thread wins the exchange, so a process trims at most once per interval.
        if super::trim_due(now, last)
            && LAST_TRIM
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            super::trim();
        }
    }
}

/// Stops trimming from inside `free` in this process. The browser process calls it at
/// startup: a trim blocks the freeing thread, which must never be its UI or IO thread,
/// and it trims from a thread of its own.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn no_trim_in_free() {
    free_hook::DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn no_trim_in_free() {}

/// Warns when `__libc_free` does not resolve to this executable's hook, for example
/// because the symbol is no longer exported: the processes without a trimming thread
/// would then keep their freed memory.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn check_free_hook() {
    // SAFETY: a null handle is RTLD_DEFAULT and the name is NUL-terminated.
    let found = unsafe { free_hook::dlsym(std::ptr::null_mut(), c"__libc_free".as_ptr()) };
    if found != free_hook::__libc_free as *mut std::ffi::c_void {
        eprintln!(
            "warning: __libc_free does not resolve to the browser's hook; the GPU, network and utility processes will not return freed memory"
        );
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn check_free_hook() {}

/// Sets the fixed `mmap` threshold. Runs at the top of `main`, so it applies to every
/// process, including the zygotes and the renderers they fork.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn configure() {
    // SAFETY: mallopt only changes allocator parameters and may be called at any time.
    if unsafe { glibc::mallopt(glibc::M_MMAP_THRESHOLD, MMAP_THRESHOLD) } == 0 {
        eprintln!("warning: cannot set the malloc mmap threshold");
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn configure() {}

/// Returns free heap pages to the system now.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn trim() {
    // SAFETY: malloc_trim takes the allocator's own locks and only releases free memory.
    unsafe { glibc::malloc_trim(0) };
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn trim() {}

/// Starts a thread that trims the heaps every few seconds. Must not run in a zygote,
/// which has to stay single-threaded to fork renderers; renderers start it once their
/// sandbox is up.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn spawn_trimmer() {
    no_trim_in_free();
    let spawned = std::thread::Builder::new()
        .name("heap-trim".to_string())
        .spawn(|| {
            loop {
                std::thread::sleep(TRIM_INTERVAL);
                trim();
            }
        });
    if let Err(e) = spawned {
        eprintln!("warning: cannot start the heap trimming thread: {e}");
    }
}

/// Only glibc's heap keeps freed memory this way; elsewhere there is nothing to trim.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn spawn_trimmer() {}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;

    #[test]
    fn trim_is_due_only_after_the_interval() {
        let interval = TRIM_INTERVAL.as_secs();
        assert!(trim_due(interval, 0));
        assert!(!trim_due(interval - 1, 0));
        assert!(!trim_due(100, 100));
        assert!(trim_due(100 + interval, 100));
    }

    #[test]
    fn trim_due_does_not_overflow() {
        assert!(!trim_due(u64::MAX - 1, u64::MAX));
    }

    #[test]
    fn libcef_free_path_releases_glibc_blocks() {
        /// glibc's `struct mallinfo2`: ten `size_t` fields; `uordblks` is in-use bytes.
        #[repr(C)]
        struct MallInfo2 {
            fields: [usize; 10],
        }
        unsafe extern "C" {
            fn __libc_malloc(size: usize) -> *mut std::ffi::c_void;
            fn mallinfo2() -> MallInfo2;
        }
        const BLOCKS: usize = 4096;
        const SIZE: usize = 1024;
        // SAFETY: mallinfo2 only reads allocator statistics.
        let in_use = || unsafe { mallinfo2() }.fields[7];
        // SAFETY: plain allocations, each freed exactly once below.
        let blocks: Vec<_> = (0..BLOCKS)
            .map(|_| unsafe { __libc_malloc(SIZE) })
            .collect();
        assert!(blocks.iter().all(|b| !b.is_null()));
        let before = in_use();
        for block in blocks.iter().copied() {
            // SAFETY: each block came from glibc's malloc and is freed once.
            unsafe { free_hook::__libc_free(block) };
        }
        // Other tests allocate concurrently, so allow some slack.
        let released = before.saturating_sub(in_use());
        assert!(
            released >= BLOCKS * SIZE * 3 / 4,
            "released only {released} bytes"
        );
    }
}
