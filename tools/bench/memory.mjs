// Memory and CPU benchmark.
//
// Launches the browser in its own systemd user scope (so its memory is accounted in one
// cgroup, isolated from other programs), opens a tab set, lets it settle, then records:
//   - cgroup memory.current and the anon/file/kernel split from memory.stat
//   - system memory delta (MemTotal - MemAvailable, minus the idle baseline)
//   - PSS per process and per process type, process count
//   - CPU used by all browser processes during an idle window
// Results are written to results/<label>-<date>/run.json.
//
// Usage:
//   node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --label baseline \
//     [--settle 45] [--idle 30] [--active first|last] [--binary target/release/browser] \
//     [-- extra browser switches...]
// Requires Node.js >= 22, systemd user session, cgroup v2.

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";

// ------------------------------------------------------------------ arguments
const argv = process.argv.slice(2);
const sep = argv.indexOf("--");
const extra = sep >= 0 ? argv.slice(sep + 1) : [];
const opts = Object.fromEntries(
  (sep >= 0 ? argv.slice(0, sep) : argv)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
const tabsetPath = opts.tabset ?? "tools/bench/tabsets/mixed-20.txt";
const label = opts.label ?? "run";
const settleSec = Number(opts.settle ?? 45);
const idleSec = Number(opts.idle ?? 30);
const activeTab = opts.active ?? "first";
const binary = resolve(opts.binary ?? "target/debug/browser");
const urls = readFileSync(tabsetPath, "utf8").split("\n").map((l) => l.trim()).filter((l) => l && !l.startsWith("#"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const port = 9300 + Math.floor(Math.random() * 500);
const CLK_TCK = Number(execFileSync("getconf", ["CLK_TCK"]).toString().trim());

// ------------------------------------------------------------------ /proc helpers
function meminfo() {
  const m = {};
  for (const line of readFileSync("/proc/meminfo", "utf8").split("\n")) {
    const [k, v] = line.split(":");
    if (v) m[k.trim()] = Number(v.trim().split(" ")[0]) * 1024;
  }
  return m;
}
const usedSystem = () => { const m = meminfo(); return m.MemTotal - m.MemAvailable; };

function zramRatio() {
  try {
    const swaps = readFileSync("/proc/swaps", "utf8").trim().split("\n").slice(1).map((l) => l.split(/\s+/)[0]);
    let original = 0, used = 0;
    for (const dev of swaps) {
      if (!dev.startsWith("/dev/zram")) return null;
      const f = readFileSync(`/sys/block/${dev.slice(5)}/mm_stat`, "utf8").trim().split(/\s+/).map(Number);
      original += f[0]; used += f[2];
    }
    return used ? original / used : null;
  } catch { return null; }
}

function cgroupOf(pid) {
  const line = readFileSync(`/proc/${pid}/cgroup`, "utf8").trim().split("\n").find((l) => l.startsWith("0::"));
  return join("/sys/fs/cgroup", line.slice(3));
}
function readCg(cg, file) { return readFileSync(join(cg, file), "utf8"); }
function cgStat(cg) {
  return Object.fromEntries(readCg(cg, "memory.stat").trim().split("\n").map((l) => {
    const [k, v] = l.split(" "); return [k, Number(v)];
  }));
}
function procInfo(pid) {
  try {
    // Chromium rewrites process titles as one space-separated string.
    const cmd = readFileSync(`/proc/${pid}/cmdline`, "utf8").split(/[\0 ]/);
    const status = readFileSync(`/proc/${pid}/status`, "utf8");
    const ppid = Number(/PPid:\s+(\d+)/.exec(status)[1]);
    const rollup = readFileSync(`/proc/${pid}/smaps_rollup`, "utf8");
    const field = (name) => Number(new RegExp(`^${name}:\\s+(\\d+)`, "m").exec(rollup)?.[1] ?? 0) * 1024;
    const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
    const after = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
    const cpuTicks = Number(after[11]) + Number(after[12]);
    const type = cmd.find((a) => a.startsWith("--type="))?.slice(7) ?? "browser";
    // Thread names identify processes whose command line is the zygote's.
    let threads = [];
    try {
      threads = [...new Set(readdirSync(`/proc/${pid}/task`).slice(0, 40)
        .map((t) => { try { return readFileSync(`/proc/${pid}/task/${t}/comm`, "utf8").trim(); } catch { return null; } })
        .filter(Boolean))].slice(0, 8);
    } catch {}
    const sub = cmd.find((a) => a.startsWith("--utility-sub-type="))?.slice(19);
    const noZygoteSandbox = cmd.includes("--no-zygote-sandbox");
    return { pid, ppid, type, sub, noZygoteSandbox, threads, pss: field("Pss"), pssAnon: field("Pss_Anon"),
             pssFile: field("Pss_File"), pssShmem: field("Pss_Shmem"), rss: field("Rss"), swap: field("Swap"),
             swapPss: field("SwapPss"), cpuTicks };
  } catch (e) {
    // A process that exited is gone; one whose memory cannot be read would make the
    // totals silently low, so that stops the run.
    if (e?.code === "EACCES" || e?.code === "EPERM") {
      throw new Error(`cannot read /proc/${pid}: ${e.message}; the browser process needs --allow-ptrace to be measured`);
    }
    return null;
  }
}
function classify(procs) {
  const byPid = new Map(procs.map((p) => [p.pid, p]));
  for (const p of procs) {
    const parent = byPid.get(p.ppid);
    // Processes forked from a zygote keep the zygote's command line.
    if (p.type === "zygote" && parent?.type === "zygote") {
      p.kind = parent.noZygoteSandbox ? "utility(zygote-child)" : "renderer";
    } else if (p.type === "zygote") {
      p.kind = p.noZygoteSandbox ? "zygote(unsandboxed)" : "zygote";
    } else {
      p.kind = p.sub ? `${p.type}:${p.sub}` : p.type;
    }
  }
  return procs;
}

// ------------------------------------------------------------------ DevTools
class Session {
  constructor(url) {
    this.ws = new WebSocket(url); this.id = 0; this.pending = new Map();
    this.ws.onmessage = (e) => {
      const m = JSON.parse(e.data); const p = this.pending.get(m.id);
      if (p) { this.pending.delete(m.id); m.error ? p.reject(new Error(m.error.message)) : p.resolve(m.result); }
    };
    this.open = new Promise((r, j) => { this.ws.onopen = r; this.ws.onerror = j; });
  }
  async send(method, params = {}) {
    await this.open; const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  async eval(expression) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
    return r.result.value;
  }
  close() { this.ws.close(); }
}
async function waitFor(what, fn, timeout = 30000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) { try { const v = await fn(); if (v) return v; } catch {} await sleep(250); }
  throw new Error(`timed out waiting for ${what}`);
}

// ------------------------------------------------------------------ run
const profile = mkdtempSync(join(tmpdir(), "browser-bench-"));
await sleep(2000);
const idleBaseline = usedSystem();
// Free zram changes what memory.reclaim can achieve; runs with very different free swap
// are not comparable.
const swapsBefore = readFileSync("/proc/swaps", "utf8").trim().split("\n").slice(1);
const unit = `browser-bench-${Date.now()}`;
const child = spawn("systemd-run", ["--user", "--scope", "--quiet", `--unit=${unit}`, "--",
  // The browser process makes itself non-dumpable, which hides its /proc files from
  // other processes of the user; --allow-ptrace (throwaway profiles only) keeps them
  // readable so its memory can be measured. It changes nothing else.
  binary, `--user-data-dir=${profile}`, `--remote-debugging-port=${port}`, "--allow-ptrace", ...extra, urls[0]],
  { env: { ...process.env, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
const t0 = Date.now();

let ui;
// Paths are stored relative to the repository so results carry no personal paths.
const result = { label, date: new Date().toISOString(), tabset: tabsetPath, tabs: urls.length, extraSwitches: extra,
                 settleSec, idleSec, activeTab, binary: relative(process.cwd(), binary) };
try {
  const uiTarget = await waitFor("UI target", async () => {
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    return list.find((t) => t.title === "Browser UI");
  });
  ui = new Session(uiTarget.webSocketDebuggerUrl);
  await waitFor("UI state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
                                      onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  for (const url of urls.slice(1)) {
    await command({ cmd: "open_tab", url });
    await sleep(Number(opts.gap ?? 1500));
  }
  const state = () => ui.eval("JSON.stringify(state)").then(JSON.parse);
  const s = await state();
  const target = activeTab === "last" ? s.tabs.at(-1) : s.tabs[0];
  await command({ cmd: "activate", id: target.id, focus: true });
  await waitFor("all tabs loaded", async () => (await state()).tabs.every((t) => !t.loading), 120000).catch(() => {
    result.warning = "some tabs were still loading when measurement started";
  });
  result.loadSeconds = (Date.now() - t0) / 1000;
  await sleep(settleSec * 1000);

  // Chromium moves its browser process into its own systemd scope at startup, so the
  // browser's processes can span several cgroups. Measure every cgroup that holds a
  // descendant of the launched process (each holds only browser processes).
  const descendants = () => {
    const parent = new Map();
    for (const d of readdirSync("/proc")) {
      if (!/^\d+$/.test(d)) continue;
      try { parent.set(Number(d), Number(/PPid:\s+(\d+)/.exec(readFileSync(`/proc/${d}/status`, "utf8"))[1])); } catch {}
    }
    const out = [];
    for (const pid of parent.keys()) {
      for (let p = pid; p > 1; p = parent.get(p) ?? 0) if (p === child.pid) { out.push(pid); break; }
    }
    return out;
  };
  const snapshot = () => classify(descendants().map(procInfo).filter(Boolean));
  const before = snapshot();
  await sleep(idleSec * 1000);
  const after = snapshot();
  const cgroups = [...new Set(after.map((p) => cgroupOf(p.pid)))];
  const stats = cgroups.map(cgStat);
  const sum = (f) => stats.reduce((s, st) => s + f(st), 0);
  const stat = { anon: sum((s) => s.anon), file: sum((s) => s.file),
                 kernel: sum((s) => s.kernel ?? (s.kernel_stack + s.pagetables + s.slab)), zswap: sum((s) => s.zswap ?? 0),
                 // Pages read back from swap: the cost of compressing memory that was still in use.
                 refaultAnon: sum((s) => s.workingset_refault_anon ?? 0), pswpin: sum((s) => s.pswpin ?? 0) };
  result.cgroups = cgroups;
  const cpuBefore = new Map(before.map((p) => [p.pid, p.cpuTicks]));
  const cpuTicks = after.reduce((sum, p) => sum + (p.cpuTicks - (cpuBefore.get(p.pid) ?? p.cpuTicks)), 0);

  const byKind = {};
  for (const p of after) {
    const k = (byKind[p.kind] ??= { count: 0, pss: 0, pssAnon: 0 });
    k.count++; k.pss += p.pss; k.pssAnon += p.pssAnon;
  }
  Object.assign(result, {
    cgroup: {
      memoryCurrent: cgroups.reduce((s, cg) => s + Number(readCg(cg, "memory.current")), 0),
      anon: stat.anon, file: stat.file, kernel: stat.kernel,
      swapCurrent: cgroups.reduce((s, cg) => s + Number(readCg(cg, "memory.swap.current")), 0),
      zswap: stat.zswap,
      refaultAnon: stat.refaultAnon,
      pswpin: stat.pswpin,
    },
    systemDelta: usedSystem() - idleBaseline,
    processCount: after.length,
    pssTotal: after.reduce((s, p) => s + p.pss, 0),
    // What the tab governor budgets: anonymous plus shared memory, without file cache.
    governedTotal: after.reduce((s, p) => s + p.pssAnon + p.pssShmem, 0),
    swapPssTotal: after.reduce((s, p) => s + p.swapPss, 0),
    zramRatio: zramRatio(),
    byKind,
    processes: after.map(({ pid, kind, threads, pss, pssAnon, pssFile, pssShmem, rss, swap, swapPss }) => ({ pid, kind, threads, pss, pssAnon, pssFile, pssShmem, rss, swap, swapPss })),
    idleCpuPercent: (cpuTicks / CLK_TCK) / idleSec * 100,
    finalState: await state(),
  });
  // Memory the browser occupies including the compressed size of what it swapped to
  // zram: the same formula the governor uses.
  result.honestTotal = result.governedTotal + (result.zramRatio ? result.swapPssTotal / result.zramRatio : result.swapPssTotal);
  // Live tabs have a page target; discarded ones do not (the UI page is excluded).
  const allTargets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  result.targets = allTargets.map((t) => ({ type: t.type, url: t.url.slice(0, 120) }));
  const pages = allTargets.filter((t) => t.type === "page" && t.title !== "Browser UI");
  const sleeping = result.finalState.tabs.filter((t) => t.sleeping).length;
  result.tabStates = { live: pages.length, discarded: urls.length - pages.length,
                       frozen: sleeping - (urls.length - pages.length) };
} catch (e) {
  result.error = e.message;
} finally {
  ui?.close();
  try { execFileSync("systemctl", ["--user", "stop", `${unit}.scope`]); } catch {}
  child.kill("SIGTERM");
  await sleep(1500);
  rmSync(profile, { recursive: true, force: true });
}

result.environment = {
  kernel: readFileSync("/proc/sys/kernel/osrelease", "utf8").trim(),
  memTotal: meminfo().MemTotal,
  swapsBefore,
  swaps: readFileSync("/proc/swaps", "utf8").trim().split("\n").slice(1),
  zswapEnabled: (() => { try { return readFileSync("/sys/module/zswap/parameters/enabled", "utf8").trim(); } catch { return "n/a"; } })(),
  mglru: (() => { try { return readFileSync("/sys/kernel/mm/lru_gen/enabled", "utf8").trim(); } catch { return "n/a"; } })(),
  commit: (() => { try { return execFileSync("git", ["rev-parse", "--short", "HEAD"]).toString().trim(); } catch { return "n/a"; } })(),
  cpu: readFileSync("/proc/cpuinfo", "utf8").match(/model name\s+:\s+(.*)/)?.[1],
};
result.stderrErrors = stderr.split("\n").filter((l) => /^error:|^warning:|:ERROR:|:FATAL:/.test(l) && !/portal\.Secret/.test(l)).slice(0, 20);

const day = new Date().toISOString().slice(0, 10);
const dir = join("results", `${label}-${day}`);
mkdirSync(dir, { recursive: true });
writeFileSync(join(dir, "run.json"), JSON.stringify(result, null, 2));

const mb = (b) => (b / 1048576).toFixed(0).padStart(6) + " MB";
console.log(`${label}: ${urls.length} tabs (${tabsetPath}) ${extra.join(" ")}`);
if (result.error) console.log(`  ERROR: ${result.error}`);
if (result.cgroup) {
  console.log(`  cgroup memory.current ${mb(result.cgroup.memoryCurrent)}  anon ${mb(result.cgroup.anon)}  file ${mb(result.cgroup.file)}  kernel ${mb(result.cgroup.kernel)}  swap ${mb(result.cgroup.swapCurrent)}`);
  console.log(`  system delta          ${mb(result.systemDelta)}   PSS total ${mb(result.pssTotal)}   anon+shmem ${mb(result.governedTotal)}   processes ${result.processCount}   idle CPU ${result.idleCpuPercent.toFixed(1)}%`);
  console.log(`  honest total (governed + SwapPss / zram ratio ${result.zramRatio?.toFixed(2)}) ${mb(result.honestTotal)}`);
  console.log(`  swap-ins: ${result.cgroup.refaultAnon} anonymous refaults, ${result.cgroup.pswpin} pages read from swap`);
  console.log(`  tabs: ${result.tabStates.live} live (${result.tabStates.frozen} of them frozen), ${result.tabStates.discarded} discarded`);
  const byType = {};
  for (const t of result.targets) byType[t.type] = (byType[t.type] ?? 0) + 1;
  console.log(`  devtools targets: ${JSON.stringify(byType)}`);
  for (const [k, v] of Object.entries(result.byKind).sort((a, b) => b[1].pss - a[1].pss)) {
    console.log(`    ${k.padEnd(28)} x${String(v.count).padEnd(3)} PSS ${mb(v.pss)}`);
  }
}
if (result.warning) console.log(`  warning: ${result.warning}`);
console.log(`  -> ${dir}/run.json`);
