//! Guest side of the plugin ABI (`docs/plugins/host-api.md`, section 1), reduced to
//! what the spike's guests need. The real SDK would wrap this in typed requests.

#[link(wasm_import_module = "nl")]
unsafe extern "C" {
    fn nl_send(ptr: *const u8, len: usize, data_ptr: *const u8, data_len: usize) -> i32;
    fn nl_log(level: i32, ptr: *const u8, len: usize);
    fn nl_monotonic_ms() -> i64;
    fn nl_wall_ms() -> i64;
    fn nl_random(ptr: *mut u8, len: usize);
}

/// Queues one JSON `GuestCall`; returns the host's code (0 when queued).
pub fn send(json: &[u8]) -> i32 {
    send_with(json, &[])
}

/// Queues one JSON `GuestCall` with an attachment (a request body).
pub fn send_with(json: &[u8], data: &[u8]) -> i32 {
    let (dp, dl) = if data.is_empty() {
        (core::ptr::null(), 0)
    } else {
        (data.as_ptr(), data.len())
    };
    // SAFETY: the pointers and lengths describe live slices of this module's memory.
    unsafe { nl_send(json.as_ptr(), json.len(), dp, dl) }
}

pub fn log(level: i32, text: &str) {
    // SAFETY: as in `send`.
    unsafe { nl_log(level, text.as_ptr(), text.len()) }
}

pub fn monotonic_ms() -> i64 {
    // SAFETY: no arguments.
    unsafe { nl_monotonic_ms() }
}

pub fn wall_ms() -> i64 {
    // SAFETY: no arguments.
    unsafe { nl_wall_ms() }
}

pub fn random(buf: &mut [u8]) {
    // SAFETY: as in `send`; the host writes at most `len` bytes.
    unsafe { nl_random(buf.as_mut_ptr(), buf.len()) }
}

/// Allocates `len` bytes that the guest owns from now on (the host writes a message
/// into them, then the guest frees them through [`take`]).
pub fn alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr
}

/// Takes back a buffer from [`alloc`] that the host filled with `len` bytes.
///
/// # Safety
/// `ptr` came from `alloc(cap)` with `cap >= len`, and the host wrote `len` bytes.
pub unsafe fn take(ptr: *mut u8, len: usize) -> Vec<u8> {
    // SAFETY: per the contract above; the capacity is at least `len` and `max(1)`.
    unsafe { Vec::from_raw_parts(ptr, len, len.max(1)) }
}

/// Defines the four exports from two functions taking the message bytes.
#[macro_export]
macro_rules! exports {
    ($start:path, $handle:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn nl_alloc(len: usize) -> *mut u8 {
            $crate::alloc(len)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn nl_start(ptr: *mut u8, len: usize) -> i32 {
            // SAFETY: the host passes a buffer it got from `nl_alloc(len)`.
            let bytes = unsafe { $crate::take(ptr, len) };
            $start(&bytes)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn nl_handle(ptr: *mut u8, len: usize, dp: *mut u8, dl: usize) -> i32 {
            // SAFETY: as for `nl_start`; the attachment, when present, is another such buffer.
            let bytes = unsafe { $crate::take(ptr, len) };
            let data = if dp.is_null() {
                Vec::new()
            } else {
                unsafe { $crate::take(dp, dl) }
            };
            $handle(&bytes, &data)
        }
    };
}
