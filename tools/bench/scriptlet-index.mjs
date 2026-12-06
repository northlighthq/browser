// Memory cost of the scriptlet index (`shield::scriptlets::index`), which every tab's
// browser carries in its `extra_info` and hands to each of its renderers.
//
// For each mode (scriptlets off, then on) and each tab count, the browser is launched on a
// fresh throwaway profile with the given filter lists stored, opens that many tabs of one
// small local page on as many sites (127.0.0.2, 127.0.0.3, ...: one renderer each, and no
// scriptlet rule names them), lets them settle, and records the PSS split of the browser
// process and of every renderer that hosts a tab (`/proc/<pid>/smaps_rollup`). With
// scriptlets on, the browser downloads uBlock Origin's pinned resources from its
// repository first; the run waits until they are stored.
//
// Usage:
//   node tools/bench/scriptlet-index.mjs --lists <dir> --label <name> \
//     [--binary target/release/browser] [--tabs 10,30] [--settle 20] [--rounds 1]
// <dir> holds easylist.txt, easyprivacy.txt, ublock-filters.txt and
// ublock-quick-fixes.txt as downloaded from the catalog's addresses. Runs on its own
// Xvfb display. Writes results/<label>-<date>/run.json.

import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";

const argv = process.argv.slice(2);
const opts = Object.fromEntries(argv.reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []));
if (!opts.lists || !opts.label) {
  console.error("usage: node tools/bench/scriptlet-index.mjs --lists <dir> --label <name> [--binary <path>] [--tabs 10,30] [--settle 20] [--rounds 1]");
  process.exit(2);
}
const LISTS = { easy_list: "easylist.txt", easy_privacy: "easyprivacy.txt", ublock_filters: "ublock-filters.txt", ublock_quick_fixes: "ublock-quick-fixes.txt" };
const listsDir = resolve(opts.lists);
for (const file of Object.values(LISTS)) {
  if (!existsSync(join(listsDir, file))) throw new Error(`${join(listsDir, file)} is missing`);
}
const binary = resolve(opts.binary ?? "target/release/browser");
const tabCounts = (opts.tabs ?? "10,30").split(",").map(Number);
const settleSec = Number(opts.settle ?? 20);
const rounds = Number(opts.rounds ?? 1);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(what, fn, timeout = 60000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try { if ((last = await fn())) return last; } catch (e) { last = e; }
    await sleep(250);
  }
  throw new Error(`timed out waiting for ${what}${last instanceof Error ? `: ${last.message}` : ""}`);
}

class Session {
  constructor(url) {
    this.ws = new WebSocket(url);
    this.id = 0;
    this.pending = new Map();
    this.ws.onmessage = (e) => {
      const msg = JSON.parse(e.data);
      const p = this.pending.get(msg.id);
      if (p) { this.pending.delete(msg.id); msg.error ? p.reject(new Error(msg.error.message)) : p.resolve(msg.result); }
    };
    this.open = new Promise((r, j) => { this.ws.onopen = r; this.ws.onerror = j; });
  }
  async eval(expression) {
    await this.open;
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
    const r = await new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
    return r.result.value;
  }
  close() { this.ws.close(); }
}

/** The PSS split of a process in bytes, from smaps_rollup. */
function rollup(pid) {
  const out = {};
  for (const line of readFileSync(`/proc/${pid}/smaps_rollup`, "utf8").split("\n")) {
    const m = /^(\w+):\s+(\d+) kB/.exec(line);
    if (m) out[m[1]] = Number(m[2]) * 1024;
  }
  return { pss: out.Pss, pssAnon: out.Pss_Anon, pssShmem: out.Pss_Shmem, pssFile: out.Pss_File, swapPss: out.SwapPss ?? 0, rss: out.Rss };
}

/** Every descendant of `root`, with its command line. */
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

// One small page; each tab gets it from a site of its own, each served on its own
// loopback address only.
const maxTabs = Math.max(...tabCounts);
const servers = [];
for (let i = 0; i < maxTabs; i++) {
  const server = createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
    res.end(`<!doctype html><title>Index bench</title><p>${"text ".repeat(200)}</p><script>window.x = 1;</script>`);
  });
  await new Promise((r) => server.listen(0, `127.0.0.${i + 2}`, r));
  servers.push(server);
}
const pageUrl = (i) => `http://127.0.0.${i + 2}:${servers[i].address().port}/`;

const display = 90 + Math.floor(Math.random() * 100);
const xvfb = spawn("Xvfb", [`:${display}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
await sleep(1500);

async function measure(mode, tabs) {
  const profile = mkdtempSync(join(tmpdir(), "browser-index-bench-"));
  mkdirSync(join(profile, "filter-lists"));
  for (const file of Object.values(LISTS)) copyFileSync(join(listsDir, file), join(profile, "filter-lists", file));
  writeFileSync(join(profile, "settings.json"), JSON.stringify({ onboarded: true, scriptlets: mode === "on", filter_lists: Object.keys(LISTS) }));
  const child = spawn(binary, [`--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, "--allow-ptrace", "--ozone-platform=x11", "about:blank"],
    { env: { ...process.env, DISPLAY: `:${display}`, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
  let stderr = "";
  child.stderr.on("data", (d) => { stderr += d; });
  let ui;
  try {
    const { port } = await ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null });
    const uiTarget = await waitFor("UI target", async () => (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.title === "Browser UI"));
    ui = new Session(uiTarget.webSocketDebuggerUrl);
    await waitFor("UI state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
    const state = () => ui.eval("JSON.stringify(state)").then(JSON.parse);
    if (mode === "on") {
      await waitFor("scriptlet code in use", async () => (await state()).settings.filters.scriptlets.version !== null, 120000);
    }
    // The engine and the index are installed a moment after the status shows the code.
    await sleep(3000);
    const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))}, onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
    for (let i = 0; i < tabs; i++) {
      await command({ cmd: "open_tab", url: pageUrl(i) });
      await sleep(400);
    }
    await waitFor("all tabs loaded", async () => (await state()).tabs.every((t) => !t.loading), 120000);
    await sleep(settleSec * 1000);
    const processes = descendants(child.pid).map((pid) => {
      try {
        // Chromium retitles its processes, which joins the arguments with spaces.
        const cmd = readFileSync(`/proc/${pid}/cmdline`, "utf8").split(/[\0 ]/);
        const type = cmd.find((a) => a.startsWith("--type="))?.slice(7) ?? (pid === child.pid ? "browser" : "other");
        return { pid, type, ...rollup(pid) };
      } catch { return null; }
    }).filter(Boolean);
    const browser = processes.find((p) => p.pid === child.pid);
    const renderers = processes.filter((p) => p.type === "renderer");
    const sum = (list, f) => list.reduce((s, p) => s + p[f], 0);
    return {
      mode, tabs, browser,
      renderers: { count: renderers.length, pss: sum(renderers, "pss"), pssAnon: sum(renderers, "pssAnon"), swapPss: sum(renderers, "swapPss") },
      processes,
    };
  } finally {
    ui?.close();
    child.kill("SIGTERM");
    await Promise.race([new Promise((r) => child.on("exit", r)), sleep(10000)]);
    if (child.exitCode === null) child.kill("SIGKILL");
    rmSync(profile, { recursive: true, force: true });
    if (stderr.includes("error:")) console.error(stderr.split("\n").filter((l) => l.includes("error:")).slice(0, 5).join("\n"));
  }
}

const runs = [];
try {
  for (let round = 1; round <= rounds; round++) {
    for (const tabs of tabCounts) {
      for (const mode of ["off", "on"]) {
        const run = { round, ...(await measure(mode, tabs)) };
        runs.push(run);
        const mb = (b) => (b / 1048576).toFixed(1);
        console.log(`round ${round}, ${mode}, ${tabs} tabs: browser PSS ${mb(run.browser.pss)} MiB (anon ${mb(run.browser.pssAnon)}), ` +
          `${run.renderers.count} renderers PSS ${mb(run.renderers.pss)} MiB (anon ${mb(run.renderers.pssAnon)})`);
      }
    }
  }
} finally {
  xvfb.kill();
  for (const server of servers) server.close();
}

let commit = "unknown";
try { commit = execFileSync("git", ["rev-parse", "HEAD"]).toString().trim(); } catch {}
const date = new Date().toISOString().slice(0, 10);
const dir = join("results", `${opts.label}-${date}`);
mkdirSync(dir, { recursive: true });
writeFileSync(join(dir, "run.json"), JSON.stringify({
  label: opts.label, date: new Date().toISOString(), binary: relative(process.cwd(), binary), commit, settleSec, rounds,
  lists: Object.fromEntries(Object.values(LISTS).map((f) => [f, readFileSync(join(listsDir, f)).length])),
  kernel: readFileSync("/proc/sys/kernel/osrelease", "utf8").trim(),
  swaps: readFileSync("/proc/swaps", "utf8").trim().split("\n").slice(1),
  runs,
}, null, 2));
console.log(`wrote ${dir}/run.json`);
