// Prints V8 heap used/total of every page target of a browser (by pid), optionally after a command.
import { readFileSync } from "node:fs";
const [pid, method] = process.argv.slice(2);
const port = /remote-debugging-port=(\d+)/.exec(readFileSync(`/proc/${pid}/cmdline`, "utf8"))[1];
const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
for (const t of list.filter((x) => x.type === "page")) {
  const ws = new WebSocket(t.webSocketDebuggerUrl); let id = 0; const pending = new Map();
  ws.onmessage = (e) => { const m = JSON.parse(e.data); pending.get(m.id)?.(m); };
  await new Promise((r) => (ws.onopen = r));
  const send = (method, params = {}) => new Promise((r) => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); setTimeout(() => r({ timeout: true }), 8000); });
  const h0 = await send("Runtime.getHeapUsage");
  let h1;
  if (method) { const t0 = Date.now(); const r = await send(method); h1 = await send("Runtime.getHeapUsage"); h1.ms = Date.now() - t0; h1.err = r.error?.message; }
  const f = (h) => h?.result ? `${(h.result.usedSize / 1048576).toFixed(1)}/${(h.result.totalSize / 1048576).toFixed(1)}` : JSON.stringify(h).slice(0, 80);
  console.log(t.url.slice(0, 40).padEnd(40), f(h0), method ? `-> ${f(h1)} ${h1.ms}ms ${h1.err ?? ""}` : "");
  ws.close();
}
