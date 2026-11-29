// End-to-end test for the tab governor: freezing of background tabs and discarding
// under a memory budget.
//
// Usage: node tools/e2e/governor.mjs [path/to/browser]
// Requires Node.js >= 22. Takes about a minute (the freeze delay is 30 s).

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const binary = resolve(process.argv[2] ?? "target/debug/browser");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// A page with a ticking counter, served from two ports (= two origins).
const page = (name) => `<!doctype html><title>${name}</title>
<script>window.ticks = 0; setInterval(() => window.ticks++, 100);</script><p>${name}</p>`;
async function serve(name) {
  const server = createServer((req, res) => { res.writeHead(200, { "content-type": "text/html" }); res.end(page(name)); });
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
  close() { this.ws.close(); }
}

async function waitFor(what, fn, timeout = 15000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) { try { last = await fn(); if (last) return last; } catch (e) { last = e; } await sleep(200); }
  throw new Error(`timed out waiting for ${what} (last: ${last})`);
}

async function launch(extraArgs, startUrl) {
  const port = 9300 + Math.floor(Math.random() * 500);
  const profile = mkdtempSync(join(tmpdir(), "browser-e2e-"));
  const child = spawn(binary, [`--user-data-dir=${profile}`, `--remote-debugging-port=${port}`, ...extraArgs, startUrl],
    { env: { ...process.env, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
  let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
  const exited = new Promise((r) => child.on("exit", r));
  const targets = async () => (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).filter((t) => t.type === "page");
  const uiTarget = await waitFor("UI target", async () => (await targets()).find((t) => t.title === "Browser UI"));
  const ui = new Session(uiTarget.webSocketDebuggerUrl);
  const state = async () => JSON.parse(await ui.eval("JSON.stringify(state)"));
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
                                       onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  const stop = async () => {
    ui.close();
    child.kill("SIGTERM");
    await Promise.race([exited, sleep(5000)]);
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  };
  return { targets, state, command, stop, stderr: () => stderr };
}

const results = [];
async function check(name, fn) {
  try { await fn(); results.push([name, "PASS"]); } catch (e) { results.push([name, `FAIL: ${e.message}`]); }
}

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
    const pageA = (await br.targets()).find((t) => t.title === "Page A");
    const sa = new Session(pageA.webSocketDebuggerUrl);

    await check("a background tab is frozen after 30 s", async () => {
      await waitFor("tab A sleeping", async () => (await br.state()).tabs.find((t) => t.title === "Page A")?.sleeping, 45000);
      const before = await sa.eval("window.ticks");
      await sleep(1500);
      const after = await sa.eval("window.ticks");
      // A frozen page runs no timers; evaluation may also be deferred until it resumes.
      if (before !== undefined && after !== undefined && after > before) {
        throw new Error(`timers still running (${before} -> ${after})`);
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
  const br = await launch(["--memory-budget-mb=128"], a.url);
  try {
    await waitFor("first tab", async () => (await br.state()).tabs[0]?.title === "Page A");
    await br.command({ cmd: "open_tab", url: b.url });
    await br.command({ cmd: "open_tab", url: c.url });

    await check("over budget, background tabs are discarded", async () => {
      await waitFor("a discarded tab", async () => {
        const s = await br.state();
        const sleeping = s.tabs.filter((t) => t.sleeping && t.id !== s.active);
        const titles = (await br.targets()).map((t) => t.title);
        // Discarded tabs have no page target any more.
        return sleeping.some((t) => !titles.includes(t.title));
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
      await waitFor("reloaded", async () => (await br.targets()).some((t) => t.title === victim.title));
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

for (const s of [a, b, c]) s.server.close();
let failed = 0;
for (const [name, status] of results) {
  if (status !== "PASS") failed++;
  console.log(`${status === "PASS" ? "PASS" : "FAIL"}  ${name}${status === "PASS" ? "" : `\n      ${status}`}`);
}
console.log(`\n${results.length - failed}/${results.length} passed`);
process.exit(failed ? 1 : 0);
