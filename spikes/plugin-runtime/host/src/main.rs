//! Plugin host spike: measures runtime options for plugin logic and their sandbox.
//! Spike code, not production: see `spikes/plugin-runtime/README.md`.
//!
//! Usage: `rtbench <mode> --rt <runtime> [--guest <guest>] [--n N] [--iters K]
//!         [--sandbox kill|trap] [--root <spike dir>]`; prints one JSON object.

mod mem;
#[cfg(feature = "qjs")]
mod native;
mod payload;
mod rt;
#[cfg(feature = "wasmi")]
mod rt_wasmi;
#[cfg(feature = "wasmtime")]
mod rt_wasmtime;
mod sandbox;
#[cfg(feature = "wizer")]
mod wizen;

use rt::{Instance, Runtime};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Instant;

struct Args {
    mode: String,
    rt: String,
    guest: String,
    n: u32,
    iters: u32,
    sandbox: Option<sandbox::Action>,
    root: PathBuf,
    out: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let mode = it.next().ok_or("missing mode")?;
    let mut a = Args {
        mode,
        rt: String::new(),
        guest: "widget".into(),
        n: 1,
        iters: 1,
        sandbox: None,
        root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."),
        out: None,
    };
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--rt" => a.rt = value()?,
            "--guest" => a.guest = value()?,
            "--n" => a.n = value()?.parse().map_err(|e| format!("--n: {e}"))?,
            "--iters" => a.iters = value()?.parse().map_err(|e| format!("--iters: {e}"))?,
            "--root" => a.root = PathBuf::from(value()?),
            "--out" => a.out = Some(PathBuf::from(value()?)),
            "--sandbox" => {
                a.sandbox = Some(match value()?.as_str() {
                    "kill" => sandbox::Action::Kill,
                    "trap" => sandbox::Action::Trap,
                    other => return Err(format!("--sandbox {other}: use kill or trap")),
                })
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

/// Everything a guest needs, read before the sandbox closes the file system (a real
/// host receives it over its socket).
struct Inputs {
    wasm: Vec<u8>,
    script: Option<(Vec<u8>, bool)>,
    memory_limit: usize,
}

fn read(path: PathBuf) -> Result<Vec<u8>, String> {
    std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn inputs(a: &Args) -> Result<Inputs, String> {
    let wasm_dir = a.root.join("guests/target/wasm32-unknown-unknown/release");
    let native = a.rt == "native";
    let (wasm_name, script) = match a.guest.as_str() {
        "widget" | "logic" | "agent" if native => {
            return Err("the native engine runs JavaScript guests only".into());
        }
        "widget" => ("tpl_widget.wasm", None),
        "logic" => ("tpl_logic.wasm", None),
        "agent" => ("tpl_agent.wasm", None),
        "js" => (
            "qjs.wasm",
            Some((read(a.root.join("js/widget.js"))?, false)),
        ),
        "js-bench" => ("qjs.wasm", Some((read(a.root.join("js/bench.js"))?, false))),
        "js-bc" => {
            let kind = if native { "native" } else { "wasm" };
            (
                "qjs.wasm",
                Some((
                    read(a.root.join(format!("target/widget.{kind}.qjsbc")))?,
                    true,
                )),
            )
        }
        "js-wizer" => ("widget.wizer.wasm", None),
        "raw" => ("", None),
        other => return Err(format!("unknown guest {other}")),
    };
    let wasm = match (native, wasm_name) {
        (true, _) => Vec::new(),
        (false, "") => sandbox::RAW_MODULE.to_vec(),
        (false, "widget.wizer.wasm") => read(a.root.join("target/widget.wizer.wasm"))?,
        (false, name) => read(wasm_dir.join(name))?,
    };
    let js = a.guest.starts_with("js");
    Ok(Inputs {
        wasm,
        script,
        memory_limit: if js {
            rt::MEMORY_LIMIT_JS
        } else {
            rt::MEMORY_LIMIT_RUST
        },
    })
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Instantiates, loads the script, starts: one plugin load after translation.
fn load<R: Runtime>(r: &R, m: &R::Module, inp: &Inputs) -> Result<(R::Inst, Value), String> {
    let t = Instant::now();
    let mut inst = r.instantiate(m, inp.memory_limit)?;
    let instantiate_ms = ms(t);
    let t = Instant::now();
    if let Some((script, bytecode)) = &inp.script {
        inst.qjs_load(script, *bytecode)?;
    }
    let script_ms = ms(t);
    let t = Instant::now();
    inst.start(br#"{"api":1,"granted":[],"config":{},"widgets":[],"theme":"dark","reduced_motion":false,"locale":"en","reason":"command"}"#)?;
    let start_ms = ms(t);
    Ok((
        inst,
        json!({"instantiate_ms": instantiate_ms, "script_ms": script_ms, "start_ms": start_ms}),
    ))
}

/// The guest's first delivery, the one that gives it its state (data, events or a reply).
fn first<I: Instance>(inst: &mut I, guest: &str) -> Result<Vec<rt::Sent>, String> {
    match guest {
        "logic" => inst.deliver(&payload::events(1)?, &[]),
        "agent" => {
            let (m, d) = payload::agent_reply(1)?;
            inst.deliver(&m, &d)
        }
        "js-bench" | "raw" => Ok(Vec::new()),
        _ => inst.deliver(&payload::data()?, &[]),
    }
}

fn run<R: Runtime>(r: &R, a: &Args, inp: &Inputs, extra: Value) -> Result<Value, String> {
    match a.mode.as_str() {
        "baseline" => {
            if let Some(action) = a.sandbox {
                sandbox::enter(action, &a.rt)?;
            }
            Ok(json!({"mem": mem::read()?}))
        }
        "instances" => {
            let initial = mem::read()?;
            let t = Instant::now();
            let m = r.compile(&inp.wasm)?;
            let compile_ms = ms(t);
            if let Some(action) = a.sandbox {
                sandbox::enter(action, &a.rt)?;
            }
            let before = mem::read()?;
            let mut insts = Vec::new();
            let mut linear = 0usize;
            for _ in 0..a.n {
                let (mut inst, _) = load(r, &m, inp)?;
                first(&mut inst, &a.guest)?;
                linear += inst.memory_bytes();
                insts.push(inst);
            }
            let after = mem::read()?;
            Ok(json!({"n": a.n, "compile_ms": compile_ms, "initial": initial, "before": before, "after": after,
                      "linear_bytes_total": linear}))
        }
        "load" => {
            // One plugin load per iteration: translate, instantiate, script, start, first
            // delivery. The first iteration of a process is the cold one.
            if let Some(action) = a.sandbox {
                sandbox::enter(action, &a.rt)?;
            }
            let mut samples = Vec::new();
            for _ in 0..a.iters {
                let t0 = Instant::now();
                let t = Instant::now();
                let m = r.compile(&inp.wasm)?;
                let compile_ms = ms(t);
                let (mut inst, mut phases) = load(r, &m, inp)?;
                let t = Instant::now();
                let sent = first(&mut inst, &a.guest)?;
                phases["first_delivery_ms"] = json!(ms(t));
                phases["compile_ms"] = json!(compile_ms);
                phases["total_ms"] = json!(ms(t0));
                phases["sent"] = json!(sent.len());
                samples.push(phases);
            }
            Ok(json!({"samples": samples}))
        }
        "deliver" => {
            let m = r.compile(&inp.wasm)?;
            if let Some(action) = a.sandbox {
                sandbox::enter(action, &a.rt)?;
            }
            let (mut inst, _) = load(r, &m, inp)?;
            let sent = first(&mut inst, &a.guest)?;
            let mut out_bytes = sent.iter().map(|s| s.0.len()).sum::<usize>();
            let nodes = sent.first().map(|s| payload::tree_nodes(&s.0)).unwrap_or(0);
            for s in &sent {
                payload::check(&s.0)?;
            }
            let mut guest_ms = Vec::new();
            let mut check_ms = Vec::new();
            let mut fuel = Vec::new();
            let mut in_bytes = 0;
            for i in 0..a.iters {
                // Widgets: a click (re-render) and a data refresh in turn; others: their kind.
                let (msg, data) = match a.guest.as_str() {
                    "logic" => (payload::events(u64::from(i) + 2)?, Vec::new()),
                    "agent" => payload::agent_reply(i + 2)?,
                    _ if a.mode == "deliver" && i % 2 == 0 => (payload::click(i % 32)?, Vec::new()),
                    _ => (payload::data()?, Vec::new()),
                };
                in_bytes = in_bytes.max(msg.len() + data.len());
                let t = Instant::now();
                let sent = inst.deliver(&msg, &data)?;
                guest_ms.push(ms(t));
                fuel.push(inst.fuel_used());
                out_bytes = out_bytes.max(sent.iter().map(|s| s.0.len() + s.1.len()).sum());
                let t = Instant::now();
                for s in &sent {
                    payload::check(&s.0)?;
                }
                check_ms.push(ms(t));
            }
            Ok(json!({"guest_ms": guest_ms, "check_ms": check_ms, "fuel": fuel,
                      "in_bytes_max": in_bytes, "out_bytes_max": out_bytes, "tree_nodes": nodes,
                      "linear_bytes": inst.memory_bytes()}))
        }
        "compute" => {
            let m = r.compile(&inp.wasm)?;
            let (mut inst, _) = load(r, &m, inp)?;
            let export = if a.guest == "widget" { "bench_compute" } else { "bench_js" };
            let mut times = Vec::new();
            let mut fuel = Vec::new();
            let mut sum = 0;
            for _ in 0..a.iters {
                let t = Instant::now();
                sum = inst.bench(export, a.n)?;
                times.push(ms(t));
                fuel.push(inst.fuel_used());
            }
            Ok(json!({"n": a.n, "ms": times, "fuel": fuel, "checksum": sum}))
        }
        "compile-js" => {
            let m = r.compile(&inp.wasm)?;
            let mut inst = r.instantiate(&m, inp.memory_limit)?;
            let source = read(a.root.join("js/widget.js"))?;
            let code = inst.qjs_compile(&source)?;
            let out = a.out.clone().ok_or("--out is required")?;
            std::fs::write(&out, &code).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
            Ok(json!({"bytecode_bytes": code.len(), "source_bytes": source.len()}))
        }
        "exercise" => sandbox::exercise(r, a, inp),
        #[cfg(feature = "wizer")]
        "wizen" => {
            let (script, bytecode) = inp.script.clone().ok_or("wizen needs a JavaScript guest")?;
            let t = Instant::now();
            let out = wizen::wizen(&inp.wasm, &script, bytecode)?;
            let wizen_ms = ms(t);
            let path = a.out.clone().ok_or("--out is required")?;
            std::fs::write(&path, &out).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            Ok(json!({"wizened_bytes": out.len(), "wizen_ms": wizen_ms}))
        }
        "idle" => {
            // A host with `n` loaded instances that waits on its input, as a host waits
            // on its socket; the driver measures processes like this from outside
            // (cgroup `memory.stat`, which includes kernel memory per process).
            let m = r.compile(&inp.wasm)?;
            if let Some(action) = a.sandbox {
                sandbox::enter(action, &a.rt)?;
            }
            let mut insts = Vec::new();
            for _ in 0..a.n {
                let (mut inst, _) = load(r, &m, inp)?;
                first(&mut inst, &a.guest)?;
                insts.push(inst);
            }
            let ready = format!("{}\n", json!({"ready": true, "mem": mem::read()?}));
            // SAFETY: writes a buffer we own to stdout; then blocks reading stdin into
            // a buffer we own until end of file.
            unsafe {
                libc::write(1, ready.as_ptr().cast(), ready.len());
                let mut buf = [0u8; 64];
                while libc::read(0, buf.as_mut_ptr().cast(), buf.len()) > 0 {}
            }
            drop(insts);
            Ok(json!({}))
        }
        "nothing" => Ok(json!({})),
        other => Err(format!("unknown mode {other}")),
    }
    .map(|mut v| {
        if let (Value::Object(o), Value::Object(e)) = (&mut v, extra) {
            o.extend(e);
            if let Some(r) = sandbox::report() {
                o.insert("sandbox".into(), r.clone());
            }
        }
        v
    })
}

fn main() {
    let result = mem::prepare().and_then(|()| parse_args()).and_then(|a| {
        if a.mode == "probe" {
            return sandbox::probe(&a.root);
        }
        let inp = inputs(&a)?;
        let extra = json!({"mode": a.mode, "rt": a.rt, "guest": a.guest, "wasm_bytes": inp.wasm.len(),
                           "script_bytes": inp.script.as_ref().map(|s| s.0.len())});
        dispatch(&a, &inp, extra)
    });
    match result {
        Ok(v) => println!("{v}"),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

fn dispatch(a: &Args, inp: &Inputs, extra: Value) -> Result<Value, String> {
    match a.rt.as_str() {
        #[cfg(feature = "wasmtime")]
        "wasmtime" | "pulley" if a.mode == "load-cached" => load_cached(
            &rt_wasmtime::Wasmtime::new(a.rt == "pulley")?,
            a,
            inp,
            extra,
        ),
        #[cfg(feature = "wasmi")]
        "wasmi" => run(&rt_wasmi::Wasmi::new(false)?, a, inp, extra),
        #[cfg(feature = "wasmi")]
        "wasmi-lazy" => run(&rt_wasmi::Wasmi::new(true)?, a, inp, extra),
        #[cfg(feature = "wasmtime")]
        "wasmtime" | "wasmtime-aot" => run(&rt_wasmtime::Wasmtime::new(false)?, a, inp, extra),
        #[cfg(feature = "pulley")]
        "pulley" => run(&rt_wasmtime::Wasmtime::new(true)?, a, inp, extra),
        #[cfg(feature = "qjs")]
        "native" => run(&native::Native, a, inp, extra),
        "none" => {
            if let Some(action) = a.sandbox {
                sandbox::enter(action, &a.rt)?;
            }
            Ok(json!({"mem": mem::read()?, "extra": extra}))
        }
        other => Err(format!("runtime {other} is not built in (features)")),
    }
}

/// wasmtime with a cache of compiled code: each load deserializes the module compiled
/// once (what a host would keep on disk or receive), then instantiates and starts.
#[cfg(feature = "wasmtime")]
fn load_cached(
    r: &rt_wasmtime::Wasmtime,
    a: &Args,
    inp: &Inputs,
    extra: Value,
) -> Result<Value, String> {
    let t = Instant::now();
    let compiled = r.serialize(&r.compile(&inp.wasm)?)?;
    let compile_ms = ms(t);
    let mut samples = Vec::new();
    for _ in 0..a.iters {
        let t0 = Instant::now();
        let t = Instant::now();
        let m = r.deserialize(&compiled)?;
        let deserialize_ms = ms(t);
        let (mut inst, mut phases) = load(r, &m, inp)?;
        let t = Instant::now();
        first(&mut inst, &a.guest)?;
        phases["first_delivery_ms"] = json!(ms(t));
        phases["deserialize_ms"] = json!(deserialize_ms);
        phases["total_ms"] = json!(ms(t0));
        samples.push(phases);
    }
    let mut v = json!({"samples": samples, "compiled_bytes": compiled.len(), "compile_once_ms": compile_ms});
    if let (Value::Object(o), Value::Object(e)) = (&mut v, extra) {
        o.extend(e);
    }
    Ok(v)
}
