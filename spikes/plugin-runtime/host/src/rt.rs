// Builds without a WebAssembly runtime (the `none` and `qjs` variants) leave parts unused.
#![allow(dead_code)]

//! What every runtime option offers the benchmarks: compile a module, instantiate it
//! with the plugin ABI's imports and limits, and call it.

/// A message the guest queued with `nl_send`: the JSON and its attachment.
pub type Sent = (Vec<u8>, Vec<u8>);

/// Linear memory limit per instance (`docs/plugins/process-model.md`, section 6: default
/// 16 MiB, at most 64 MiB). The JavaScript guests get the maximum; the Rust ones the default.
pub const MEMORY_LIMIT_RUST: usize = 16 << 20;
pub const MEMORY_LIMIT_JS: usize = 64 << 20;

/// Fuel given to every invocation: far more than any benchmark needs, so fuel is
/// metered (and its cost paid) without ever running out.
pub const FUEL: u64 = 1 << 40;

/// Largest message `nl_send` accepts (`docs/plugins/host-api.md`: 256 KiB).
pub const MAX_SEND: usize = 256 * 1024;

pub trait Runtime {
    type Module;
    type Inst: Instance;
    /// Validates and translates (or compiles) a module.
    fn compile(&self, wasm: &[u8]) -> Result<Self::Module, String>;
    fn instantiate(&self, module: &Self::Module, memory_limit: usize)
    -> Result<Self::Inst, String>;
}

pub trait Instance {
    fn start(&mut self, start: &[u8]) -> Result<(), String>;
    fn deliver(&mut self, msg: &[u8], data: &[u8]) -> Result<Vec<Sent>, String>;
    fn qjs_load(&mut self, script: &[u8], bytecode: bool) -> Result<(), String>;
    fn qjs_compile(&mut self, source: &[u8]) -> Result<Vec<u8>, String>;
    fn bench(&mut self, export: &str, n: u32) -> Result<u32, String>;
    /// Bytes of linear memory (for the native engine: the JavaScript heap in use).
    fn memory_bytes(&mut self) -> usize;
    /// Fuel the last invocation used (0 where there is no fuel).
    fn fuel_used(&self) -> u64;
}

pub fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_millis() as i64 / 1000) * 1000)
        .unwrap_or(0)
}

pub fn now_us() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as f64)
        .unwrap_or(0.0)
}

static FUEL_NOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(FUEL);
static BUDGET_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(60_000);

/// Fuel for the next invocations (lowered only to exercise fuel exhaustion).
pub fn fuel() -> u64 {
    FUEL_NOW.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_fuel(fuel: u64) {
    FUEL_NOW.store(fuel, std::sync::atomic::Ordering::Relaxed);
}

/// Wall-time budget of the native engine's interrupt handler, in milliseconds.
pub fn budget_ms() -> u64 {
    BUDGET_MS.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_budget_ms(ms: u64) {
    BUDGET_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
}

pub fn fill_random(buf: &mut [u8]) {
    // SAFETY: the pointer and length describe `buf`; getrandom writes at most that many.
    let _ = unsafe { libc::getrandom(buf.as_mut_ptr().cast(), buf.len(), 0) };
}
