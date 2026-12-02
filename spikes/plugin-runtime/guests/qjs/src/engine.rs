//! The JavaScript side of a plugin, shared by the WebAssembly guest (`lib.rs`) and the
//! native QuickJS option of the host (`host/src/native.rs` includes this file), so both
//! run the same engine code.
//!
//! A plugin's script is an ES module that sets `globalThis.__nl_handle(json) -> string?`
//! (the JSON `GuestCall` to send, if any) and may set `globalThis.__bench(n) -> number`.

use rquickjs::module::{WriteOptions, WriteOptionsEndianness};
use rquickjs::{Context, Function, Module, Promise, Runtime};

pub struct Engine {
    pub rt: Runtime,
    pub ctx: Context,
}

#[derive(Debug)]
pub struct EngineError(pub String);

impl From<rquickjs::Error> for EngineError {
    fn from(e: rquickjs::Error) -> Self {
        EngineError(e.to_string())
    }
}

impl Engine {
    /// A runtime with `memory_limit` bytes for the JavaScript heap (0: none) and the
    /// standard intrinsics.
    pub fn new(memory_limit: usize) -> Result<Self, EngineError> {
        let rt = Runtime::new()?;
        if memory_limit > 0 {
            rt.set_memory_limit(memory_limit);
        }
        let ctx = Context::full(&rt)?;
        Ok(Engine { rt, ctx })
    }

    /// Compiles `source` to QuickJS bytecode (what a package would ship, javy-style).
    pub fn compile(&self, source: &[u8]) -> Result<Vec<u8>, EngineError> {
        self.ctx.with(|ctx| {
            let module = Module::declare(ctx, "plugin", source.to_vec())?;
            let options = WriteOptions {
                endianness: WriteOptionsEndianness::Little,
                ..Default::default()
            };
            Ok(module.write(options)?)
        })
    }

    /// Evaluates the plugin's module, from source or from bytecode.
    pub fn load(&self, bytes: &[u8], bytecode: bool) -> Result<(), EngineError> {
        self.ctx.with(|ctx| {
            let module = if bytecode {
                // SAFETY: QuickJS bytecode is trusted input here: produced by `compile`
                // with the same engine build (a real host would verify it came from the
                // browser's own compiler, since malformed bytecode is not checked).
                unsafe { Module::load(ctx.clone(), bytes)? }
            } else {
                Module::declare(ctx.clone(), "plugin", bytes.to_vec())?
            };
            let (_, promise): (_, Promise) = module.eval()?;
            promise.finish::<()>()?;
            Ok(())
        })
    }

    /// One delivery: returns the `GuestCall` JSON the script wants sent, if any.
    pub fn handle(&self, delivery: &str) -> Result<Option<String>, EngineError> {
        self.ctx.with(|ctx| {
            let f: Function = ctx.globals().get("__nl_handle")?;
            let out: Option<String> = f.call((delivery,))?;
            Ok(out)
        })
    }

    pub fn bench(&self, n: u32) -> Result<u32, EngineError> {
        self.ctx.with(|ctx| {
            let f: Function = ctx.globals().get("__bench")?;
            let out: f64 = f.call((n,))?;
            Ok(out as u32)
        })
    }
}
