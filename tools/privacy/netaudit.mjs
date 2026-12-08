// Network audit: what the browser sends on its own.
//
// Launches target/debug/browser on a throwaway profile and a private Xvfb display,
// records Chromium's NetLog (--log-net-log, default capture mode: no cookies, no
// credentials, no bodies), samples the socket table of every browser process, waits
// --idle-before seconds, navigates the tab to --page, waits --idle-after seconds and
// closes the browser through DevTools. With --strace the browser runs under
// `strace -f -e trace=connect,sendto,sendmmsg` (and --allow-ptrace, so strace can read
// its memory after startup) to catch connections made outside Chromium's network
// stack, which the NetLog does not see.
//
// The raw files (netlog.json, ss.txt, strace.txt) hold the machine's addresses and the
// profile path: they stay in the output directory, which must not be committed.
// tools/privacy/summarize.mjs turns them into a run.json without them.
//
//   node tools/privacy/netaudit.mjs --out target/privacy/<name> [--idle-before 120]
//     [--page https://example.org/] [--idle-after 300] [--strace]
//     [--prefs prefs.json] [--settings settings.json] [-- <switches>]
//
// --prefs seeds the profile's Default/Preferences before the first start, to try a
// preference without code; --settings seeds the browser's own settings.json; switches
// after `--` are added to the browser's.
import { spawn, execFileSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const dash = argv.indexOf("--");
const extra = dash >= 0 ? argv.slice(dash + 1) : [];
const opts = dash >= 0 ? argv.slice(0, dash) : argv;
const opt = (name, fallback) => {
  const i = opts.indexOf(`--${name}`);
  return i >= 0 ? opts[i + 1] : fallback;
};
const out = opt("out");
if (!out) {
  console.error("error: --out <directory> is required");
  process.exit(2);
}
if (existsSync(out) && readdirSync(out).length) {
  console.error(`error: ${out} is not empty; runs are never overwritten`);
  process.exit(2);
}
const idleBefore = Number(opt("idle-before", "120"));
const idleAfter = Number(opt("idle-after", "300"));
const page = opt("page", "https://example.org/");
const prefs = opt("prefs");
const settings = opt("settings");
const useStrace = opts.includes("--strace");

mkdirSync(out, { recursive: true });
const binary = join(repo, "target/debug/browser");
const profile = mkdtempSync(join(out, "profile-"));
if (prefs) {
  mkdirSync(join(profile, "Default"), { recursive: true });
  writeFileSync(join(profile, "Default", "Preferences"), readFileSync(prefs));
}
if (settings) writeFileSync(join(profile, "settings.json"), readFileSync(settings));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const t0 = Date.now();
const events = [];
const log = (event) => {
  const entry = { t: Number(((Date.now() - t0) / 1000).toFixed(1)), ...event };
  events.push(entry);
  console.log(JSON.stringify(entry));
};

let display = 90 + (process.pid % 50);
while (existsSync(`/tmp/.X11-unix/X${display}`) || existsSync(`/tmp/.X${display}-lock`)) display++;
const xvfb = spawn("Xvfb", [`:${display}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
for (let i = 0; i < 50 && !existsSync(`/tmp/.X11-unix/X${display}`); i++) await sleep(100);
if (!existsSync(`/tmp/.X11-unix/X${display}`)) {
  console.error("error: Xvfb did not start; install it (the audit never uses the desktop)");
  process.exit(1);
}

const env = { ...process.env, LD_LIBRARY_PATH: dirname(binary), DISPLAY: `:${display}` };
delete env.WAYLAND_DISPLAY;
const args = [
  `--user-data-dir=${profile}`,
  DEVTOOLS_PORT_SWITCH,
  "--ozone-platform=x11",
  `--log-net-log=${join(out, "netlog.json")}`,
  ...extra,
];
const child = useStrace
  ? spawn("strace", ["-f", "-tt", "-s", "512", "-xx", "-e", "trace=connect,sendto,sendmmsg", "-o", join(out, "strace.txt"), binary, "--allow-ptrace", ...args], { env, stdio: ["ignore", "ignore", "pipe"] })
  : spawn(binary, args, { env, stdio: ["ignore", "ignore", "pipe"] });
let stderr = "";
child.stderr.on("data", (d) => { stderr += d; });
const exited = new Promise((r) => child.on("exit", (code, signal) => r({ code, signal })));
log({ event: "launched", epochMs: t0, strace: useStrace, switches: extra, prefs: prefs ? JSON.parse(readFileSync(prefs, "utf8")) : null });

// Every TCP and UDP socket of a process descended from the browser, twice a second.
function descendants(root) {
  const children = new Map();
  for (const d of readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue;
    try {
      const stat = readFileSync(`/proc/${d}/stat`, "utf8");
      const ppid = Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[1]);
      if (!children.has(ppid)) children.set(ppid, []);
      children.get(ppid).push(Number(d));
    } catch {}
  }
  const all = new Set([root]);
  const stack = [root];
  while (stack.length) for (const c of children.get(stack.pop()) ?? []) if (!all.has(c)) { all.add(c); stack.push(c); }
  return all;
}
let sampling = true;
const sampler = (async () => {
  while (sampling) {
    try {
      const pids = descendants(child.pid);
      const table = execFileSync("ss", ["-tunapH"], { encoding: "utf8" });
      const t = ((Date.now() - t0) / 1000).toFixed(1);
      for (const line of table.split("\n")) {
        const own = [...line.matchAll(/pid=(\d+)/g)].map((m) => Number(m[1])).filter((p) => pids.has(p));
        if (!own.length) continue;
        let kind = "browser";
        try {
          const cmd = readFileSync(`/proc/${own[0]}/cmdline`, "utf8").split("\0");
          const type = cmd.find((a) => a.startsWith("--type="));
          const sub = cmd.find((a) => a.startsWith("--utility-sub-type="));
          kind = (type ? type.slice(7) : "browser") + (sub ? `:${sub.slice(19)}` : "");
        } catch {}
        appendFileSync(join(out, "ss.txt"), `${t} ${kind} ${line}\n`);
      }
    } catch {}
    await sleep(500);
  }
})();

async function cdp(wsUrl, method, params = {}) {
  const ws = new WebSocket(wsUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  const res = await new Promise((r) => { ws.onmessage = (e) => r(JSON.parse(e.data)); ws.send(JSON.stringify({ id: 1, method, params })); });
  ws.close();
  return res;
}
// The browser's DevTools endpoint, looked up only after the idle period so that the
// harness opens no connection while the browser idles.
let endpoint = null;
async function targets() {
  for (let i = 0; i < 100; i++) {
    try { return await (await fetch(`http://127.0.0.1:${endpoint.port}/json/list`)).json(); } catch { await sleep(500); }
  }
  throw new Error("DevTools never answered");
}

let failure = null;
try {
  await sleep(idleBefore * 1000);
  endpoint = await ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null });
  // The browser's own pages (the UI, the top bar, the surface) are not tabs.
  const own = ["Browser UI", "Browser top bar", "Browser surface"];
  const tab = (await targets()).find((t) => t.type === "page" && !own.includes(t.title));
  if (!tab) throw new Error("no tab to navigate");
  log({ event: "navigate", page });
  const result = await cdp(tab.webSocketDebuggerUrl, "Page.navigate", { url: page });
  if (result.result?.errorText) throw new Error(`navigation failed: ${result.result.errorText}`);
  await sleep(idleAfter * 1000);
} catch (e) {
  failure = String(e);
  log({ event: "failed", error: failure });
}
if (endpoint) {
  const version = await (await fetch(`http://127.0.0.1:${endpoint.port}/json/version`)).json();
  log({ event: "closing", browser: version.Browser });
  await cdp(endpoint.browserUrl, "Browser.close");
} else {
  log({ event: "closing", browser: null });
  child.kill("SIGTERM");
}
const result = await Promise.race([exited, sleep(30000).then(() => null)]);
if (!result) child.kill("SIGKILL");
log({ event: "exited", result });
sampling = false;
await sampler;
xvfb.kill("SIGTERM");
writeFileSync(join(out, "stderr.txt"), stderr);
writeFileSync(join(out, "driver.json"), JSON.stringify({ idleBefore, idleAfter, page, events }, null, 1));
if (failure) {
  console.error(`error: ${failure}`);
  process.exit(1);
}
