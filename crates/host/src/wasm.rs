//! The WebAssembly runtime: wasmi, an interpreter (ADR 0018), and the ABI of
//! `docs/plugins/host-api.md` on top of it.
//!
//! One [`Engine`] for the host; one module, store and instance per plugin instance.
//! Modules are validated when they are loaded and each function is translated on its
//! first call (`CompilationMode::LazyTranslation`). Every store has its linear memory
//! limit, one memory, one table, one instance, and traps when growth fails; every
//! invocation gets the fuel `load` asked for. No WASI: a module that imports anything
//! but the five `nl` functions, with their exact types, is refused with the import's
//! name.
//!
//! The host functions read guest memory only within its bounds and copy what they read
//! before acting; a pointer or length outside the memory traps the invocation. Pointers
//! and lengths are the guest's 32-bit values taken as unsigned, as wasm32 addresses are.

use crate::abi::{Guest, MAX_LOG_BYTES};
use crate::scheduler::{self, Load, Runtime};
use ipc::InstanceId;
use ipc::delivery::{Delivery, DeliveryKind};
use ipc::messages::{HostMessage, LoadFailure, TrapKind};
use ipc::text::Text;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use wasmi::{
    Caller, CompilationMode, Config, Engine, Error, Extern, ExternType, Linker, Memory, Module,
    Store, StoreLimits, StoreLimitsBuilder, TrapCode, TypedFunc, ValType,
};

/// The runtime's name in `ready`.
pub const NAME: &str = "wasmi";
/// The runtime's version in `ready`. Keep it in step with the exact pin of `wasmi` in
/// `Cargo.toml`.
pub const VERSION: &str = "2.0.5";

/// Table elements an instance may have. Not documented: a function table holds one
/// entry per function whose address is taken, a few thousand in a large Rust module.
pub const MAX_TABLE_ELEMENTS: usize = 65_536;
/// Bytes `nl_random` fills at most per call (host-api, section 1).
pub const MAX_RANDOM: u32 = 256;

const MODULE: &str = "nl";

/// The functions the host offers, with their exact types (host-api, section 1).
const IMPORTS: &[(&str, &[ValType], &[ValType])] = &[
    (
        "nl_send",
        &[ValType::I32, ValType::I32, ValType::I32, ValType::I32],
        &[ValType::I32],
    ),
    ("nl_log", &[ValType::I32, ValType::I32, ValType::I32], &[]),
    ("nl_monotonic_ms", &[], &[ValType::I64]),
    ("nl_wall_ms", &[], &[ValType::I64]),
    ("nl_random", &[ValType::I32, ValType::I32], &[]),
];

/// What a store holds besides the instance.
struct Data {
    guest: Guest,
    limits: StoreLimits,
}

/// The host's WebAssembly runtime: the engine and the host functions every instance is
/// linked against.
pub struct Wasm {
    engine: Engine,
    linker: Linker<Data>,
}

/// One plugin instance: its store, memory and the exports the host calls.
pub struct Instance {
    store: Store<Data>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    handle: TypedFunc<(i32, i32, i32, i32), i32>,
    fuel: u64,
}

/// How an invocation ended abnormally.
fn trap_kind(error: &Error) -> TrapKind {
    match error.as_trap_code() {
        Some(TrapCode::OutOfFuel) => TrapKind::Fuel,
        Some(
            TrapCode::MemoryOutOfBounds
            | TrapCode::GrowthOperationLimited
            | TrapCode::OutOfSystemMemory,
        ) => TrapKind::Memory,
        Some(TrapCode::UnreachableCodeReached) => TrapKind::Unreachable,
        Some(TrapCode::StackOverflow) => TrapKind::Stack,
        _ => TrapKind::Other,
    }
}

fn out_of_bounds() -> Error {
    Error::from(TrapCode::MemoryOutOfBounds)
}

/// The range `[ptr, ptr + len)` of `memory`, or a trap when it is not inside.
fn range(memory: &[u8], ptr: i32, len: i32) -> Result<&[u8], Error> {
    let start = ptr as u32 as usize;
    let end = start
        .checked_add(len as u32 as usize)
        .ok_or_else(out_of_bounds)?;
    memory.get(start..end).ok_or_else(out_of_bounds)
}

fn memory_of(caller: &Caller<'_, Data>) -> Result<Memory, Error> {
    caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(out_of_bounds)
}

fn offered(module: &str, name: &str, ty: &ExternType) -> bool {
    let ExternType::Func(ty) = ty else {
        return false;
    };
    module == MODULE
        && IMPORTS.iter().any(|(n, params, results)| {
            *n == name && ty.params() == *params && ty.results() == *results
        })
}

fn wall_ms() -> i64 {
    // Rounded down to the second (host-api: coarse for timing attacks). A clock before
    // 1970 reads as the epoch.
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| {
        i64::try_from(d.as_secs()).unwrap_or(i64::MAX / 1000) * 1000
    })
}

/// Fills `buf` from the kernel. The system call itself, not glibc's `getrandom`, which
/// since glibc 2.41 first sets up a per-thread state for the vDSO with
/// `rt_sigprocmask` and `mmap`, calls the filter otherwise has no use for.
fn fill_random(buf: &mut [u8]) -> Result<(), Error> {
    let mut filled = 0;
    while filled < buf.len() {
        let rest = &mut buf[filled..];
        // SAFETY: the pointer and length describe `rest`, which getrandom writes at most.
        let n = unsafe {
            libc::syscall(
                libc::SYS_getrandom,
                rest.as_mut_ptr(),
                rest.len(),
                0 as libc::c_uint,
            )
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(Error::new(format!("nl_random: {e}")));
        }
        filled += n as usize;
    }
    Ok(())
}

impl Wasm {
    /// The engine with fuel metering and lazy translation, and the five host functions.
    /// `Err` says which function could not be defined, a bug of the host's.
    pub fn new() -> Result<Self, String> {
        let mut config = Config::default();
        config.consume_fuel(true);
        config.compilation_mode(CompilationMode::LazyTranslation);
        let engine = Engine::new(&config);
        let mut linker = Linker::<Data>::new(&engine);
        let e = |e: wasmi::errors::LinkerError| format!("cannot define the host functions: {e}");
        linker
            .func_wrap(
                MODULE,
                "nl_send",
                |mut caller: Caller<'_, Data>, ptr: i32, len: i32, data_ptr: i32, data_len: i32| {
                    let memory = memory_of(&caller)?;
                    let (bytes, data) = memory.data_and_store_mut(&mut caller);
                    let json = range(bytes, ptr, len)?;
                    let body = if data_len == 0 {
                        None
                    } else {
                        Some(range(bytes, data_ptr, data_len)?)
                    };
                    Ok(data.guest.send(json, body))
                },
            )
            .map_err(e)?;
        linker
            .func_wrap(
                MODULE,
                "nl_log",
                |mut caller: Caller<'_, Data>, level: i32, ptr: i32, len: i32| {
                    let memory = memory_of(&caller)?;
                    let (bytes, data) = memory.data_and_store_mut(&mut caller);
                    let text = range(bytes, ptr, len)?;
                    let text = &text[..text.len().min(MAX_LOG_BYTES)];
                    data.guest.log(level, text, Instant::now());
                    Ok(())
                },
            )
            .map_err(e)?;
        linker
            .func_wrap(MODULE, "nl_monotonic_ms", |caller: Caller<'_, Data>| {
                caller.data().guest.monotonic_ms(Instant::now())
            })
            .map_err(e)?;
        linker.func_wrap(MODULE, "nl_wall_ms", wall_ms).map_err(e)?;
        linker
            .func_wrap(
                MODULE,
                "nl_random",
                |mut caller: Caller<'_, Data>, ptr: i32, len: i32| {
                    if len as u32 > MAX_RANDOM {
                        return Err(Error::new(format!(
                            "nl_random asks for more than {MAX_RANDOM} bytes"
                        )));
                    }
                    let memory = memory_of(&caller)?;
                    let bytes = memory.data_mut(&mut caller);
                    let start = ptr as u32 as usize;
                    let end = start
                        .checked_add(len as u32 as usize)
                        .ok_or_else(out_of_bounds)?;
                    fill_random(bytes.get_mut(start..end).ok_or_else(out_of_bounds)?)
                },
            )
            .map_err(e)?;
        Ok(Self { engine, linker })
    }

    /// Steps of `load` before the guest's start runs; `Err` is the reason to report.
    fn create(
        &self,
        id: InstanceId,
        load: &Load,
    ) -> Result<(Store<Data>, wasmi::Instance), LoadFailure> {
        let module = Module::new(&self.engine, &load.module[..])
            .map_err(|_| LoadFailure::InvalidModule {})?;
        if let Some(import) = module
            .imports()
            .find(|i| !offered(i.module(), i.name(), i.ty()))
        {
            return Err(LoadFailure::MissingImport {
                name: Text::truncated(&format!("{}.{}", import.module(), import.name())),
            });
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(load.memory_bytes)
            .memories(1)
            .tables(1)
            .table_elements(MAX_TABLE_ELEMENTS)
            .instances(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(
            &self.engine,
            Data {
                guest: Guest::new(id, Instant::now()),
                limits,
            },
        );
        store.limiter(|data| &mut data.limits);
        store
            .set_fuel(load.fuel)
            .map_err(|_| LoadFailure::Trap {})?;
        // Instantiation runs the module's own start function, if it has one.
        let instance = self
            .linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| match e.as_trap_code().map(|_| trap_kind(&e)) {
                Some(TrapKind::Fuel) => LoadFailure::Fuel {},
                Some(TrapKind::Memory) => LoadFailure::Memory {},
                Some(_) => LoadFailure::Trap {},
                // A memory or table the limits refused, or a data segment that does not
                // fit: the module needs more than it may have.
                None => LoadFailure::Memory {},
            })?;
        Ok((store, instance))
    }
}

impl Instance {
    /// Copies `bytes` into a buffer the guest allocates. `nl_alloc` returning 0 traps as
    /// `memory` (host-api, section 1).
    fn put(&mut self, bytes: &[u8]) -> Result<(i32, i32), TrapKind> {
        let len = i32::try_from(bytes.len()).map_err(|_| TrapKind::Memory)?;
        let ptr = self
            .alloc
            .call(&mut self.store, len)
            .map_err(|e| trap_kind(&e))?;
        if ptr == 0 {
            return Err(TrapKind::Memory);
        }
        self.memory
            .write(&mut self.store, ptr as u32 as usize, bytes)
            .map_err(|_| TrapKind::Memory)?;
        Ok((ptr, len))
    }

    /// Starts an invocation's fuel.
    fn refuel(&mut self) -> Result<(), String> {
        self.store
            .set_fuel(self.fuel)
            .map_err(|e| format!("cannot set fuel: {e}"))
    }

    /// Ends an invocation: queues `usage` when it is due.
    fn account(&mut self) {
        let left = self.store.get_fuel().unwrap_or(0);
        let used = self.fuel.saturating_sub(left);
        let memory = self.memory.data_size(&self.store) as u64;
        self.store
            .data_mut()
            .guest
            .usage(memory, used, Instant::now());
    }

    fn guest(&mut self) -> &mut Guest {
        &mut self.store.data_mut().guest
    }
}

impl Runtime for Wasm {
    type Instance = Instance;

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
        let (store, instance) = match self.create(id, &load) {
            Ok(created) => created,
            Err(reason) => return fail(reason, out),
        };
        let memory = instance.get_memory(&store, "memory");
        let alloc = instance.get_typed_func::<i32, i32>(&store, "nl_alloc");
        let start = instance.get_typed_func::<(i32, i32), i32>(&store, "nl_start");
        let handle = instance.get_typed_func::<(i32, i32, i32, i32), i32>(&store, "nl_handle");
        let (Some(memory), Ok(alloc), Ok(start), Ok(handle)) = (memory, alloc, start, handle)
        else {
            return fail(LoadFailure::InvalidModule {}, out);
        };
        let mut instance = Instance {
            store,
            memory,
            alloc,
            handle,
            fuel: load.fuel,
        };
        let json = match serde_json::to_vec(&load.start) {
            Ok(json) => json,
            Err(e) => {
                eprintln!("error: cannot serialize start of instance {id}: {e}");
                return fail(LoadFailure::Trap {}, out);
            }
        };
        if let Err(e) = instance.refuel() {
            eprintln!("error: {e}");
            return fail(LoadFailure::Trap {}, out);
        }
        let result = instance.put(&json).and_then(|(ptr, len)| {
            start
                .call(&mut instance.store, (ptr, len))
                .map_err(|e| trap_kind(&e))
        });
        let reason = match result {
            Ok(0) => None,
            // A start that reports failure: the plugin could not start.
            Ok(_) => Some(LoadFailure::Trap {}),
            Err(TrapKind::Fuel) => Some(LoadFailure::Fuel {}),
            Err(TrapKind::Memory) => Some(LoadFailure::Memory {}),
            Err(_) => Some(LoadFailure::Trap {}),
        };
        if let Some(reason) = reason {
            // The instance is not created, so what it asked for during start is dropped.
            drop(instance.guest().take_frames());
            return fail(reason, out);
        }
        push(out, &HostMessage::Loaded { instance: id });
        instance.account();
        out.extend(instance.guest().take_frames());
        Some(instance)
    }

    fn deliver(
        &self,
        instance: &mut Instance,
        delivery: Delivery,
        attachment: Option<Vec<u8>>,
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        instance.guest().arrives(&delivery)?;
        let kind = delivery.kind();
        let json = serde_json::to_vec(&delivery)
            .map_err(|e| format!("cannot serialize a {} delivery: {e}", kind.name()))?;
        instance.refuel()?;
        let handle = instance.handle;
        let result = instance.put(&json).and_then(|(ptr, len)| {
            let (data_ptr, data_len) = match attachment.as_deref() {
                Some(data) => instance.put(data)?,
                None => (0, 0),
            };
            handle
                .call(&mut instance.store, (ptr, len, data_ptr, data_len))
                .map_err(|e| trap_kind(&e))
        });
        let id = instance.guest().instance();
        match result {
            Ok(0) => {}
            Ok(code) => instance.guest().log(
                3,
                format!("nl_handle returned {code} for a {} delivery", kind.name()).as_bytes(),
                Instant::now(),
            ),
            Err(trap) => instance.guest().push(&trap_message(id, trap, kind)),
        }
        instance.account();
        out.extend(instance.guest().take_frames());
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
