// In-depth memory profile of one browser run (ours or stock Chromium).
// Usage: node profile.mjs --kind ours|chromium --binary PATH --urls a,b,c --out file.json
//        [--settle 45] [--gap 2500] [--dump 1] [-- extra switches]
import { spawn } from "node:child_process";
import { mkdtempSync, mkdirSync, copyFileSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const argv = process.argv.slice(2);
const sep = argv.indexOf("--");
const extra = sep >= 0 ? argv.slice(sep + 1) : [];
const opts = Object.fromEntries((sep >= 0 ? argv.slice(0, sep) : argv)
  .reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []));
const kind = opts.kind ?? "ours";
const binary = opts.binary;
const urls = (opts.urls ?? "about:blank").split(",").filter(Boolean);
const settle = Number(opts.settle ?? 45);
const gap = Number(opts.gap ?? 2500);
const wantDump = (opts.dump ?? "1") === "1";
const port = 9800 + Math.floor(Math.random() * 150);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const MB = 1048576;

class Session {
  constructor(url) {
    this.ws = new WebSocket(url); this.id = 0; this.pending = new Map(); this.listeners = [];
    this.ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id) { const p = this.pending.get(m.id); if (p) { this.pending.delete(m.id); m.error ? p.reject(new Error(m.error.message)) : p.resolve(m.result); } }
      else for (const l of this.listeners) l(m);
    };
    this.open = new Promise((r, j) => { this.ws.onopen = r; this.ws.onerror = j; });
  }
  async send(method, params = {}, sessionId) {
    await this.open; const id = ++this.id;
    this.ws.send(JSON.stringify(sessionId ? { id, method, params, sessionId } : { id, method, params }));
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
  while (Date.now() < end) { try { const v = await fn(); if (v) return v; } catch {} await sleep(300); }
  throw new Error(`timed out waiting for ${what}`);
}

// ---------------------------------------------------------------- /proc
function descendants(root) {
  const parent = new Map();
  for (const d of readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue;
    try { parent.set(Number(d), Number(/PPid:\s+(\d+)/.exec(readFileSync(`/proc/${d}/status`, "utf8"))[1])); } catch {}
  }
  const out = [root];
  for (const pid of parent.keys()) for (let p = parent.get(pid); p > 1; p = parent.get(p) ?? 0) if (p === root) { out.push(pid); break; }
  return { pids: out, parent };
}

function category(name, perms) {
  if (!name) return "anon:unnamed";
  if (name === "[heap]") return "anon:[heap] (brk malloc)";
  if (name.startsWith("[stack")) return "anon:stack";
  if (name.startsWith("[anon:")) return "anon:" + name.slice(6, -1).replace(/\d{3,}/g, "N");
  if (name.startsWith("[anon_shmem:")) return "shmem:" + name.slice(12, -1);
  if (name === "[vvar]" || name === "[vdso]" || name === "[vsyscall]" || name === "[vvar_vclock]") return "kernel-special";
  if (name.startsWith("/memfd:")) return "shmem:memfd:" + name.slice(7).replace(/ \(deleted\)$/, "").replace(/\d+/g, "N");
  if (name.startsWith("/dev/shm/")) return "shmem:/dev/shm";
  if (name.startsWith("/SYSV")) return "shmem:sysv";
  if (name.startsWith("/dev/dri/")) return "gpu:/dev/dri";
  if (name.startsWith("/dev/")) return "dev:" + name;
  const base = name.replace(/ \(deleted\)$/, "").split("/").pop();
  if (/^libcef\.so/.test(base) || base === "chromium" || base === "chrome") return "file:engine binary (" + (perms.includes("x") ? "code" : "data") + ")";
  if (base === "browser") return "file:browser exe";
  if (/\.pak$/.test(base)) return "file:.pak resources";
  if (base === "icudtl.dat") return "file:icudtl.dat";
  if (/snapshot.*\.bin$/.test(base)) return "file:v8 snapshot";
  if (/\.(ttf|otf|ttc|pfb|woff2?)$/i.test(base)) return "file:fonts";
  if (/libvk_swiftshader|libvulkan|libEGL|libGLESv2|vk_swiftshader/.test(base)) return "file:gl/vulkan libs (bundled)";
  if (/\.so/.test(base)) {
    if (/libgallium|_dri\.so|libLLVM|radeonsi|libdrm|libGLX|libEGL_mesa|libvulkan_radeon|libgbm|libglapi/.test(base)) return "file:mesa/llvm/drm libs";
    return "file:other system .so";
  }
  if (/\.cache$|fontconfig/.test(name)) return "file:fontconfig cache";
  if (/locale|gconv/.test(name)) return "file:locale";
  return "file:other";
}

function smaps(pid) {
  const text = readFileSync(`/proc/${pid}/smaps`, "utf8");
  const cats = {};
  const vmas = [];
  let cur = null, vma = null;
  for (const line of text.split("\n")) {
    const head = /^[0-9a-f]+-[0-9a-f]+\s+(\S+)\s+\S+\s+\S+\s+\S+\s*(.*)$/.exec(line);
    if (head) {
      const c = category(head[2].trim(), head[1]); cur = (cats[c] ??= { pss: 0, rss: 0, anon: 0, swapPss: 0, privDirty: 0, vmas: 0 }); cur.vmas++;
      const [lo, hi] = line.split(" ")[0].split("-").map((x) => parseInt(x, 16));
      vma = (c === "anon:unnamed" || c.startsWith("anon:[heap")) ? { size: (hi - lo) / 1024, rss: 0, perms: head[1] } : null;
      if (vma) vmas.push(vma);
      continue;
    }
    if (vma && line.startsWith("Rss:")) vma.rss = Number(/(\d+)/.exec(line)[1]);
    const f = /^(\w+):\s+(\d+) kB/.exec(line);
    if (!f || !cur) continue;
    const v = Number(f[2]) * 1024;
    if (f[1] === "Pss") cur.pss += v;
    else if (f[1] === "Rss") cur.rss += v;
    else if (f[1] === "Anonymous") cur.anon += v;
    else if (f[1] === "SwapPss") cur.swapPss += v;
    else if (f[1] === "Private_Dirty") cur.privDirty += v;
  }
  // Unnamed anonymous VMAs, largest RSS first (kB): glibc arenas are 64 MiB heaps.
  cats.__vmas = vmas.filter((v) => v.rss > 256).sort((x, y) => y.rss - x.rss).slice(0, 60);
  return cats;
}

// GPU driver memory per DRM client (deduplicated by drm-client-id), from fdinfo.
function drmMemory(pid) {
  const clients = {};
  let fds = [];
  try { fds = readdirSync(`/proc/${pid}/fdinfo`); } catch { return clients; }
  for (const fd of fds) {
    let t; try { t = readFileSync(`/proc/${pid}/fdinfo/${fd}`, "utf8"); } catch { continue; }
    const id = /drm-client-id:\s+(\d+)/.exec(t)?.[1];
    if (!id || clients[id]) continue;
    const mem = {};
    for (const m of t.matchAll(/^(drm-(?:total|resident|memory|shared|purgeable|active)-[\w-]+):\s+(\d+)\s*(\w*)/gm)) {
      const mult = { KiB: 1024, MiB: 1048576, kB: 1024, "": 1 }[m[3]] ?? 1; mem[m[1]] = Number(m[2]) * mult;
    }
    clients[id] = mem;
  }
  return clients;
}

function procInfo(pid) {
  try {
    let cmd = readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0").filter(Boolean);
    // Chromium rewrites argv of its children into one space-separated string.
    if (cmd.length === 1) cmd = cmd[0].split(" ");
    const status = readFileSync(`/proc/${pid}/status`, "utf8");
    const rollup = readFileSync(`/proc/${pid}/smaps_rollup`, "utf8");
    const field = (n) => Number(new RegExp(`^${n}:\\s+(\\d+)`, "m").exec(rollup)?.[1] ?? 0) * 1024;
    const st = (n) => Number(new RegExp(`^${n}:\\s+(\\d+)`, "m").exec(status)?.[1] ?? 0) * 1024;
    const type = cmd.find((a) => a.startsWith("--type="))?.slice(7) ?? "browser";
    const sub = cmd.find((a) => a.startsWith("--utility-sub-type="))?.slice(19);
    const threads = readdirSync(`/proc/${pid}/task`).length;
    const ppid = Number(/PPid:\s+(\d+)/.exec(status)[1]);
    const nsPid = /NSpid:\s+(.*)/.exec(status)?.[1].trim().split(/\s+/).map(Number);
    return { pid, ppid, nsPid, type, sub, noZygoteSandbox: cmd.includes("--no-zygote-sandbox"), threads,
      pss: field("Pss"), pssAnon: field("Pss_Anon"), pssFile: field("Pss_File"), pssShmem: field("Pss_Shmem"),
      rss: field("Rss"), swapPss: field("SwapPss"), vmPTE: st("VmPTE"), cats: smaps(pid), drm: drmMemory(pid),
      ozone: (cmd.find((a) => a.startsWith("--ozone-platform=")) ?? "").slice(17), cmdline: cmd.filter((a) => a.startsWith("--") && !a.startsWith("--field-trial")).join(" ").slice(0, 1500),
      libs: { wayland: /libwayland-client/.test(readFileSync(`/proc/${pid}/maps`, "utf8")), x11: /libX11\.so/.test(readFileSync(`/proc/${pid}/maps`, "utf8")) },
      threadNames: [...new Set(readdirSync(`/proc/${pid}/task`).map((t) => { try { return readFileSync(`/proc/${pid}/task/${t}/comm`, "utf8").trim(); } catch { return ""; } }))].slice(0, 60) };
  } catch (e) { return null; }
}
function classify(procs) {
  const byPid = new Map(procs.map((p) => [p.pid, p]));
  for (const p of procs) {
    const parent = byPid.get(p.ppid);
    if (p.type === "zygote" && parent?.type === "zygote") {
      if (parent.noZygoteSandbox) p.kind = p.threadNames.some((t) => /Gpu|VizCompositor|CrGpu/.test(t)) || p.threadNames.some((t) => /:disk\$|:cs0/.test(t)) ? "gpu" : "utility(unsandboxed-zygote child)";
      else p.kind = p.threadNames.length <= 2 && p.threads <= 2 ? "zygote-helper" : "renderer";
    } else if (p.type === "zygote") p.kind = p.noZygoteSandbox ? "zygote(unsandboxed)" : "zygote";
    else p.kind = p.sub ? `utility:${p.sub.replace(/\.mojom\..*/, "")}` : p.type;
  }
  return procs;
}

// ---------------------------------------------------------------- run
const profile = mkdtempSync(join(tmpdir(), `memprof-${kind}-`));
if (opts.seed) { mkdirSync(join(profile, "filter-lists"), { recursive: true }); copyFileSync(opts.seed, join(profile, "filter-lists", "engine.dat")); }
const common = [`--user-data-dir=${profile}`, `--remote-debugging-port=${port}`];
const args = kind === "ours"
  ? [...common, "--memory-budget-mb=100000", ...extra, urls[0]]
  : [...common, "--no-first-run", "--no-default-browser-check", "--password-store=basic", ...extra, urls[0]];
const env = { ...process.env };
if (kind === "ours") env.LD_LIBRARY_PATH = dirname(binary);
if (opts.env) for (const kv of opts.env.split(";")) { const i = kv.indexOf("="); env[kv.slice(0, i)] = kv.slice(i + 1); }
const child = spawn(binary, args, { env, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
const result = { kind, binary, urls, extra, settle, seeded: !!opts.seed, env: opts.env ?? null, date: new Date().toISOString(), zram: (() => { try { const f = readFileSync("/sys/block/zram0/mm_stat", "utf8").trim().split(/\s+/).map(Number); return { orig: f[0], compr: f[1], used: f[2] }; } catch { return null; } })(), memAvailable: Number(/MemAvailable:\s+(\d+)/.exec(readFileSync("/proc/meminfo", "utf8"))[1]) * 1024 };
let browser, ui;
try {
  const ver = await waitFor("devtools", async () => (await fetch(`http://127.0.0.1:${port}/json/version`)).json(), 40000);
  result.version = ver.Browser;
  browser = new Session(ver.webSocketDebuggerUrl);
  if (kind === "ours") {
    const uiTarget = await waitFor("UI target", async () => (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.title === "Browser UI"));
    ui = new Session(uiTarget.webSocketDebuggerUrl);
    await waitFor("UI state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
  }
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))}, onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  await sleep(gap);
  for (const url of urls.slice(1)) {
    if (kind === "ours") await command({ cmd: "open_tab", url });
    else await browser.send("Target.createTarget", { url });
    await sleep(gap);
  }
  // Activate the first tab so the others are background tabs.
  if (kind === "ours") { const s = JSON.parse(await ui.eval("JSON.stringify(state)")); await command({ cmd: "activate", id: s.tabs[0].id }); }
  else { const t = (await browser.send("Target.getTargets")).targetInfos.filter((t) => t.type === "page"); const first = t.find((x) => x.url.startsWith(urls[0].slice(0, 20))) ?? t.at(-1); await browser.send("Target.activateTarget", { targetId: first.targetId }); }
  await sleep(settle * 1000);
  const targets = (await browser.send("Target.getTargets")).targetInfos;
  result.targets = targets.map((t) => ({ type: t.type, url: t.url.slice(0, 100), title: t.title?.slice(0, 40) }));

  try { const si = await browser.send("SystemInfo.getInfo"); result.gpuInfo = { devices: si.gpu.devices, featureStatus: si.gpu.featureStatus, aux: si.gpu.auxAttributes && { glRenderer: si.gpu.auxAttributes.glRenderer, glImplementationParts: si.gpu.auxAttributes.glImplementationParts, displayType: si.gpu.auxAttributes.displayType } }; } catch (e) { result.gpuInfo = { error: e.message }; }
  if (kind === "ours") try { result.uiState = JSON.parse(await ui.eval("JSON.stringify(state)")); } catch {}
  const { pids } = descendants(child.pid);
  result.processes = classify(pids.map(procInfo).filter(Boolean));

  // V8 heap per page target, to match renderer processes to tabs afterwards.
  result.pageHeaps = [];
  for (const t of targets.filter((t) => t.type === "page")) {
    try {
      const { sessionId } = await browser.send("Target.attachToTarget", { targetId: t.targetId, flatten: true });
      const h = await browser.send("Runtime.getHeapUsage", {}, sessionId);
      let media = null;
      try { const ev = await browser.send("Runtime.evaluate", { expression: "JSON.stringify([...document.querySelectorAll('video,audio')].map(v => ({ playing: !v.paused, w: v.videoWidth || 0, src: (v.currentSrc || '').slice(0, 30) })))", returnByValue: true }, sessionId); media = ev.result?.value; } catch {}
      result.pageHeaps.push({ url: t.url.slice(0, 80), title: t.title?.slice(0, 40), used: h.usedSize, total: h.totalSize, media });
      await browser.send("Target.detachFromTarget", { sessionId });
    } catch (e) { result.pageHeaps.push({ url: t.url.slice(0, 80), error: e.message }); }
  }
  if (wantDump) {
    const events = [];
    let done;
    const finished = new Promise((r) => { done = r; });
    browser.listeners.push((m) => {
      if (m.method === "Tracing.dataCollected") events.push(...m.params.value);
      if (m.method === "Tracing.tracingComplete") done(m.params);
    });
    await browser.send("Tracing.start", { traceConfig: { includedCategories: ["disabled-by-default-memory-infra", "__metadata", "devtools.timeline", "disabled-by-default-devtools.timeline", "disabled-by-default-devtools.timeline.frame", "navigation", "loading"], excludedCategories: ["*"], memoryDumpConfig: { triggers: [] } }, transferMode: "ReportEvents" });
    await sleep(1000);
    const dumpRes = await browser.send("Tracing.requestMemoryDump", { deterministic: false, levelOfDetail: "detailed" });
    await sleep(1000);
    await browser.send("Tracing.end");
    await Promise.race([finished, sleep(30000)]);
    result.dumpOk = dumpRes.success;
    const names = {};
    const labels = {};
    for (const e of events) if (e.ph === "M" && e.name === "process_name") names[e.pid] = e.args.name;
    for (const e of events) if (e.ph === "M" && e.name === "process_labels") labels[e.pid] = e.args.labels;
    // Renderer PID -> frame URLs, from the TracingStartedInBrowser event.
    const frames = {};
    for (const e of events) if (e.name === "TracingStartedInBrowser") for (const f of e.args?.data?.frames ?? []) (frames[f.processId] ??= []).push((f.url ?? "").slice(0, 80));
    for (const e of events) if ((e.name === "FrameCommittedInBrowser" || e.name === "ProcessReadyInBrowser") && e.args?.data?.processId) (frames[e.args.data.processId] ??= []).push((e.args.data.url ?? "").slice(0, 80));
    for (const [pid, us] of Object.entries(frames)) labels[pid] ??= [...new Set(us)].join(" | ");
    result.labels = labels;
    result.eventNames = Object.entries(events.reduce((a, e) => ((a[e.name] = (a[e.name] ?? 0) + 1), a), {})).sort((x, y) => y[1] - x[1]).slice(0, 40);
    result.sampleFrames = events.filter((e) => /TracingStarted|FrameCommitted|ProcessReady|ActiveProcesses/.test(e.name)).slice(0, 4);
    const dumps = {};
    for (const e of events) {
      if (e.ph !== "v" || !e.args?.dumps) continue;
      const d = (dumps[e.pid] ??= { name: names[e.pid], totals: null, allocators: {} });
      if (e.args.dumps.process_totals) d.totals = Object.fromEntries(Object.entries(e.args.dumps.process_totals).map(([k, v]) => [k, typeof v === "string" ? parseInt(v, 16) : v]));
      for (const [n, a] of Object.entries(e.args.dumps.allocators ?? {})) {
        const out = {};
        for (const [k, v] of Object.entries(a.attrs ?? {})) if (v.units === "bytes" || v.units === "objects") out[k] = parseInt(v.value, 16);
        d.allocators[n] = out;
      }
      d.edges = e.args.dumps.allocators_graph ?? [];
    }
    result.dumps = dumps;
  }
} catch (e) {
  result.error = e.stack;
} finally {
  ui?.close(); browser?.close();
  // Remember our processes (PID + start time) so only they are killed if they linger.
  const startTime = (p) => { try { const s = readFileSync(`/proc/${p}/stat`, "utf8"); return s.slice(s.lastIndexOf(")") + 2).split(" ")[19]; } catch { return null; } };
  const ours = descendants(child.pid).pids.map((p) => [p, startTime(p)]);
  try { process.kill(child.pid, "SIGTERM"); } catch {}
  await sleep(5000);
  for (const [p, t] of ours) if (t && startTime(p) === t) try { process.kill(p, "SIGKILL"); } catch {}
  rmSync(profile, { recursive: true, force: true });
}
result.stderrTail = stderr.split("\n").filter((l) => /error|ERROR|FATAL|warning/.test(l)).slice(-15);
writeFileSync(opts.out ?? "out.json", JSON.stringify(result));
console.log(`${kind} ${result.version ?? ""} -> ${opts.out}${result.error ? " ERROR " + result.error : ""}`);
