//! QuickJS-ng run natively in the host through `rquickjs`, with a JavaScript heap limit
//! and an interrupt handler as the time budget. No WebAssembly: isolation between
//! plugins in one host would rest on QuickJS's C code.

#[path = "../../guests/qjs/src/engine.rs"]
mod engine;

use crate::rt::{Instance, Runtime, Sent};
use engine::Engine;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Same heap limit as the WebAssembly guest's (`guests/qjs/src/lib.rs`).
const JS_MEMORY_LIMIT: usize = 12 * 1024 * 1024;
/// Wall time an invocation may take before the interrupt handler stops it
/// (`rt::budget_ms`, 60 s unless lowered): generous so the benchmarks finish, like the
/// fuel given to the WebAssembly options.
fn budget() -> Duration {
    Duration::from_millis(crate::rt::budget_ms())
}

pub struct Native;

pub struct Inst {
    engine: Engine,
    deadline: Rc<Cell<Instant>>,
}

impl Runtime for Native {
    type Module = ();
    type Inst = Inst;

    fn compile(&self, _wasm: &[u8]) -> Result<(), String> {
        Ok(())
    }

    fn instantiate(&self, _module: &(), _memory_limit: usize) -> Result<Inst, String> {
        let engine = Engine::new(JS_MEMORY_LIMIT).map_err(|e| e.0)?;
        let deadline = Rc::new(Cell::new(Instant::now() + budget()));
        let d = deadline.clone();
        engine
            .rt
            .set_interrupt_handler(Some(Box::new(move || Instant::now() > d.get())));
        Ok(Inst { engine, deadline })
    }
}

impl Inst {
    fn arm(&self) {
        self.deadline.set(Instant::now() + budget());
    }
}

impl Instance for Inst {
    fn start(&mut self, _start: &[u8]) -> Result<(), String> {
        Ok(())
    }

    fn deliver(&mut self, msg: &[u8], _data: &[u8]) -> Result<Vec<Sent>, String> {
        self.arm();
        let text = std::str::from_utf8(msg).map_err(|e| e.to_string())?;
        let out = self.engine.handle(text).map_err(|e| e.0)?;
        Ok(out
            .map(|s| vec![(s.into_bytes(), Vec::new())])
            .unwrap_or_default())
    }

    fn qjs_load(&mut self, script: &[u8], bytecode: bool) -> Result<(), String> {
        self.arm();
        self.engine.load(script, bytecode).map_err(|e| e.0)
    }

    fn qjs_compile(&mut self, source: &[u8]) -> Result<Vec<u8>, String> {
        self.engine.compile(source).map_err(|e| e.0)
    }

    fn bench(&mut self, export: &str, n: u32) -> Result<u32, String> {
        if export != "bench_js" {
            return Err(format!("no export {export} in the native engine"));
        }
        self.arm();
        self.engine.bench(n).map_err(|e| e.0)
    }

    fn memory_bytes(&mut self) -> usize {
        usize::try_from(self.engine.rt.memory_usage().memory_used_size).unwrap_or(0)
    }

    fn fuel_used(&self) -> u64 {
        0
    }
}
