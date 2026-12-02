//! QuickJS-ng as a plugin module: the plugin ABI around a JavaScript engine, so a
//! widget's JavaScript runs inside the WebAssembly sandbox of the plugin host.
//!
//! Spike-only exports beside the ABI: `qjs_load` gives the engine the plugin's script
//! (source or bytecode) before `nl_start`; `qjs_compile` turns source into bytecode and
//! leaves it at `qjs_out_ptr`/`qjs_out_len`; `bench_js` runs the script's `__bench`.

mod engine;

use engine::Engine;
use std::cell::RefCell;

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// JavaScript heap limit inside the instance; the linear memory limit is the host's.
const JS_MEMORY_LIMIT: usize = 12 * 1024 * 1024;

fn with_engine<T>(
    f: impl FnOnce(&Engine) -> Result<T, engine::EngineError>,
) -> Result<T, engine::EngineError> {
    ENGINE.with(|e| {
        let mut e = e.borrow_mut();
        if e.is_none() {
            *e = Some(Engine::new(JS_MEMORY_LIMIT)?);
        }
        match e.as_ref() {
            Some(engine) => f(engine),
            None => Err(engine::EngineError("no engine".into())),
        }
    })
}

fn fail(e: engine::EngineError) -> i32 {
    nl::log(3, &e.0);
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn nl_alloc(len: usize) -> *mut u8 {
    nl::alloc(len)
}

#[unsafe(no_mangle)]
pub extern "C" fn qjs_load(ptr: *mut u8, len: usize, bytecode: i32) -> i32 {
    // SAFETY: the host passes a buffer it got from `nl_alloc(len)`.
    let bytes = unsafe { nl::take(ptr, len) };
    with_engine(|e| e.load(&bytes, bytecode != 0)).map_or_else(fail, |()| 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn qjs_compile(ptr: *mut u8, len: usize) -> i32 {
    // SAFETY: as in `qjs_load`.
    let bytes = unsafe { nl::take(ptr, len) };
    match with_engine(|e| e.compile(&bytes)) {
        Ok(code) => {
            OUT.with(|o| *o.borrow_mut() = code);
            0
        }
        Err(e) => fail(e),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn qjs_out_ptr() -> *const u8 {
    OUT.with(|o| o.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn qjs_out_len() -> usize {
    OUT.with(|o| o.borrow().len())
}

#[unsafe(no_mangle)]
pub extern "C" fn nl_start(ptr: *mut u8, len: usize) -> i32 {
    // SAFETY: as in `qjs_load`.
    let _start = unsafe { nl::take(ptr, len) };
    with_engine(|_| Ok(())).map_or_else(fail, |()| 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn nl_handle(ptr: *mut u8, len: usize, dp: *mut u8, dl: usize) -> i32 {
    // SAFETY: as in `qjs_load`; the attachment, when present, is another such buffer.
    let bytes = unsafe { nl::take(ptr, len) };
    if !dp.is_null() {
        // SAFETY: as above.
        drop(unsafe { nl::take(dp, dl) });
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return 1;
    };
    match with_engine(|e| e.handle(text)) {
        Ok(Some(call)) => nl::send(call.as_bytes()),
        Ok(None) => 0,
        Err(e) => fail(e),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn bench_js(n: u32) -> u32 {
    with_engine(|e| e.bench(n)).unwrap_or_else(|e| {
        fail(e);
        u32::MAX
    })
}
