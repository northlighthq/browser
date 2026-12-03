//! The JavaScript runtime: QuickJS-ng linked natively (ADR 0018, Consequences; ADR
//! 0030), with the ABI of `docs/plugins/host-api.md`, section 1.1.
//!
//! It runs in `plugin-host-js`, a host process of its own per JavaScript plugin, with one
//! worker and one instance ever (`init` must say so), because isolation rests on the
//! process sandbox rather than on QuickJS's C code: a compromised engine gains no other
//! plugin's grants. Per instance:
//!
//! - **Source only.** The module arrives as bytes from the verified package and must be
//!   source text ([`source`]). The host compiles it in a context of its own, the only
//!   one with QuickJS's `eval` intrinsic, which runs none of the plugin's code, writes the
//!   bytecode and reads it into the plugin's context. Bytecode from a package is never
//!   loaded: QuickJS does not check bytecode.
//! - **No code from elsewhere.** The plugin's context has no `eval` intrinsic, so
//!   `eval`, `Function`, and the constructors of async and generator functions throw.
//!   Every module name fails to resolve, so `import()` and static imports fail; the
//!   module is the plugin's whole program.
//! - **Limits.** QuickJS allocates through [`memory::Limited`], which holds the instance
//!   to the `load`'s `memory_mib`; its stack is [`MAX_STACK`]. Each invocation (the
//!   module's evaluation, `start`, `handle`, and the promise jobs they queue) has a
//!   deadline: the `load`'s fuel turned into milliseconds with `init`'s fuel hint,
//!   enforced by QuickJS's interrupt handler, which ends the invocation with an
//!   exception the plugin cannot catch, and checked between promise jobs.
//! - **No blocking.** `Atomics.wait` throws (QuickJS's default for a runtime that may
//!   not block); no host function waits.
//!
//! An invocation is a trap, reported with the delivery's kind, when the deadline passed
//! during it (`fuel`), when the memory limit refused an allocation during it (`memory`,
//! even if the plugin caught the error: QuickJS may lose such failures, see
//! [`memory`]), or when it ended with an uncaught exception: `stack` for QuickJS's stack
//! overflow, `other` for anything else (its name and message are logged as an error
//! line). A promise rejected by a stack overflow and never handled counts as uncaught,
//! since QuickJS turns errors inside promise jobs into rejections. A plugin can throw an
//! error that looks like the stack overflow; that only misreports its own trap.

pub mod memory;
pub mod source;

use crate::abi::{self, Guest, MAX_LOG_BYTES};
use crate::scheduler::{self, Load, Runtime};
use ipc::InstanceId;
use ipc::delivery::{Delivery, DeliveryKind};
use ipc::messages::{HostLimits, HostMessage, LoadFailure, TrapKind};
use ipc::text::Text;
use memory::{Budget, Limited};
use rquickjs::context::intrinsic;
use rquickjs::function::Opt;
use rquickjs::promise::PromiseState;
use rquickjs::{
    Context, Ctx, Error, Exception, Function, Module, Object, Persistent, TypedArray, Value,
    WriteOptions, qjs,
};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// The runtime's name in `ready`.
pub const NAME: &str = "quickjs-ng";
/// The engine's version in `ready`: the QuickJS-ng that `rquickjs` bundles (checked
/// against the engine in the tests). Keep it in step with the exact pin of `rquickjs`.
pub const VERSION: &str = "0.18.0";

/// QuickJS's stack limit. Its default (1 MiB) fits the workers' 2 MiB stacks with room
/// for the host's own frames.
pub const MAX_STACK: usize = 1024 * 1024;
/// Bytes `nl.random` returns at most per call, as `nl_random` (host-api, section 1).
pub const MAX_RANDOM: usize = 256;

/// The module's name, which nothing can import.
const MODULE_NAME: &str = "plugin";

/// The intrinsics of the plugin's context: the language without `eval`, the
/// `Performance` and `WeakRef` objects or `DOMException`. The base objects (Object,
/// Array, Error, Math, Reflect, Symbol, BigInt, iterators, generators) are always there.
type Intrinsics = (
    intrinsic::Date,
    intrinsic::RegExpCompiler,
    intrinsic::RegExp,
    intrinsic::Json,
    intrinsic::Proxy,
    intrinsic::MapSet,
    intrinsic::TypedArrays,
    intrinsic::Promise,
);

/// The host's JavaScript runtime. Each instance gets an engine of its own; this holds
/// what `init` said.
pub struct Js {
    /// `init`'s fuel hint: how a `load`'s fuel becomes a deadline.
    fuel_per_ms: AtomicU64,
}

unsafe extern "C" {
    /// glibc's `tzset(3)`; the `libc` crate does not bind it on Unix.
    fn tzset();
}

impl Js {
    /// The runtime, before the sandbox. glibc reads the time zone (`TZ`, unset in the
    /// host's empty environment, so `/etc/localtime`) the first time a date needs local
    /// time; under the sandbox the root is empty and `openat` kills the host, so it is
    /// read here, once, for every later `Date`.
    pub fn new() -> Result<Self, String> {
        // SAFETY: tzset only sets glibc's time zone globals; the process has one thread.
        unsafe { tzset() };
        Ok(Self {
            fuel_per_ms: AtomicU64::new(0),
        })
    }
}

/// What the interrupt handler and the host functions share with the host.
struct Shared {
    guest: RefCell<Guest>,
    /// The end of the current invocation; `None` between invocations.
    deadline: Cell<Option<Instant>>,
    /// The interrupt handler ended the current invocation.
    interrupted: Cell<bool>,
    /// The instance's memory, and whether the limit refused an allocation during the
    /// current invocation.
    memory: Rc<Budget>,
    /// The first promise of the current invocation that was rejected with no handler,
    /// and why; emptied when the invocation ends, so that nothing of the engine
    /// outlives it here.
    rejection: RefCell<Option<(Persistent<Value<'static>>, Persistent<Value<'static>>)>>,
}

/// One plugin instance: its own QuickJS runtime and context.
///
/// Field order is drop order: the exported functions before the context, the context
/// before the runtime, and the runtime before `import`, which its module normalizer
/// points to.
pub struct Instance {
    start: Persistent<Function<'static>>,
    handle: Persistent<Function<'static>>,
    context: Context,
    _runtime: rquickjs::Runtime,
    shared: Rc<Shared>,
    /// The first module name anything tried to import, for `missing_import`.
    _import: Box<RefCell<Option<String>>>,
    /// How long each invocation may run.
    time: Duration,
    fuel_per_ms: u64,
}

// SAFETY: `Instance` is not `Send` because rquickjs's `Runtime`, `Context` and
// `Persistent`s, and the `Rc`s, are reference-counted without atomics. Every clone of
// them is owned by this instance: `shared` is also held by the host functions in the
// context and by the interrupt handler and rejection tracker in the runtime,
// `shared.memory` also by the runtime's allocator, and the persistent values point into
// this runtime only. Nothing outside the instance holds any of them, so moving the
// instance moves every owner together. The scheduler lets one thread at a time use an
// instance (it is taken out of its slot under the scheduler's lock), and rquickjs resets
// QuickJS's stack limit to the current thread's stack at every `Context::with`.
unsafe impl Send for Instance {}

/// How an invocation ended abnormally, and the text to log for `other`.
struct Failure {
    kind: TrapKind,
    detail: Option<String>,
}

/// How long an invocation may run: `fuel` turned into milliseconds at `fuel_per_ms`, at
/// least one.
pub fn time_for(fuel: u64, fuel_per_ms: u64) -> Duration {
    Duration::from_millis((fuel / fuel_per_ms.max(1)).max(1))
}

/// The module normalizer: refuses every name and records the first one, so that a
/// static import fails the load as `missing_import` and `import()` rejects.
///
/// # Safety
/// QuickJS calls it with a live context and NUL-terminated names; `opaque` is the
/// instance's `import` cell, which outlives the runtime.
unsafe extern "C" fn refuse_import(
    ctx: *mut qjs::JSContext,
    _base: *const c_char,
    name: *const c_char,
    opaque: *mut c_void,
) -> *mut c_char {
    // SAFETY: see the function's contract.
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    // SAFETY: `opaque` is the `RefCell` the instance boxed for this runtime; only this
    // thread uses the runtime, and nothing else borrows the cell during a call into it.
    let cell = unsafe { &*(opaque as *const RefCell<Option<String>>) };
    if let Ok(mut first) = cell.try_borrow_mut() {
        first.get_or_insert_with(|| name.chars().take(256).collect());
    }
    let message = c"a plugin's module imports nothing".as_ptr();
    // SAFETY: a live context and a NUL-terminated message without format directives.
    unsafe { qjs::JS_ThrowReferenceError(ctx, message) };
    std::ptr::null_mut()
}

/// Reads an exception's name and message, as far as it has them.
fn describe(value: &Value<'_>) -> (String, String) {
    let Some(object) = value.as_object() else {
        return (String::new(), "a thrown value that is not an error".into());
    };
    let text = |field: &str| object.get::<_, Option<String>>(field).ok().flatten();
    (
        text("name").unwrap_or_default(),
        text("message").unwrap_or_default(),
    )
}

/// The trap a limit makes of the current invocation, if one was reached: the deadline
/// first, since a refused allocation after it is its consequence.
fn limit_reached(shared: &Shared) -> Option<Failure> {
    let kind = if shared.interrupted.get() {
        TrapKind::Fuel
    } else if shared.memory.refused.get() {
        TrapKind::Memory
    } else {
        return None;
    };
    Some(Failure { kind, detail: None })
}

/// What an exception means for the invocation.
fn failure(ctx: &Ctx<'_>, error: Error, shared: &Shared) -> Failure {
    if let Some(failure) = limit_reached(shared) {
        return failure;
    }
    let value = match error {
        Error::Exception => ctx.catch(),
        Error::Allocation => {
            return Failure {
                kind: TrapKind::Memory,
                detail: None,
            };
        }
        other => {
            return Failure {
                kind: TrapKind::Other,
                detail: Some(other.to_string()),
            };
        }
    };
    failure_of(&value, shared)
}

/// What a thrown value means for the invocation.
fn failure_of(value: &Value<'_>, shared: &Shared) -> Failure {
    if let Some(failure) = limit_reached(shared) {
        return failure;
    }
    let (name, message) = describe(value);
    // Reading `name` and `message` may run the plugin's getters, which the limits still
    // bound.
    if let Some(failure) = limit_reached(shared) {
        return failure;
    }
    let kind = match (name.as_str(), message.as_str()) {
        ("RangeError", "Maximum call stack size exceeded") => TrapKind::Stack,
        _ => TrapKind::Other,
    };
    Failure {
        kind,
        detail: (kind == TrapKind::Other).then(|| {
            if name.is_empty() {
                format!("uncaught exception: {message}")
            } else {
                format!("uncaught {name}: {message}")
            }
        }),
    }
}

/// Runs the promise jobs an invocation queued, until none is left, one fails, or the
/// deadline passes.
///
/// The deadline is checked between jobs, not only by the interrupt handler: QuickJS
/// turns an exception in a promise reaction, the interrupt's included, into the
/// rejection of the reaction's promise, so a chain of short jobs that each queue the
/// next would never end otherwise. For the same reason an invocation that returned
/// normally after the interrupt fired still ran out of time.
fn drain(ctx: &Ctx<'_>, shared: &Shared) -> Result<(), Failure> {
    // SAFETY: the context is live; JS_GetRuntime only reads its runtime pointer.
    let runtime = unsafe { qjs::JS_GetRuntime(ctx.as_raw().as_ptr()) };
    loop {
        if shared
            .deadline
            .get()
            .is_some_and(|end| Instant::now() >= end)
        {
            shared.interrupted.set(true);
        }
        if let Some(failure) = limit_reached(shared) {
            return Err(failure);
        }
        let mut job_context = std::ptr::null_mut();
        // SAFETY: the runtime is live and used by this thread only, inside
        // `Context::with`; QuickJS writes the job's context to `job_context`.
        match unsafe { qjs::JS_ExecutePendingJob(runtime, &mut job_context) } {
            0 => return settled(ctx, shared),
            1 => {}
            _ => {
                // SAFETY: a job failed, so the runtime holds its exception;
                // JS_GetException moves it out and `Value::from_raw` takes ownership.
                let value = unsafe {
                    Value::from_raw(ctx.clone(), qjs::JS_GetException(ctx.as_raw().as_ptr()))
                };
                return Err(failure_of(&value, shared));
            }
        }
    }
}

/// The end of a drained invocation: a limit reached at any point is a trap, and so is a
/// promise rejected by a stack overflow and never handled (QuickJS turns errors inside
/// promise jobs into rejections). Other unhandled rejections are the plugin's own
/// business.
fn settled(ctx: &Ctx<'_>, shared: &Shared) -> Result<(), Failure> {
    if let Some(failure) = limit_reached(shared) {
        return Err(failure);
    }
    let Some((_, reason)) = shared.rejection.borrow_mut().take() else {
        return Ok(());
    };
    let reason = reason.restore(ctx).map_err(|e| failure(ctx, e, shared))?;
    match failure_of(&reason, shared) {
        failure @ Failure {
            kind: TrapKind::Stack | TrapKind::Fuel | TrapKind::Memory,
            ..
        } => Err(failure),
        _ => Ok(()),
    }
}

/// The `nl` object: the host functions of host-api, section 1.1.
fn host_functions<'js>(ctx: &Ctx<'js>, shared: &Rc<Shared>) -> rquickjs::Result<Object<'js>> {
    let nl = Object::new(ctx.clone())?;
    let s = Rc::clone(shared);
    nl.set(
        "send",
        Function::new(
            ctx.clone(),
            move |json: String, body: Opt<TypedArray<'js, u8>>| -> rquickjs::Result<i32> {
                let body = match &body.0 {
                    Some(array) => {
                        // SAFETY: the slice is copied before any JavaScript runs again.
                        let bytes = unsafe { array.as_bytes() };
                        Some(bytes.ok_or(Error::Unknown)?.to_vec())
                    }
                    None => None,
                };
                let mut guest = s.guest.borrow_mut();
                Ok(guest.send(json.as_bytes(), body.as_deref()))
            },
        )?,
    )?;
    let s = Rc::clone(shared);
    nl.set(
        "log",
        Function::new(ctx.clone(), move |level: i32, text: String| {
            let text = text.as_bytes();
            let text = &text[..text.len().min(MAX_LOG_BYTES)];
            s.guest.borrow_mut().log(level, text, Instant::now());
        })?,
    )?;
    let s = Rc::clone(shared);
    nl.set(
        "monotonicMs",
        Function::new(ctx.clone(), move || {
            s.guest.borrow().monotonic_ms(Instant::now()) as f64
        })?,
    )?;
    nl.set(
        "wallMs",
        Function::new(ctx.clone(), || abi::wall_ms(SystemTime::now()) as f64)?,
    )?;
    nl.set(
        "random",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, len: f64| -> rquickjs::Result<TypedArray<'js, u8>> {
                if !(0.0..=MAX_RANDOM as f64).contains(&len) || len.fract() != 0.0 {
                    return Err(Exception::throw_range(
                        &ctx,
                        "nl.random gives 0 to 256 bytes",
                    ));
                }
                let mut bytes = vec![0u8; len as usize];
                abi::fill_random(&mut bytes)
                    .map_err(|e| Exception::throw_internal(&ctx, &format!("nl.random: {e}")))?;
                TypedArray::new(ctx, bytes)
            },
        )?,
    )?;
    Ok(nl)
}

impl Js {
    /// Compiles `source` in a context of its own, the only one with `eval`, and returns
    /// its bytecode. No code of the plugin runs here.
    fn compile(
        runtime: &rquickjs::Runtime,
        source: &str,
        memory: &Budget,
    ) -> Result<Vec<u8>, LoadFailure> {
        // A syntax error is an invalid module, unless parsing reached the memory limit.
        let refused = |_| {
            if memory.refused.get() {
                LoadFailure::Memory {}
            } else {
                LoadFailure::InvalidModule {}
            }
        };
        let compiler = Context::custom::<(Intrinsics, intrinsic::Eval)>(runtime)
            .map_err(|_| LoadFailure::Memory {})?;
        compiler.with(|ctx| {
            let module = Module::declare(ctx.clone(), MODULE_NAME, source).map_err(|e| {
                // The exception is dropped with the compiler's context.
                drop(ctx.catch());
                refused(e)
            })?;
            module.write(WriteOptions::default()).map_err(refused)
        })
    }

    /// Creates the instance up to the guest's `start`: the engine, the module evaluated,
    /// its two exports. `Err` is the reason to report.
    fn create(&self, id: InstanceId, load: &Load) -> Result<Instance, LoadFailure> {
        let source = source::check(&load.module).map_err(|_| LoadFailure::InvalidModule {})?;
        let fuel_per_ms = self.fuel_per_ms.load(Ordering::Relaxed);
        let memory = Rc::new(Budget::default());
        let runtime =
            rquickjs::Runtime::new_with_alloc(Limited::new(load.memory_bytes, Rc::clone(&memory)))
                .map_err(|_| LoadFailure::Memory {})?;
        runtime.set_max_stack_size(MAX_STACK);
        let import: Box<RefCell<Option<String>>> = Box::new(RefCell::new(None));
        let raw = runtime_ptr(&runtime)?;
        // SAFETY: `raw` is this runtime's pointer; the normalizer's opaque is the boxed
        // cell, which the instance drops after the runtime (field order), and no
        // loader is set, so nothing else reads the opaque.
        unsafe {
            qjs::JS_SetModuleLoaderFunc(
                raw,
                Some(refuse_import),
                None,
                &*import as *const RefCell<Option<String>> as *mut c_void,
            )
        };
        let shared = Rc::new(Shared {
            guest: RefCell::new(Guest::new(id, Instant::now())),
            deadline: Cell::new(None),
            interrupted: Cell::new(false),
            memory: Rc::clone(&memory),
            rejection: RefCell::new(None),
        });
        let s = Rc::clone(&shared);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let past = s.deadline.get().is_some_and(|end| Instant::now() >= end);
            if past {
                s.interrupted.set(true);
            }
            past
        })));
        // Kept for `unhandled`, which judges the reason once the jobs are drained: the
        // tracker runs no JavaScript, since QuickJS may call it with the stack or the
        // memory nearly exhausted.
        let s = Rc::clone(&shared);
        runtime.set_host_promise_rejection_tracker(Some(Box::new(
            move |ctx, promise, reason, handled| {
                let Ok(mut slot) = s.rejection.try_borrow_mut() else {
                    return;
                };
                match (&*slot, handled) {
                    (None, false) => {
                        *slot = Some((
                            Persistent::save(&ctx, promise),
                            Persistent::save(&ctx, reason),
                        ));
                    }
                    (Some((first, _)), true)
                        if first
                            .clone()
                            .restore(&ctx)
                            .is_ok_and(|first| first == promise) =>
                    {
                        *slot = None;
                    }
                    _ => {}
                }
            },
        )));
        // QuickJS resolves a module's static imports while it compiles it.
        let bytecode = Self::compile(&runtime, source, &memory).map_err(|failure| match import
            .borrow()
            .as_deref()
        {
            Some(name) => LoadFailure::MissingImport {
                name: Text::truncated(name),
            },
            None => failure,
        })?;
        let context =
            Context::custom::<Intrinsics>(&runtime).map_err(|_| LoadFailure::Memory {})?;
        let time = time_for(load.fuel, fuel_per_ms);
        arm(&shared, time);
        let exports = context.with(|ctx| -> Result<_, LoadFailure> {
            let as_load = |f: Failure| match f.kind {
                TrapKind::Fuel => LoadFailure::Fuel {},
                TrapKind::Memory => LoadFailure::Memory {},
                _ => LoadFailure::Trap {},
            };
            let nl = host_functions(&ctx, &shared).map_err(|_| LoadFailure::Memory {})?;
            ctx.globals()
                .set("nl", nl)
                .map_err(|_| LoadFailure::Memory {})?;
            // SAFETY: the bytecode was written by `compile` above, in this process, by
            // this engine, from the package's source; it never came from the package.
            let (module, promise) = unsafe { Module::load(ctx.clone(), &bytecode) }
                .and_then(|module| module.eval())
                .map_err(|e| as_load(failure(&ctx, e, &shared)))?;
            drain(&ctx, &shared).map_err(as_load)?;
            match promise.state() {
                PromiseState::Resolved => {}
                // Top-level `await` on something that never settles.
                PromiseState::Pending => return Err(LoadFailure::Trap {}),
                PromiseState::Rejected => {
                    let error = promise
                        .result::<Value>()
                        .and_then(Result::err)
                        .unwrap_or(Error::Unknown);
                    return Err(as_load(failure(&ctx, error, &shared)));
                }
            }
            let namespace = module
                .namespace()
                .map_err(|_| LoadFailure::InvalidModule {})?;
            let export = |name: &str| -> Result<Persistent<Function<'static>>, LoadFailure> {
                let value: Value = namespace
                    .get(name)
                    .map_err(|_| LoadFailure::InvalidModule {})?;
                let function = value.into_function().ok_or(LoadFailure::InvalidModule {})?;
                Ok(Persistent::save(&ctx, function))
            };
            Ok((export("start")?, export("handle")?))
        });
        disarm(&shared);
        let (start, handle) = exports?;
        Ok(Instance {
            start,
            handle,
            context,
            _runtime: runtime,
            shared,
            _import: import,
            time,
            fuel_per_ms,
        })
    }
}

/// The raw runtime, which rquickjs gives only through a context: a throwaway base
/// context, freed at once.
fn runtime_ptr(runtime: &rquickjs::Runtime) -> Result<*mut qjs::JSRuntime, LoadFailure> {
    let context = Context::base(runtime).map_err(|_| LoadFailure::Memory {})?;
    // SAFETY: the context is live; JS_GetRuntime only reads its runtime pointer.
    Ok(unsafe { qjs::JS_GetRuntime(context.as_raw().as_ptr()) })
}

fn arm(shared: &Shared, time: Duration) {
    shared.interrupted.set(false);
    shared.memory.refused.set(false);
    shared.deadline.set(Some(Instant::now() + time));
}

fn disarm(shared: &Shared) {
    shared.deadline.set(None);
    drop(shared.rejection.borrow_mut().take());
}

impl Instance {
    /// Calls `start` or `handle` with `args`, then runs the jobs it queued, all under one
    /// deadline.
    fn invoke(
        &mut self,
        which: Export,
        json: String,
        data: Option<Vec<u8>>,
    ) -> Result<(), Failure> {
        arm(&self.shared, self.time);
        let shared = &self.shared;
        let function = match which {
            Export::Start => self.start.clone(),
            Export::Handle => self.handle.clone(),
        };
        let result = self.context.with(|ctx| {
            let function = function
                .restore(&ctx)
                .map_err(|e| failure(&ctx, e, shared))?;
            let data = match data {
                Some(bytes) => TypedArray::<u8>::new(ctx.clone(), bytes)
                    .map(TypedArray::into_value)
                    .map_err(|e| failure(&ctx, e, shared))?,
                None => Value::new_undefined(ctx.clone()),
            };
            function
                .call::<_, Value>((json, data))
                .map_err(|e| failure(&ctx, e, shared))?;
            drain(&ctx, shared)
        });
        disarm(&self.shared);
        result
    }

    /// Ends an invocation that started at `began`: queues `usage` when it is due.
    fn account(&mut self, began: Instant) {
        let now = Instant::now();
        let micros =
            u64::try_from(now.saturating_duration_since(began).as_micros()).unwrap_or(u64::MAX);
        let fuel = micros.saturating_mul(self.fuel_per_ms) / 1000;
        let memory = u64::try_from(self.shared.memory.used.get()).unwrap_or(u64::MAX);
        self.shared.guest.borrow_mut().usage(memory, fuel, now);
    }

    fn frames(&self) -> Vec<u8> {
        self.shared.guest.borrow_mut().take_frames()
    }
}

#[derive(Clone, Copy)]
enum Export {
    Start,
    Handle,
}

impl Runtime for Js {
    type Instance = Instance;

    /// One worker: a JavaScript host runs one instance.
    const WORKERS: usize = 1;

    fn init(&self, limits: &HostLimits, fuel_per_ms_hint: u64) -> Result<(), String> {
        if limits.workers != 1 || limits.max_instances != Some(1) {
            return Err(
                "a JavaScript host runs one instance on one worker (workers 1, max_instances 1)"
                    .into(),
            );
        }
        self.fuel_per_ms.store(fuel_per_ms_hint, Ordering::Relaxed);
        Ok(())
    }

    fn load(&self, id: InstanceId, load: Load, out: &mut Vec<u8>) -> Option<Instance> {
        let fail = |reason: LoadFailure, out: &mut Vec<u8>| {
            push(
                out,
                &HostMessage::LoadFailed {
                    instance: id,
                    reason,
                },
            );
            None
        };
        let began = Instant::now();
        let mut instance = match self.create(id, &load) {
            Ok(instance) => instance,
            Err(reason) => return fail(reason, out),
        };
        let json = match serde_json::to_string(&load.start) {
            Ok(json) => json,
            Err(e) => {
                eprintln!("error: cannot serialize start of instance {id}: {e}");
                return fail(LoadFailure::Trap {}, out);
            }
        };
        if let Err(failure) = instance.invoke(Export::Start, json, None) {
            // The instance is not created, so what it asked for during start is dropped.
            drop(instance.frames());
            let reason = match failure.kind {
                TrapKind::Fuel => LoadFailure::Fuel {},
                TrapKind::Memory => LoadFailure::Memory {},
                _ => LoadFailure::Trap {},
            };
            return fail(reason, out);
        }
        push(out, &HostMessage::Loaded { instance: id });
        instance.account(began);
        out.extend(instance.frames());
        Some(instance)
    }

    fn deliver(
        &self,
        instance: &mut Instance,
        delivery: Delivery,
        attachment: Option<Vec<u8>>,
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        instance.shared.guest.borrow_mut().arrives(&delivery)?;
        let kind = delivery.kind();
        let json = serde_json::to_string(&delivery)
            .map_err(|e| format!("cannot serialize a {} delivery: {e}", kind.name()))?;
        let began = Instant::now();
        if let Err(failure) = instance.invoke(Export::Handle, json, attachment) {
            let mut guest = instance.shared.guest.borrow_mut();
            let id = guest.instance();
            if let Some(detail) = &failure.detail {
                guest.log(3, detail.as_bytes(), Instant::now());
            }
            guest.push(&trap_message(id, failure.kind, kind));
        }
        instance.account(began);
        out.extend(instance.frames());
        Ok(())
    }
}

fn trap_message(instance: InstanceId, kind: TrapKind, during: DeliveryKind) -> HostMessage {
    HostMessage::Trap {
        instance,
        kind,
        during,
    }
}

fn push(out: &mut Vec<u8>, message: &HostMessage) {
    match scheduler::frames(message) {
        Ok(frames) => out.extend(frames),
        Err(e) => eprintln!("error: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reported_version_is_the_linked_engines() {
        // SAFETY: JS_GetVersion returns a static NUL-terminated string.
        let linked = unsafe { CStr::from_ptr(qjs::JS_GetVersion()) };
        assert_eq!(linked.to_str().unwrap(), VERSION);
    }

    #[test]
    fn the_deadline_is_the_fuel_at_the_hinted_rate_and_never_zero() {
        assert_eq!(time_for(150_000_000, 3_000_000), Duration::from_millis(50));
        assert_eq!(time_for(10_000_000, 3_000_000), Duration::from_millis(3));
        assert_eq!(time_for(1, 3_000_000), Duration::from_millis(1));
        // A zero hint never reaches here (the decoder refuses it); it cannot divide by 0.
        assert_eq!(time_for(5, 0), Duration::from_millis(5));
    }
}
