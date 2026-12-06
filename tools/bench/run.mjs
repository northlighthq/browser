// Browser benchmark suite: compares builds of our browser with each other and with stock
// Chromium over repeated, interleaved launches.
//
// Suites:
//   speedometer  Speedometer 3.0 (WebKit/Speedometer release/3.0, served locally)
//   jetstream    JetStream 2.2 (WebKit/JetStream tag JetStream2.2, served locally)
//   startup      process launch to first contentful paint of a local page, then idle CPU
//                and memory with that one page open
//   memory       tools/bench/memory.mjs (our browser only: it drives our UI)
// Targets: debug, release (target/<profile>/browser), chromium (stock, /usr/bin/chromium),
//   chromium-tuned (stock Chromium with the switches from crates/app/src/system/tuning.rs).
//
// Every launch uses a fresh throwaway profile. Rounds are interleaved and the target order
// rotates each round to spread drift; warm-up launches are recorded but not summarized.
// Results go to results/<name>-<date>/run.json and README.md; an existing directory is
// never overwritten.
//
// Usage:
//   node tools/bench/run.mjs --suite speedometer --browser release,chromium --runs 5 \
//     [--name <name>] [--warmup 1] [--iterations 10] [--suites <speedometer suites>] \
//     [--settle 5] [--idle 30] [--cooldown 10] [--timeout 1800] [--chromium <path>] \
//     [--tabset <file>] [--display headless|desktop] [-- extra switches for every target]
// Requires Node.js >= 22, tar and (for the default headless display) weston; the
// benchmark sources are downloaded on first use. The browsers render on the GPU Weston
// uses; on hybrid-GPU machines choose it with __EGL_VENDOR_LIBRARY_FILENAMES.

import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, renameSync, rmSync, statSync, writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { cpus, homedir, tmpdir } from "node:os";
import { basename, dirname, extname, join, normalize, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";

process.chdir(resolve(dirname(fileURLToPath(import.meta.url)), "../.."));

// ------------------------------------------------------------------ arguments
const argv = process.argv.slice(2);
const dashdash = argv.indexOf("--");
const extra = dashdash >= 0 ? argv.slice(dashdash + 1) : [];
const opts = Object.fromEntries(
  (dashdash >= 0 ? argv.slice(0, dashdash) : argv)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
const fail = (message) => { console.error(`error: ${message}`); process.exit(1); };
const suites = (opts.suite ?? "speedometer").split(",");
const targetNames = (opts.browser ?? "release,chromium").split(",");
const runs = Number(opts.runs ?? 5);
const warmup = Number(opts.warmup ?? 1);
const iterations = Number(opts.iterations ?? 10);
const settleSec = Number(opts.settle ?? 5);
const idleSec = Number(opts.idle ?? 30);
const cooldownSec = Number(opts.cooldown ?? 10);
const timeoutSec = Number(opts.timeout ?? 1800);
const day = new Date().toISOString().slice(0, 10);
const name = opts.name ?? suites.join("-");
const outDir = join("results", `${name}-${day}`);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const CLK_TCK = Number(execFileSync("getconf", ["CLK_TCK"]).toString().trim());
// Range (max - min) over median above which a summary is flagged as noisy.
const HIGH_VARIANCE = 0.05;
// Chromium window size. Our window is fixed at 1280x800 (crates/app/src/shell/) with a
// 40 px UI bar; Chromium's taller toolbar needs 850 px for a similar viewport, and
// Speedometer needs at least 850x650 around its 800x600 frame.
const WINDOW_SIZE = "1280,850";
// Every Chromium launch: no first-run UI or keyring prompt that would block a run.
const CHROMIUM_ARGS = ["--no-first-run", "--no-default-browser-check", "--password-store=basic", `--window-size=${WINDOW_SIZE}`];
// "headless" runs every browser in a private Weston compositor, so other windows cannot
// cover it (a covered window gets no frame callbacks and animation frames stop) and the
// user's desktop is untouched. "desktop" uses the current session.
const displayMode = opts.display ?? "headless";
// Headless output refresh rate in mHz; Speedometer measures with animation frames.
const REFRESH_MHZ = 60000;

// Pinned upstream releases, downloaded once into target/bench/ (git-ignored) and served
// from 127.0.0.1; nothing is copied into the repository. Speedometer's LICENSE and
// JetStream's driver are BSD-2-Clause; the bundled workloads keep their own licenses.
const SOURCES = {
  speedometer: { version: "3.0", repo: "WebKit/Speedometer", ref: "release/3.0",
                 commit: "8d67f28d0281ac4330f283495b7f48286654ad7d" },
  jetstream: { version: "2.2", repo: "WebKit/JetStream", ref: "JetStream2.2",
               commit: "332d8ee1e4d5c40d9492c56f6865e64a9525ee9f" },
};

// The switches our browser adds unconditionally, read from the source so that
// chromium-tuned follows changes to tuning.rs.
function tuningSwitches() {
  const src = readFileSync("crates/app/src/system/tuning.rs", "utf8");
  const list = (constName) => {
    const body = new RegExp(`pub const ${constName}: &\\[&str\\] = &\\[([\\s\\S]*?)\\];`).exec(src)?.[1];
    if (body === undefined) fail(`cannot find ${constName} in crates/app/src/system/tuning.rs`);
    return [...body.matchAll(/^\s*"([^"]+)",/gm)].map((m) => m[1]);
  };
  return [...list("SWITCHES").map((s) => `--${s}`), `--disable-features=${list("DISABLED_FEATURES").join(",")}`];
}
const chromiumBinary = opts.chromium ?? "/usr/bin/chromium";
const TARGETS = {
  debug: { kind: "ours", binary: "target/debug/browser", switches: [] },
  release: { kind: "ours", binary: "target/release/browser", switches: [] },
  chromium: { kind: "chromium", binary: chromiumBinary, switches: [] },
  "chromium-tuned": { kind: "chromium", binary: chromiumBinary, switches: tuningSwitches() },
};
const SUITES = ["speedometer", "jetstream", "startup", "memory"];
for (const s of suites) if (!SUITES.includes(s)) fail(`unknown suite ${s} (known: ${SUITES.join(", ")})`);
for (const t of targetNames) {
  if (!TARGETS[t]) fail(`unknown browser ${t} (known: ${Object.keys(TARGETS).join(", ")})`);
  if (!existsSync(TARGETS[t].binary)) fail(`${TARGETS[t].binary} not found; build it first`);
  if (suites.includes("memory") && TARGETS[t].kind !== "ours") fail(`the memory suite drives our UI and cannot run ${t}`);
}
if (!(runs >= 1) || !(warmup >= 0) || !(iterations >= 1)) fail("--runs and --iterations must be >= 1, --warmup >= 0");
if (displayMode !== "headless" && displayMode !== "desktop") fail(`unknown --display ${displayMode} (headless or desktop)`);
if (existsSync(outDir)) fail(`${outDir} already exists; runs are never overwritten, choose another --name`);

// ------------------------------------------------------------------ /proc helpers
const readText = (path) => { try { return readFileSync(path, "utf8").trim(); } catch { return null; } };
// CPUs this process may run on (its affinity, inherited by the browsers).
const CPUS_ALLOWED = /Cpus_allowed_list:\s+(.*)/.exec(readText("/proc/self/status") ?? "")?.[1] ?? null;
const NPROC = CPUS_ALLOWED
  ? CPUS_ALLOWED.split(",").reduce((n, r) => { const [a, b = a] = r.split("-").map(Number); return n + b - a + 1; }, 0)
  : cpus().length;
// Smallest CPU quota (cgroup cpu.max) on the cgroup path of `pid`, in CPUs; null when
// unlimited. A session or service manager can cap the harness, and the browsers it starts
// inherit the cap unless they move to another cgroup (Chromium moves to its own scope).
function cpuQuota(pid) {
  const line = (readText(`/proc/${pid}/cgroup`) ?? "").split("\n").find((l) => l.startsWith("0::"));
  if (!line) return null;
  let quota = null;
  for (let dir = line.slice(3); ; dir = dirname(dir)) {
    const [max, period] = (readText(join("/sys/fs/cgroup", dir, "cpu.max")) ?? "max").split(" ");
    if (max !== "max") quota = Math.min(quota ?? Infinity, Number(max) / Number(period));
    if (dir === "/") break;
  }
  return quota;
}

function processTable() {
  const table = new Map();
  for (const d of readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue;
    const stat = readText(`/proc/${d}/stat`);
    if (!stat) continue;
    const comm = stat.slice(stat.indexOf("(") + 1, stat.lastIndexOf(")"));
    const f = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
    table.set(Number(d), { pid: Number(d), comm, ppid: Number(f[1]), ticks: Number(f[11]) + Number(f[12]), start: f[19] });
  }
  return table;
}
function descendants(root) {
  const table = processTable();
  const out = [];
  for (const p of table.values()) {
    for (let q = p.pid; q > 1; q = table.get(q)?.ppid ?? 0) if (q === root) { out.push(p); break; }
  }
  return out;
}
function memoryOf(pid) {
  const rollup = readText(`/proc/${pid}/smaps_rollup`);
  if (!rollup) return null;
  const field = (n) => Number(new RegExp(`^${n}:\\s+(\\d+)`, "m").exec(rollup)?.[1] ?? 0) * 1024;
  return { pss: field("Pss"), pssAnon: field("Pss_Anon"), pssShmem: field("Pss_Shmem"), swapPss: field("SwapPss") };
}
// Compression ratio of the zram swap devices (as in memory.mjs); null without zram.
function zramRatio() {
  const devices = (readText("/proc/swaps") ?? "").split("\n").slice(1).map((l) => l.split(/\s+/)[0]);
  let original = 0, used = 0;
  for (const dev of devices) {
    if (!dev.startsWith("/dev/zram")) return null;
    const f = (readText(`/sys/block/${dev.slice(5)}/mm_stat`) ?? "").split(/\s+/).map(Number);
    original += f[0]; used += f[2];
  }
  return used ? original / used : null;
}

// Display server the browser talks to (its ozone backend), found by matching the
// browser's socket inodes against the peers of the Wayland and X11 server sockets.
function displayBackend(procs) {
  let rows;
  try { rows = execFileSync("ss", ["-xH"]).toString().split("\n"); } catch { return "unknown"; }
  const servers = new Map();
  for (const row of rows) {
    const f = row.trim().split(/\s+/);
    const wayland = /wayland-/.test(f[4]) || (process.env.WAYLAND_DISPLAY && f[4]?.endsWith(`/${process.env.WAYLAND_DISPLAY}`));
    if (f.length >= 8 && (wayland || /X11-unix/.test(f[4]))) servers.set(f[7], wayland ? "wayland" : "x11");
  }
  const found = new Set();
  for (const p of procs) {
    let fds = [];
    try { fds = readdirSync(`/proc/${p.pid}/fd`); } catch {}
    for (const fd of fds) {
      try {
        const inode = /^socket:\[(\d+)\]$/.exec(readlinkSync(`/proc/${p.pid}/fd/${fd}`))?.[1];
        if (servers.has(inode)) found.add(servers.get(inode));
      } catch {}
    }
  }
  return found.size ? [...found].sort().join("+") : "unknown";
}

// ------------------------------------------------------------------ environment
const git = (...args) => { try { return execFileSync("git", args, { stdio: ["ignore", "pipe", "ignore"] }).toString().trim(); } catch { return null; } };
function staticEnvironment() {
  const meminfo = readText("/proc/meminfo") ?? "";
  const zram = readText("/sys/block/zram0/comp_algorithm");
  return {
    kernel: readText("/proc/sys/kernel/osrelease"),
    distro: /PRETTY_NAME="?([^"\n]*)/.exec(readText("/etc/os-release") ?? "")?.[1] ?? null,
    cpu: /model name\s+:\s+(.*)/.exec(readText("/proc/cpuinfo") ?? "")?.[1] ?? null,
    // CPUs this process (and every browser it starts) may run on, and CPUs online.
    logicalCpus: NPROC,
    cpusOnline: cpus().length,
    cpusAllowed: CPUS_ALLOWED,
    memTotal: Number(/MemTotal:\s+(\d+)/.exec(meminfo)?.[1] ?? 0) * 1024,
    swaps: (readText("/proc/swaps") ?? "").split("\n").slice(1),
    zramAlgorithm: zram ? /\[(\w+)\]/.exec(zram)?.[1] ?? zram : null,
    zswapEnabled: readText("/sys/module/zswap/parameters/enabled"),
    mglru: readText("/sys/kernel/mm/lru_gen/enabled"),
    sessionType: process.env.XDG_SESSION_TYPE ?? null,
    gpus: readdirSync("/sys/class/drm").filter((c) => /^card\d+$/.test(c)).map((c) => ({
      card: c,
      vendor: readText(`/sys/class/drm/${c}/device/vendor`),
      device: readText(`/sys/class/drm/${c}/device/device`),
      driver: (() => { try { return basename(readlinkSync(`/sys/class/drm/${c}/device/driver`)); } catch { return null; } })(),
    })),
    commit: git("rev-parse", "--short", "HEAD"),
    // Uncommitted changes to what the binary is built from.
    dirty: git("status", "--porcelain", "--untracked-files=no", "--", "crates", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml") !== "",
    node: process.version,
  };
}

// CPU use per process over one second, to spot other programs competing for the CPU.
async function busyProcesses() {
  const before = processTable();
  await sleep(1000);
  const after = processTable();
  const busy = [];
  for (const p of after.values()) {
    const b = before.get(p.pid);
    if (!b || b.start !== p.start || p.pid === process.pid) continue;
    const percent = ((p.ticks - b.ticks) / CLK_TCK) * 100;
    if (percent >= 20) busy.push({ comm: p.comm, cpuPercent: Math.round(percent) });
  }
  return busy.sort((a, b) => b.cpuPercent - a.cpuPercent).slice(0, 10);
}
async function conditions() {
  const supplies = readdirSync("/sys/class/power_supply").map((s) => ({
    type: readText(`/sys/class/power_supply/${s}/type`), online: readText(`/sys/class/power_supply/${s}/online`),
    status: readText(`/sys/class/power_supply/${s}/status`),
  }));
  const mains = supplies.filter((s) => s.type === "Mains");
  const battery = supplies.find((s) => s.type === "Battery");
  const governors = [...new Set(readdirSync("/sys/devices/system/cpu").filter((c) => /^cpu\d+$/.test(c))
    .map((c) => readText(`/sys/devices/system/cpu/${c}/cpufreq/scaling_governor`)).filter(Boolean))];
  const meminfo = readText("/proc/meminfo");
  const c = {
    loadAverage: readText("/proc/loadavg").split(" ").slice(0, 3).map(Number),
    acOnline: mains.length ? mains.some((s) => s.online === "1") : null,
    batteryStatus: battery?.status ?? null,
    governors,
    energyPerformancePreference: readText("/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference"),
    platformProfile: readText("/sys/firmware/acpi/platform_profile"),
    memAvailableFraction: Number(/MemAvailable:\s+(\d+)/.exec(meminfo)[1]) / Number(/MemTotal:\s+(\d+)/.exec(meminfo)[1]),
    swapUsed: (Number(/SwapTotal:\s+(\d+)/.exec(meminfo)[1]) - Number(/SwapFree:\s+(\d+)/.exec(meminfo)[1])) * 1024,
    cpuQuota: cpuQuota(process.pid),
  };
  // Only the total is stored: process names would reveal the user's own programs in
  // published results. The names are printed so the user can act on them.
  const busy = await busyProcesses();
  c.busyCpuPercent = busy.reduce((s, p) => s + p.cpuPercent, 0);
  if (busy.length) console.log(`busy processes: ${busy.map((p) => `${p.comm} ${p.cpuPercent}%`).join(", ")}`);
  c.warnings = [];
  if (c.acOnline === false || c.batteryStatus === "Discharging") c.warnings.push("on battery");
  if (governors.some((g) => g !== "performance")) c.warnings.push(`CPU governor: ${governors.join("/")}`);
  if (c.platformProfile && c.platformProfile !== "performance") c.warnings.push(`platform profile: ${c.platformProfile}`);
  if (c.loadAverage[0] > NPROC / 4) c.warnings.push(`high load: ${c.loadAverage[0]} on ${NPROC} CPUs`);
  if (NPROC < cpus().length) c.warnings.push(`restricted CPU affinity: ${NPROC} of ${cpus().length} CPUs`);
  if (c.cpuQuota !== null) c.warnings.push(`CPU quota: ${c.cpuQuota} CPUs on the harness cgroup`);
  if (c.memAvailableFraction < 0.2) c.warnings.push(`low memory: ${Math.round(c.memAvailableFraction * 100)}% available`);
  if (c.busyCpuPercent >= 50) c.warnings.push(`busy processes: ${c.busyCpuPercent}% of one core`);
  return c;
}

// ------------------------------------------------------------------ benchmark sources
async function source(suite) {
  const s = SOURCES[suite];
  const dir = join("target", "bench", `${suite}-${s.version}-${s.commit.slice(0, 12)}`);
  const archive = `${dir}.tar.gz`;
  if (!existsSync(dir)) {
    const url = `https://codeload.github.com/${s.repo}/tar.gz/${s.commit}`;
    console.log(`downloading ${s.repo} ${s.ref} (${s.commit.slice(0, 12)})`);
    const res = await fetch(url);
    if (!res.ok) fail(`cannot download ${url}: HTTP ${res.status}`);
    mkdirSync(dirname(dir), { recursive: true });
    writeFileSync(archive, Buffer.from(await res.arrayBuffer()));
    // Extract into an empty directory of its own, then move it into place.
    const staging = `${dir}.partial`;
    rmSync(staging, { recursive: true, force: true });
    mkdirSync(staging);
    execFileSync("tar", ["-xzf", archive, "-C", staging, "--no-same-owner", "--strip-components=1"]);
    renameSync(staging, dir);
  }
  const sha256 = createHash("sha256").update(readFileSync(archive)).digest("hex");
  return { ...s, dir, archiveSha256: sha256 };
}

// ------------------------------------------------------------------ local server
const MIME = {
  ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css",
  ".json": "application/json", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".png": "image/png",
  ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".gif": "image/gif", ".webp": "image/webp", ".ico": "image/x-icon",
  ".woff": "font/woff", ".woff2": "font/woff2", ".ttf": "font/ttf", ".txt": "text/plain", ".map": "application/json",
  ".mp4": "video/mp4", ".webm": "video/webm", ".xml": "application/xml",
};
// The startup page reports its first contentful paint back to the harness.
const STARTUP_PAGE = `<!doctype html><title>Startup</title><p>startup</p><script>
const token = new URLSearchParams(location.search).get("t");
new PerformanceObserver((list, observer) => {
  const fcp = list.getEntriesByName("first-contentful-paint")[0];
  if (!fcp) return;
  observer.disconnect();
  navigator.sendBeacon("/beacon", JSON.stringify({ token, timeOrigin: performance.timeOrigin,
    firstPaint: performance.getEntriesByName("first-paint")[0]?.startTime ?? null, firstContentfulPaint: fcp.startTime }));
}).observe({ type: "paint", buffered: true });
</script>`;
const waiters = new Map();
const notFound = new Set();
const expect = (key) => new Promise((resolve) => waiters.set(key, resolve));
const roots = {};
const server = createServer((req, res) => {
  const url = new URL(req.url, "http://localhost");
  if (req.method === "POST" && (url.pathname === "/beacon" || url.pathname === "/report")) {
    let body = "";
    req.on("data", (d) => { body += d; });
    req.on("end", () => {
      const at = performance.now();
      res.writeHead(200).end();
      try {
        const data = JSON.parse(body);
        // JetStream posts its results to /report; only one runs at a time.
        const key = url.pathname === "/report" ? "report" : `beacon:${data.token}`;
        waiters.get(key)?.({ data, at });
        waiters.delete(key);
      } catch { /* malformed body: the waiter times out */ }
    });
    return;
  }
  if (url.pathname === "/startup.html") {
    res.writeHead(200, { "content-type": "text/html" }).end(STARTUP_PAGE);
    return;
  }
  const [, prefix, ...rest] = url.pathname.split("/");
  const root = roots[prefix];
  if (!root) { res.writeHead(404).end(); return; }
  let rel;
  try { rel = decodeURIComponent(rest.join("/")) || "index.html"; } catch { res.writeHead(400).end(); return; }
  let file = normalize(join(root, rel));
  if (!file.startsWith(root + sep)) { res.writeHead(403).end(); return; }
  try {
    if (statSync(file).isDirectory()) file = join(file, "index.html");
    const body = readFileSync(file);
    res.writeHead(200, { "content-type": MIME[extname(file).toLowerCase()] ?? "application/octet-stream" }).end(body);
  } catch {
    // Recorded with the run: a missing file can make a benchmark hang or skip work.
    notFound.add(url.pathname);
    res.writeHead(404).end();
  }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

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
  async send(method, params = {}, timeout = 10000) {
    await this.open; const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      setTimeout(() => reject(new Error(`${method} timed out`)), timeout);
    });
  }
  async eval(expression) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  }
  close() { this.ws.close(); }
}
async function waitFor(what, fn, timeoutMs, intervalMs = 250) {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) { try { const v = await fn(); if (v) return v; } catch {} await sleep(intervalMs); }
  throw new Error(`timed out waiting for ${what}`);
}
const withTimeout = (promise, ms, what) =>
  Promise.race([promise, sleep(ms).then(() => { throw new Error(`timed out waiting for ${what}`); })]);
// Waits for `promise` unless the browser exits first.
const whileRunning = (b, promise) =>
  Promise.race([promise, b.exited.then(({ code, signal }) => {
    throw new Error(`the browser exited during the run (code ${code}, signal ${signal})`);
  })]);

// ------------------------------------------------------------------ display
// Processes to kill if the harness exits early: Weston and the running browser.
const owned = new Set();
process.on("exit", () => {
  const table = processTable();
  for (const p of owned) if (table.get(p.pid)?.start === p.start) { try { process.kill(p.pid, "SIGKILL"); } catch {} }
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(130));

async function startCompositor() {
  const socket = `browser-bench-${process.pid}`;
  const runtimeDir = process.env.XDG_RUNTIME_DIR;
  if (!runtimeDir) fail("XDG_RUNTIME_DIR is not set; Weston needs it for its socket");
  let log = "";
  const weston = spawn("weston", ["--backend=headless", "--renderer=gl", "--width=1920", "--height=1080",
    `--refresh-rate=${REFRESH_MHZ}`, `--socket=${socket}`, "--idle-time=0", "--no-config"],
    { stdio: ["ignore", "pipe", "pipe"] });
  weston.on("error", (e) => fail(`cannot start weston: ${e.message} (install it or use --display desktop)`));
  weston.stdout.on("data", (d) => { log += d; });
  weston.stderr.on("data", (d) => { log += d; });
  try {
    await waitFor("the Weston socket", () => existsSync(join(runtimeDir, socket)) && /GL renderer:/.test(log), 15000);
  } catch {
    fail(`weston did not start with the GL renderer:\n${log.split("\n").slice(-10).join("\n")}`);
  }
  owned.add(processTable().get(weston.pid));
  // Every browser, and memory.mjs, inherits the private display.
  process.env.WAYLAND_DISPLAY = socket;
  delete process.env.DISPLAY;
  return {
    mode: "headless",
    compositor: (() => { try { return execFileSync("weston", ["--version"]).toString().trim(); } catch { return null; } })(),
    glRenderer: /GL renderer: (.*)/.exec(log)[1].trim(),
    refreshMilliHz: REFRESH_MHZ,
    eglVendorLibraryFilenames: process.env.__EGL_VENDOR_LIBRARY_FILENAMES ?? null,
  };
}

// ------------------------------------------------------------------ launch and teardown
async function launch(target, url) {
  const t = TARGETS[target];
  const profile = mkdtempSync(join(tmpdir(), "browser-bench-"));
  // Settings of their own, so our first-run flow does not cover the window (it hides
  // the pages); `{}` keeps every default and is read by older builds too.
  if (t.kind === "ours") writeFileSync(join(profile, "settings.json"), "{}");
  const args = [...(t.kind === "chromium" ? CHROMIUM_ARGS : []), `--user-data-dir=${profile}`,
                DEVTOOLS_PORT_SWITCH, ...t.switches, ...extra, url];
  const env = t.kind === "ours" ? { ...process.env, LD_LIBRARY_PATH: dirname(resolve(t.binary)) } : process.env;
  const spawnEpoch = Date.now();
  const spawnAt = performance.now();
  const child = spawn(resolve(t.binary), args, { env, stdio: ["ignore", "ignore", "pipe"] });
  let stderr = "";
  child.stderr.on("data", (d) => { stderr = (stderr + d).slice(-65536); });
  const exited = new Promise((r) => child.on("exit", (code, signal) => r({ code, signal })));
  // Looked up on first use, so that polling for it does not load the browser while a
  // measurement of its startup runs.
  let endpoint;
  const devtools = async (path) => {
    endpoint ??= ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null })
      .catch((e) => { endpoint = undefined; throw e; });
    const { port } = await endpoint;
    return (await fetch(`http://127.0.0.1:${port}${path}`)).json();
  };
  const self = processTable().get(child.pid);
  if (self) owned.add(self);
  return { child, self, profile, spawnEpoch, spawnAt, exited, devtools, stderr: () => stderr };
}

// The tab showing `prefix`, matched on our server's origin so another program's
// browser on a colliding port is never mistaken for ours.
const findTab = async (b, prefix) =>
  (await b.devtools("/json/list")).find((t) => t.type === "page" && t.url.startsWith(`${origin}/${prefix}`));

async function browserInfo(b) {
  const procs = descendants(b.child.pid);
  const info = { display: displayBackend(procs), cpuQuotas: [...new Set(procs.map((p) => cpuQuota(p.pid) ?? "none"))] };
  try {
    const version = await b.devtools("/json/version");
    info.version = version.Browser;
    info.userAgent = version["User-Agent"];
    const s = new Session(version.webSocketDebuggerUrl);
    try {
      const sys = await s.send("SystemInfo.getInfo");
      const aux = sys.gpu.auxAttributes ?? {};
      info.gpu = { renderer: aux.glRenderer ?? null, glImplementation: aux.glImplementationParts ?? null,
                   skiaBackend: aux.skiaBackendType ?? null, featureStatus: sys.gpu.featureStatus };
    } catch (e) { info.gpu = { error: e.message }; }
    s.close();
  } catch (e) { info.error = e.message; }
  return info;
}

async function close(b) {
  const procs = descendants(b.child.pid);
  let exitedCleanly = false;
  try {
    const s = new Session((await b.devtools("/json/version")).webSocketDebuggerUrl);
    await s.send("Browser.close", {}, 5000).catch(() => {});
    s.close();
  } catch {}
  const waitExit = (ms) => withTimeout(b.exited, ms, "exit").then(() => true, () => false);
  if (await waitExit(10000)) exitedCleanly = true;
  else { b.child.kill("SIGTERM"); if (!(await waitExit(5000))) b.child.kill("SIGKILL"); }
  await sleep(500);
  // Only processes this harness started: same PID and same start time as before.
  const now = processTable();
  for (const p of procs) if (now.get(p.pid)?.start === p.start) { try { process.kill(p.pid, "SIGKILL"); } catch {} }
  owned.delete(b.self);
  rmSync(b.profile, { recursive: true, force: true });
  return exitedCleanly;
}
const errorLines = (stderr) =>
  stderr.split("\n").filter((l) => /^error:|^warning:|:ERROR:|:FATAL:/.test(l) && !/portal\.Secret/.test(l)).slice(0, 10);

// CPU ticks per browser process; ticksBetween sums the growth between two snapshots
// (processes started in between count in full, processes that exited are ignored).
function treeTicks(b) {
  return new Map(descendants(b.child.pid).map((p) => [`${p.pid}:${p.start}`, p.ticks]));
}
function ticksBetween(earlier, later) {
  let used = 0;
  for (const [key, ticks] of later) used += ticks - (earlier.get(key) ?? 0);
  return used;
}
// Startup work (profile creation, filter lists, component updates) competes with a
// benchmark that starts too early. Waits at least `settleSec`, then until the browser
// uses under 10 % of a core over 2 s, for at most 60 s more.
async function quiesce(b) {
  const start = performance.now();
  await sleep(settleSec * 1000);
  while (performance.now() - start < (settleSec + 60) * 1000) {
    const before = treeTicks(b);
    await sleep(2000);
    if (ticksBetween(before, treeTicks(b)) / CLK_TCK / 2 < 0.1) return { seconds: (performance.now() - start) / 1000, quiet: true };
  }
  return { seconds: (performance.now() - start) / 1000, quiet: false };
}

// ------------------------------------------------------------------ suites
const RUNNERS = {
  async speedometer(target) {
    const params = new URLSearchParams({ iterationCount: String(iterations) });
    if (opts.suites) params.set("suites", opts.suites);
    const b = await launch(target, `${origin}/speedometer/index.html?${params}`);
    try {
      const tab = await waitFor("Speedometer tab", () => findTab(b, "speedometer/"), 60000);
      const settle = await quiesce(b);
      const s = new Session(tab.webSocketDebuggerUrl);
      await waitFor("Speedometer runner", () => s.eval("document.readyState === 'complete' && typeof benchmarkClient === 'object'"), 30000);
      const viewport = await s.eval(`({ width: innerWidth, height: innerHeight, devicePixelRatio,
        visibility: document.visibilityState,
        tooSmall: getComputedStyle(document.getElementById("screen-size-warning")).display !== "none" })`);
      // Below Speedometer's minimum the centered 800x600 frame is partly outside the viewport.
      if (viewport.tooSmall) throw new Error(`viewport ${viewport.width}x${viewport.height} is below Speedometer's minimum`);
      await s.eval("benchmarkClient.start(); true");
      s.close();
      // Poll the target list, not the page: evaluating in the page would add main-thread work.
      // A running Speedometer keeps a core busy; far less means it stalled, for example on a
      // window that is not presented (covered, minimised, another workspace gets no
      // animation frames) or on a missing resource.
      const started = performance.now();
      const cpu = [];
      const outcome = await waitFor("Speedometer results", async () => {
        if (b.child.exitCode !== null || b.child.signalCode !== null) return "exited";
        cpu.push({ at: performance.now(), ticks: treeTicks(b) });
        const last = cpu.at(-1);
        const first = cpu.find((c) => last.at - c.at <= 90000);
        if (last.at - cpu[0].at >= 90000 && ticksBetween(first.ticks, last.ticks) / CLK_TCK < 0.25 * 90) return "stalled";
        return (await findTab(b, "speedometer/"))?.title === "Speedometer 3 Results Summary" && "done";
      }, timeoutSec * 1000, 5000);
      if (outcome === "exited") throw new Error("the browser exited during the run");
      if (outcome === "stalled") throw new Error("the benchmark stalled (under 25 % of a core for 90 s): is the window presented, or is a resource missing?");
      const durationSec = (performance.now() - started) / 1000;
      const r = new Session(tab.webSocketDebuggerUrl);
      const metrics = JSON.parse(await r.eval("JSON.stringify(benchmarkClient.metrics)"));
      const visibilityAtEnd = await r.eval("document.visibilityState");
      r.close();
      const pick = (m) => ({ mean: m.mean, unit: m.unit, values: m.values });
      const subtests = Object.fromEntries(Object.entries(metrics)
        .filter(([n]) => !n.startsWith("Iteration-") && n !== "Score" && n !== "Geomean").map(([n, m]) => [n, m.mean]));
      const suiteTotals = Object.fromEntries(Object.entries(subtests).filter(([n]) => !n.includes("/")));
      return { browser: await browserInfo(b), settle, viewport, visibilityAtEnd, durationSec,
               metrics: { score: metrics.Score.mean, ...Object.fromEntries(Object.entries(suiteTotals).map(([n, v]) => [`${n} (ms)`, v])) },
               score: pick(metrics.Score), geomean: pick(metrics.Geomean), subtests, stderrErrors: errorLines(b.stderr()),
               closedCleanly: await close(b) };
    } catch (e) {
      e.closedCleanly = await close(b);
      throw e;
    }
  },

  async jetstream(target) {
    const report = expect("report");
    // JetStream starts itself 4 s after loading, so it is opened only once the browser is
    // quiet; its ?report=true mode posts the results to /report.
    const b = await launch(target, `${origin}/startup.html`);
    try {
      const blank = await waitFor("start page", () => findTab(b, "startup.html"), 60000);
      const settle = await quiesce(b);
      const s0 = new Session(blank.webSocketDebuggerUrl);
      await s0.eval(`location.href = ${JSON.stringify(`${origin}/jetstream/index.html?report=true`)}; true`);
      s0.close();
      const started = performance.now();
      const { data } = await withTimeout(whileRunning(b, report), timeoutSec * 1000, "JetStream report");
      const durationSec = (performance.now() - started) / 1000;
      const tests = data["JetStream2.0"].tests;
      const scores = Object.fromEntries(Object.entries(tests).map(([n, t]) => [n, t.metrics.Score.current[0]]));
      const values = Object.values(scores);
      // The overall score is the geometric mean of the benchmark scores, as JetStream shows it.
      const score = Math.exp(values.reduce((s, v) => s + Math.log(v), 0) / values.length);
      const tab = await findTab(b, "jetstream/");
      const s = new Session(tab.webSocketDebuggerUrl);
      const page = await s.eval(`({ shown: document.querySelector("#result-summary .score")?.textContent ?? null,
        width: innerWidth, height: innerHeight, devicePixelRatio, visibility: document.visibilityState })`);
      s.close();
      return { browser: await browserInfo(b), settle, page, durationSec, metrics: { score }, benchmarks: scores,
               stderrErrors: errorLines(b.stderr()), closedCleanly: await close(b) };
    } catch (e) {
      e.closedCleanly = await close(b);
      throw e;
    }
  },

  async startup(target) {
    const token = Math.random().toString(36).slice(2);
    const beacon = expect(`beacon:${token}`);
    const b = await launch(target, `${origin}/startup.html?t=${token}`);
    try {
      const { data, at } = await withTimeout(whileRunning(b, beacon), 60000, "first paint");
      const paint = {
        // Wall clock: performance.timeOrigin and Date.now() share the system clock.
        launchToFirstContentfulPaintMs: data.timeOrigin + data.firstContentfulPaint - b.spawnEpoch,
        launchToFirstPaintMs: data.firstPaint === null ? null : data.timeOrigin + data.firstPaint - b.spawnEpoch,
        // Same clock as the launch: when the page's report reached the harness.
        launchToReportMs: at - b.spawnAt,
        navigationToFirstContentfulPaintMs: data.firstContentfulPaint,
      };
      await sleep(settleSec * 1000);
      const before = new Map(descendants(b.child.pid).map((p) => [p.pid, p]));
      await sleep(idleSec * 1000);
      const after = descendants(b.child.pid);
      const ticks = after.reduce((s, p) => {
        const prev = before.get(p.pid);
        return s + (prev && prev.start === p.start ? p.ticks - prev.ticks : 0);
      }, 0);
      const mem = after.map((p) => memoryOf(p.pid)).filter(Boolean);
      const sum = (f) => mem.reduce((s, m) => s + m[f], 0);
      const ratio = zramRatio();
      const idle = {
        idleCpuPercent: (ticks / CLK_TCK) / idleSec * 100,
        governedMiB: (sum("pssAnon") + sum("pssShmem")) / 1048576,
        pssMiB: sum("pss") / 1048576,
        swapPssMiB: sum("swapPss") / 1048576,
        zramRatio: ratio,
        processes: after.length,
      };
      // Same formula as memory.mjs and the governor: swapped memory at its compressed size.
      idle.honestMiB = idle.governedMiB + (ratio ? idle.swapPssMiB / ratio : idle.swapPssMiB);
      return { browser: await browserInfo(b), paint, idle,
               metrics: { "launch to first contentful paint (ms)": paint.launchToFirstContentfulPaintMs,
                          "launch to report (ms)": paint.launchToReportMs, "idle CPU (% of one core)": idle.idleCpuPercent,
                          "honest total (MiB)": idle.honestMiB, processes: idle.processes },
               stderrErrors: errorLines(b.stderr()), closedCleanly: await close(b) };
    } catch (e) {
      e.closedCleanly = await close(b);
      throw e;
    }
  },

  // tools/bench/memory.mjs writes results/<label>-<date>/run.json; that directory is moved
  // into this run's directory and its headline figures are summarized.
  async memory(target, label) {
    const tmpLabel = `.bench-${process.pid}-${label}`;
    const args = ["tools/bench/memory.mjs", "--binary", TARGETS[target].binary, "--label", tmpLabel];
    if (opts.tabset) args.push("--tabset", opts.tabset);
    if (extra.length) args.push("--", ...extra);
    execFileSync(process.execPath, args, { stdio: ["ignore", "inherit", "inherit"] });
    const produced = join("results", `${tmpLabel}-${new Date().toISOString().slice(0, 10)}`);
    const dest = join(outDir, "memory", label);
    mkdirSync(dirname(dest), { recursive: true });
    renameSync(produced, dest);
    const run = JSON.parse(readFileSync(join(dest, "run.json"), "utf8"));
    if (run.error) throw new Error(`memory.mjs: ${run.error}`);
    const mib = (v) => v / 1048576;
    return { runJson: relative(".", join(dest, "run.json")),
             metrics: { "honest total (MiB)": mib(run.honestTotal), "governed (MiB)": mib(run.governedTotal),
                        "PSS total (MiB)": mib(run.pssTotal), "idle CPU (% of one core)": run.idleCpuPercent,
                        processes: run.processCount } };
  },
};

// ------------------------------------------------------------------ statistics
function quantile(sorted, q) {
  const pos = (sorted.length - 1) * q;
  const lo = Math.floor(pos), hi = Math.ceil(pos);
  return sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo);
}
function summarize(values) {
  const s = [...values].sort((a, b) => a - b);
  const n = s.length;
  const mean = s.reduce((a, v) => a + v, 0) / n;
  const median = quantile(s, 0.5);
  const stdev = n > 1 ? Math.sqrt(s.reduce((a, v) => a + (v - mean) ** 2, 0) / (n - 1)) : null;
  const relativeRange = median ? (s[n - 1] - s[0]) / Math.abs(median) : null;
  return { n, median, q1: quantile(s, 0.25), q3: quantile(s, 0.75), min: s[0], max: s[n - 1], mean, stdev,
           relativeRange, highVariance: relativeRange !== null && relativeRange > HIGH_VARIANCE };
}

// ------------------------------------------------------------------ run
const result = {
  name, date: new Date().toISOString(),
  command: `node tools/bench/run.mjs ${argv.join(" ")}`,
  settings: { suites, targets: targetNames, runs, warmup, iterations, speedometerSuites: opts.suites ?? null, settleSec,
              idleSec, cooldownSec, timeoutSec, extraSwitches: extra, chromiumArgs: CHROMIUM_ARGS,
              tabset: suites.includes("memory") ? opts.tabset ?? "tools/bench/tabsets/mixed-20.txt" : null,
              highVarianceThreshold: HIGH_VARIANCE },
  targets: Object.fromEntries(targetNames.map((t) => [t, { ...TARGETS[t],
    buildProfile: TARGETS[t].kind === "ours" ? basename(dirname(TARGETS[t].binary)) : null }])),
  sources: {},
  environment: staticEnvironment(),
  display: displayMode === "headless" ? await startCompositor()
    : { mode: "desktop", sessionType: process.env.XDG_SESSION_TYPE ?? null, desktop: process.env.XDG_CURRENT_DESKTOP ?? null },
  complete: false,
  runs: [],
};
// Written after every run so an interrupted series keeps its data (`complete` stays
// false and no README is written until the end).
function save(readme) {
  const json = JSON.stringify(result, null, 2);
  if (json.includes(homedir()) || readme?.includes(homedir())) {
    const fallback = mkdtempSync(join(tmpdir(), "browser-bench-result-"));
    writeFileSync(join(fallback, "run.json"), json);
    fail(`the results contain the home directory path; not written to ${outDir}, raw results in ${fallback}/run.json`);
  }
  mkdirSync(outDir, { recursive: true });
  writeFileSync(join(outDir, "run.json"), json);
  if (readme) writeFileSync(join(outDir, "README.md"), readme + "\n");
}
try {
  result.targets.chromium && (result.targets.chromium.versionOutput = execFileSync(chromiumBinary, ["--version"]).toString().trim());
  result.targets["chromium-tuned"] && (result.targets["chromium-tuned"].versionOutput = execFileSync(chromiumBinary, ["--version"]).toString().trim());
} catch (e) { fail(`cannot run ${chromiumBinary} --version: ${e.message}`); }
if (result.environment.dirty) console.log("warning: crates/ or Cargo files have uncommitted changes; the commit hash does not describe the build");

for (const suite of suites) {
  if (SOURCES[suite]) {
    const src = await source(suite);
    roots[suite] = resolve(src.dir);
    result.sources[suite] = { version: src.version, repo: src.repo, ref: src.ref, commit: src.commit, archiveSha256: src.archiveSha256 };
  }
  const plan = [];
  for (let w = 0; w < warmup; w++) for (const t of targetNames) plan.push({ target: t, round: -1 - w, warmup: true });
  for (let r = 0; r < runs; r++) {
    for (let i = 0; i < targetNames.length; i++) plan.push({ target: targetNames[(i + r) % targetNames.length], round: r, warmup: false });
  }
  for (const [index, step] of plan.entries()) {
    if (index > 0) await sleep(cooldownSec * 1000);
    const label = `${step.target}-${step.warmup ? `warmup${-step.round}` : step.round + 1}`;
    process.stdout.write(`${suite} ${label} (${index + 1}/${plan.length}) ... `);
    const before = await conditions();
    const entry = { suite, ...step, startedAt: new Date().toISOString(), conditions: before };
    notFound.clear();
    try {
      Object.assign(entry, await RUNNERS[suite](step.target, label));
    } catch (e) {
      entry.error = e.message;
      if (e.closedCleanly !== undefined) entry.closedCleanly = e.closedCleanly;
    }
    if (notFound.size) entry.notFound = [...notFound].slice(0, 50);
    entry.loadAverageAfter = readText("/proc/loadavg").split(" ").slice(0, 3).map(Number);
    result.runs.push(entry);
    save();
    const headline = entry.metrics ? Object.entries(entry.metrics)[0] : null;
    console.log(entry.error ? `ERROR: ${entry.error}` : `${headline[0]} ${headline[1].toFixed(2)}`);
    for (const w of before.warnings) console.log(`  warning: ${w}`);
  }
}

// ------------------------------------------------------------------ summary
result.summary = {};
for (const suite of suites) {
  result.summary[suite] = {};
  for (const t of targetNames) {
    const ok = result.runs.filter((r) => r.suite === suite && r.target === t && !r.warmup && r.metrics);
    const failed = result.runs.filter((r) => r.suite === suite && r.target === t && !r.warmup && r.error).length;
    const metrics = {};
    for (const key of ok.length ? Object.keys(ok[0].metrics) : []) {
      metrics[key] = summarize(ok.map((r) => r.metrics[key]).filter((v) => typeof v === "number"));
    }
    const warned = result.runs.filter((r) => r.suite === suite && r.target === t && !r.warmup && r.conditions.warnings.length).length;
    const viewports = [...new Set(ok.map((r) => r.viewport ?? r.page).filter(Boolean)
      .map((v) => `${v.width}x${v.height}@${v.devicePixelRatio}`))];
    result.summary[suite][t] = { runs: ok.length, failed, runsWithWarnings: warned, viewports,
                                 version: ok[0]?.browser?.version ?? null, display: ok[0]?.browser?.display ?? null,
                                 gpuRenderer: ok[0]?.browser?.gpu?.renderer ?? null,
                                 cpuQuotas: [...new Set(ok.flatMap((r) => r.browser?.cpuQuotas ?? []))].join(" / ") || null,
                                 metrics };
  }
}

const fmt = (v) => (v === null || v === undefined ? "-" : Math.abs(v) >= 100 ? v.toFixed(0) : v.toFixed(2));
const lines = [];
for (const suite of suites) {
  lines.push(`### ${suite}`, "", "| Target | Metric | Median | IQR | Min - max | Runs | Notes |", "|---|---|---|---|---|---|---|");
  for (const t of targetNames) {
    const s = result.summary[suite][t];
    const shown = Object.entries(s.metrics).filter(([k]) => suite !== "speedometer" || k === "score");
    for (const [k, m] of shown) {
      const notes = [m.highVariance && "high variance", s.failed && `${s.failed} failed`,
                     s.runsWithWarnings && `${s.runsWithWarnings} with warnings`].filter(Boolean).join(", ");
      lines.push(`| ${t} | ${k} | ${fmt(m.median)} | ${fmt(m.q1)} - ${fmt(m.q3)} | ${fmt(m.min)} - ${fmt(m.max)} | ${m.n} | ${notes} |`);
    }
    if (!shown.length) lines.push(`| ${t} | - | - | - | - | 0 | ${s.failed} failed |`);
  }
  lines.push("");
  if (suite === "speedometer") {
    // Per-suite breakdown: median of each run's mean time, lower is better.
    const keys = [...new Set(targetNames.flatMap((t) => Object.keys(result.summary[suite][t].metrics)))].filter((k) => k !== "score");
    if (keys.length) {
      lines.push(`| Suite (median ms) | ${targetNames.join(" | ")} |`, `|---|${targetNames.map(() => "---|").join("")}`);
      for (const k of keys) {
        lines.push(`| ${k.replace(" (ms)", "")} | ${targetNames.map((t) => fmt(result.summary[suite][t].metrics[k]?.median)).join(" | ")} |`);
      }
      lines.push("");
    }
  }
}
// Run conditions grouped by kind, with how many runs had them and one example value.
const byKind = new Map();
for (const w of result.runs.flatMap((r) => r.conditions.warnings)) {
  const [kind, detail] = w.split(": ");
  byKind.set(kind, [...(byKind.get(kind) ?? []), detail]);
}
const allWarnings = [...byKind].map(([kind, details]) =>
  `${kind} in ${details.length} of ${result.runs.length} runs` + (details[0] ? ` (e.g. ${details[0]})` : ""));
// A few pixels of window decoration do not matter; a different scale or size does.
const viewports = result.runs.map((r) => r.viewport ?? r.page).filter(Boolean);
const spread = (f) => Math.max(...viewports.map(f)) / Math.min(...viewports.map(f));
if (viewports.length && (spread((v) => v.devicePixelRatio) > 1 || spread((v) => v.width) > 1.02 || spread((v) => v.height) > 1.02)) {
  allWarnings.push("targets ran with different viewports or device pixel ratios");
}
for (const field of ["display", "gpuRenderer", "cpuQuotas"]) {
  const seen = new Set(suites.flatMap((s) => targetNames.map((t) => result.summary[s][t][field])).filter(Boolean));
  if (seen.size > 1) allWarnings.push(`targets differ in ${field}: ${[...seen].join(" / ")}`);
}
// The browsers should render on the compositor's GPU; compare the vendor names.
if (result.display.glRenderer) {
  const vendor = result.display.glRenderer.split(" ")[0];
  for (const t of targetNames) {
    const renderer = Object.values(result.summary).map((x) => x[t].gpuRenderer).find(Boolean);
    if (renderer && !renderer.includes(vendor)) allWarnings.push(`${t} renders on ${renderer}, Weston on ${result.display.glRenderer}`);
  }
}
result.warnings = allWarnings;

const env = result.environment;
const seen = (f) => [...new Set(result.runs.map((r) => String(f(r.conditions))))].join(" / ") || "-";
const readme = [
  `# ${name} (${day})`,
  "",
  "Generated by `tools/bench/run.mjs`; protocol in `results/README.md`.",
  "",
  `Command: \`${result.command}\``,
  "",
  `- Machine: ${env.cpu} (${env.logicalCpus} logical CPUs), ${(env.memTotal / 2 ** 30).toFixed(0)} GiB RAM, ` +
    `GPU ${env.gpus.map((g) => `${g.vendor}:${g.device} (${g.driver})`).join(", ")}`,
  `- System: ${env.distro}, kernel ${env.kernel}, ${env.sessionType ?? "unknown"} session, swap ${env.swaps.map((l) => { const f = l.split(/\s+/); return `${f[0]} ${(f[2] / 2 ** 20).toFixed(1)} GiB`; }).join("; ") || "none"}, ` +
    `zram ${env.zramAlgorithm ?? "n/a"}, zswap ${env.zswapEnabled ?? "n/a"}, MGLRU ${env.mglru ?? "n/a"}`,
  result.display.mode === "headless"
    ? `- Display: private ${result.display.compositor} (headless, GL renderer ${result.display.glRenderer}, ` +
      `${result.display.refreshMilliHz / 1000} Hz)` +
      (result.display.eglVendorLibraryFilenames ? `, __EGL_VENDOR_LIBRARY_FILENAMES=${result.display.eglVendorLibraryFilenames}` : "")
    : `- Display: the desktop session (${result.display.desktop ?? "unknown"}, ${result.display.sessionType ?? "unknown"})`,
  `- Commit ${env.commit}${env.dirty ? " (uncommitted changes to the build sources)" : ""}; Node ${env.node}`,
  ...targetNames.map((t) => {
    const s = Object.values(result.summary).map((x) => x[t]).find((x) => x.version) ?? {};
    return `- \`${t}\`: \`${result.targets[t].binary}\`, ${s.version ?? "version unknown"}, display ${s.display ?? "unknown"}, CPU quota ${s.cpuQuotas ?? "unknown"}, GPU ${s.gpuRenderer ?? "unknown"}` +
      (result.targets[t].switches.length ? `, switches \`${result.targets[t].switches.join(" ")}\`` : "");
  }),
  ...Object.entries(result.sources).map(([k, s]) => `- ${k}: ${s.repo} ${s.ref} at ${s.commit}`),
  `- ${runs} interleaved runs per target, ${warmup} warm-up run(s) per target excluded` +
    (suites.includes("speedometer") ? `, ${iterations} Speedometer iterations per run` : "") +
    (extra.length ? `, extra switches \`${extra.join(" ")}\`` : ""),
  `- Chromium base switches \`${CHROMIUM_ARGS.join(" ")}\`` + (result.settings.tabset ? `; memory tab set \`${result.settings.tabset}\`` : ""),
  `- Power and CPU (values seen across runs): AC ${seen((c) => c.acOnline)}, battery ${seen((c) => c.batteryStatus)}, ` +
    `governor ${seen((c) => c.governors.join("/"))}, energy preference ${seen((c) => c.energyPerformancePreference)}, ` +
    `platform profile ${seen((c) => c.platformProfile)}, CPUs ${env.cpusAllowed ?? "?"} (${env.logicalCpus} of ${env.cpusOnline})`,
  `- Conditions: ${allWarnings.length ? allWarnings.join("; ") : "no warnings"}`,
  "",
  "Median and quartiles use linear interpolation between samples; \"high variance\" means " +
    `(max - min) / median > ${HIGH_VARIANCE * 100} %.`,
  "",
  ...lines,
].join("\n");

result.complete = true;
save(readme);
console.log(`\n${lines.join("\n")}`);
for (const w of allWarnings) console.log(`warning: ${w}`);
console.log(`-> ${outDir}/run.json, ${outDir}/README.md`);
// Pending timeout timers would otherwise keep the process alive. Failed runs make the
// exit status non-zero so scripts notice them.
process.exit(result.runs.some((r) => !r.warmup && r.error) ? 1 : 0);
