// End-to-end test for the tab governor: freezing of background tabs, compressing a frozen
// tab only once Chromium's background purge is over, discarding under a memory budget
// (also once another program moved the browser's processes out of its scope), pinned
// tabs never discarded and tabs kept active never put to sleep, freezing tabs of a site
// open in several tabs only while the site holds no lock, stopping the service worker
// of a discarded tab, and, with the patched libcef, a tab discarded in place coming back
// with its history, scroll position and form contents, and the speaker icon and freezing
// following a tab's sound.
//
// Usage: node tools/e2e/governor.mjs [path/to/browser]
// Requires Node.js >= 22, zram as the only swap, and per-renderer cgroups: a process
// manager that regroups executables by name can take a binary called "browser" out of
// its scope, so pass a copy with another name (e.g. target/debug/nldev) there. Takes
// about two minutes (the freeze delay is 30 s). On Linux with Xvfb installed the browser
// runs on a display of its own, as in smoke.mjs, so its windows never cover the desktop;
// BROWSER_E2E_DISPLAY=shared uses the desktop instead.

import { execFile, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "./lib/devtools-endpoint.mjs";

const binary = resolve(process.argv[2] ?? "target/debug/browser");
// A small budget, and discards allowed for any tab left 10 s whatever the tab count:
// by default only tabs unused for 12 hours are discarded, and only with 100 tabs open.
const DISCARD_EAGERLY = ["--memory-budget-mb=128", "--discard-after-minutes=0", "--discard-min-tabs=0"];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** A display of the browser's own (Xvfb), or null for the desktop's. */
async function isolatedDisplay() {
  if (process.platform !== "linux" || process.env.BROWSER_E2E_DISPLAY === "shared") return null;
  try {
    await run("which", ["Xvfb"]);
  } catch {
    return null;
  }
  for (let n = 90 + (process.pid % 50); n < 190; n++) {
    if (existsSync(`/tmp/.X11-unix/X${n}`) || existsSync(`/tmp/.X${n}-lock`)) continue;
    const server = spawn("Xvfb", [`:${n}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
    if (await waitFor("Xvfb", () => existsSync(`/tmp/.X11-unix/X${n}`), 5000).catch(() => false)) {
      return { name: `Xvfb :${n}`, server, env: { DISPLAY: `:${n}`, WAYLAND_DISPLAY: undefined }, args: ["--ozone-platform=x11"] };
    }
    server.kill("SIGTERM");
    return null;
  }
  return null;
}

// A page with a ticking counter, served from two ports (= two origins).
const page = (name) => `<!doctype html><title>${name}</title>
<script>window.ticks = 0; setInterval(() => window.ticks++, 100);</script><p>${name}</p>`;
// A page whose service worker answers /ping, and which keeps the worker busy (running)
// by fetching /ping every 2 s and once more while it closes.
const workerScript = `self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(clients.claim()));
self.addEventListener("fetch", (e) => { if (new URL(e.request.url).pathname === "/ping") e.respondWith(new Response("from worker")); });`;
const workerPage = (name) => `<!doctype html><title>${name}</title><p>${name}</p>
<script>navigator.serviceWorker.register("/sw.js"); setInterval(() => fetch("/ping").catch(() => {}), 2000);
addEventListener("pagehide", () => fetch("/ping", { keepalive: true }));</script>`;
async function serve(name, withWorker = false) {
  const server = createServer((req, res) => {
    if (withWorker && req.url === "/sw.js") { res.writeHead(200, { "content-type": "text/javascript" }); res.end(workerScript); return; }
    if (req.url === "/ping") { res.writeHead(200, { "content-type": "text/plain" }); res.end("from network"); return; }
    res.writeHead(200, { "content-type": "text/html" }); res.end(withWorker ? workerPage(name) : page(name));
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return { server, url: `http://127.0.0.1:${server.address().port}/` };
}

// A site whose pages are titled "<name> <path>" and run `script`, for tabs of one origin.
async function serveSite(name, script) {
  const server = createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(`<!doctype html><title>${name} ${req.url}</title><p>${name}</p><script>${script}</script>`);
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return { server, url: `http://127.0.0.1:${server.address().port}/` };
}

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
  async eval(expression, timeout = 3000) {
    const r = await Promise.race([
      this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true }),
      sleep(timeout).then(() => ({ timedOut: true })),
    ]);
    if (r.timedOut) return undefined;
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
    return r.result.value;
  }
  /**
   * Calls `fn` in the page with `args`, passed as values rather than spliced into source
   * text, as `eval` does: `undefined` after `timeout` ms.
   */
  async call(fn, args, timeout = 3000) {
    this.calls = (this.calls ?? 0) + 1;
    const objectGroup = `call-${this.calls}`;
    const run = async () => {
      const { result: global } = await this.send("Runtime.evaluate", { expression: "globalThis", objectGroup });
      try {
        return await this.send("Runtime.callFunctionOn", {
          functionDeclaration: String(fn), objectId: global.objectId, arguments: args.map((value) => ({ value })),
          awaitPromise: true, returnByValue: true,
        });
      } finally {
        this.send("Runtime.releaseObjectGroup", { objectGroup }).catch(() => {});
      }
    };
    const r = await Promise.race([run(), sleep(timeout).then(() => ({ timedOut: true }))]);
    if (r.timedOut) return undefined;
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
    return r.result.value;
  }
  close() { this.ws.close(); }
}

// The processes below `root`, from the parent ids in /proc/<pid>/stat.
function descendants(root) {
  const children = new Map();
  for (const name of readdirSync("/proc")) {
    if (!/^\d+$/.test(name)) continue;
    let stat;
    try { stat = readFileSync(`/proc/${name}/stat`, "utf8"); } catch { continue; }
    // The process name is in parentheses and can contain anything; fields follow the last ")".
    const ppid = Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[1]);
    if (!children.has(ppid)) children.set(ppid, []);
    children.get(ppid).push(Number(name));
  }
  const found = [];
  for (let queue = [root]; queue.length;) {
    for (const child of children.get(queue.shift()) ?? []) { found.push(child); queue.push(child); }
  }
  return found;
}
const cmdline = (pid) => { try { return readFileSync(`/proc/${pid}/cmdline`, "utf8"); } catch { return ""; } };
const cgroupOf = (pid) => { try { return readFileSync(`/proc/${pid}/cgroup`, "utf8"); } catch { return undefined; } };
// Bytes swapped out of the browser's renderer cgroups (`<scope>/renderers/<pid>`), or a
// reason why there are none to read.
function rendererSwap(browserPid) {
  const line = (cgroupOf(browserPid) ?? "").split("\n").find((l) => l.startsWith("0::"));
  const own = line?.slice(3).match(/^(.*\/app-org\.chromium\.Chromium[^/]*-\d+\.scope)\/browser$/);
  if (!own) return { reason: `the browser runs in ${line?.slice(3)}, not in a scope of its own` };
  const dir = join("/sys/fs/cgroup", own[1], "renderers");
  let swap = 0;
  for (const name of readdirSync(dir)) {
    try { swap += Number(readFileSync(join(dir, name, "memory.swap.current"), "utf8")); } catch { /* exited */ }
  }
  return { swap };
}
const zramOnly = () => {
  const swaps = readFileSync("/proc/swaps", "utf8").trim().split("\n").slice(1).map((l) => l.split(/\s+/)[0]);
  return swaps.length > 0 && swaps.every((d) => d.startsWith("/dev/zram"));
};
const run = (file, args) => new Promise((resolve, reject) => execFile(file, args, (e, out) => (e ? reject(e) : resolve(out))));

async function waitFor(what, fn, timeout = 15000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) { try { last = await fn(); if (last) return last; } catch (e) { last = e; } await sleep(200); }
  throw new Error(`timed out waiting for ${what} (last: ${last})`);
}

async function launch(extraArgs, startUrl) {
  const profile = mkdtempSync(join(tmpdir(), "browser-e2e-"));
  // Settings of their own, so the first-run flow does not cover the window (it hides
  // the pages); `{}` keeps every default and is read by older builds too.
  writeFileSync(join(profile, "settings.json"), "{}");
  const child = spawn(binary, [`--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, ...(display?.args ?? []), ...extraArgs, ...(startUrl ? [startUrl] : [])],
    { env: { ...process.env, ...display?.env, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
  let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
  const exited = new Promise((r) => child.on("exit", r));
  let port;
  try {
    ({ port } = await ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null }));
  } catch (e) {
    child.kill("SIGTERM");
    await Promise.race([exited, sleep(5000)]);
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    throw new Error(`${e.message}\n${stderr}`);
  }
  const allTargets = async () => (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const targets = async () => (await allTargets()).filter((t) => t.type === "page");
  const uiTarget = await waitFor("UI target", async () => (await targets()).find((t) => t.title === "Browser UI"));
  const ui = new Session(uiTarget.webSocketDebuggerUrl);
  const state = async () => JSON.parse(await ui.eval("JSON.stringify(state)"));
  const command = (cmd) => ui.call((request) => new Promise((r) => cefQuery({ request,
                                       onSuccess: r, onFailure: (c, m) => r("ERR " + m) })), [JSON.stringify(cmd)]);
  const stop = async () => {
    ui.close();
    child.kill("SIGTERM");
    await Promise.race([exited, sleep(5000)]);
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  };
  // Whether the tab titled `title` has a page. A tab discarded by closing its browser has
  // no page target; one discarded in place (with the patched libcef, see
  // crates/app/src/system/contents.rs) keeps its target, but no renderer answers it until
  // the tab wakes. A frozen page still answers DevTools.
  const hasPage = async (title) => {
    const target = (await targets()).find((t) => t.title === title);
    if (!target) return false;
    const session = new Session(target.webSocketDebuggerUrl);
    try {
      return await Promise.race([session.send("Page.getFrameTree").then(() => true), sleep(2000).then(() => false)]);
    } finally {
      session.close();
    }
  };
  return { pid: child.pid, targets, allTargets, state, command, stop, hasPage, stderr: () => stderr };
}

const results = [];
async function check(name, fn) {
  try { await fn(); results.push([name, "PASS"]); } catch (e) { results.push([name, `FAIL: ${e.message}`]); }
}

const display = await isolatedDisplay();
// Stopped however the run ends, a failed launch included.
process.on("exit", () => display?.server.kill("SIGTERM"));
console.log(display ? `display: ${display.name}` : "display: shared desktop (Xvfb is not installed or BROWSER_E2E_DISPLAY=shared)");
const a = await serve("Page A");
const b = await serve("Page B");
const c = await serve("Page C");

// ------------------------------------------------------------ freezing
{
  const br = await launch([], a.url);
  try {
    await waitFor("first tab", async () => (await br.state()).tabs[0]?.title === "Page A");
    await br.command({ cmd: "open_tab", url: b.url });
    await waitFor("second tab active", async () => {
      const s = await br.state();
      return s.tabs.find((t) => t.id === s.active)?.title === "Page B";
    });
    const hiddenAt = Date.now();
    const pageA = (await br.targets()).find((t) => t.title === "Page A");
    const sa = new Session(pageA.webSocketDebuggerUrl);
    let atFreeze;

    await check("a background tab is frozen after 30 s", async () => {
      // On a timeout, what tab A looked like last and how many reads of the UI state
      // failed tell a late freeze from a stalled UI page.
      let seen = "nothing read";
      let failedReads = 0;
      await waitFor("tab A sleeping", async () => {
        let state;
        try {
          state = await br.state();
        } catch (e) {
          failedReads++;
          throw e;
        }
        const tab = state.tabs.find((t) => t.title === "Page A");
        seen = `${JSON.stringify(tab && { loading: tab.loading, sleeping: tab.sleeping, audible: tab.audible, active: tab.id === state.active })} `
          + `${Date.now() - hiddenAt} ms after hiding, ${failedReads} failed reads`;
        return tab?.sleeping;
      }, 45000).catch((e) => { throw new Error(`${e.message}; tab A: ${seen}`); });
      atFreeze = { ...rendererSwap(br.pid), after: Date.now() - hiddenAt };
      const before = await sa.eval("window.ticks");
      await sleep(1500);
      const after = await sa.eval("window.ticks");
      // A frozen page runs no timers; evaluation may also be deferred until it resumes.
      if (before !== undefined && after !== undefined && after > before) {
        throw new Error(`timers still running (${before} -> ${after})`);
      }
    });

    // Chromium's background purge runs 15-20 s after hiding (the browser's
    // MemoryPurgeInBackground parameters) and its collection reads the whole heap; the
    // governor compresses a frozen tab only 35 s after it was hidden.
    await check("a frozen tab is compressed only after Chromium's background purge can have finished", async () => {
      if (!zramOnly()) throw new Error("needs zram as the only swap; compression is disabled without it");
      if (atFreeze?.reason) throw new Error(`needs per-renderer cgroups: ${atFreeze.reason}`);
      if (!atFreeze) throw new Error("tab A was not frozen");
      if (atFreeze.after >= 34000) throw new Error(`frozen only ${atFreeze.after} ms after hiding, too late to check the wait`);
      if (atFreeze.swap !== 0) throw new Error(`${atFreeze.swap} bytes compressed ${atFreeze.after} ms after hiding`);
      for (;;) {
        const { swap, reason } = rendererSwap(br.pid);
        if (reason) throw new Error(reason);
        const after = Date.now() - hiddenAt;
        if (swap > 0) {
          if (after < 35000) throw new Error(`compressed ${after} ms after hiding`);
          break;
        }
        if (after > 55000) throw new Error("nothing compressed 55 s after hiding");
        await sleep(250);
      }
    });

    await check("activating a frozen tab resumes it without reloading", async () => {
      const ticksBefore = await sa.eval("window.ticks", 1000);
      const s = await br.state();
      await br.command({ cmd: "activate", id: s.tabs.find((t) => t.title === "Page A").id, focus: true });
      await waitFor("awake", async () => (await br.state()).tabs.find((t) => t.title === "Page A")?.sleeping === false);
      const t1 = await waitFor("ticks readable", async () => (await sa.eval("window.ticks")) ?? null);
      await sleep(600);
      const t2 = await sa.eval("window.ticks");
      if (!(t2 > t1)) throw new Error(`timers did not resume (${t1} -> ${t2})`);
      if (ticksBefore !== undefined && t1 < ticksBefore) throw new Error("page was reloaded (counter reset)");
    });
    sa.close();
  } finally {
    await br.stop();
  }
}

// ------------------------------------------------------------ discarding
{
  const br = await launch(DISCARD_EAGERLY, a.url);
  try {
    await waitFor("first tab", async () => (await br.state()).tabs[0]?.title === "Page A");
    await br.command({ cmd: "open_tab", url: b.url });
    await br.command({ cmd: "open_tab", url: c.url });

    await check("over budget, background tabs are discarded", async () => {
      await waitFor("a discarded tab", async () => {
        const s = await br.state();
        for (const t of s.tabs.filter((t) => t.sleeping && t.id !== s.active)) {
          if (!(await br.hasPage(t.title))) return true;
        }
        return false;
      }, 30000);
    });

    await check("the active tab is never discarded", async () => {
      const s = await br.state();
      const active = s.tabs.find((t) => t.id === s.active);
      if (active.sleeping) throw new Error("active tab is sleeping");
    });

    await check("activating a discarded tab reloads it", async () => {
      const s = await br.state();
      const victim = s.tabs.find((t) => t.sleeping && t.id !== s.active);
      await br.command({ cmd: "activate", id: victim.id, focus: true });
      await waitFor("reloaded", async () => br.hasPage(victim.title));
      await waitFor("awake", async () => (await br.state()).tabs.find((t) => t.id === victim.id)?.sleeping === false);
    });

    await check("closing a discarded tab removes it", async () => {
      await waitFor("another discard", async () => {
        const s = await br.state();
        return s.tabs.some((t) => t.sleeping && t.id !== s.active);
      }, 30000);
      const s = await br.state();
      const victim = s.tabs.find((t) => t.sleeping && t.id !== s.active);
      await br.command({ cmd: "close_tab", id: victim.id });
      await waitFor("removed", async () => !(await br.state()).tabs.some((t) => t.id === victim.id));
    });
  } finally {
    const errors = br.stderr().split("\n").filter((l) => /^error:/.test(l));
    if (errors.length) results.push(["no error output", `FAIL: ${errors.join(" | ")}`]);
    await br.stop();
  }
}

// ------------------------------------------------------------ discarding in place
// With the patched libcef a discarded page leaves its renderer but keeps its history
// entries, whose page state Chromium restores when the tab reloads.
{
  const site = createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(`<!doctype html><title>Long ${req.url}</title><body style="height:5000px"><input id=field>
<script>window.loadedAt = performance.timeOrigin;</script></body>`);
  });
  await new Promise((r) => site.listen(0, "127.0.0.1", r));
  const url = `http://127.0.0.1:${site.address().port}`;
  const br = await launch(DISCARD_EAGERLY, `${url}/one`);
  try {
    await waitFor("first tab", async () => (await br.state()).tabs[0]?.title === "Long /one");
    const patched = !br.stderr().includes("this libcef lacks the browser's patch");
    if (!patched) {
      results.push(["a tab discarded in place comes back with its history, scroll position and form contents",
        "SKIP: needs the patched libcef (docs/adr/0037-patched-libcef-for-discarding-in-place.md)"]);
    } else {
      await check("a tab discarded in place comes back with its history, scroll position and form contents", async () => {
        const id = (await br.state()).tabs[0].id;
        const page = async () => new Session((await br.targets()).find((t) => t.title.startsWith("Long")).webSocketDebuggerUrl);
        let session = await page();
        await session.eval(`location.href = "${url}/two"`);
        session.close();
        await waitFor("second page", async () => (await br.state()).tabs[0]?.title === "Long /two");
        session = await page();
        const before = await waitFor("scrolled and typed", () => session.call(() => {
          scrollTo(0, 1500);
          document.getElementById("field").value = "typed text";
          return scrollY === 1500 ? window.loadedAt : null;
        }, []));
        session.close();
        // Only the interface's renderers and this tab's run now; the discard must end
        // this tab's (one kept alive would hold the memory the discard is for).
        const renderers = descendants(br.pid).filter((pid) => cmdline(pid).includes("--type=renderer"));
        await br.command({ cmd: "open_tab", url: a.url });
        await waitFor("discarded", async () => (await br.state()).tabs.find((t) => t.id === id)?.sleeping
          && !(await br.hasPage("Long /two")), 60000);
        await waitFor("its renderer exited", () => renderers.some((pid) => !existsSync(`/proc/${pid}`)), 10000);
        await br.command({ cmd: "activate", id, focus: true });
        await waitFor("reloaded", () => br.hasPage("Long /two"));
        session = await page();
        const after = await waitFor("restored", () => session.call(() => (
          document.readyState === "complete" && scrollY > 0
            ? { loadedAt: window.loadedAt, history: history.length, y: scrollY, field: document.getElementById("field").value }
            : null), []), 15000);
        session.close();
        if (after.loadedAt === before) throw new Error("the page was not reloaded");
        if (after.history !== 2) throw new Error(`history has ${after.history} entries, not 2`);
        if (after.y !== 1500) throw new Error(`scrolled to ${after.y}, not 1500`);
        if (after.field !== "typed text") throw new Error(`the field holds "${after.field}"`);
      });
    }
  } finally {
    const errors = br.stderr().split("\n").filter((l) => /^error:/.test(l));
    if (errors.length) results.push(["no error output when discarding in place", `FAIL: ${errors.join(" | ")}`]);
    await br.stop();
    site.close();
  }
}

// ------------------------------------------------------------ sound
// With the patched libcef the browser knows whether a tab sounds now: its speaker icon
// follows the sound, and a tab that went silent can be frozen. The tab is muted, so the
// tone is never heard; Chromium still measures it.
{
  const tone = createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(`<!doctype html><title>Tone</title><script>
window.play = () => { const c = new AudioContext(); const o = c.createOscillator(); const g = c.createGain();
  g.gain.value = 0.2; o.connect(g).connect(c.destination); o.start(); window.silence = () => c.close(); return true; };
</script>`);
  });
  await new Promise((r) => tone.listen(0, "127.0.0.1", r));
  const br = await launch([], `http://127.0.0.1:${tone.address().port}/`);
  try {
    await waitFor("first tab", async () => (await br.state()).tabs[0]?.title === "Tone");
    const patched = !br.stderr().includes("this libcef lacks the browser's patch");
    const names = ["a tab's speaker icon follows its sound", "a tab that went silent is frozen"];
    if (!patched) {
      for (const name of names) results.push([name, "SKIP: needs the patched libcef (docs/adr/0037-patched-libcef-for-discarding-in-place.md)"]);
    } else {
      const id = (await br.state()).tabs[0].id;
      const audible = async () => (await br.state()).tabs.find((t) => t.id === id)?.audible;
      const session = new Session((await br.targets()).find((t) => t.title === "Tone").webSocketDebuggerUrl);
      await check(names[0], async () => {
        await br.command({ cmd: "set_muted", id, muted: true });
        // AudioContext needs a user gesture to start.
        await session.send("Runtime.evaluate", { expression: "play()", userGesture: true, returnByValue: true });
        await waitFor("audible", audible, 10000);
        await session.eval("silence()");
        await waitFor("silent", async () => (await audible()) === false, 10000);
      });
      await check(names[1], async () => {
        await br.command({ cmd: "open_tab", url: a.url });
        // Frozen 30 s after it was left and 60 s after it last sounded.
        await waitFor("frozen", async () => (await br.state()).tabs.find((t) => t.id === id)?.sleeping, 90000);
      });
      session.close();
    }
  } finally {
    const errors = br.stderr().split("\n").filter((l) => /^error:/.test(l));
    if (errors.length) results.push(["no error output with sound", `FAIL: ${errors.join(" | ")}`]);
    await br.stop();
    tone.close();
  }
}

// ------------------------------------------------------------ pinned and kept-active tabs
{
  const br = await launch(DISCARD_EAGERLY, a.url);
  try {
    await waitFor("first tab", async () => (await br.state()).tabs[0]?.title === "Page A");
    await br.command({ cmd: "open_tab", url: b.url });
    await br.command({ cmd: "open_tab", url: c.url });
    const tab = async (title) => (await br.state()).tabs.find((t) => t.title === title);
    await waitFor("three tabs", async () => (await tab("Page C")) !== undefined);
    await br.command({ cmd: "set_pinned", id: (await tab("Page A")).id, pinned: true });
    await br.command({ cmd: "set_keep_active", id: (await tab("Page B")).id, keep: true });
    const live = (title) => br.hasPage(title);

    await check("over budget, a pinned tab is frozen but not discarded, and a tab kept active never sleeps", async () => {
      if (!(await tab("Page B")).keep_active) throw new Error("Page B is not marked kept active");
      // Over budget the governor freezes after 10 s and discards one tab every 4 s; the
      // other two background tabs are the only candidates, so 25 s is ample.
      await waitFor("Page A frozen", async () => (await tab("Page A"))?.sleeping, 30000);
      const until = Date.now() + 25000;
      while (Date.now() < until) {
        if (!(await live("Page A"))) throw new Error("the pinned tab was discarded");
        if ((await tab("Page B")).sleeping) throw new Error("the tab kept active was put to sleep");
        await sleep(1000);
      }
    });

    await check("letting a kept-active tab sleep hands it back to the governor", async () => {
      await br.command({ cmd: "set_keep_active", id: (await tab("Page B")).id, keep: false });
      await waitFor("Page B discarded", async () => (await tab("Page B"))?.sleeping && !(await live("Page B")), 60000);
    });

    await check("keeping a discarded tab active reloads it in the background", async () => {
      const active = (await br.state()).active;
      await br.command({ cmd: "set_keep_active", id: (await tab("Page B")).id, keep: true });
      await waitFor("Page B reloaded", async () => !(await tab("Page B"))?.sleeping && (await live("Page B")), 15000);
      if ((await br.state()).active !== active) throw new Error("keeping the tab active switched to it");
    });
  } finally {
    const errors = br.stderr().split("\n").filter((l) => /^error:/.test(l));
    if (errors.length) results.push(["no error output with pinned and kept-active tabs", `FAIL: ${errors.join(" | ")}`]);
    await br.stop();
  }
}

// ------------------------------------------------------------ sites open in several tabs
// A frozen page keeps its Web Locks and IndexedDB connections, which can stall another tab
// of its site; such tabs are frozen only after their page reported holding none.
{
  const plain = await serveSite("Plain", "");
  // Holds a Web Lock for good, and hides it from scripts of its own world: the question
  // runs in an isolated world the page cannot change.
  const locked = await serveSite("Locked", `navigator.locks.request("held", () => new Promise(() => {}));
navigator.locks.query = async () => ({ held: [], pending: [] });`);
  const stored = await serveSite("Stored", `indexedDB.open("notes", 1);`);
  const br = await launch([], `${plain.url}1`);
  try {
    const tab = async (title) => (await br.state()).tabs.find((t) => t.title === title);
    await waitFor("first tab", async () => (await tab("Plain /1")) !== undefined);
    for (const url of [`${plain.url}2`, `${locked.url}1`, `${locked.url}2`, `${stored.url}1`, `${stored.url}2`, a.url]) {
      await br.command({ cmd: "open_tab", url });
    }
    await waitFor("every tab loaded", async () => (await tab("Page A")) && (await br.state()).tabs.every((t) => !t.loading), 30000);
    const leftAt = Date.now();

    await check("tabs of a site holding no lock are frozen though the site is open in several tabs", async () => {
      await waitFor("both plain tabs frozen", async () => (await tab("Plain /1"))?.sleeping && (await tab("Plain /2"))?.sleeping, 60000);
    });

    await check("tabs of a site holding a Web Lock or an IndexedDB database stay awake", async () => {
      // The plain tabs froze; give the others as long again before looking.
      await sleep(Date.now() - leftAt + 4000);
      for (const title of ["Locked /1", "Locked /2", "Stored /1", "Stored /2"]) {
        if ((await tab(title))?.sleeping) throw new Error(`${title} was put to sleep`);
      }
    });
  } finally {
    const errors = br.stderr().split("\n").filter((l) => /^error:/.test(l));
    if (errors.length) results.push(["no error output with sites open in several tabs", `FAIL: ${errors.join(" | ")}`]);
    await br.stop();
    for (const site of [plain, locked, stored]) site.server.close();
  }
}

// ------------------------------------------------------------ service workers
// Chromium stops an idle worker only 30 s after its last event, and a running worker
// keeps the renderer of its discarded page alive until then.
{
  const w = await serve("Worker page", true);
  const br = await launch(DISCARD_EAGERLY, w.url);
  const workerRunning = async () => (await br.allTargets()).some((t) => t.type === "service_worker" && t.url.startsWith(w.url));
  try {
    await waitFor("first tab", async () => (await br.state()).tabs[0]?.title === "Worker page");
    await waitFor("worker running", workerRunning);
    await br.command({ cmd: "open_tab", url: b.url });

    await check("discarding a tab stops its running service worker", async () => {
      await waitFor("worker page discarded", async () => {
        const s = await br.state();
        const tab = s.tabs.find((t) => t.title === "Worker page");
        return tab?.sleeping && !(await br.hasPage("Worker page"));
      }, 30000);
      if (!(await waitFor("worker stopped", async () => !(await workerRunning()), 5000).catch(() => false))) {
        throw new Error("the worker was still running 5 s after the discard");
      }
    });

    await check("a reloaded tab is served by its restarted service worker", async () => {
      const s = await br.state();
      await br.command({ cmd: "activate", id: s.tabs.find((t) => t.title === "Worker page").id, focus: true });
      await waitFor("reloaded", async () => br.hasPage("Worker page"));
      const target = (await br.targets()).find((t) => t.title === "Worker page");
      const session = new Session(target.webSocketDebuggerUrl);
      try {
        const body = await waitFor("controlled fetch", async () => {
          const text = await session.eval(`navigator.serviceWorker.controller ? fetch("/ping").then((r) => r.text()) : ""`);
          return text || null;
        });
        if (body !== "from worker") throw new Error(`/ping answered "${body}"`);
      } finally {
        session.close();
      }
    });
  } finally {
    const errors = br.stderr().split("\n").filter((l) => /^error:/.test(l));
    if (errors.length) results.push(["no error output with service workers", `FAIL: ${errors.join(" | ")}`]);
    await br.stop();
    w.server.close();
  }
}

// ------------------------------------------------------------ outside the browser's scope
// Another program can move the browser's processes out of the systemd scope the browser
// created for itself: a process manager that groups processes by executable name puts
// them into a scope it shares with every other process of that name. The memory budget
// must keep working there. The shared cgroup holds a process of the test as well, so
// memory cannot be compressed in it and the budget is kept by discarding.
{
  const br = await launch(DISCARD_EAGERLY);
  const unit = `browser-e2e-moved-${br.pid}.scope`;
  const neighbour = spawn("sleep", ["600"], { stdio: "ignore" });
  try {
    await check("over budget, tabs are discarded after another program moved the browser's processes", async () => {
      const pids = [br.pid, ...descendants(br.pid)];
      // Fails for processes that another program already moved where this user's
      // systemd cannot reach them; they are outside the browser's scope all the same.
      await run("busctl", ["--user", "call", "org.freedesktop.systemd1", "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager", "StartTransientUnit", "ssa(sv)a(sa(sv))", unit, "fail", "2",
        "PIDs", "au", String(pids.length + 1), ...pids.map(String), String(neighbour.pid),
        "CollectMode", "s", "inactive-or-failed", "0"]).catch(() => {});
      const ownScope = new RegExp(`/app-org\\.chromium\\.Chromium[^/]*-${br.pid}\\.scope(/|$)`);
      await waitFor("every browser process outside the browser's scope", () =>
        [br.pid, ...descendants(br.pid)].every((pid) => !ownScope.test(cgroupOf(pid) ?? "")), 5000);
      for (const s of [a, b, c]) await br.command({ cmd: "open_tab", url: s.url });
      await waitFor("a discarded tab", async () => {
        const s = await br.state();
        for (const t of s.tabs.filter((t) => t.sleeping && t.id !== s.active)) {
          if (!(await br.hasPage(t.title))) return true;
        }
        return false;
      }, 30000);
    });
  } finally {
    const errors = br.stderr().split("\n").filter((l) => /^error:/.test(l));
    if (errors.length) results.push(["no error output outside the browser's scope", `FAIL: ${errors.join(" | ")}`]);
    await br.stop();
    neighbour.kill();
    await run("systemctl", ["--user", "stop", unit]).catch(() => {});
  }
}

for (const s of [a, b, c]) s.server.close();
let failed = 0;
let skipped = 0;
for (const [name, status] of results) {
  const kind = status === "PASS" ? "PASS" : status.startsWith("SKIP") ? "SKIP" : "FAIL";
  if (kind === "FAIL") failed++;
  if (kind === "SKIP") skipped++;
  console.log(`${kind}  ${name}${kind === "PASS" ? "" : `\n      ${status}`}`);
}
const ran = results.length - skipped;
console.log(`\n${ran - failed}/${ran} passed${skipped ? `, ${skipped} skipped` : ""}`);
process.exit(failed ? 1 : 0);
