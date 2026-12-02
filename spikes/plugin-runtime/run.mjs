#!/usr/bin/env node
// Measurement driver of the plugin runtime spike. Waits for a quiet machine, runs the
// `rtbench` binaries (one per runtime option, built by `build.sh`) pinned to one CPU,
// and writes `results/<name>-<date>/run.json`.
//
//   node spikes/plugin-runtime/run.mjs --name plugin-runtime-s1 [--cpu 6] [--quick]
//
// Two gates, checked before each step and recorded with it (`conditions`):
// - memory steps (baseline, instances, processes) measure the host's own PSS and its
//   scope's memory.stat, which another idle program does not change: external power and
//   load1 < 4;
// - timing steps (load, deliver, compute): external power, load1 < 1.0 and no `cargo`,
//   `rustc` or end-to-end test (`tools/e2e/`) anywhere, nor any process whose command
//   line matches the `NL_TIMING_BLOCK` pattern (another checkout's jobs). After
//   `--max-wait-min` (default 120) without such a window the timing steps run anyway
//   and are marked `gate: "timed out"`, with the load and processes seen.
// Each step records the processes using the most CPU before and after it (names only).
//
// Statistics: p50 and p95 by nearest rank over the samples listed with each figure
// (sorted ascending, element ceil(q * n) - 1). Per-instance memory is the least-squares
// slope of the governed memory added by N instances (N = 1, 10, 50; several processes
// each) over N; the intercept is what the first instance costs beyond the slope.

import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const here = path.dirname(new URL(import.meta.url).pathname);
const repo = path.resolve(here, "../..");
const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => {
    if (a.startsWith("--")) acc.push([a.slice(2), all[i + 1] && !all[i + 1].startsWith("--") ? all[i + 1] : true]);
    return acc;
  }, []),
);
const name = args.name || "plugin-runtime-s1";
// This machine's process manager (procmgrd) moves every process whose executable path
// contains "node" into a group restricted to the odd CPUs, and those whose path contains
// "browser" or "idea" (as this repository's path does) into groups with a lower
// priority. The driver runs under node, so its children are pinned to an odd CPU, and
// the binaries are run from a copy outside the repository (`binDir`).
const cpu = String(args.cpu ?? 3);
const binDir = path.join(process.env.HOME, ".cache", "nl-spike-rt");
const quick = Boolean(args.quick);
const date = new Date().toISOString().slice(0, 10);
// `--smoke <dir>`: a functional check of the driver; skips the quiet gate and writes
// into <dir>, never into results/.
const smoke = typeof args.smoke === "string" ? args.smoke : null;
const outDir = smoke ?? path.join(repo, "results", `${name}-${date}`);

const bin = (variant) => path.join(binDir, `rtbench-${variant}`);
function copyBinaries() {
  fs.mkdirSync(binDir, { recursive: true });
  for (const f of fs.readdirSync(path.join(here, "target", "bin"))) {
    fs.copyFileSync(path.join(here, "target", "bin", f), path.join(binDir, f));
    fs.chmodSync(path.join(binDir, f), 0o755);
  }
}
const read = (p) => { try { return fs.readFileSync(p, "utf8").trim(); } catch { return null; } };
const sh = (cmd, a) => { try { return execFileSync(cmd, a, { encoding: "utf8" }).trim(); } catch { return null; } };

// ---- quiet gate ----
function conditions() {
  const supplies = fs.readdirSync("/sys/class/power_supply").map((s) => ({
    name: s, type: read(`/sys/class/power_supply/${s}/type`), online: read(`/sys/class/power_supply/${s}/online`),
  }));
  // External power: the mains adapter or a USB-C power source.
  const ac = supplies.some((s) => (s.type === "Mains" || s.type === "USB") && s.online === "1");
  const load = read("/proc/loadavg").split(" ").slice(0, 3).map(Number);
  const count = (argv) => {
    const r = spawnSync("pgrep", argv, { encoding: "utf8" });
    return r.stdout.trim() ? r.stdout.trim().split("\n").length : 0;
  };
  const busy = {};
  for (const p of ["cargo", "rustc", "browser", "nldev"]) busy[p] = count(["-x", p]);
  busy.e2e = count(["-f", "tools/e2e/"]);
  if (process.env.NL_TIMING_BLOCK) busy.blockPattern = count(["-f", process.env.NL_TIMING_BLOCK]);
  const memoryQuiet = ac && load[0] < 4;
  const timingQuiet = ac && load[0] < 1.0 && busy.cargo === 0 && busy.rustc === 0 && busy.e2e === 0 && !busy.blockPattern;
  const top = (sh("ps", ["-eo", "pcpu=,comm=", "--sort=-pcpu"]) ?? "ps failed").split("\n").slice(0, 10).map((l) => l.trim());
  const online = read("/sys/devices/system/cpu/online");
  const maxFreqKHz = Number(read(`/sys/devices/system/cpu/cpu${cpu}/cpufreq/cpuinfo_max_freq`));
  return { time: new Date().toISOString(), ac, supplies, load, busy, top, online, maxFreqKHz, memoryQuiet, timingQuiet };
}

const startedAt = Date.now();
async function waitQuiet(label, kind) {
  if (smoke) return { ...conditions(), gate: "smoke" };
  const deadline = startedAt + Number(args["max-wait-min"] ?? 120) * 60_000;
  for (;;) {
    const c = conditions();
    if (kind === "memory" ? c.memoryQuiet : c.timingQuiet) return { ...c, gate: "quiet" };
    console.error(`[${label}] not quiet for ${kind}: load ${c.load[0]}, ac ${c.ac}, busy ${JSON.stringify(c.busy)}; waiting`);
    if (Date.now() > deadline) {
      if (kind === "memory") throw new Error(`machine never became quiet for ${label}`);
      console.error(`[${label}] gave up waiting; measuring anyway, marked "timed out"`);
      return { ...c, gate: "timed out" };
    }
    await new Promise((r) => setTimeout(r, 120_000));
  }
}

// ---- running ----
function run(variant, argv) {
  const r = spawnSync("taskset", ["-c", cpu, bin(variant), ...argv, "--root", here], { encoding: "utf8", maxBuffer: 64 << 20 });
  if (r.status !== 0) throw new Error(`${variant} ${argv.join(" ")}: exit ${r.status}: ${r.stderr}`);
  return JSON.parse(r.stdout);
}

const q = (xs, p) => { const s = [...xs].sort((a, b) => a - b); return s[Math.max(0, Math.ceil(p * s.length) - 1)]; };
const stats = (xs) => ({ n: xs.length, p50: q(xs, 0.5), p95: q(xs, 0.95), min: Math.min(...xs), max: Math.max(...xs) });

function slope(points) {
  const n = points.length;
  const mx = points.reduce((a, p) => a + p[0], 0) / n;
  const my = points.reduce((a, p) => a + p[1], 0) / n;
  const sxx = points.reduce((a, p) => a + (p[0] - mx) ** 2, 0);
  const sxy = points.reduce((a, p) => a + (p[0] - mx) * (p[1] - my), 0);
  const b = sxy / sxx;
  return { perInstanceBytes: b, interceptBytes: my - b * mx, points: points.length };
}

const RUNTIMES = ["wasmi", "wasmi-lazy", "wasmtime", "pulley"];
const variantOf = (rt) => ({ "wasmi-lazy": "wasmi" })[rt] ?? (rt === "native" ? "qjs" : rt);
const GUESTS_WASM = ["widget", "logic", "agent", "js", "js-bc", "js-wizer"];
const GUESTS_NATIVE = ["js", "js-bc"];
const combos = [
  ...RUNTIMES.flatMap((rt) => GUESTS_WASM.map((g) => [rt, g])),
  ...GUESTS_NATIVE.map((g) => ["native", g]),
];

function environment() {
  const cpuModel = (read("/proc/cpuinfo").match(/model name\s*:\s*(.*)/) || [])[1];
  const cg = read("/proc/self/cgroup").split("::")[1];
  const cgChain = [];
  for (let p = cg; p && p !== "/"; p = path.dirname(p)) {
    cgChain.push({ cgroup: p, cpuMax: read(`/sys/fs/cgroup${p}/cpu.max`), cpusetEffective: read(`/sys/fs/cgroup${p}/cpuset.cpus.effective`) });
  }
  return {
    kernel: sh("uname", ["-r"]),
    distro: (read("/etc/os-release").match(/PRETTY_NAME="(.*)"/) || [])[1],
    cpu: cpuModel, cpus: Number(sh("nproc", ["--all"])),
    memTotal: (read("/proc/meminfo").match(/MemTotal:\s*(.*)/) || [])[1],
    swaps: read("/proc/swaps"),
    zramAlgorithm: read("/sys/block/zram0/comp_algorithm"),
    zswap: read("/sys/module/zswap/parameters/enabled"),
    mglru: read("/sys/kernel/mm/lru_gen/enabled"),
    governor: read(`/sys/devices/system/cpu/cpu${cpu}/cpufreq/scaling_governor`),
    epp: read(`/sys/devices/system/cpu/cpu${cpu}/cpufreq/energy_performance_preference`),
    platformProfile: read("/sys/firmware/acpi/platform_profile"),
    pinnedCpu: Number(cpu), onlineCpus: read("/sys/devices/system/cpu/online"),
    pinnedCpuSiblings: read(`/sys/devices/system/cpu/cpu${cpu}/topology/thread_siblings_list`),
    cpuinfoMaxFreqKHz: Number(read(`/sys/devices/system/cpu/cpu${cpu}/cpufreq/cpuinfo_max_freq`)),
    scalingMaxFreqKHz: Number(read(`/sys/devices/system/cpu/cpu${cpu}/cpufreq/scaling_max_freq`)),
    cpufreqDriver: read(`/sys/devices/system/cpu/cpu${cpu}/cpufreq/scaling_driver`),
    amdPstate: read("/sys/devices/system/cpu/amd_pstate/status"), affinityOfDriver: sh("taskset", ["-pc", String(process.pid)]),
    cgroupChain: cgChain,
    childPlacement: sh("taskset", ["-c", cpu, "sh", "-c", "cat /proc/self/cgroup; grep -E 'Cpus_allowed_list|^Nice|^Pid' /proc/self/status; cut -d' ' -f19 /proc/self/stat"]),
    binDir,
    commit: sh("git", ["-C", repo, "rev-parse", "HEAD"]),
    dirty: sh("git", ["-C", repo, "status", "--porcelain", "--", "spikes"]) !== "",
    rustc: sh("rustc", ["--version"]), node: process.version,
  };
}

function sizes() {
  const out = {};
  for (const v of ["none", "wasmi", "wasmtime", "pulley", "qjs"]) {
    const f = bin(v);
    const stripped = `${f}.stripped`;
    fs.copyFileSync(f, stripped);
    execFileSync("strip", [stripped]);
    out[v] = { bytes: fs.statSync(f).size, strippedBytes: fs.statSync(stripped).size };
    fs.unlinkSync(stripped);
  }
  const wasmDir = path.join(here, "guests/target/wasm32-unknown-unknown/release");
  const guests = {};
  for (const f of ["tpl_widget.wasm", "tpl_logic.wasm", "tpl_agent.wasm", "qjs.wasm"]) guests[f] = fs.statSync(path.join(wasmDir, f)).size;
  for (const f of ["widget.wasm.qjsbc", "widget.native.qjsbc", "widget.wizer.wasm"]) guests[f] = fs.statSync(path.join(here, "target", f)).size;
  guests["widget.js"] = fs.statSync(path.join(here, "js/widget.js")).size;
  return { hosts: out, guests };
}

async function main() {
  fs.mkdirSync(outDir, { recursive: true });
  copyBinaries();
  const result = { name, date, environment: environment(), conditions: [], sizes: sizes() };
  const step = async (label, fn) => {
    if (typeof args.steps === "string" && !args.steps.split(",").includes(label)) return undefined;
    const kind = ["baseline", "instances", "processes"].includes(label) ? "memory" : "timing";
    const before = await waitQuiet(label, kind);
    const t = Date.now();
    const value = fn();
    const after = conditions();
    result.conditions.push({ step: label, kind, gate: before.gate, before,
      after: { load: after.load, busy: after.busy, ac: after.ac, top: after.top }, seconds: (Date.now() - t) / 1000 });
    console.error(`[${label}] done in ${(Date.now() - t) / 1000}s`);
    return value;
  };
  const reps = quick ? 1 : 5;

  // Host baseline: engine and imports ready, no module; without and with the sandbox.
  result.baseline = await step("baseline", () => {
    const out = {};
    for (const rt of ["none", "wasmi", "wasmtime", "pulley", "native"]) {
      for (const sb of [null, "kill"]) {
        const samples = [];
        for (let i = 0; i < reps * 2; i++) samples.push(run(variantOf(rt), ["baseline", "--rt", rt, "--guest", rt === "native" ? "js" : "widget", ...(sb ? ["--sandbox", sb] : [])]));
        out[`${rt}${sb ? "+sandbox" : ""}`] = {
          governed: stats(samples.map((s) => s.mem.governed)),
          rss: stats(samples.map((s) => s.mem.rss)),
          pss: stats(samples.map((s) => s.mem.pss)),
          vmSize: stats(samples.map((s) => s.mem.vm_size)),
          swapPss: Math.max(...samples.map((s) => s.mem.swap_pss)),
          sandbox: samples[0].sandbox ?? null,
        };
      }
    }
    return out;
  });

  // Memory per instance (each instance loaded, started, given its first delivery).
  result.instances = await step("instances", () => {
    const out = {};
    for (const [rt, guest] of combos) {
      const pts = [];
      const raw = [];
      for (const n of [1, 10, 50]) {
        for (let i = 0; i < (quick ? 1 : 3); i++) {
          const r = run(variantOf(rt), ["instances", "--rt", rt, "--guest", guest, "--n", String(n)]);
          pts.push([n, r.after.governed - r.before.governed]);
          raw.push({ n, compileMs: r.compile_ms, moduleGovernedBytes: r.before.governed - r.initial.governed,
                     addedGoverned: r.after.governed - r.before.governed, addedRss: r.after.rss - r.before.rss,
                     linearBytesTotal: r.linear_bytes_total, swapPss: r.after.swap_pss });
        }
      }
      out[`${rt}/${guest}`] = { ...slope(pts), moduleGovernedBytes: stats(raw.map((r) => r.moduleGovernedBytes)),
        linearBytesPerInstance: raw.find((r) => r.n === 50).linearBytesTotal / 50,
        maxSwapPss: Math.max(...raw.map((r) => r.swapPss)), runs: raw };
    }
    return out;
  });

  // Process cost: N sandboxed hosts with one loaded instance each, idle, in a transient
  // systemd scope; the scope's memory.stat includes kernel memory (stacks, page tables)
  // that smaps does not show. Slope over N = cost of one more host process.
  result.processes = await step("processes", () => {
    const out = {};
    const plan = [["qjs", "native", "js"], ["wasmi", "wasmi-lazy", "js"], ["wasmi", "wasmi-lazy", "widget"], ["wasmi", "wasmi", "widget"]];
    for (const [variant, rt, guest] of plan) {
      const pts = {};
      const raw = [];
      for (const n of quick ? [1, 4] : [1, 8, 24]) {
        for (let rep = 0; rep < (quick ? 1 : 2); rep++) {
          const script = `set -e
f=$(mktemp -u); mkfifo "$f"; exec 3<>"$f"; rm "$f"
i=0; while [ $i -lt ${n} ]; do "${bin(variant)}" idle --rt ${rt} --guest ${guest} --n 1 --sandbox kill --root "${here}" <&3 >/dev/null & i=$((i+1)); done
sleep ${Math.ceil(n / 4) + 4}
alive=0; for p in $(jobs -p); do kill -0 $p 2>/dev/null && alive=$((alive+1)); done
cg=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)
echo "alive $alive"; echo "current $(cat $cg/memory.current)"; cat $cg/memory.stat
kill $(jobs -p)`;
          const r = spawnSync("systemd-run", ["--user", "--scope", "--quiet", `--unit=nl-spike-proc-${process.pid}-${variant}-${rt}-${guest}-${n}-${rep}`,
            "taskset", "-c", cpu, "sh", "-c", script], { encoding: "utf8" });
          const stat = Object.fromEntries(r.stdout.trim().split("\n").map((l) => l.split(" ")).map(([k, v]) => [k, Number(v)]));
          if (stat.alive !== n) throw new Error(`processes ${rt}/${guest} n=${n}: ${stat.alive} alive: ${r.stderr}`);
          raw.push({ n, stat });
          for (const k of ["current", "anon", "file", "kernel", "kernel_stack", "pagetables", "percpu", "sock", "shmem", "slab"]) {
            (pts[k] ??= []).push([n, stat[k]]);
          }
        }
      }
      out[`${rt}/${guest}`] = {
        perProcessBytes: Object.fromEntries(Object.entries(pts).map(([k, p]) => [k, slope(p).perInstanceBytes])),
        runs: raw.map(({ n, stat }) => ({ n, current: stat.current, anon: stat.anon, file: stat.file, kernel: stat.kernel })),
      };
    }
    return out;
  });

  // Plugin load: cold (one load in a fresh process) and warm (repeated loads in one).
  result.load = await step("load", () => {
    const out = {};
    for (const [rt, guest] of combos) {
      const cold = [];
      for (let i = 0; i < (quick ? 3 : 20); i++) cold.push(run(variantOf(rt), ["load", "--rt", rt, "--guest", guest, "--iters", "1"]).samples[0]);
      const warm = run(variantOf(rt), ["load", "--rt", rt, "--guest", guest, "--iters", String(quick ? 5 : 31)]).samples.slice(1);
      const phase = (xs, k) => stats(xs.map((s) => s[k]));
      const keys = ["compile_ms", "instantiate_ms", "script_ms", "start_ms", "first_delivery_ms", "total_ms"];
      out[`${rt}/${guest}`] = {
        cold: Object.fromEntries(keys.map((k) => [k, phase(cold, k)])),
        warm: Object.fromEntries(keys.map((k) => [k, phase(warm, k)])),
      };
    }
    for (const rt of ["wasmtime", "pulley"]) {
      for (const guest of ["widget", "js", "js-wizer"]) {
        const cold = [];
        for (let i = 0; i < (quick ? 3 : 20); i++) cold.push(run(rt, ["load-cached", "--rt", rt, "--guest", guest, "--iters", "1"]));
        const keys = ["deserialize_ms", "instantiate_ms", "script_ms", "start_ms", "first_delivery_ms", "total_ms"];
        out[`${rt}-cached/${guest}`] = {
          cold: Object.fromEntries(keys.map((k) => [k, stats(cold.map((c) => c.samples[0][k]))])),
          compiledBytes: cold[0].compiled_bytes, compileOnceMs: stats(cold.map((c) => c.compile_once_ms)),
        };
      }
    }
    return out;
  });

  // Deliveries: widgets alternate a click (re-render) and a data refresh (2 KiB in, the
  // 200-node tree out); logic gets event batches; the agent model replies.
  result.deliver = await step("deliver", () => {
    const out = {};
    for (const [rt, guest] of combos) {
      const click = [], data = [], other = [], check = [], fuelClick = [], fuelData = [];
      let last;
      for (let i = 0; i < (quick ? 1 : 3); i++) {
        const r = run(variantOf(rt), ["deliver", "--rt", rt, "--guest", guest, "--iters", String(quick ? 20 : 200)]);
        last = r;
        r.guest_ms.forEach((ms, k) => {
          if (k < 2) return; // the first click and refresh of a process warm it up
          if (["logic", "agent"].includes(guest)) other.push(ms);
          else if (k % 2 === 0) { click.push(ms); fuelClick.push(r.fuel[k]); }
          else { data.push(ms); fuelData.push(r.fuel[k]); }
        });
        check.push(...r.check_ms.slice(2));
      }
      out[`${rt}/${guest}`] = {
        click: click.length ? stats(click) : undefined, data: data.length ? stats(data) : undefined,
        other: other.length ? stats(other) : undefined, hostCheck: stats(check),
        fuelClick: fuelClick.length ? stats(fuelClick) : undefined, fuelData: fuelData.length ? stats(fuelData) : undefined,
        inBytesMax: last.in_bytes_max, outBytesMax: last.out_bytes_max, treeNodes: last.tree_nodes, linearBytes: last.linear_bytes,
      };
    }
    return out;
  });

  // Compute: the same benchmark in Rust (compiled to WebAssembly) and in JavaScript.
  result.compute = await step("compute", () => {
    const out = {};
    const n = String(args.n ?? 200000);
    const plan = [
      ...RUNTIMES.filter((r) => r !== "wasmi-lazy").map((rt) => [rt, "widget"]),
      ...RUNTIMES.filter((r) => r !== "wasmi-lazy").map((rt) => [rt, "js-bench"]),
      ["native", "js-bench"],
    ];
    for (const [rt, guest] of plan) {
      const r = run(variantOf(rt), ["compute", "--rt", rt, "--guest", guest, "--n", n, "--iters", String(quick ? 2 : 6)]);
      out[`${rt}/${guest === "widget" ? "rust" : "js"}`] = { ms: stats(r.ms.slice(1)), fuel: r.fuel[1], checksum: r.checksum, n: Number(n) };
    }
    return out;
  });

  fs.writeFileSync(path.join(outDir, "run.json"), JSON.stringify(result, null, 1));
  console.error(`wrote ${path.join(outDir, "run.json")}`);
}

main().catch((e) => { console.error(`error: ${e.message}`); process.exit(1); });
