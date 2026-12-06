// Shared pieces of the site-data sealing spike: fixture origins on loopback, a browser
// on a throwaway profile with an Xvfb display of its own, DevTools sessions, and scans
// of files and process memory for marker strings. Nothing here prints a marker value,
// a storage value or a full URL with a query.

import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readSync, closeSync, readdirSync, statSync, writeFileSync, lstatSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { Session } from "../e2e/lib/harness.mjs";
import { DEVTOOLS_PORT_SWITCH, forgetEndpoint, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";

export { Session };
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export const here = dirname(new URL(import.meta.url).pathname);
export const rand = (n = 6) => randomBytes(n).toString("hex");

export async function waitFor(what, fn, timeout = 20000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try { last = await fn(); if (last) return last; } catch (e) { last = e; }
    await sleep(150);
  }
  throw new Error(`timed out waiting for ${what} (last: ${last})`);
}

// ---------------------------------------------------------------- fixture origins
// One server, many origins: http://<label>.localhost:<port>. Chromium resolves every
// *.localhost name to loopback and treats it as a secure context, so service workers,
// Cache Storage and OPFS work over plain HTTP. The labels are random, so a search of the
// disk for them finds where a visited site's name was written.
export async function startOrigins(count) {
  const tag = `sd${rand(4)}`;
  const hosts = Array.from({ length: count }, (_, i) => `${tag}-${i + 1}.localhost`);
  // Per host: a marker inside an HTTP-cacheable script, so the HTTP cache can be found.
  const httpMarkers = Object.fromEntries(hosts.map((h) => [h, `nlhttp${rand()}`]));
  // Paths (never queries) each host was asked for: shows what reached the network.
  const seen = Object.fromEntries(hosts.map((h) => [h, []]));
  const server = createServer((req, res) => {
    const host = (req.headers.host ?? "").split(":")[0];
    const path = req.url.split("?")[0];
    seen[host]?.push(path);
    if (path === "/page.html") {
      res.writeHead(200, { "content-type": "text/html" });
      res.end(`<!doctype html><title>site ${host.split(".")[0]}</title><p>fixture</p>`);
    } else if (path === "/cached.js") {
      res.writeHead(200, { "content-type": "text/javascript", "cache-control": "public, max-age=86400" });
      res.end(`window.httpCached = "${httpMarkers[host]}";`);
    } else if (path === "/hello.txt") {
      res.writeHead(200, { "content-type": "text/plain", "access-control-allow-origin": "*" });
      res.end("hello from the network");
    } else if (path === "/sw.js") {
      res.writeHead(200, { "content-type": "text/javascript" });
      res.end(readFileSync(join(here, "sw.js")));
    } else if (path === "/frame.html") {
      res.writeHead(200, { "content-type": "text/html" });
      res.end("<!doctype html><title>frame</title><script>localStorage.setItem('nl-3p', location.hash.slice(1)); document.title='frame done'</script>");
    } else {
      res.writeHead(404, { "content-type": "text/plain" });
      res.end("not found");
    }
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  const origins = hosts.map((h) => `http://${h}:${port}`);
  return { server, hosts, origins, httpMarkers, seen, port };
}

// ---------------------------------------------------------------- browser
export async function startDisplay() {
  for (let n = 160 + (process.pid % 30); n < 230; n++) {
    if (existsSync(`/tmp/.X11-unix/X${n}`) || existsSync(`/tmp/.X${n}-lock`)) continue;
    const xvfb = spawn("Xvfb", [`:${n}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
    process.on("exit", () => xvfb.kill());
    await waitFor("Xvfb", () => existsSync(`/tmp/.X11-unix/X${n}`), 5000);
    return { xvfb, display: `:${n}` };
  }
  throw new Error("no free X display number");
}

/** A fresh throwaway profile with empty filter lists, so nothing is downloaded at start. */
export function newProfile() {
  const profile = mkdtempSync(join(tmpdir(), "browser-sitedata-"));
  mkdirSync(join(profile, "filter-lists"));
  for (const f of ["easylist.txt", "easyprivacy.txt"]) {
    writeFileSync(join(profile, "filter-lists", f), "[Adblock Plus 2.0]\n! Title: empty spike list\n");
  }
  return profile;
}

/**
 * Launches `binary` on `profile` with a DevTools port, optionally under
 * `strace -f` (file system calls only), and connects to the UI page.
 */
export async function launch({ binary, profile, display, url = null, strace = null, extraArgs = [] }) {
  forgetEndpoint(profile);
  const args = [`--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, "--ozone-platform=x11", ...extraArgs, ...(url ? [url] : [])];
  const env = { ...process.env, LD_LIBRARY_PATH: dirname(resolve(binary)), DISPLAY: display };
  delete env.WAYLAND_DISPLAY;
  const [cmd, argv] = strace
    ? ["strace", ["-f", "-qq", "-o", strace, "-e", "trace=open,openat,openat2,creat,rename,renameat,renameat2,link,linkat,mkdir,mkdirat,truncate,memfd_create", "-e", "signal=none", resolve(binary), ...args]]
    : [resolve(binary), args];
  const child = spawn(cmd, argv, { env, stdio: ["ignore", "ignore", "pipe"] });
  // A failed run must not leave its browser behind.
  process.on("exit", () => { if (child.exitCode === null) child.kill("SIGKILL"); });
  let stderr = "";
  child.stderr.on("data", (d) => { stderr += d; });
  const exited = new Promise((r) => child.on("exit", (code, signal) => r({ code, signal })));
  const { port } = await ownEndpoint(profile, { timeout: 40000, running: () => child.exitCode === null && child.signalCode === null });
  const all = async () => (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const uiTarget = await waitFor("UI target", async () => (await all()).find((t) => t.title === "Browser UI"), 40000);
  const ui = new Session(uiTarget.webSocketDebuggerUrl);
  const command = (cmd) => ui.call((request) => new Promise((r) => cefQuery({ request, onSuccess: r, onFailure: (c, m) => r("ERR " + c + " " + m) })), JSON.stringify(cmd));
  const uiState = async () => JSON.parse(await ui.eval("JSON.stringify(state)"));
  return { child, exited, port, ui, command, uiState, all, stderr: () => stderr };
}

/** A DevTools session on the page target whose URL starts with `prefix`. */
export async function attach(b, prefix, timeout = 20000) {
  const t = await waitFor(`target ${prefix.split("/")[2]}`, async () => (await b.all()).find((x) => x.type === "page" && x.url.startsWith(prefix)), timeout);
  return new Session(t.webSocketDebuggerUrl);
}

/** Evaluates `fn(...args)` in the page's main world (by value, awaited). */
export async function callMain(session, fn, ...args) {
  const { result: g } = await session.send("Runtime.evaluate", { expression: "globalThis" });
  const r = await session.send("Runtime.callFunctionOn", { functionDeclaration: String(fn), objectId: g.objectId, arguments: args.map((value) => ({ value })), awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
}

// ---------------------------------------------------------------- scans
const needlesOf = (markers) => markers.flatMap((m) => [[m, Buffer.from(m)], [m, Buffer.from(m, "utf16le")]]);

/**
 * Files under `root` (not following links) that contain any marker, in either
 * encoding; only files changed since `since` (ms) when given. Returns
 * { files, hits: [{ path, marker label }] } with paths relative to `root`.
 */
export function scanTree(root, markers, { since = 0, maxBytes = 512 * 1024 * 1024 } = {}) {
  const needles = needlesOf(Object.values(markers));
  const label = Object.fromEntries(Object.entries(markers).map(([k, v]) => [v, k]));
  const hits = [];
  let files = 0;
  const walk = (dir) => {
    let entries;
    try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return; }
    for (const e of entries) {
      const path = join(dir, e.name);
      if (e.isDirectory()) { walk(path); continue; }
      if (!e.isFile()) continue;
      let st;
      try { st = lstatSync(path); } catch { continue; }
      if (st.mtimeMs < since || st.size > maxBytes) continue;
      let data;
      try { data = readFileSync(path); } catch { continue; }
      files++;
      for (const [m, n] of needles) if (data.includes(n)) hits.push({ path: path.slice(root.length + 1) || path, marker: label[m] });
    }
  };
  if (existsSync(root)) walk(root);
  const dedup = [...new Map(hits.map((h) => [`${h.path}|${h.marker}`, h])).values()];
  return { files, hits: dedup };
}

/** Every descendant process of `pid` (from /proc), with its command line's --type. */
export function descendants(pid) {
  const parent = new Map();
  for (const p of readdirSync("/proc").filter((d) => /^\d+$/.test(d))) {
    try {
      const stat = readFileSync(`/proc/${p}/stat`, "utf8");
      parent.set(Number(p), Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[1]));
    } catch { /* gone */ }
  }
  const out = [];
  const add = (p) => {
    for (const [c, pp] of parent) if (pp === p) { out.push(c); add(c); }
  };
  add(pid);
  return out.map((p) => {
    let cmd = "";
    try { cmd = readFileSync(`/proc/${p}/cmdline`, "utf8").split("\0").join(" "); } catch { /* gone */ }
    const type = /--type=(\S+)/.exec(cmd)?.[1] ?? (cmd.includes("strace") ? "strace" : "browser");
    const sub = /--utility-sub-type=(\S+)/.exec(cmd)?.[1];
    return { pid: p, type: sub ? `${type}:${sub.split(".").pop()}` : type };
  });
}

/**
 * Searches the readable memory of process `pid` for the markers (both encodings).
 * Needs to be the process's ancestor under Yama ptrace_scope 1, and the process must be
 * dumpable. Returns { readable, bytes, found: [marker labels], error }.
 */
export function scanMemory(pid, markers) {
  const needles = needlesOf(Object.values(markers));
  const label = Object.fromEntries(Object.entries(markers).map(([k, v]) => [v, k]));
  const found = new Set();
  let bytes = 0;
  let fd;
  try {
    fd = openSync(`/proc/${pid}/mem`, "r");
  } catch (e) {
    return { readable: false, bytes: 0, found: [], error: e.code };
  }
  try {
    const maps = readFileSync(`/proc/${pid}/maps`, "utf8").trim().split("\n");
    const chunk = Buffer.alloc(8 * 1024 * 1024);
    for (const line of maps) {
      const [range, perms, , , , path = ""] = line.split(/\s+/);
      if (!perms.startsWith("r") || path === "[vvar]" || path === "[vsyscall]" || path === "[vvar_vclock]") continue;
      // Code and read-only data of libraries cannot hold site data.
      if (path.startsWith("/") && !perms.includes("w") && !path.startsWith("/memfd") && !path.startsWith("/dev/shm")) continue;
      const [a, b] = range.split("-").map((x) => BigInt(`0x${x}`));
      // Overlap so a marker across a chunk border is found.
      for (let at = a; at < b; at += BigInt(chunk.length - 128)) {
        const len = Number(b - at < BigInt(chunk.length) ? b - at : BigInt(chunk.length));
        let n = 0;
        try { n = readSync(fd, chunk, 0, len, at); } catch { break; }
        bytes += n;
        const view = chunk.subarray(0, n);
        for (const [m, nd] of needles) if (!found.has(label[m]) && view.includes(nd)) found.add(label[m]);
      }
    }
  } finally {
    closeSync(fd);
  }
  return { readable: true, bytes, found: [...found].sort() };
}

export function sizeOf(path) {
  try { return statSync(path).size; } catch { return -1; }
}
