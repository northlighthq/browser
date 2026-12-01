// Launches the browser on a throwaway profile with an Xvfb of its own, opens a tab in
// plain container 3 that sets a lasting cookie and local storage, and collects evidence:
// each process's sandbox state and namespaces, where the container's files are, and
// what a same-user process outside (not the browser's ancestor) can reach.
// Usage: node drive.mjs <out dir> <binary> [spike]
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, writeFileSync, readFileSync, readdirSync, readlinkSync, existsSync, mkdirSync, rmSync } from "node:fs";
import { join, dirname, resolve } from "node:path";
import { tmpdir } from "node:os";

const [outDir, binaryArg, mode] = process.argv.slice(2);
const spike = mode === "spike";
const binary = resolve(binaryArg);
const here = dirname(new URL(import.meta.url).pathname);
mkdirSync(outDir, { recursive: true });
const log = [];
const say = (...a) => { const l = a.join(" "); log.push(l); console.log(l); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const read = (p) => { try { return readFileSync(p, "utf8"); } catch (e) { return `ERR ${e.code}`; } };
const link = (p) => { try { return readlinkSync(p); } catch (e) { return `ERR ${e.code}`; } };

const server = createServer((req, res) => {
  if (req.url.startsWith("/set")) {
    res.writeHead(200, { "content-type": "text/html", "set-cookie": "spikecookie=VALUE-7f3a; Max-Age=86400" });
    res.end("<title>set</title><script>localStorage.setItem('spikels','LS-9b2c');document.title='stored'</script>");
  } else { res.writeHead(200, { "content-type": "text/html" }); res.end("<title>one</title>one"); }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

let xvfb, disp;
for (let n = 140; n < 160; n++) {
  if (existsSync(`/tmp/.X11-unix/X${n}`) || existsSync(`/tmp/.X${n}-lock`)) continue;
  xvfb = spawn("Xvfb", [`:${n}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
  for (let i = 0; i < 50 && !existsSync(`/tmp/.X11-unix/X${n}`); i++) await sleep(100);
  disp = `:${n}`; break;
}
say("display", disp, "binary", binary, "spike", spike);

const profile = mkdtempSync(join(tmpdir(), "browser-mountns-"));
writeFileSync(join(profile, "settings.json"), JSON.stringify({ containers: [{ id: 3, name: "Spike", color: "blue" }] }));
const port = 9800 + Math.floor(Math.random() * 100);
const args = [`--user-data-dir=${profile}`, `--remote-debugging-port=${port}`, "--ozone-platform=x11",
  ...(spike ? ["--spike-private-mount=3"] : []), `${origin}/one`];
const env = { ...process.env, LD_LIBRARY_PATH: dirname(binary), DISPLAY: disp };
delete env.WAYLAND_DISPLAY;

// Startup-window probe: a reader that is not the browser's ancestor.
const pidFile = join(outDir, "browser.pid");
rmSync(pidFile, { force: true });
spawnSync("setsid", ["-f", "python3", "-I", join(here, "window_probe.py"), pidFile, join(outDir, "window.txt")], { stdio: "ignore" });
const child = spawn(binary, args, { env, stdio: ["ignore", "ignore", "pipe"] });
writeFileSync(pidFile, String(child.pid));
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
const exited = new Promise((r) => child.on("exit", (code, signal) => r({ code, signal })));

async function waitFor(what, fn, timeout = 20000) {
  const end = Date.now() + timeout; let last;
  while (Date.now() < end) { try { last = await fn(); if (last) return last; } catch (e) { last = e; } await sleep(200); }
  throw new Error(`timed out waiting for ${what} (${last})`);
}
class Cdp {
  constructor(url) { this.ws = new WebSocket(url); this.id = 0; this.p = new Map();
    this.ws.onmessage = (e) => { const m = JSON.parse(e.data); const f = this.p.get(m.id); if (f) { this.p.delete(m.id); f(m); } };
    this.open = new Promise((r, j) => { this.ws.onopen = r; this.ws.onerror = j; }); }
  async send(method, params = {}) { await this.open; const id = ++this.id; this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((r) => this.p.set(id, r)); }
  async eval(expr) { const m = await this.send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
    return m.result?.result?.value; }
}
const targets = async () => (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
try {
  const uiT = await waitFor("UI", async () => (await targets()).find((t) => t.title === "Browser UI"));
  const ui = new Cdp(uiT.webSocketDebuggerUrl);
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))}, onSuccess: r, onFailure: (c, m) => r("ERR " + c + " " + m) }))`);
  say("new_container_tab:", await command({ cmd: "new_container_tab", container: 3 }));
  await sleep(1500);
  say("navigate:", await command({ cmd: "navigate", input: `${origin}/set` }));
  const page = await waitFor("stored", async () => (await targets()).find((t) => t.title === "stored"));
  say("container tab loaded:", page.url, page.title);
  const state = JSON.parse(await ui.eval("JSON.stringify(state)"));
  const tab = state.tabs.find((t) => t.url.includes("/set"));
  say("tab session:", JSON.stringify(tab?.session));
  await sleep(4000); // let cookies and LevelDB reach their files

  const all = readdirSync("/proc").filter((d) => /^\d+$/.test(d));
  const parent = (p) => Number(read(`/proc/${p}/stat`).replace(/^.*\) /, "").split(" ")[1]);
  const desc = new Set([child.pid]);
  for (let changed = true; changed;) { changed = false;
    for (const p of all) { const n = Number(p); if (!desc.has(n) && desc.has(parent(n))) { desc.add(n); changed = true; } } }
  const procs = [];
  for (const pid of desc) {
    // Chromium rewrites process titles, so arguments may be separated by spaces.
    const cmd = read(`/proc/${pid}/cmdline`).split(/[\0 ]/);
    const type = (cmd.find((a) => a.startsWith("--type=")) ?? "--type=browser").slice(7);
    const sub = (cmd.find((a) => a.startsWith("--utility-sub-type=")) ?? "").slice(19);
    const st = read(`/proc/${pid}/status`);
    const f = (k) => (st.match(new RegExp(`^${k}:\\s*(.*)$`, "m")) ?? [])[1];
    const ns = Object.fromEntries(["user", "pid", "net", "mnt"].map((n) => [n, link(`/proc/${pid}/ns/${n}`)]));
    const owner = spawnSync("stat", ["-c", "%U", `/proc/${pid}/status`]).stdout.toString().trim();
    procs.push({ pid, type: sub ? `${type}:${sub}` : type, seccomp: f("Seccomp"), nnp: f("NoNewPrivs"),
      capEff: f("CapEff"), uidmap: read(`/proc/${pid}/uid_map`).trim().replace(/\s+/g, " "), procOwner: owner, ns,
      root: link(`/proc/${pid}/root`), cgroup: read(`/proc/${pid}/cgroup`).trim() });
  }
  say("own namespaces:", JSON.stringify(Object.fromEntries(["user", "pid", "net", "mnt"].map((n) => [n, link(`/proc/self/ns/${n}`)]))));
  for (const p of procs) say("proc", JSON.stringify(p));
  writeFileSync(join(outDir, "procs.json"), JSON.stringify(procs, null, 1));

  const dir = join(profile, "container-3");
  say("outside: ls container-3:", existsSync(dir) ? JSON.stringify(readdirSync(dir)) : "missing");
  say("outside: container-3 in /proc/self/mountinfo:", read("/proc/self/mountinfo").includes(dir));
  say("outside: files on disk naming the cookie or storage key:",
    spawnSync("grep", ["-rlE", "spikecookie|spikels", profile]).stdout.toString().trim().replace(/\n/g, " ") || "(none)");
  for (const p of procs) {
    const r = spawnSync("setsid", ["-w", "python3", "-I", join(here, "readmem.py"), String(p.pid), dir]).stdout.toString().trim();
    say("reach", `${p.pid} ${p.type}: ${r.replace(/\n/g, " | ")}`);
  }
  const target = procs.find((p) => p.type === "gpu-process") ?? procs.find((p) => p.type !== "browser");
  const ns = spawnSync("setsid", ["-w", "nsenter", "-t", String(target.pid), "-U", "-m", "--preserve-credentials", "sh", "-c",
    `ls ${dir} | wc -l; grep -rlE "spikecookie|spikels" ${dir} | head -3; grep -c ' ${dir} ' /proc/self/mountinfo`]);
  say(`nsenter -U -m via ${target.type} ${target.pid}: entries, files naming the cookie/key, mounts at the dir:`,
    ns.stdout.toString().replace(/\n/g, " | "), ns.stderr.toString());
} catch (e) {
  say("FAILED:", e.message);
}
child.kill("SIGTERM");
const ex = await Promise.race([exited, sleep(10000).then(() => null)]);
if (!ex) { child.kill("SIGKILL"); await exited; }
say("exit:", JSON.stringify(ex));
await sleep(500);
say("window probe:", read(join(outDir, "window.txt")).replace(/\n/g, " | "));
writeFileSync(join(outDir, "stderr.txt"), stderr);
say("stderr lines of interest:");
for (const l of stderr.split("\n").filter((l) => /sandbox|namespace|zygote|uid_map|not a child|in-memory|memory only|did not open|instead of|spike|cache_path|seccomp|setgroups|left|error:|warning:|FATAL|ERROR/i.test(l))) say("  ", l.slice(0, 300));
writeFileSync(join(outDir, "log.txt"), log.join("\n") + "\n");
xvfb?.kill(); server.close();
rmSync(profile, { recursive: true, force: true });
