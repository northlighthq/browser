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
//! - `malloc_trim(0)` on a timer returns the free pages inside the heaps.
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
