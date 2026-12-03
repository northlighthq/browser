//! wasmtime: Cranelift to native code (needs executable memory), or Cranelift to Pulley
//! bytecode run by wasmtime's interpreter (no executable memory). Fuel on, default
//! memory configuration (guard pages and signal-based traps), no parallel compilation.

use crate::rt::{self, FUEL, Instance, MAX_SEND, Runtime, Sent};
use wasmtime::{
    Caller, Config, Engine, Extern, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TypedFunc,
};

pub struct State {
    sent: Vec<Sent>,
    limits: StoreLimits,
    started: std::time::Instant,
}

pub struct Wasmtime {
    pub engine: Engine,
    linker: Linker<State>,
}

fn memory(caller: &mut Caller<'_, State>) -> Option<Memory> {
    caller.get_export("memory").and_then(Extern::into_memory)
}

fn read(caller: &mut Caller<'_, State>, ptr: i32, len: i32) -> Option<Vec<u8>> {
    let mem = memory(caller)?;
    let mut buf = vec![0u8; usize::try_from(len).ok()?];
    mem.read(&*caller, usize::try_from(ptr).ok()?, &mut buf)
        .ok()?;
    Some(buf)
}

impl Wasmtime {
    pub fn new(pulley: bool) -> Result<Self, String> {
        let mut config = Config::new();
        config.consume_fuel(true);
        if pulley {
            #[cfg(feature = "pulley")]
            {
                config.target("pulley64").map_err(|e| e.to_string())?;
            }
            #[cfg(not(feature = "pulley"))]
            return Err("built without the pulley feature".into());
        }
        let engine = Engine::new(&config).map_err(|e| e.to_string())?;
        let mut linker = Linker::<State>::new(&engine);
        fn e(e: impl std::fmt::Display) -> String {
            e.to_string()
        }
        linker
            .func_wrap(
                "nl",
                "nl_send",
                |mut caller: Caller<'_, State>, ptr: i32, len: i32, dp: i32, dl: i32| -> i32 {
                    if len as usize > MAX_SEND || dl as usize > MAX_SEND {
                        return 413;
                    }
                    let Some(json) = read(&mut caller, ptr, len) else {
                        return 400;
                    };
                    let data = if dl > 0 {
                        read(&mut caller, dp, dl).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    caller.data_mut().sent.push((json, data));
                    0
                },
            )
            .map_err(e)?;
        linker
            .func_wrap(
                "nl",
                "nl_log",
                |mut caller: Caller<'_, State>, level: i32, ptr: i32, len: i32| {
                    if let Some(text) = read(&mut caller, ptr, len.min(2000)) {
                        eprintln!("guest log {level}: {}", String::from_utf8_lossy(&text));
                    }
                },
            )
            .map_err(e)?;
        linker
            .func_wrap(
                "nl",
                "nl_monotonic_ms",
                |caller: Caller<'_, State>| -> i64 {
                    caller.data().started.elapsed().as_millis() as i64
                },
            )
            .map_err(e)?;
        linker
            .func_wrap("nl", "nl_wall_ms", || -> i64 { rt::wall_ms() })
            .map_err(e)?;
        linker
            .func_wrap(
                "nl",
                "nl_random",
                |mut caller: Caller<'_, State>, ptr: i32, len: i32| {
                    let mut buf = vec![0u8; len.clamp(0, 256) as usize];
                    rt::fill_random(&mut buf);
                    if let Some(mem) = memory(&mut caller) {
                        let _ = mem.write(&mut caller, ptr as usize, &buf);
                    }
                },
            )
            .map_err(e)?;
        linker
            .func_wrap("env", "__rquickjs_host_now_us", || -> f64 { rt::now_us() })
            .map_err(e)?;
        Ok(Wasmtime { engine, linker })
    }

    /// A compiled module as bytes (what a host would cache to skip compilation).
    pub fn serialize(&self, module: &Module) -> Result<Vec<u8>, String> {
        module.serialize().map_err(|e| e.to_string())
    }

    /// Loads a module from `serialize`'s bytes.
    pub fn deserialize(&self, bytes: &[u8]) -> Result<Module, String> {
        // SAFETY: the bytes come from `serialize` of this engine in this process; wasmtime
        // checks the engine configuration and version in the header.
        unsafe { Module::deserialize(&self.engine, bytes) }.map_err(|e| e.to_string())
    }
}

pub struct Inst {
    store: Store<State>,
    instance: wasmtime::Instance,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    fuel_used: u64,
}

impl Runtime for Wasmtime {
    type Module = Module;
    type Inst = Inst;

    fn compile(&self, wasm: &[u8]) -> Result<Module, String> {
        Module::new(&self.engine, wasm).map_err(|e| e.to_string())
    }

    fn instantiate(&self, module: &Module, memory_limit: usize) -> Result<Inst, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(memory_limit)
            .instances(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(
            &self.engine,
            State {
                sent: Vec::new(),
                limits,
                started: std::time::Instant::now(),
            },
        );
        store.limiter(|s| &mut s.limits);
        store.set_fuel(FUEL).map_err(|e| e.to_string())?;
        let instance = self
            .linker
            .instantiate(&mut store, module)
            .map_err(|e| e.to_string())?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or("no memory export")?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&mut store, "nl_alloc")
            .map_err(|e| e.to_string())?;
        Ok(Inst {
            store,
            instance,
            memory,
            alloc,
            fuel_used: 0,
        })
    }
}

impl Inst {
    #[cfg(feature = "wizer")]
    pub fn into_parts(self) -> (Store<State>, wasmtime::Instance) {
        (self.store, self.instance)
    }

    fn refuel(&mut self) -> Result<(), String> {
        self.store.set_fuel(rt::fuel()).map_err(|e| e.to_string())
    }

    fn account(&mut self) {
        let fuel = rt::fuel();
        self.fuel_used = fuel - self.store.get_fuel().unwrap_or(fuel);
    }

    fn put(&mut self, bytes: &[u8]) -> Result<i32, String> {
        let ptr = self
            .alloc
            .call(&mut self.store, bytes.len() as i32)
            .map_err(|e| e.to_string())?;
        if ptr == 0 {
            return Err("nl_alloc failed".into());
        }
        self.memory
            .write(&mut self.store, ptr as usize, bytes)
            .map_err(|e| e.to_string())?;
        Ok(ptr)
    }

    fn func<P: wasmtime::WasmParams, R: wasmtime::WasmResults>(
        &mut self,
        name: &str,
    ) -> Result<TypedFunc<P, R>, String> {
        self.instance
            .get_typed_func::<P, R>(&mut self.store, name)
            .map_err(|e| format!("{name}: {e}"))
    }
}

impl Instance for Inst {
    fn start(&mut self, start: &[u8]) -> Result<(), String> {
        self.refuel()?;
        let ptr = self.put(start)?;
        let f = self.func::<(i32, i32), i32>("nl_start")?;
        let rc = f
            .call(&mut self.store, (ptr, start.len() as i32))
            .map_err(|e| e.to_string())?;
        self.account();
        if rc != 0 {
            Err(format!("nl_start returned {rc}"))
        } else {
            Ok(())
        }
    }

    fn deliver(&mut self, msg: &[u8], data: &[u8]) -> Result<Vec<Sent>, String> {
        self.refuel()?;
        let ptr = self.put(msg)?;
        let (dp, dl) = if data.is_empty() {
            (0, 0)
        } else {
            (self.put(data)?, data.len() as i32)
        };
        let f = self.func::<(i32, i32, i32, i32), i32>("nl_handle")?;
        let rc = f
            .call(&mut self.store, (ptr, msg.len() as i32, dp, dl))
            .map_err(|e| e.to_string())?;
        self.account();
        if rc != 0 {
            return Err(format!("nl_handle returned {rc}"));
        }
        Ok(std::mem::take(&mut self.store.data_mut().sent))
    }

    fn qjs_load(&mut self, script: &[u8], bytecode: bool) -> Result<(), String> {
        self.refuel()?;
        let ptr = self.put(script)?;
        let f = self.func::<(i32, i32, i32), i32>("qjs_load")?;
        let rc = f
            .call(
                &mut self.store,
                (ptr, script.len() as i32, i32::from(bytecode)),
            )
            .map_err(|e| e.to_string())?;
        self.account();
        if rc != 0 {
            Err(format!("qjs_load returned {rc}"))
        } else {
            Ok(())
        }
    }

    fn qjs_compile(&mut self, source: &[u8]) -> Result<Vec<u8>, String> {
        self.refuel()?;
        let ptr = self.put(source)?;
        let f = self.func::<(i32, i32), i32>("qjs_compile")?;
        if f.call(&mut self.store, (ptr, source.len() as i32))
            .map_err(|e| e.to_string())?
            != 0
        {
            return Err("qjs_compile failed".into());
        }
        let p = self
            .func::<(), i32>("qjs_out_ptr")?
            .call(&mut self.store, ())
            .map_err(|e| e.to_string())?;
        let l = self
            .func::<(), i32>("qjs_out_len")?
            .call(&mut self.store, ())
            .map_err(|e| e.to_string())?;
        let mut out = vec![0u8; l as usize];
        self.memory
            .read(&self.store, p as usize, &mut out)
            .map_err(|e| e.to_string())?;
        Ok(out)
    }

    fn bench(&mut self, export: &str, n: u32) -> Result<u32, String> {
        self.refuel()?;
        let f = self.func::<i32, i32>(export)?;
        let r = f
            .call(&mut self.store, n as i32)
            .map_err(|e| e.to_string())?;
        self.account();
        Ok(r as u32)
    }

    fn memory_bytes(&mut self) -> usize {
        self.memory.data_size(&self.store)
    }

    fn fuel_used(&self) -> u64 {
        self.fuel_used
    }
}
