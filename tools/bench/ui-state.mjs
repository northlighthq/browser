// UI state traffic benchmark: how often the browser pushes its state to the UI page and
// how large each push is, while idle, while the pointer moves over links and while a
// file downloads.
//
// Launches the browser on a throwaway profile (on a private Xvfb display when Xvfb is
// installed, else on the current display), opens `--tabs` local pages that each have
// their own favicon, and counts the messages the UI page receives, by type, with their
// length in characters: `JSON.parse` in the UI page, which parses every message (see
// `ui/src/app/bridge.ts`), is wrapped over DevTools. Nothing in the browser is changed for
// the measurement, so any build can be compared. Also records the CPU time of all
// browser processes in each phase. Results are written to results/<label>-<date>/run.json.
//
// Usage:
//   node tools/bench/ui-state.mjs --label <name> [--binary target/debug/browser]
//     [--tabs 20] [--phase 10] [-- extra browser switches...]
// Requires Node.js >= 22.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { loadavg, tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";
import { crc32, deflateSync } from "node:zlib";

// ------------------------------------------------------------------ arguments
const argv = process.argv.slice(2);
const sep = argv.indexOf("--");
const extra = sep >= 0 ? argv.slice(sep + 1) : [];
const opts = Object.fromEntries(
  (sep >= 0 ? argv.slice(0, sep) : argv)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
const label = opts.label ?? "ui-state";
const binary = resolve(opts.binary ?? "target/debug/browser");
const tabCount = Number(opts.tabs ?? 20);
const phaseSec = Number(opts.phase ?? 10);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const CLK_TCK = Number(execFileSync("getconf", ["CLK_TCK"]).toString().trim());
/** Pointer moves per second in the hover phase: one per frame at 60 Hz. */
const MOVES_PER_SEC = 60;
/** Links on each page; the hover phase moves to the next one on every move. */
const LINKS = 240;

// ------------------------------------------------------------------ fixtures
// A 32x32 PNG (the browser's favicon size) whose pixels depend on `seed`, so every tab
// has its own icon. A third of its rows are noise, so the data URL the browser re-encodes
// is about 1.5 KB, the median of the mixed-20 sites' favicons (358 to 5162 characters).
function png(seed) {
  const size = 32;
  const raw = Buffer.alloc((size * 4 + 1) * size);
  let x = seed * 2654435761 >>> 0;
  for (let row = 0; row < size; row++) {
    raw[row * (size * 4 + 1)] = 0;
    for (let i = 1; i <= size * 4; i++) {
      x = (x * 1103515245 + 12345) >>> 0;
      raw[row * (size * 4 + 1) + i] = i % 4 === 0 ? 255 : row < 11 ? (x >>> 16) & 0xff : seed & 0xff;
    }
  }
  const chunk = (type, data) => {
    const len = Buffer.alloc(4); len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type), data]);
    const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(body));
    return Buffer.concat([len, body, crc]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0); header.writeUInt32BE(size, 4);
  header[8] = 8; header[9] = 6; header[10] = 0; header[11] = 0; header[12] = 0;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", header),
                        chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}
const page = (n) => `<!doctype html><html><head><meta charset="utf-8"><title>Page ${n}</title>
<link rel="icon" type="image/png" href="/icon/${n}.png"><style>
body{margin:0;display:grid;grid-template-columns:repeat(12,1fr)}a{display:block;height:40px;font:12px sans-serif}
</style></head><body>${Array.from({ length: LINKS }, (_, i) => `<a href="/target/${n}/${i}?q=${i}">link ${i}</a>`).join("")}</body></html>`;
// The download: `phaseSec` seconds of data in 64 KiB pieces, so the browser reports progress
// for the whole phase.
const DOWNLOAD_PIECE = 64 * 1024;
const PIECES_PER_SEC = 20;
const server = createServer((req, res) => {
  const icon = /^\/icon\/(\d+)\.png$/.exec(req.url);
  const pageNo = /^\/page\/(\d+)$/.exec(req.url);
  if (icon) {
    res.writeHead(200, { "content-type": "image/png", "cache-control": "no-store" });
    res.end(png(Number(icon[1]) + 1));
  } else if (pageNo) {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(page(Number(pageNo[1])));
  } else if (req.url === "/download") {
    const pieces = phaseSec * PIECES_PER_SEC;
    res.writeHead(200, { "content-type": "application/octet-stream", "content-length": pieces * DOWNLOAD_PIECE,
                         "content-disposition": "attachment; filename=\"bench.bin\"" });
    let sent = 0;
    const timer = setInterval(() => {
      if (sent++ >= pieces || res.destroyed) { clearInterval(timer); res.end(); return; }
      res.write(Buffer.alloc(DOWNLOAD_PIECE, sent & 0xff));
    }, 1000 / PIECES_PER_SEC);
  } else {
    res.writeHead(204); res.end();
  }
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
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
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
function cpuTicks(pids) {
  let total = 0;
  for (const pid of pids) {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      const after = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
      total += Number(after[11]) + Number(after[12]);
    } catch {}
  }
  return total;
}

// ------------------------------------------------------------------ run
const display = await privateDisplay();
const profile = mkdtempSync(join(tmpdir(), "browser-bench-"));
// Settings of their own, so the first-run flow does not cover the window (it hides
// the pages); `{}` keeps every default and is read by older builds too.
writeFileSync(join(profile, "settings.json"), "{}");
const downloads = mkdtempSync(join(tmpdir(), "browser-bench-downloads-"));
const env = { ...process.env, LD_LIBRARY_PATH: dirname(binary), XDG_DOWNLOAD_DIR: downloads, ...display?.env };
if (display) delete env.WAYLAND_DISPLAY;
const child = spawn(binary, [`--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, "--allow-ptrace",
  ...(display?.args ?? []), ...extra, `${origin}/page/0`], { env, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });

const result = { label, date: new Date().toISOString(), binary: relative(process.cwd(), binary), tabs: tabCount, phaseSec,
                 movesPerSec: MOVES_PER_SEC, display: display?.name ?? "shared", extraSwitches: extra,
                 loadAvgBefore: loadavg(), phases: {} };
let ui;
try {
  const { port } = await ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null });
  const list = async () => (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  ui = new Session((await waitFor("UI target", async () => (await list()).find((t) => t.title === "Browser UI"))).webSocketDebuggerUrl);
  await waitFor("UI state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
                                      onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  for (let n = 1; n < tabCount; n++) await command({ cmd: "open_tab", url: `${origin}/page/${n}` });
  const first = await ui.eval("state.tabs[0].id");
  await command({ cmd: "activate", id: first, focus: true });
  await waitFor("every tab loaded with its favicon", () => ui.eval(`state.tabs.length === ${tabCount}
    && state.tabs.every((t) => !t.loading) && document.querySelectorAll(".tab-icon img.favicon").length === ${tabCount}`), 120000);
  await sleep(3000);

  // Records every message the UI page receives from now on: its type, its length and,
  // for a state that carries favicons, their length.
  await ui.eval(`(() => {
    const parse = JSON.parse;
    globalThis.__messages = [];
    JSON.parse = function (text, ...rest) {
      const value = parse.call(this, text, ...rest);
      if (typeof value?.type === "string" && typeof text === "string") {
        const favicons = value.type === "state" ? value.tabs.reduce((n, t) => n + (t.favicon?.length ?? 0), 0) : 0;
        globalThis.__messages.push({ type: value.type, chars: text.length, favicons });
      }
      return value;
    };
    return true;
  })()`);
  const pids = () => descendantsOf(child.pid);
  async function phase(name, during) {
    await ui.eval("globalThis.__messages.length = 0, true");
    const before = cpuTicks(pids());
    const started = Date.now();
    await during();
    const seconds = (Date.now() - started) / 1000;
    const messages = await ui.eval("globalThis.__messages");
    const median = (values) => values.sort((a, b) => a - b)[Math.floor(values.length / 2)] ?? 0;
    const states = messages.filter((m) => m.type === "state");
    const byType = {};
    for (const m of messages) {
      const t = (byType[m.type] ??= { count: 0, chars: 0 });
      t.count++; t.chars += m.chars;
    }
    const charsTotal = messages.reduce((n, m) => n + m.chars, 0);
    result.phases[name] = {
      seconds, pushes: states.length, pushesPerSec: states.length / seconds,
      // Every message, states included.
      messages: messages.length, charsTotal, charsPerSec: charsTotal / seconds, byType,
      charsMedian: median(states.map((m) => m.chars)), charsMax: Math.max(0, ...states.map((m) => m.chars)),
      faviconCharsMedian: median(states.map((m) => m.favicons)),
      cpuSeconds: (cpuTicks(pids()) - before) / CLK_TCK,
    };
  }

  await phase("idle", () => sleep(phaseSec * 1000));

  const tab = await waitFor("first tab's target", async () => (await list()).find((t) => t.url === `${origin}/page/0`));
  const page0 = new Session(tab.webSocketDebuggerUrl);
  const links = await page0.eval(`[...document.querySelectorAll("a")].map((a) => { const r = a.getBoundingClientRect();
    return [Math.round(r.x + r.width / 2), Math.round(r.y + r.height / 2)]; }).filter(([x, y]) => y < innerHeight && x < innerWidth)`);
  await phase("hover", async () => {
    const end = Date.now() + phaseSec * 1000;
    for (let i = 0; Date.now() < end; i++) {
      const [x, y] = links[i % links.length];
      await page0.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      await sleep(1000 / MOVES_PER_SEC);
    }
    await page0.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 1 });
  });
  page0.close();

  await phase("download", async () => {
    await command({ cmd: "navigate", input: `${origin}/download` });
    await waitFor("download started", () => ui.eval("state.downloads.length > 0"), 15000);
    await waitFor("download done", () => ui.eval("state.downloads.every((d) => d.state !== 'running')"), (phaseSec + 30) * 1000);
  });
  result.finalCharsWithoutFavicons = await ui.eval("JSON.stringify({ ...state, tabs: state.tabs.map((t) => ({ ...t, favicon: null })) }).length");
  result.finalChars = await ui.eval("JSON.stringify(state).length");
  // Size of each field of the last state, largest first.
  result.finalCharsByField = await ui.eval(`Object.fromEntries(Object.entries(state)
    .map(([k, v]) => [k, JSON.stringify(v)?.length ?? 0]).sort((a, b) => b[1] - a[1]))`);
} catch (e) {
  result.error = e.message;
} finally {
  ui?.close();
  child.kill("SIGTERM");
  await sleep(2000);
  display?.xvfb.kill("SIGTERM");
  server.close();
  rmSync(profile, { recursive: true, force: true });
  rmSync(downloads, { recursive: true, force: true });
}

result.loadAvgAfter = loadavg();
result.environment = {
  kernel: readFileSync("/proc/sys/kernel/osrelease", "utf8").trim(),
  cpu: readFileSync("/proc/cpuinfo", "utf8").match(/model name\s+:\s+(.*)/)?.[1],
  commit: (() => { try { return execFileSync("git", ["rev-parse", "--short", "HEAD"]).toString().trim(); } catch { return "n/a"; } })(),
};
result.stderrErrors = stderr.split("\n").filter((l) => /^error:|:FATAL:/.test(l)).slice(0, 20);

const dir = join("results", `${label}-${new Date().toISOString().slice(0, 10)}`);
mkdirSync(dir, { recursive: true });
writeFileSync(join(dir, "run.json"), JSON.stringify(result, null, 2));
console.log(`${label}: ${tabCount} tabs, ${result.binary}, load ${result.loadAvgBefore.map((l) => l.toFixed(1)).join(" ")}`);
if (result.error) console.log(`  ERROR: ${result.error}`);
for (const [name, p] of Object.entries(result.phases)) {
  console.log(`  ${name.padEnd(9)} ${String(p.pushes).padStart(5)} states (${p.pushesPerSec.toFixed(1)}/s), median ${p.charsMedian} chars `
    + `(favicons ${p.faviconCharsMedian}); all messages ${p.messages}, ${(p.charsPerSec / 1024).toFixed(0)} KiB/s; CPU ${p.cpuSeconds.toFixed(2)} s`);
}
console.log(`  -> ${dir}/run.json`);
