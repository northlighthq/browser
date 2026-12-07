// New tab page idle cost: the CPU time all browser processes use while a new tab page
// sits idle, with a static background and with an animated one (moving, hidden behind
// another tab, and under reduced motion).
//
// Launches the browser on a throwaway profile (on a private Xvfb display when Xvfb is
// installed, else on the current display), opens a new tab and sets its background
// through the page's own calls to the browser (a new tab page draws what it was given and
// cannot reload itself, so each phase opens a fresh new tab), then waits `--settle`
// seconds and counts the CPU ticks of every process descended from the browser over
// `--phase` seconds, split by process type. Phases are repeated `--runs` times in turn.
// Results are written to results/<label>-<date>/run.json.
//
// Usage:
//   node tools/bench/landing-idle.mjs --label <name> [--binary target/debug/browser]
//     [--runs 3] [--phase 20] [--settle 5] [-- extra browser switches...]
// Requires Node.js >= 22.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { loadavg, tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";

// ------------------------------------------------------------------ arguments
const argv = process.argv.slice(2);
const sep = argv.indexOf("--");
const extra = sep >= 0 ? argv.slice(sep + 1) : [];
const opts = Object.fromEntries(
  (sep >= 0 ? argv.slice(0, sep) : argv).reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
const label = opts.label ?? "landing-idle";
const binary = resolve(opts.binary ?? "target/debug/browser");
const runs = Number(opts.runs ?? 3);
const phaseSec = Number(opts.phase ?? 20);
const settleSec = Number(opts.settle ?? 5);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const CLK_TCK = Number(execFileSync("getconf", ["CLK_TCK"]).toString().trim());

// A plain local page, shown in front of the new tab page in the "hidden" phase.
const server = createServer((_, res) => {
  res.writeHead(200, { "Content-Type": "text/html" });
  res.end("<!doctype html><title>Plain</title><p>Plain page");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

// ------------------------------------------------------------------ display
const which = (name) => { try { return execFileSync("which", [name], { encoding: "utf8" }).trim() || null; } catch { return null; } };
async function privateDisplay() {
  if (process.env.BROWSER_BENCH_DISPLAY === "shared" || !which("Xvfb")) return null;
  for (let n = 190 + (process.pid % 50); n < 290; n++) {
    if (existsSync(`/tmp/.X11-unix/X${n}`) || existsSync(`/tmp/.X${n}-lock`)) continue;
    const xvfb = spawn("Xvfb", [`:${n}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
    for (let i = 0; i < 50 && !existsSync(`/tmp/.X11-unix/X${n}`); i++) await sleep(100);
    if (existsSync(`/tmp/.X11-unix/X${n}`)) return { name: `Xvfb :${n}`, xvfb, env: { DISPLAY: `:${n}` }, args: ["--ozone-platform=x11"] };
    xvfb.kill("SIGTERM");
    return null;
  }
  return null;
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
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  }
  close() { this.ws.close(); }
}
async function waitFor(what, fn, timeout = 60000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) { try { const v = await fn(); if (v) return v; } catch {} await sleep(250); }
  throw new Error(`timed out waiting for ${what}`);
}

// ------------------------------------------------------------------ /proc
function descendantsOf(root) {
  const parent = new Map();
  for (const d of readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue;
    try { parent.set(Number(d), Number(/PPid:\s+(\d+)/.exec(readFileSync(`/proc/${d}/status`, "utf8"))[1])); } catch {}
  }
  return [...parent.keys()].filter((pid) => { for (let p = pid; p > 1; p = parent.get(p) ?? 0) if (p === root) return true; return false; });
}
/** CPU ticks of each process by its type (`--type=`; the launched process is `browser`). */
function ticksByType(root) {
  const out = {};
  for (const pid of [root, ...descendantsOf(root)]) {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      const after = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
      const cmd = readFileSync(`/proc/${pid}/cmdline`, "utf8");
      const type = pid === root ? "browser" : (/--type=([\w-]+)/.exec(cmd)?.[1] ?? "other");
      out[type] = (out[type] ?? 0) + Number(after[11]) + Number(after[12]);
    } catch {}
  }
  return out;
}

// ------------------------------------------------------------------ run
const display = await privateDisplay();
const profile = mkdtempSync(join(tmpdir(), "browser-bench-"));
// `onboarded` so that the first-run flow does not cover the window.
writeFileSync(join(profile, "settings.json"), JSON.stringify({ onboarded: true }));
const env = { ...process.env, LD_LIBRARY_PATH: dirname(binary), ...display?.env };
if (display) delete env.WAYLAND_DISPLAY;
const child = spawn(binary, [`--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, ...(display?.args ?? []), ...extra],
  { env, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });

const result = { label, date: new Date().toISOString(), binary: relative(process.cwd(), binary), runs, phaseSec, settleSec,
                 display: display?.name ?? "shared", extraSwitches: extra, loadAvgBefore: loadavg(), samples: [] };
let ui;
let landing = null;
try {
  const { port } = await ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null });
  const list = async () => (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  ui = new Session((await waitFor("UI target", async () => (await list()).find((t) => t.title === "Browser UI"))).webSocketDebuggerUrl);
  await waitFor("UI state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
                                      onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  const first = await waitFor("the new tab page", async () => (await list()).find((t) => t.title === "New tab"));
  landing = { id: await ui.eval("state.active"), page: new Session(first.webSocketDebuggerUrl) };
  await waitFor("its board", () => landing.page.eval("!!document.querySelector('.board .widget')"));
  /** Opens a new tab page, which shows the board as the browser holds it now, and
   * closes the previous one. */
  const freshLanding = async () => {
    const earlier = new Set((await list()).filter((t) => t.title === "New tab").map((t) => t.id));
    await command({ cmd: "new_tab" });
    const target = await waitFor("a new tab page", async () => (await list()).find((t) => t.title === "New tab" && !earlier.has(t.id)));
    const next = { id: await ui.eval("state.active"), page: new Session(target.webSocketDebuggerUrl) };
    await waitFor("its board", () => next.page.eval("!!document.querySelector('.board .widget')"));
    landing.page.close();
    await command({ cmd: "close_tab", id: landing.id });
    landing = next;
  };
  const call = (path, body) => landing.page.eval(`(async () => {
    const t = document.querySelector('meta[name="landing-token"]').content;
    const r = await fetch("https://new-tab.invalid/landing/${path}?t=" + t, { method: "POST", body: ${JSON.stringify(JSON.stringify(body))} });
    if (!r.ok) throw new Error(await r.text());
    return true;
  })()`);
  await call("act", { do: "motion", motion: "always" });
  await command({ cmd: "open_tab", url: `${origin}/` });
  const plainId = await waitFor("the plain tab", async () => { const s = JSON.parse(await ui.eval("JSON.stringify(state)")); return s.tabs.find((t) => t.url === `${origin}/`)?.id; });

  const animated = { kind: "animated", style: "drift" };
  const phases = {
    theme: { background: { kind: "theme" } },
    photo: { background: { kind: "photo" } },
    animated: { background: animated },
    "animated-hidden": { background: animated, then: () => command({ cmd: "activate", id: plainId, focus: true }) },
    "animated-reduced-motion": {
      background: animated,
      then: () => landing.page.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] }),
    },
  };
  for (let run = 0; run < runs; run++) {
    for (const [name, phase] of Object.entries(phases)) {
      await call("change", { op: "background", background: phase.background });
      await freshLanding();
      await phase.then?.();
      await sleep(settleSec * 1000);
      const moving = await landing.page.eval("document.body.hasAttribute('data-moving')");
      const before = ticksByType(child.pid);
      await sleep(phaseSec * 1000);
      const after = ticksByType(child.pid);
      const byType = Object.fromEntries(Object.keys(after).map((k) => [k, ((after[k] - (before[k] ?? 0)) / CLK_TCK / phaseSec) * 100]));
      const total = Object.values(byType).reduce((a, b) => a + b, 0);
      result.samples.push({ run, phase: name, moving, cpuPercentOfOneCore: total, byType });
      console.log(`  run ${run} ${name.padEnd(24)} ${total.toFixed(2)} % of a core (moving: ${moving})`);
    }
  }
} catch (e) {
  result.error = e.message;
} finally {
  landing?.page.close();
  ui?.close();
  child.kill("SIGTERM");
  await sleep(2000);
  display?.xvfb.kill("SIGTERM");
  server.close();
  rmSync(profile, { recursive: true, force: true });
}

const median = (xs) => { const s = [...xs].sort((a, b) => a - b); const m = s.length >> 1; return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2; };
result.medians = {};
for (const name of new Set(result.samples.map((s) => s.phase))) {
  const of = result.samples.filter((s) => s.phase === name);
  result.medians[name] = { cpuPercentOfOneCore: median(of.map((s) => s.cpuPercentOfOneCore)),
    min: Math.min(...of.map((s) => s.cpuPercentOfOneCore)), max: Math.max(...of.map((s) => s.cpuPercentOfOneCore)), n: of.length };
}
result.loadAvgAfter = loadavg();
result.environment = {
  kernel: readFileSync("/proc/sys/kernel/osrelease", "utf8").trim(),
  cpu: readFileSync("/proc/cpuinfo", "utf8").match(/model name\s+:\s+(.*)/)?.[1],
  cores: readFileSync("/proc/cpuinfo", "utf8").match(/^processor/gm)?.length,
  governor: (() => { try { return readFileSync("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor", "utf8").trim(); } catch { return null; } })(),
  power: (() => { try { return readdirSync("/sys/class/power_supply").map((d) => { try { return `${d}:${readFileSync(`/sys/class/power_supply/${d}/online`, "utf8").trim()}`; } catch { return d; } }); } catch { return []; } })(),
  commit: (() => { try { return execFileSync("git", ["rev-parse", "--short", "HEAD"]).toString().trim(); } catch { return "n/a"; } })(),
};
result.stderrErrors = stderr.split("\n").filter((l) => /^error:|:FATAL:/.test(l)).slice(0, 20);

const dir = join("results", `${label}-${new Date().toISOString().slice(0, 10)}`);
mkdirSync(dir, { recursive: true });
writeFileSync(join(dir, "run.json"), JSON.stringify(result, null, 2));
if (result.error) console.log(`  ERROR: ${result.error}`);
for (const [name, m] of Object.entries(result.medians)) console.log(`  ${name.padEnd(24)} median ${m.cpuPercentOfOneCore.toFixed(2)} % (${m.min.toFixed(2)}-${m.max.toFixed(2)}, n=${m.n})`);
console.log(`  -> ${dir}/run.json`);
