# Plugin runtime spike

Throwaway prototypes for the plugin platform's spikes S1 (runtime) and S2 (sandbox)
of `docs/plugins/implementation-plan.md`, extended to the question of running widget
logic written in JavaScript inside the plugin host. Not part of the browser's
workspace or build; nothing here is production code. Findings and numbers:
`results/plugin-runtime-s1-2026-12-02/` and `results/plugin-runtime-sandbox-2026-12-02/`.

## Layout

- `guests/` (own workspace, `wasm32-unknown-unknown`): modules implementing the ABI of
  `docs/plugins/host-api.md` (`nl_alloc`, `nl_start`, `nl_handle`; imports from `nl`).
  - `tpl-widget`: stand-in for the "widget" template with logic: a `data` delivery of
    about 2 KiB in, a 200-node component tree of about 18 KiB out, re-rendered on
    clicks; also the Rust compute benchmark (`bench_compute`).
  - `tpl-logic`: stand-in for the "logic" template: event batches, counts, `ack`,
    a `notify` every 50 events.
  - `tpl-agent`: stand-in for the "agent" template's model loop: a `reply` with the
    model's answer as attachment, the next `net_fetch` with the conversation as body.
    The automation requests are not defined in `ipc` yet and are not exercised.
  - `qjs`: QuickJS-ng 0.18.0 (through `rquickjs` 0.15.0, which builds it for
    `wasm32-unknown-unknown` against its vendored wasi-libc) as a plugin module. Its
    only import beyond `nl` is `env.__rquickjs_host_now_us`. Spike-only exports load
    the plugin's script (`qjs_load`), compile it to bytecode (`qjs_compile`) and run
    the JavaScript benchmark (`bench_js`). `src/engine.rs` is shared with the host's
    native QuickJS option, so both run the same engine code.
- `js/widget.js`: the same status widget in JavaScript with hooks (`useState`), as
  the JSX transform (`jsxFactory: h`) would emit it, with a small runtime standing in
  for an SDK; `js/bench.js`: the compute benchmark in JavaScript (same checksum).
- `host/` (own workspace): `rtbench`, one binary per runtime option through features:
  `wasmi` (eager or lazy translation), `wasmtime` (Cranelift, native code), `pulley`
  (wasmtime compiling to its Pulley interpreter), `qjs` (QuickJS natively through
  `rquickjs`, with a heap limit and an interrupt handler), `wizer` (tool mode that
  snapshots a started JavaScript guest). `src/sandbox.rs` holds the sandbox in the
  order of `docs/plugins/process-model.md` section 3, with a hand-written seccomp
  filter, and the probes. Host-side checks use the real `ipc` decoder and
  `plugins::components::validate`.
- `build.sh` builds all of it into `target/`; `run.mjs` and `syscalls.mjs` measure
  (they wait for a quiet machine) and write `results/`.

## Running

```sh
spikes/plugin-runtime/build.sh
node spikes/plugin-runtime/run.mjs --name plugin-runtime-s1
TMPDIR=<scratch dir> node spikes/plugin-runtime/syscalls.mjs --name plugin-runtime-sandbox
```

The guests need `rustup target add wasm32-unknown-unknown` and a clang with the
WebAssembly back end (the system clang is used by `rquickjs-sys`'s build script).
