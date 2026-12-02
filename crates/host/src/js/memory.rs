//! QuickJS's allocator: glibc's `malloc`, with the instance's memory limit and a record
//! of every allocation the limit refused.
//!
//! QuickJS reports a refused allocation as an "out of memory" error only when it can
//! still allocate that error; otherwise it throws `null`, and inside its promise
//! machinery it may drop the failure altogether. So the host does not judge a memory
//! trap by the error the plugin sees: the allocator records the refusal, and an
//! invocation during which one happened ends as a `memory` trap.

use rquickjs::allocator::Allocator;
use std::cell::Cell;
use std::rc::Rc;

/// What the allocator and the instance share.
#[derive(Debug, Default)]
pub struct Budget {
    /// Bytes allocated now, as `malloc_usable_size` counts them.
    pub used: Cell<usize>,
    /// An allocation was refused since the instance last cleared this.
    pub refused: Cell<bool>,
}

/// glibc's allocator under a limit of `limit` bytes.
pub struct Limited {
    limit: usize,
    budget: Rc<Budget>,
}

impl Limited {
    /// An allocator that refuses whatever would take `budget.used` past `limit`.
    pub fn new(limit: usize, budget: Rc<Budget>) -> Self {
        Self { limit, budget }
    }

    /// Whether `more` bytes fit; records a refusal when they do not.
    fn fits(&self, more: usize) -> bool {
        let fits = self
            .budget
            .used
            .get()
            .checked_add(more)
            .is_some_and(|total| total <= self.limit);
        if !fits {
            self.budget.refused.set(true);
        }
        fits
    }

    fn counted(&self, ptr: *mut u8) -> *mut u8 {
        if !ptr.is_null() {
            // SAFETY: `ptr` was just returned by glibc's allocator.
            let size = unsafe { libc::malloc_usable_size(ptr.cast()) };
            self.budget.used.set(self.budget.used.get() + size);
        }
        ptr
    }
}

// SAFETY: every pointer comes from glibc's malloc, calloc or realloc, which return null
// or memory aligned to 16 bytes and at least the size asked for, and `usable_size` is
// glibc's own figure for it.
unsafe impl Allocator for Limited {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !self.fits(size) {
            return std::ptr::null_mut();
        }
        // SAFETY: malloc has no preconditions.
        self.counted(unsafe { libc::malloc(size) }.cast())
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        match count.checked_mul(size) {
            Some(total) if self.fits(total) => {
                // SAFETY: calloc has no preconditions.
                self.counted(unsafe { libc::calloc(count, size) }.cast())
            }
            Some(_) => std::ptr::null_mut(),
            None => {
                self.budget.refused.set(true);
                std::ptr::null_mut()
            }
        }
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        // SAFETY: the caller passes a pointer this allocator returned (trait contract).
        let size = unsafe { libc::malloc_usable_size(ptr.cast()) };
        self.budget
            .used
            .set(self.budget.used.get().saturating_sub(size));
        // SAFETY: as above; it is freed once.
        unsafe { libc::free(ptr.cast()) };
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        if ptr.is_null() {
            return self.alloc(new_size);
        }
        // SAFETY: the caller passes a pointer this allocator returned (trait contract).
        let old = unsafe { libc::malloc_usable_size(ptr.cast()) };
        if new_size > old && !self.fits(new_size - old) {
            return std::ptr::null_mut();
        }
        // SAFETY: as above; on failure realloc leaves `ptr` allocated, and it stays
        // counted.
        let moved: *mut u8 = unsafe { libc::realloc(ptr.cast(), new_size) }.cast();
        if moved.is_null() {
            return moved;
        }
        self.budget
            .used
            .set(self.budget.used.get().saturating_sub(old));
        self.counted(moved)
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize {
        // SAFETY: the caller passes a pointer this allocator returned (trait contract).
        unsafe { libc::malloc_usable_size(ptr.cast()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limited(limit: usize) -> (Limited, Rc<Budget>) {
        let budget = Rc::new(Budget::default());
        (Limited::new(limit, Rc::clone(&budget)), budget)
    }

    #[test]
    fn counts_what_it_hands_out_and_gets_back() {
        let (mut a, budget) = limited(1 << 20);
        let p = a.alloc(1000);
        assert!(!p.is_null());
        assert!(budget.used.get() >= 1000);
        let q = a.calloc(10, 100);
        assert!(!q.is_null());
        assert!(budget.used.get() >= 2000);
        // SAFETY: both came from `a`.
        unsafe {
            a.dealloc(p);
            a.dealloc(q);
        }
        assert_eq!(budget.used.get(), 0);
        assert!(!budget.refused.get());
    }

    #[test]
    fn refuses_past_the_limit_and_records_it() {
        let (mut a, budget) = limited(4096);
        assert!(a.alloc(8192).is_null());
        assert!(budget.refused.get());
        assert_eq!(budget.used.get(), 0);
    }

    #[test]
    fn a_refused_growth_keeps_the_old_block_counted() {
        let (mut a, budget) = limited(4096);
        let p = a.alloc(1000);
        let before = budget.used.get();
        // SAFETY: `p` came from `a`.
        let q = unsafe { a.realloc(p, 8192) };
        assert!(q.is_null());
        assert!(budget.refused.get());
        assert_eq!(budget.used.get(), before);
        // SAFETY: `p` is still allocated after the refused growth.
        let r = unsafe { a.realloc(p, 2000) };
        assert!(!r.is_null());
        assert!(budget.used.get() >= 2000);
        // SAFETY: `r` came from `a`.
        unsafe { a.dealloc(r) };
        assert_eq!(budget.used.get(), 0);
    }

    #[test]
    fn an_overflowing_calloc_is_refused() {
        let (mut a, budget) = limited(usize::MAX);
        assert!(a.calloc(usize::MAX, 2).is_null());
        assert!(budget.refused.get());
    }
}
