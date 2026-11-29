// Per-tab probe: what a DevTools memory command does to a background tab's renderers.
// Usage: node probe.mjs <binary> <treatment: none|gc|moderate|critical|...> <out.json> [pages...]
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const [binaryArg, treatment, out, ...pagesArg] = process.argv.slice(2);
const binary = resolve(binaryArg);
const extra = (process.env.PROBE_SWITCHES ?? "").split(" ").filter(Boolean);
const pages = pagesArg.length ? pagesArg : [
  "https://www.youtube.com/", "https://www.nytimes.com/", "https://vscode.dev/",
  "https://en.wikipedia.org/wiki/United_States", "https://www.theverge.com/",
];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const port = 9300 + Math.floor(Math.random() * 500);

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
async function waitFor(what, fn, timeout = 60000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) { try { const v = await fn(); if (v) return v; } catch {} await sleep(300); }
  throw new Error(`timed out waiting for ${what}`);
}

function descendants(root) {
  const parent = new Map();
  for (const d of readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue;
    try { parent.set(Number(d), Number(/PPid:\s+(\d+)/.exec(readFileSync(`/proc/${d}/status`, "utf8"))[1])); } catch {}
  }
  const res = [];
  for (const pid of parent.keys()) for (let p = pid; p > 1; p = parent.get(p) ?? 0) if (p === root) { res.push(pid); break; }
  return res;
}
function info(pid) {
  try {
    const cmd = readFileSync(`/proc/${pid}/cmdline`, "utf8");
    const rollup = readFileSync(`/proc/${pid}/smaps_rollup`, "utf8");
    const f = (n) => Number(new RegExp(`^${n}:\\s+(\\d+)`, "m").exec(rollup)?.[1] ?? 0) * 1024;
    const renderer = /--type=renderer/.test(cmd) || /renderer-client-id/.test(cmd);
    return { pid, renderer, gov: f("Pss_Anon") + f("Pss_Shmem"), swap: f("SwapPss") };
  } catch { return null; }
}
const snap = (root) => new Map(descendants(root).map(info).filter(Boolean).map((p) => [p.pid, p]));
const sumOf = (m, pids) => [...pids].reduce((s, pid) => s + (m.get(pid)?.gov ?? 0), 0);
const total = (m) => [...m.values()].reduce((s, p) => s + p.gov, 0);
const MiB = (b) => Math.round(b / 1048576 * 10) / 10;

const commands = {
  none: [],
  gc: [["HeapProfiler.collectGarbage", {}]],
  moderate: [["Memory.simulatePressureNotification", { level: "moderate" }]],
  critical: [["Memory.simulatePressureNotification", { level: "critical" }]],
  "critical+gc": [["Memory.simulatePressureNotification", { level: "critical" }], ["HeapProfiler.collectGarbage", {}]],
};

const profile = mkdtempSync(join(tmpdir(), "browser-probe-"));
const child = spawn(binary, [`--user-data-dir=${profile}`, `--remote-debugging-port=${port}`, "--memory-budget-mb=100000", ...extra, "about:blank"],
  { env: { ...process.env, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
const result = { treatment, extra, pages: [] };
try {
  const list = async () => (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json());
  const uiT = await waitFor("ui", async () => (await list()).find((t) => t.title === "Browser UI"));
  const ui = new Session(uiT.webSocketDebuggerUrl);
  await waitFor("state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))}, onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  const state = async () => JSON.parse(await ui.eval("JSON.stringify(state)"));
  for (const url of pages) {
    const before = snap(child.pid);
    const knownTargets = new Set((await list()).map((t) => t.id));
    await command({ cmd: "open_tab", url });
    await sleep(1500);
    const s0 = await state();
    const tabId = s0.active;
    await waitFor("loaded", async () => !(await state()).tabs.find((t) => t.id === tabId).loading, 90000).catch(() => {});
    await sleep(15000);
    const target = (await list()).find((t) => t.type === "page" && !knownTargets.has(t.id) && t.title !== "Browser UI");
    const loaded = snap(child.pid);
    const mine = new Set([...loaded.keys()].filter((p) => !before.has(p) && loaded.get(p).renderer));
    await command({ cmd: "open_tab", url: "about:blank" });
    await sleep(12000);
    const m0 = snap(child.pid);
    const replies = [];
    const mark = String(Math.random());
    if (target) {
      const s = new Session(target.webSocketDebuggerUrl);
      try { await Promise.race([s.eval(`window.__probeMark = ${JSON.stringify(mark)}`), sleep(5000)]); } catch {}
      for (const [method, params] of commands[treatment]) {
        const t = Date.now();
        try { await s.send(method, params); replies.push([method, "ok", Date.now() - t]); }
        catch (e) { replies.push([method, e.message, Date.now() - t]); }
      }
      s.close();
    }
    await sleep(8000);
    const m1 = snap(child.pid);
    const others = new Set([...m0.keys()].filter((p) => !mine.has(p) && m1.has(p)));
    const entry = { url, tabId, targetId: target?.id, mark, renderers: [...mine], replies,
      mine0: MiB(sumOf(m0, mine)), mine1: MiB(sumOf(m1, mine)),
      others0: MiB(sumOf(m0, others)), others1: MiB(sumOf(m1, others)),
      total0: MiB(total(m0)), total1: MiB(total(m1)) };
    result.pages.push(entry);
    console.log(JSON.stringify(entry));
  }
  // Every page tab is frozen 30 s after it went to the background.
  await sleep(35000);
  const end = snap(child.pid);
  for (const e of result.pages) e.mineFrozen = MiB(sumOf(end, new Set(e.renderers)));
  result.final = { total: MiB(total(end)), sleeping: (await state()).tabs.filter((t) => t.sleeping).length };
  // Check the pages still respond after resuming.
  for (const e of result.pages) {
    await command({ cmd: "activate", id: e.tabId });
    await sleep(2500);
    const t = (await list()).find((x) => x.id === e.targetId);
    if (!t) { e.alive = "no target"; continue; }
    const s = new Session(t.webSocketDebuggerUrl);
    try { e.alive = await Promise.race([s.eval("window.__probeMark"), sleep(5000).then(() => "timeout")]) === e.mark ? "kept" : "LOST"; } catch (err) { e.alive = "err " + err.message; }
    s.close();
  }
  console.log(JSON.stringify(result.final), result.pages.map((e) => [e.url, e.mineFrozen, e.alive]));
  ui.close();
} catch (e) {
  result.error = e.message; console.log("ERROR", e.message);
} finally {
  child.kill("SIGTERM");
  await sleep(3000);
  rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
result.stderr = stderr.split("\n").filter((l) => /^error:|^warning:|FATAL/.test(l)).slice(0, 20);
writeFileSync(out, JSON.stringify(result, null, 2));
