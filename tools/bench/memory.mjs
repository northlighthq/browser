// Memory and CPU benchmark.
//
// Launches the browser in its own systemd user scope (so its memory is accounted in one
// cgroup, isolated from other programs), opens a tab set, lets it settle, then records:
//   - cgroup memory.current and the anon/file/kernel split from memory.stat
//   - system memory delta (MemTotal - MemAvailable, minus the idle baseline)
//   - PSS per process and per process type, process count
//   - CPU used by all browser processes during an idle window
// After those samples, a detail pass (which never changes the figures above) records the
// role of each process (which renderer hosts the UI page, which host web pages), every
// process's mappings grouped by kind, the GPU driver memory and a Chromium memory-infra
// dump with the allocator totals (glibc malloc, V8, ...). With --switch-probe N, it then
// activates up to N frozen tabs one after another and records the time until each shows
// a new frame, and the anonymous pages its renderers read back from swap meanwhile.
// Results are written to results/<label>-<date>/run.json.
//
// Usage:
//   node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --label baseline \
//     [--settle 45] [--idle 30] [--active first|last] [--binary target/release/browser] \
//     [--switch-probe 3] [-- extra browser switches...]
// Requires Node.js >= 22, systemd user session, cgroup v2.

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";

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
// The DevTools port of the browser this run started, once it serves DevTools.
let port;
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
    const clientId = Number(cmd.find((a) => a.startsWith("--renderer-client-id="))?.slice(21)) || null;
    const comm = stat.slice(stat.indexOf("(") + 1, stat.lastIndexOf(")"));
    return { pid, ppid, type, sub, noZygoteSandbox, clientId, comm, threads, pss: field("Pss"), pssAnon: field("Pss_Anon"),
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

// Mappings of one process grouped by kind, from /proc/<pid>/smaps. Per-mapping smaps has
// no Pss_Anon/Pss_Shmem split, so `governed` is estimated: all of Pss for anonymous and
// shared-memory mappings, and the anonymous (copy-on-write) share of Pss for file
// mappings. Names are reduced to file names, so no local paths are stored.
const ALIGN_64M = 64 * 1024 * 1024;
function fileLabel(path) {
  const base = path.replace(/ \(deleted\)$/, "").split("/").pop();
  if (/^libcef\.so/.test(base)) return "libcef.so";
  if (path === binary) return "executable";
  if (/\.pak$/.test(base)) return ".pak resources";
  if (base === "icudtl.dat") return "icudtl.dat";
  if (/snapshot.*\.bin$/.test(base)) return "v8 snapshot";
  if (/\.(ttf|otf|ttc|pfb|woff2?)$/i.test(base)) return "fonts";
  if (/libvk_swiftshader|libvulkan|libEGL|libGLESv2/.test(base) && dirname(path) === dirname(binary)) return "bundled gl/vulkan .so";
  if (/libgallium|_dri\.so|libLLVM|radeonsi|libdrm|libGLX|libEGL_mesa|libvulkan_radeon|libgbm|libglapi/.test(base)) return "mesa/llvm/drm .so";
  if (/\.so/.test(base)) return "other .so";
  return "other files";
}
function mappingCategory(name, perms, start, prev) {
  if (!name) {
    // An unnamed mapping that starts where the writable data segment of a binary ends is
    // that binary's bss.
    const binaryLabel = prev?.name.startsWith("/") && prev.perms === "rw-p" && prev.end === start && fileLabel(prev.name);
    if (binaryLabel && /\.so$|^executable$/.test(binaryLabel)) return `anon:bss of ${binaryLabel}`;
    if (perms === "---p") return "anon:reserved (no access)";
    // glibc's non-main malloc arenas are 64 MiB-aligned heaps (HEAP_MAX_SIZE on 64-bit).
    if (start % ALIGN_64M === 0) return "anon:malloc arena (64 MiB-aligned)";
    // Thread stacks sit right above a no-access guard mapping.
    if (prev && !prev.name && prev.perms === "---p" && prev.end === start) return "anon:after a guard (thread stacks)";
    return "anon:other";
  }
  if (name === "[heap]") return "anon:[heap] (glibc main arena)";
  if (name.startsWith("[stack")) return "anon:[stack]";
  if (name.startsWith("[anon:")) return `anon:${name.replace(/\d{3,}/g, "N")}`;
  if (name.startsWith("[anon_shmem:")) return `shmem:${name}`;
  if (/^\[(vvar|vdso|vsyscall|vvar_vclock|uprobes)\]$/.test(name)) return "kernel";
  if (name.startsWith("/memfd:")) return `shmem:memfd:${name.slice(7).replace(/ \(deleted\)$/, "").replace(/\d+/g, "N")}`;
  if (name.startsWith("/dev/shm/")) return "shmem:/dev/shm";
  if (name.startsWith("/SYSV")) return "shmem:sysv";
  if (name.startsWith("/dev/zero")) return "shmem:shared anonymous";
  if (name.startsWith("/dev/dri/")) return "gpu:/dev/dri";
  if (name.startsWith("/dev/")) return `dev:${name.split("/").pop()}`;
  const access = perms.includes("x") ? "code" : perms.includes("w") ? "data" : "read-only";
  return `file:${fileLabel(name)} (${access})`;
}
function smapsDetail(pid) {
  let text;
  try { text = readFileSync(`/proc/${pid}/smaps`, "utf8"); } catch { return null; }
  const cats = {};
  const vmas = [];
  let cur = null, vma = null, prev = null;
  for (const line of text.split("\n")) {
    const head = /^([0-9a-f]+)-([0-9a-f]+)\s+(\S+)\s+\S+\s+\S+\s+\S+\s*(.*)$/.exec(line);
    if (head) {
      const start = parseInt(head[1], 16), end = parseInt(head[2], 16), perms = head[3], name = head[4].trim();
      const category = mappingCategory(name, perms, start, prev);
      cur = (cats[category] ??= { vmas: 0, size: 0, rss: 0, pss: 0, anonymous: 0, swapPss: 0, privateDirty: 0, governed: 0 });
      cur.vmas++; cur.size += end - start;
      vma = { category, start, size: end - start, rss: 0, pss: 0, anonymous: 0, swapPss: 0 };
      vmas.push(vma);
      prev = { name, perms, end };
      continue;
    }
    const f = /^(\w+):\s+(\d+) kB/.exec(line);
    if (!f || !cur) continue;
    const v = Number(f[2]) * 1024;
    if (f[1] === "Rss") { cur.rss += v; vma.rss = v; }
    else if (f[1] === "Pss") { cur.pss += v; vma.pss = v; }
    else if (f[1] === "Anonymous") { cur.anonymous += v; vma.anonymous = v; }
    else if (f[1] === "SwapPss") { cur.swapPss += v; vma.swapPss = v; }
    else if (f[1] === "Private_Dirty") cur.privateDirty += v;
  }
  for (const v of vmas) {
    cats[v.category].governed += /^(anon|shmem):/.test(v.category) ? v.pss : v.rss ? v.pss * (v.anonymous / v.rss) : 0;
  }
  for (const c of Object.values(cats)) c.governed = Math.round(c.governed);
  // The largest anonymous mappings, for a closer look at heaps and arenas.
  const topAnon = vmas.filter((v) => v.category.startsWith("anon:") && v.rss >= 1048576)
    .sort((a, b) => b.pss - a.pss).slice(0, 30)
    .map(({ category, start, size, rss, pss, swapPss }) => ({ category, aligned64M: start % ALIGN_64M === 0, size, rss, pss, swapPss }));
  return { categories: cats, topAnon };
}
// GPU driver memory per DRM client (deduplicated by drm-client-id), from fdinfo. Buffers
// in GTT on an integrated GPU are system RAM that PSS does not show unless mapped.
function drmMemory(pid) {
  const clients = {};
  let fds = [];
  try { fds = readdirSync(`/proc/${pid}/fdinfo`); } catch { return null; }
  for (const fd of fds) {
    let t; try { t = readFileSync(`/proc/${pid}/fdinfo/${fd}`, "utf8"); } catch { continue; }
    const id = /drm-client-id:\s+(\d+)/.exec(t)?.[1];
    if (!id || clients[id]) continue;
    const mem = {};
    for (const m of t.matchAll(/^(drm-(?:total|resident|memory|shared|purgeable|active)-[\w-]+):\s+(\d+)\s*(\w*)/gm)) {
      mem[m[1]] = Number(m[2]) * ({ KiB: 1024, MiB: 1048576, kB: 1024 }[m[3]] ?? 1);
    }
    clients[id] = mem;
  }
  return clients;
}
// Load average and the processes that used at least 20 % of a core over 2 s (names
// only), to judge whether the machine was quiet.
const loadAverage = () => readFileSync("/proc/loadavg", "utf8").split(" ").slice(0, 3).map(Number);
async function busyProcesses() {
  const ticks = () => {
    const m = new Map();
    for (const d of readdirSync("/proc")) {
      if (!/^\d+$/.test(d)) continue;
      try {
        const st = readFileSync(`/proc/${d}/stat`, "utf8");
        const f = st.slice(st.lastIndexOf(")") + 2).split(" ");
        m.set(d, { comm: st.slice(st.indexOf("(") + 1, st.lastIndexOf(")")), start: f[19], ticks: Number(f[11]) + Number(f[12]) });
      } catch {}
    }
    return m;
  };
  const first = ticks();
  await sleep(2000);
  const busy = [];
  for (const [pid, p] of ticks()) {
    const q = first.get(pid);
    if (!q || q.start !== p.start) continue;
    const percent = ((p.ticks - q.ticks) / CLK_TCK) / 2 * 100;
    if (percent >= 20) busy.push({ comm: p.comm, cpuPercent: Math.round(percent) });
  }
  return busy.sort((x, y) => y.cpuPercent - x.cpuPercent).slice(0, 10);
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
  // `sessionId` addresses a target attached with `flatten: true`.
  async send(method, params = {}, sessionId = undefined) {
    await this.open; const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  // Starts a trace, waits `ms`, runs `beforeEnd`, ends the trace and returns its events.
  async trace(traceConfig, ms, sessionId = undefined, beforeEnd = async () => {}) {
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
      await beforeEnd();
      await this.send("Tracing.end", {}, sessionId);
      let timer;
      await Promise.race([finished, new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("a trace did not complete within 30 s")), 30000);
      })]).finally(() => clearTimeout(timer));
    } finally {
      this.listeners.delete(listener);
    }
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

// ------------------------------------------------------------------ detail pass
// Page URLs without query strings or fragments; the UI page's data: URL is shortened.
function safeUrl(url) {
  if (!url || url.startsWith("data:")) return url ? "data:" : "";
  try { const u = new URL(url); return u.protocol.startsWith("http") ? (u.origin + u.pathname).slice(0, 120) : url.slice(0, 60); }
  catch { return url.slice(0, 60); }
}
// Size of one memory-infra dump: its own `size`, or the sum of its children's.
function dumpSize(attrsByName, name) {
  const own = attrsByName.get(name)?.size;
  if (own !== undefined) return own;
  let total = 0;
  for (const child of attrsByName.keys()) {
    if (child.startsWith(`${name}/`) && !child.slice(name.length + 1).includes("/")) total += dumpSize(attrsByName, child);
  }
  return total;
}
async function detailPass(procs) {
  // Mappings first: the traces below start a tracing service and make processes work.
  const smaps = new Map(procs.map((p) => [p.pid, smapsDetail(p.pid)]));
  const gpu = procs.find((p) => p.type === "gpu-process");
  result.gpuDrm = gpu ? drmMemory(gpu.pid) : null;

  const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  result.browserVersion = version.Browser;
  const browser = new Session(version.webSocketDebuggerUrl);
  try {
    // Which renderer hosts which frame: a trace started on a page target begins with
    // TracingStartedInBrowser, which lists the page's frames with the PID of their
    // renderer as the browser process sees it (renderers have their own PID namespace).
    const pageTargets = (await browser.send("Target.getTargets")).targetInfos.filter((t) => t.type === "page");
    const uiTarget = pageTargets.find((t) => t.title === "Browser UI");
    // Our own pages: the UI page and the windows it opens (surface, top bar, dock).
    const own = (t) => t === uiTarget || (uiTarget && t.openerId === uiTarget.targetId);
    const state = result.finalState;
    const hosted = new Map();
    for (const t of pageTargets) {
      const { sessionId } = await browser.send("Target.attachToTarget", { targetId: t.targetId, flatten: true });
      try {
        const events = await browser.trace({ includedCategories: ["devtools.timeline", "disabled-by-default-devtools.timeline"],
                                              excludedCategories: ["*"] }, 100, sessionId);
        const frames = events.find((e) => e.name === "TracingStartedInBrowser")?.args?.data?.frames;
        if (!frames) throw new Error(`no frame list in the trace of a ${own(t) ? "UI" : "web"} page`);
        const tab = own(t) ? null : state.tabs.find((x) => x.url === t.url);
        for (const f of frames) {
          if (!hosted.has(f.processId)) hosted.set(f.processId, []);
          hosted.get(f.processId).push({
            page: own(t) ? t.title : safeUrl(t.url), frame: f.parent ? safeUrl(f.url) : "main",
            tab: tab && !f.parent ? { active: state.active === tab.id, sleeping: tab.sleeping } : null,
          });
        }
      } finally {
        await browser.send("Target.detachFromTarget", { sessionId });
      }
    }
    const uiPid = [...hosted].find(([, frames]) => frames.some((f) => f.page === "Browser UI" && f.frame === "main"))?.[0];
    if (!uiPid) throw new Error("no renderer hosts the UI page");

    // Allocator totals per process from a memory-infra dump (no forced garbage
    // collection). For glibc, Chromium reports mallinfo2(): see results/README.md.
    const events = await browser.trace({ includedCategories: ["disabled-by-default-memory-infra", "__metadata"],
                                          excludedCategories: ["*"], memoryDumpConfig: { triggers: [] } }, 1000, undefined,
      async () => {
        const r = await browser.send("Tracing.requestMemoryDump", { deterministic: false, levelOfDetail: "detailed" });
        if (!r.success) throw new Error("the memory-infra dump failed");
        await sleep(1000);
      });
    const names = new Map(events.filter((e) => e.ph === "M" && e.name === "process_name").map((e) => [e.pid, e.args.name]));
    const infra = new Map();
    for (const e of events) {
      if (e.ph !== "v" || !e.args?.dumps) continue;
      if (!infra.has(e.pid)) infra.set(e.pid, { processName: names.get(e.pid) ?? null, allocators: {} });
      const d = infra.get(e.pid);
      const footprint = e.args.dumps.process_totals?.private_footprint_bytes;
      if (footprint) d.privateFootprint = parseInt(footprint, 16);
      const attrsByName = new Map(Object.entries(e.args.dumps.allocators ?? {}).map(([name, a]) =>
        [name, Object.fromEntries(Object.entries(a.attrs ?? {}).filter(([, v]) => v.units === "bytes").map(([k, v]) => [k, parseInt(v.value, 16)]))]));
      for (const name of attrsByName.keys()) {
        if (name.includes("/")) continue;
        d.allocators[name] = name === "malloc" ? attrsByName.get(name) : { size: dumpSize(attrsByName, name) };
      }
    }

    for (const p of procs) {
      p.role = p.pid === child.pid ? "browser"
        // No --type: not a Chromium process (for example GTK's sandboxed image loaders).
        : p.type === "browser" ? `other:${p.comm}`
        // Both processes of the sandboxed zygote (the namespace's init and the zygote
        // itself) carry --type=zygote; `kind` counts the second as a renderer.
        : p.type === "zygote" ? (p.noZygoteSandbox ? "zygote(unsandboxed)" : "zygote")
        : p.type === "renderer" ? (p.pid === uiPid ? "renderer:ui" : hosted.has(p.pid) ? "renderer:web" : "renderer:no frames")
        : p.type === "utility" && p.sub ? `utility:${p.sub.replace(/\.mojom\..*$/, "")}`
        : p.kind;
    }
    const byRole = {};
    for (const p of procs) {
      const r = (byRole[p.role] ??= { count: 0, pss: 0, governed: 0, pssAnon: 0, pssShmem: 0, pssFile: 0, swapPss: 0 });
      r.count++; r.pss += p.pss; r.governed += p.pssAnon + p.pssShmem; r.pssAnon += p.pssAnon; r.pssShmem += p.pssShmem;
      r.pssFile += p.pssFile; r.swapPss += p.swapPss;
    }
    result.byRole = byRole;
    for (const entry of result.processes) {
      const p = procs.find((x) => x.pid === entry.pid);
      const s = smaps.get(entry.pid);
      entry.role = p.role;
      entry.frames = hosted.get(entry.pid) ?? null;
      entry.memoryInfra = infra.get(entry.pid) ?? null;
      entry.smaps = s?.categories ?? null;
      // How far the per-mapping estimate is from smaps_rollup's Pss_Anon + Pss_Shmem.
      entry.smapsGovernedResidual = s ? Object.values(s.categories).reduce((a, c) => a + c.governed, 0) - (p.pssAnon + p.pssShmem) : null;
      if (p.role === "browser" || p.role === "renderer:ui") entry.topAnon = s?.topAnon ?? null;
    }
  } finally {
    browser.close();
  }
}

// Activates up to `count` frozen tabs (live, in tab order) one after another and returns,
// for each, the time from the activate command until the page ran two animation frames
// (it was shown and drew), and the anonymous pages its renderers' cgroups read back from
// swap meanwhile (`workingset_refault_anon`). Runs after the detail pass, which maps
// pages to renderers; the first tab is activated again at the end.
async function switchProbe(count, command) {
  const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  const browser = new Session(version.webSocketDebuggerUrl);
  const refaults = (pids) => pids.reduce((sum, pid) => {
    try { return sum + (cgStat(cgroupOf(pid)).workingset_refault_anon ?? 0); } catch { return sum; }
  }, 0);
  const withTimeout = (promise, what) => {
    let timer;
    return Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(`${what} did not finish within 30 s`)), 30000);
    })]).finally(() => clearTimeout(timer));
  };
  const out = [];
  try {
    const targets = (await browser.send("Target.getTargets")).targetInfos.filter((t) => t.type === "page");
    const state = result.finalState;
    const frozen = state.tabs.filter((tab) => tab.sleeping && targets.some((t) => t.url === tab.url));
    for (const tab of frozen.slice(0, count)) {
      const page = safeUrl(tab.url);
      // Showing a tab adds memory, and the governor may discard another tab meanwhile;
      // a tab discarded before its turn is recorded as such.
      const now = (await browser.send("Target.getTargets")).targetInfos;
      const target = now.find((t) => t.type === "page" && t.url === tab.url);
      if (!target) {
        out.push({ page, skipped: "discarded before it was shown" });
        continue;
      }
      const pids = (result.processes ?? []).filter((p) => p.frames?.some((f) => f.page === page)).map((p) => p.pid);
      let sessionId;
      try {
        ({ sessionId } = await browser.send("Target.attachToTarget", { targetId: target.targetId, flatten: true }));
        const before = refaults(pids);
        const t0 = performance.now();
        await withTimeout(command({ cmd: "activate", id: tab.id, focus: true }), "activating a tab");
        const r = await withTimeout(browser.send("Runtime.evaluate", {
          expression: "new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(true))))",
          awaitPromise: true, returnByValue: true }, sessionId), "two animation frames");
        if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
        out.push({ page, ms: Math.round(performance.now() - t0), refaultPages: refaults(pids) - before, renderers: pids.length });
      } catch (e) {
        out.push({ page, error: e.message });
      } finally {
        if (sessionId) await browser.send("Target.detachFromTarget", { sessionId }).catch(() => {});
      }
      await sleep(3000);
    }
    await command({ cmd: "activate", id: state.tabs[0].id, focus: true });
  } finally {
    browser.close();
  }
  return out;
}

// ------------------------------------------------------------------ run
const profile = mkdtempSync(join(tmpdir(), "browser-bench-"));
// Settings of their own, so the first-run flow does not cover the window (it hides
// the pages); `{}` keeps every default and is read by older builds too.
writeFileSync(join(profile, "settings.json"), "{}");
await sleep(2000);
const idleBaseline = usedSystem();
// Free zram changes what memory.reclaim can achieve; runs with very different free swap
// are not comparable.
const swapsBefore = readFileSync("/proc/swaps", "utf8").trim().split("\n").slice(1);
const conditionsBefore = { loadAverage: loadAverage(), busyProcesses: await busyProcesses() };
const unit =`browser-bench-${Date.now()}`;
const child = spawn("systemd-run", ["--user", "--scope", "--quiet", `--unit=${unit}`, "--",
  // The browser process makes itself non-dumpable, which hides its /proc files from
  // other processes of the user; --allow-ptrace (throwaway profiles only) keeps them
  // readable so its memory can be measured. It changes nothing else. about:blank is
  // the first tab of a start without an address, and the browser refuses it as a link
  // from another program, so it is not passed.
  binary, `--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, "--allow-ptrace", ...extra,
  ...(urls[0] === "about:blank" ? [] : [urls[0]])],
  { env: { ...process.env, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
const t0 = Date.now();

let ui;
// Paths are stored relative to the repository so results carry no personal paths.
const result = { label, date: new Date().toISOString(), tabset: tabsetPath, tabs: urls.length, extraSwitches: extra,
                 settleSec, idleSec, activeTab, binary: relative(process.cwd(), binary), conditionsBefore };
try {
  ({ port } = await ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null }));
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
    const k = (byKind[p.kind] ??= { count: 0, pss: 0, pssAnon: 0, pssShmem: 0, governed: 0, pssFile: 0, swapPss: 0 });
    k.count++; k.pss += p.pss; k.pssAnon += p.pssAnon; k.pssShmem += p.pssShmem; k.governed += p.pssAnon + p.pssShmem;
    k.pssFile += p.pssFile; k.swapPss += p.swapPss;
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
    processes: after.map(({ pid, kind, clientId, comm, threads, pss, pssAnon, pssFile, pssShmem, rss, swap, swapPss }) =>
      ({ pid, kind, clientId, comm, threads, pss, pssAnon, pssFile, pssShmem, rss, swap, swapPss })),
    idleCpuPercent: (cpuTicks / CLK_TCK) / idleSec * 100,
    // The download directory is a local path that names the user.
    finalState: await state().then((s) => ({ ...s, settings: s.settings && { ...s.settings, downloadDir: undefined } })),
  });
  // Memory the browser occupies including the compressed size of what it swapped to
  // zram: the same formula the governor uses.
  result.honestTotal = result.governedTotal + (result.zramRatio ? result.swapPssTotal / result.zramRatio : result.swapPssTotal);
  // Live tabs have a page target; discarded ones do not. The UI page and the windows it
  // opens (surface, top bar, dock) are pages too: they are found through Target.getTargets,
  // which names the UI page as their opener.
  const allTargets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  result.targets = allTargets.map((t) => ({ type: t.type, url: t.url.slice(0, 120) }));
  const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  const browserSession = new Session(version.webSocketDebuggerUrl);
  const infos = await browserSession.send("Target.getTargets").finally(() => browserSession.close());
  const uiId = infos.targetInfos.find((t) => t.title === "Browser UI")?.targetId;
  if (!uiId) throw new Error("the UI page has no DevTools target");
  const own = new Set(infos.targetInfos.filter((t) => t.targetId === uiId || t.openerId === uiId).map((t) => t.targetId));
  const pages = allTargets.filter((t) => t.type === "page" && !own.has(t.id));
  const sleeping = result.finalState.tabs.filter((t) => t.sleeping).length;
  result.tabStates = { live: pages.length, discarded: urls.length - pages.length,
                       frozen: sleeping - (urls.length - pages.length) };

  // Detail pass. Everything below runs after the figures above were taken and changes
  // none of them; a failure here is recorded without discarding the run.
  try {
    let timer;
    await Promise.race([detailPass(after).finally(() => clearTimeout(timer)), new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error("the detail pass did not finish within 180 s")), 180000);
    })]);
  } catch (e) {
    result.detailError = e.message;
  }
  if (opts["switch-probe"]) {
    try {
      result.switchProbe = await switchProbe(Number(opts["switch-probe"]), command);
    } catch (e) {
      result.switchProbeError = e.message;
    }
  }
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
  loadAverageAfter: loadAverage(),
  display: process.env.WAYLAND_DISPLAY ? "wayland" : process.env.DISPLAY ? "x11" : "none",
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
  if (result.byRole) {
    console.log("  by role (governed, SwapPss, file-backed PSS):");
    for (const [k, v] of Object.entries(result.byRole).sort((a, b) => b[1].governed - a[1].governed)) {
      console.log(`    ${k.padEnd(28)} x${String(v.count).padEnd(3)} ${mb(v.governed)} ${mb(v.swapPss)} ${mb(v.pssFile)}`);
    }
  }
}
if (result.detailError) console.log(`  detail pass failed: ${result.detailError}`);
if (result.warning) console.log(`  warning: ${result.warning}`);
console.log(`  -> ${dir}/run.json`);
