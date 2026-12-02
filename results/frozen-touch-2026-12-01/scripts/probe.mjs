// Diagnoses what frozen renderers keep doing. Not a benchmark: the figures it prints are
// diagnostics (per-thread CPU and page faults, referenced pages per mapping, trace events),
// not memory totals.
//
// Launches the browser like tools/bench/memory.mjs (own systemd user scope, throwaway
// profile, DevTools port, --allow-ptrace so /proc of the browser stays readable), opens a
// tab set and activates the first tab (t = 0: the others are hidden). Right away, before
// the governor freezes them (30 s), it maps every renderer to the frames it hosts (a short
// trace on each page target), so no DevTools work touches a frozen page later. From t = 0
// on, every 5 s, it records the CPU ticks and faults of each renderer's main, thread-pool
// and trimming threads (`series`). After --wait seconds:
//   A  (--window N) resident: clears the referenced bits of every renderer
//      (/proc/<pid>/clear_refs, 1) and records per thread CPU time and minor/major
//      faults, and per mapping kind the resident and referenced bytes at the end;
//   B  (--reclaim, --window-b N) compressed: writes memory.reclaim (swappiness=max, as
//      the browser does) for every renderer cgroup that hosts only frames of frozen tabs,
//      then records per thread CPU and faults (a major fault is a page read back from
//      zram), per cgroup the refaults, per mapping kind the swap before and after, and
//      every 30 s each renderer's swap (`swapSeries`). With --cgfreeze the compressed
//      renderers' cgroups are also frozen (cgroup.freeze) for the window and thawed after.
//      With --trace N, a trace on the browser target runs during the last N seconds of
//      B (not with --cgfreeze, whose frozen processes cannot answer it): events counted per
//      process, thread and name, and the main-thread tasks of frozen renderers listed
//      with where they were posted from.
//   S  afterwards, the second tab is shown again and the time until it ran two
//      animation frames is recorded.
//
// Usage:
//   node probe.mjs --binary target/release/nlprobe --tabset <file> --out <file.json>
//     [--wait 75] [--window 60] [--reclaim] [--window-b 180] [--cgfreeze] [--trace 20]
//     [-- extra switches]

import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const argv = process.argv.slice(2);
const sep = argv.indexOf("--");
const extra = sep >= 0 ? argv.slice(sep + 1) : [];
const opts = Object.fromEntries(
  (sep >= 0 ? argv.slice(0, sep) : argv)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]?.startsWith("--") ? true : all[i + 1] ?? true]] : acc), []),
);
const binary = resolve(opts.binary ?? "target/release/nlprobe");
const urls = readFileSync(opts.tabset, "utf8").split("\n").map((l) => l.trim()).filter((l) => l && !l.startsWith("#"));
const waitSec = Number(opts.wait ?? 75);
const windowSec = Number(opts.window ?? 60);
const traceSec = Number(opts.trace ?? 0);
const windowBSec = Number(opts["window-b"] ?? windowSec);
const port = 9300 + Math.floor(Math.random() * 500);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const CLK_TCK = Number(execFileSync("getconf", ["CLK_TCK"]).toString().trim());
const log = (...a) => console.error(new Date().toISOString().slice(11, 19), ...a);

// ------------------------------------------------------------------ /proc
function statFields(text) { return text.slice(text.lastIndexOf(")") + 2).split(" "); }
function threads(pid) {
  const out = [];
  let tids = [];
  try { tids = readdirSync(`/proc/${pid}/task`); } catch { return out; }
  for (const tid of tids) {
    try {
      const st = readFileSync(`/proc/${pid}/task/${tid}/stat`, "utf8");
      const f = statFields(st);
      out.push({ tid: Number(tid), comm: st.slice(st.indexOf("(") + 1, st.lastIndexOf(")")),
                 minflt: Number(f[7]), majflt: Number(f[9]), ticks: Number(f[11]) + Number(f[12]) });
    } catch {}
  }
  return out;
}
// Thread name without numbers, so pools of threads group together.
const threadKind = (comm) => comm.replace(/\d+/g, "N");
function threadDelta(before, after) {
  const prev = new Map(before.map((t) => [t.tid, t]));
  const kinds = {};
  for (const t of after) {
    const p = prev.get(t.tid) ?? { minflt: 0, majflt: 0, ticks: 0 };
    const k = (kinds[threadKind(t.comm)] ??= { threads: 0, cpuMs: 0, minflt: 0, majflt: 0 });
    k.threads++;
    k.cpuMs += Math.round((t.ticks - p.ticks) / CLK_TCK * 1000);
    k.minflt += t.minflt - p.minflt;
    k.majflt += t.majflt - p.majflt;
  }
  // Threads that exited during the window are lost; count them so that is visible.
  const exited = before.filter((t) => !after.some((a) => a.tid === t.tid)).length;
  return { kinds, exited };
}
function cgroupOf(pid) {
  const line = readFileSync(`/proc/${pid}/cgroup`, "utf8").trim().split("\n").find((l) => l.startsWith("0::"));
  return join("/sys/fs/cgroup", line.slice(3));
}
function cgStat(cg) {
  return Object.fromEntries(readFileSync(join(cg, "memory.stat"), "utf8").trim().split("\n").map((l) => {
    const [k, v] = l.split(" "); return [k, Number(v)];
  }));
}
const CG_KEYS = ["anon", "workingset_refault_anon", "pswpin", "pswpout", "pgfault", "pgmajfault"];
function cgCounters(cg) {
  try { const s = cgStat(cg); return Object.fromEntries(CG_KEYS.map((k) => [k, s[k] ?? 0])); } catch { return null; }
}
const ALIGN_64M = 64 * 1024 * 1024;
function category(name, perms, start, prev) {
  if (!name) {
    if (prev?.name.startsWith("/") && prev.perms === "rw-p" && prev.end === start) return "anon:bss";
    if (perms === "---p") return "anon:reserved";
    if (start % ALIGN_64M === 0) return "anon:malloc arena (64 MiB-aligned)";
    if (prev && !prev.name && prev.perms === "---p" && prev.end === start) return "anon:after a guard (stacks, PartitionAlloc, V8)";
    return "anon:other";
  }
  if (name === "[heap]") return "anon:[heap]";
  if (name.startsWith("[stack")) return "anon:[stack]";
  if (name.startsWith("[anon:")) return `anon:${name.replace(/\d{3,}/g, "N")}`;
  if (name.startsWith("/memfd:") || name.startsWith("/dev/shm/") || name.startsWith("[anon_shmem:")) return "shmem";
  if (name.startsWith("/dev/")) return `dev:${name.split("/").pop()}`;
  if (name.startsWith("[")) return "kernel";
  return perms.includes("w") ? "file:writable" : "file:read-only";
}
// Per mapping kind: resident, referenced, anonymous and swapped bytes.
function smaps(pid) {
  let text;
  try { text = readFileSync(`/proc/${pid}/smaps`, "utf8"); } catch (e) { return { error: e.code }; }
  const cats = {};
  let cur = null, prev = null;
  for (const line of text.split("\n")) {
    const head = /^([0-9a-f]+)-([0-9a-f]+)\s+(\S+)\s+\S+\s+\S+\s+\S+\s*(.*)$/.exec(line);
    if (head) {
      const start = parseInt(head[1], 16), end = parseInt(head[2], 16), name = head[4].trim();
      cur = (cats[category(name, head[3], start, prev)] ??= { rss: 0, referenced: 0, anonymous: 0, swap: 0 });
      prev = { name, perms: head[3], end };
      continue;
    }
    const f = /^(Rss|Referenced|Anonymous|Swap):\s+(\d+) kB/.exec(line);
    if (f && cur) cur[f[1].toLowerCase()] += Number(f[2]) * 1024;
  }
  return cats;
}
function clearRefs(pid) {
  try { writeFileSync(`/proc/${pid}/clear_refs`, "1"); return null; } catch (e) { return e.code; }
}
function descendants(root) {
  const parent = new Map();
  for (const d of readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue;
    try { parent.set(Number(d), Number(/PPid:\s+(\d+)/.exec(readFileSync(`/proc/${d}/status`, "utf8"))[1])); } catch {}
  }
  const out = [];
  for (const pid of parent.keys()) {
    for (let p = pid; p > 1; p = parent.get(p) ?? 0) if (p === root) { out.push(pid); break; }
  }
  return out;
}
function procType(pid) {
  try {
    const cmd = readFileSync(`/proc/${pid}/cmdline`, "utf8").split(/[\0 ]/);
    return { type: cmd.find((a) => a.startsWith("--type="))?.slice(7) ?? "browser",
             clientId: Number(cmd.find((a) => a.startsWith("--renderer-client-id="))?.slice(21)) || null,
             sub: cmd.find((a) => a.startsWith("--utility-sub-type="))?.slice(19)?.replace(/\.mojom\..*$/, "") ?? null };
  } catch { return null; }
}

// ------------------------------------------------------------------ DevTools
class Session {
  constructor(url) {
    this.ws = new WebSocket(url); this.id = 0; this.pending = new Map(); this.listeners = new Set();
    this.ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id === undefined) { for (const l of this.listeners) l(m); return; }
      const p = this.pending.get(m.id);
      if (p) { this.pending.delete(m.id); m.error ? p.reject(new Error(m.error.message)) : p.resolve(m.result); }
    };
    this.open = new Promise((r, j) => { this.ws.onopen = r; this.ws.onerror = j; });
  }
  async send(method, params = {}, sessionId = undefined) {
    await this.open; const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  async trace(traceConfig, ms, sessionId = undefined) {
    const events = [];
    let done;
    const finished = new Promise((r) => { done = r; });
    const listener = (m) => {
      if (m.sessionId !== sessionId) return;
      if (m.method === "Tracing.dataCollected") events.push(...m.params.value);
      if (m.method === "Tracing.tracingComplete") done();
    };
    this.listeners.add(listener);
    try {
      await this.send("Tracing.start", { traceConfig, transferMode: "ReportEvents" }, sessionId);
      await sleep(ms);
      await this.send("Tracing.end", {}, sessionId);
      await Promise.race([finished, sleep(60000).then(() => { throw new Error("trace did not complete"); })]);
    } finally { this.listeners.delete(listener); }
    return events;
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
function safeUrl(url) {
  if (!url || url.startsWith("data:")) return url ? "data:" : "";
  try { const u = new URL(url); return u.protocol.startsWith("http") ? (u.origin + u.pathname).slice(0, 100) : url.slice(0, 60); }
  catch { return url.slice(0, 60); }
}

const TRACE_CONFIG = { includedCategories: ["toplevel", "v8", "blink.gc", "cc", "viz", "gpu", "blink",
  "renderer.scheduler", "sequence_manager", "memory", "base", "disabled-by-default-v8.gc", "ipc", "mojom", "__metadata"],
  excludedCategories: ["*"] };
// Events per renderer thread and name; for frozen renderers' main threads also the tasks
// with the location they were posted from, when the trace records it.
function summarizeTrace(events, procs) {
  const names = new Map(events.filter((e) => e.ph === "M" && e.name === "thread_name").map((e) => [`${e.pid}/${e.tid}`, e.args.name]));
  const counts = {};
  const tasks = {};
  for (const e of events) {
    if (e.ph !== "X" && e.ph !== "B") continue;
    const p = procs.find((x) => x.pid === e.pid);
    if (!p || p.type !== "renderer") continue;
    const thread = threadKind(names.get(`${e.pid}/${e.tid}`) ?? String(e.tid));
    const key = `${e.pid} ${p.role} | ${thread}`;
    const n = ((counts[key] ??= {})[e.name] ??= { count: 0, durMs: 0 });
    n.count++; n.durMs += (e.dur ?? 0) / 1000;
    if (/frozen/.test(p.role) && thread === "CrRendererMain" && e.args && Object.keys(e.args).length) {
      const t = (tasks[`${e.pid} ${p.role}`] ??= []);
      if (t.length < 40) t.push({ name: e.name, durMs: Math.round((e.dur ?? 0) / 100) / 10, args: JSON.stringify(e.args).slice(0, 300) });
    }
  }
  return {
    counts: Object.fromEntries(Object.entries(counts).map(([key, byName]) => [key,
      Object.fromEntries(Object.entries(byName).sort((a, b) => b[1].count - a[1].count).slice(0, 25)
        .map(([n, v]) => [n, { count: v.count, durMs: Math.round(v.durMs) }]))])),
    frozenMainTasks: tasks,
  };
}

// ------------------------------------------------------------------ run
const profile = mkdtempSync(join(tmpdir(), "browser-probe-"));
const unit = `browser-probe-${Date.now()}`;
const child = spawn("systemd-run", ["--user", "--scope", "--quiet", `--unit=${unit}`, "--",
  binary, `--user-data-dir=${profile}`, `--remote-debugging-port=${port}`, "--allow-ptrace", ...extra, urls[0]],
  { env: { ...process.env, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
const result = { date: new Date().toISOString(), tabset: opts.tabset, extraSwitches: extra, waitSec, windowSec,
                 loadBefore: readFileSync("/proc/loadavg", "utf8").split(" ").slice(0, 3).map(Number) };
let ui;
let sampler;
try {
  const uiTarget = await waitFor("UI target", async () =>
    (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.title === "Browser UI"));
  ui = new Session(uiTarget.webSocketDebuggerUrl);
  await waitFor("UI state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
                                      onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  for (const url of urls.slice(1)) { await command({ cmd: "open_tab", url }); await sleep(1500); }
  const state = () => ui.eval("JSON.stringify(state)").then(JSON.parse);
  await command({ cmd: "activate", id: (await state()).tabs[0].id, focus: true });
  // From here on, every 5 s: CPU ticks and faults (minor + major) of each renderer's
  // main, thread-pool and trimming threads, to see when they work after their tab was
  // hidden (t = 0).
  const hiddenAt = Date.now();
  result.series = {};
  const group = (comm) => comm === "heap-trim" ? "trim" : /^ThreadPool/.test(comm) ? "pool"
    : /^(nlprobe|browser|nlmeasure)$/.test(comm) ? "main" : "other";
  sampler = setInterval(() => {
    const t = Math.round((Date.now() - hiddenAt) / 1000);
    for (const pid of descendants(child.pid)) {
      if (procType(pid)?.type !== "renderer") continue;
      const g = {};
      for (const th of threads(pid)) {
        const k = (g[group(th.comm)] ??= [0, 0, 0]);
        k[0] += th.ticks; k[1] += th.minflt; k[2] += th.majflt;
      }
      (result.series[pid] ??= []).push([t, g]);
    }
  }, 5000);
  await waitFor("all tabs loaded", async () => (await state()).tabs.every((t) => !t.loading), 120000).catch(() => {
    result.warning = "some tabs were still loading";
  });

  // Which renderer hosts which frame (see memory.mjs, detail pass), before the freeze.
  const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  const browser = new Session(version.webSocketDebuggerUrl);
  const pageTargets = (await browser.send("Target.getTargets")).targetInfos.filter((t) => t.type === "page");
  const own = (t) => t.title === "Browser UI" || pageTargets.some((u) => u.title === "Browser UI" && t.openerId === u.targetId);
  const hosted = new Map();
  for (const t of pageTargets) {
    const { sessionId } = await browser.send("Target.attachToTarget", { targetId: t.targetId, flatten: true });
    try {
      const events = await browser.trace({ includedCategories: ["devtools.timeline", "disabled-by-default-devtools.timeline"],
                                            excludedCategories: ["*"] }, 100, sessionId);
      const frames = events.find((e) => e.name === "TracingStartedInBrowser")?.args?.data?.frames ?? [];
      for (const f of frames) {
        if (!hosted.has(f.processId)) hosted.set(f.processId, []);
        hosted.get(f.processId).push({ url: own(t) ? null : t.url, page: own(t) ? "UI" : safeUrl(t.url), main: !f.parent,
                                       frame: f.parent ? safeUrl(f.url) : "main" });
      }
    } finally { await browser.send("Target.detachFromTarget", { sessionId }); }
  }
  result.mappedAtSec = (Date.now() - hiddenAt) / 1000;
  log(`loaded and mapped at t = ${result.mappedAtSec} s; waiting ${waitSec} s for background tabs to freeze`);
  await sleep(waitSec * 1000);
  const s = await state();
  result.tabs = s.tabs.map((t) => ({ page: safeUrl(t.url), active: s.active === t.id, sleeping: t.sleeping }));
  for (const frames of hosted.values()) {
    for (const f of frames) {
      const tab = f.url && s.tabs.find((x) => x.url === f.url);
      f.state = f.page === "UI" ? "ui" : !tab ? "unknown" : s.active === tab.id ? "active" : tab.sleeping ? "frozen" : "background";
    }
  }
  const procs = descendants(child.pid).map((pid) => ({ pid, ...procType(pid) })).filter((p) => p.type);
  const role = (p) => {
    if (p.type !== "renderer") return p.sub ? `${p.type}:${p.sub}` : p.type;
    const frames = hosted.get(p.pid);
    if (!frames) return "renderer:no frames";
    const states = new Set(frames.map((f) => f.state));
    if (states.has("ui")) return "renderer:ui";
    if (states.size > 1) return `renderer:mixed (${[...states].join("+")})`;
    const st = [...states][0];
    return frames.some((f) => f.main) ? `renderer:${st} tab` : `renderer:${st} subframes only`;
  };
  for (const p of procs) {
    p.role = role(p);
    p.frames = hosted.get(p.pid) ?? null;
    try { p.cgroup = cgroupOf(p.pid).split("/").slice(-2).join("/"); } catch {}
  }
  result.processes = procs.map(({ pid, type, clientId, role, frames, cgroup }) => ({ pid, type, clientId, role, cgroup,
    pages: frames && [...new Set(frames.map((f) => `${f.page}${f.main ? "" : " > " + f.frame}`))].slice(0, 6) }));
  const renderers = procs.filter((p) => p.type === "renderer");

  // ---------------------------------------------------------------- window A
  log(`window A (resident), ${windowSec} s`);
  const clear = Object.fromEntries(renderers.map((p) => [p.pid, clearRefs(p.pid)]));
  let before = new Map(procs.map((p) => [p.pid, threads(p.pid)]));
  let cgBefore = new Map(renderers.map((p) => [p.pid, cgCounters(cgroupOf(p.pid))]));
  await sleep(windowSec * 1000);
  result.windowA = procs.map((p) => {
    const after = cgCounters(cgroupOf(p.pid));
    const b = cgBefore.get(p.pid);
    return { pid: p.pid, role: p.role, clearRefs: clear[p.pid] ?? undefined, threads: threadDelta(before.get(p.pid), threads(p.pid)),
             cgroup: b && after ? Object.fromEntries(CG_KEYS.map((k) => [k, after[k] - b[k]])) : undefined,
             smaps: p.type === "renderer" ? smaps(p.pid) : undefined };
  });

  // ---------------------------------------------------------------- window B
  if (opts.reclaim) {
    const frozenOnly = renderers.filter((p) => /^renderer:frozen /.test(p.role));
    const reclaim = {};
    for (const p of frozenOnly) {
      const cg = cgroupOf(p.pid);
      const anon = cgStat(cg).anon;
      const t0 = Date.now();
      try { writeFileSync(join(cg, "memory.reclaim"), `${anon} swappiness=max`); reclaim[p.pid] = { anon, ms: Date.now() - t0 }; }
      catch (e) { reclaim[p.pid] = { anon, ms: Date.now() - t0, error: e.code }; }
    }
    result.reclaim = reclaim;
    if (opts.cgfreeze) for (const p of frozenOnly) writeFileSync(join(cgroupOf(p.pid), "cgroup.freeze"), "1");
    log(`window B (compressed ${frozenOnly.length} renderers${opts.cgfreeze ? ", cgroups frozen" : ""}), ${windowBSec} s`);
    const swapBefore = new Map(renderers.map((p) => [p.pid, smaps(p.pid)]));
    before = new Map(procs.map((p) => [p.pid, threads(p.pid)]));
    cgBefore = new Map(renderers.map((p) => [p.pid, cgCounters(cgroupOf(p.pid))]));
    const rollupSwap = (pid) => { try { return Number(/^Swap:\s+(\d+)/m.exec(readFileSync(`/proc/${pid}/smaps_rollup`, "utf8"))[1]) * 1024; } catch { return null; } };
    result.swapSeries = Object.fromEntries(frozenOnly.map((p) => [p.pid, [[0, rollupSwap(p.pid)]]]));
    const bStart = Date.now();
    const swapTimer = setInterval(() => {
      for (const p of frozenOnly) result.swapSeries[p.pid].push([Math.round((Date.now() - bStart) / 1000), rollupSwap(p.pid)]);
    }, 30000);
    const traceInB = traceSec && !opts.cgfreeze;
    try {
      await sleep((windowBSec - (traceInB ? traceSec : 0)) * 1000);
      if (traceInB) {
        log(`trace, last ${traceSec} s of window B`);
        result.trace = summarizeTrace(await browser.trace(TRACE_CONFIG, traceSec * 1000), procs);
      }
    } finally { clearInterval(swapTimer); }
    for (const p of frozenOnly) result.swapSeries[p.pid].push([Math.round((Date.now() - bStart) / 1000), rollupSwap(p.pid)]);
    result.windowB = procs.map((p) => {
      const after = cgCounters(cgroupOf(p.pid));
      const b = cgBefore.get(p.pid);
      const sb = swapBefore.get(p.pid);
      const sa = p.type === "renderer" ? smaps(p.pid) : null;
      return { pid: p.pid, role: p.role, threads: threadDelta(before.get(p.pid), threads(p.pid)),
               cgroup: b && after ? Object.fromEntries(CG_KEYS.map((k) => [k, after[k] - b[k]])) : undefined,
               smaps: sa && Object.fromEntries(Object.entries(sa).map(([k, v]) => [k, { rss: v.rss, swapBefore: sb?.[k]?.swap ?? 0, swapAfter: v.swap }])) };
    });
    if (opts.cgfreeze) for (const p of frozenOnly) writeFileSync(join(cgroupOf(p.pid), "cgroup.freeze"), "0");
  }

  // ---------------------------------------------------------------- show a frozen tab
  const second = s.tabs[1];
  const target = (await browser.send("Target.getTargets")).targetInfos.find((t) => t.type === "page" && t.url === second.url);
  if (target) {
    const { sessionId } = await browser.send("Target.attachToTarget", { targetId: target.targetId, flatten: true });
    const t0 = performance.now();
    await command({ cmd: "activate", id: second.id, focus: true });
    const r = await Promise.race([browser.send("Runtime.evaluate", {
      expression: "new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(true))))",
      awaitPromise: true, returnByValue: true }, sessionId), sleep(30000).then(() => ({ timeout: true }))]);
    result.show = { page: safeUrl(second.url), ms: Math.round(performance.now() - t0), timeout: r.timeout ?? false };
  }
  browser.close();
} catch (e) {
  result.error = e.stack;
} finally {
  clearInterval(sampler);
  ui?.close();
  try { execFileSync("systemctl", ["--user", "stop", `${unit}.scope`]); } catch {}
  child.kill("SIGTERM");
  await sleep(1500);
  rmSync(profile, { recursive: true, force: true });
}
result.loadAfter = readFileSync("/proc/loadavg", "utf8").split(" ").slice(0, 3).map(Number);
result.stderrErrors = stderr.split("\n").filter((l) => /^error:|^warning:|:FATAL:/.test(l)).slice(0, 20);
writeFileSync(opts.out, JSON.stringify(result, null, 1));
log(`wrote ${opts.out}${result.error ? " (error: " + result.error.split("\n")[0] + ")" : ""}`);
// Pending timeouts of finished waits must not keep the process alive.
process.exit(0);
