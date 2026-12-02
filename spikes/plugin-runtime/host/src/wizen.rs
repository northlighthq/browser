//! Snapshot of a started JavaScript guest (Wizer, as javy does): the QuickJS module is
//! instrumented, instantiated, given the widget's script and started, and its memory
//! and globals become the data segments of a new module, so a load skips creating
//! the engine and evaluating the script.

use crate::rt::{Instance, Runtime};
use crate::rt_wasmtime::Wasmtime;

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        // Wizer's snapshot over a wasmtime instance never waits on anything: it only
        // reads memory and globals, so a poll loop without a real waker is enough.
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

pub fn wizen(wasm: &[u8], script: &[u8], bytecode: bool) -> Result<Vec<u8>, String> {
    let wizer = wasmtime_wizer::Wizer::new();
    let (cx, instrumented) = wizer.instrument(wasm).map_err(|e| e.to_string())?;
    let rt = Wasmtime::new(false)?;
    let module = rt.compile(&instrumented)?;
    let mut inst = rt.instantiate(&module, crate::rt::MEMORY_LIMIT_JS)?;
    inst.qjs_load(script, bytecode)?;
    inst.start(b"{}")?;
    let (mut store, instance) = inst.into_parts();
    let mut state = wasmtime_wizer::WasmtimeWizer {
        store: &mut store,
        instance,
    };
    block_on(wizer.snapshot(&cx, &mut state)).map_err(|e| e.to_string())
}
