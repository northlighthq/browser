// Checks whether freezing a tab (the governor's Page.setWebLifecycleState "frozen") also
// stops its cross-site iframes. A local server serves a top page on 127.0.0.1 that embeds
// a frame from localhost (another site, so another renderer under site isolation). Both
// report to the server every second from a timer; the frame also from a dedicated worker,
// and it plays a muted looping audio file (a muted page is not audible, so the governor
// freezes it). With --rtc the frame also runs a local WebRTC call (two peer connections
// with an audio track from an oscillator and a data channel). The tab is put in the
// background, and once the governor froze it the reports are counted for --window seconds
// together with the CPU time and faults of each renderer's threads. Then the tab is shown
// again and the frame reports how far its audio advanced while frozen.
//
// Usage: node oopif.mjs --binary target/release/nlprobe --out <file.json> [--window 60] [--rtc]
//          [-- extra switches]

import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const argv = process.argv.slice(2);
const sep = argv.indexOf("--");
const extra = sep >= 0 ? argv.slice(sep + 1) : [];
const opts = Object.fromEntries(
  (sep >= 0 ? argv.slice(0, sep) : argv)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]?.startsWith("--") ? true : all[i + 1] ?? true]] : acc), []),
);
const binary = resolve(opts.binary ?? "target/release/nlprobe");
const windowSec = Number(opts.window ?? 60);
const rtc = Boolean(opts.rtc);
const port = 9300 + Math.floor(Math.random() * 500);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const CLK_TCK = Number(execFileSync("getconf", ["CLK_TCK"]).toString().trim());
const log = (...a) => console.error(new Date().toISOString().slice(11, 19), ...a);

// ------------------------------------------------------------------ fixture server
// One second of 8 kHz mono silence-like tone as WAV, looped by the page.
function wav() {
  const rate = 8000, n = rate;
  const b = Buffer.alloc(44 + n);
  b.write("RIFF", 0); b.writeUInt32LE(36 + n, 4); b.write("WAVEfmt ", 8); b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(rate, 24); b.writeUInt32LE(rate, 28);
  b.writeUInt16LE(1, 32); b.writeUInt16LE(8, 34); b.write("data", 36); b.writeUInt32LE(n, 40);
  for (let i = 0; i < n; i++) b[44 + i] = 128 + Math.round(20 * Math.sin(i / 8));
  return b;
}
const ticks = [];
const reports = [];
let serverPort;
const pages = {
  "/top": () => `<!doctype html><title>top</title><p>top
<iframe src="http://localhost:${serverPort}/frame${rtc ? "?rtc=1" : ""}" width=400 height=200></iframe>
<script>setInterval(() => fetch("/tick?src=top-timer"), 1000);</script>`,
  "/frame": () => `<!doctype html><title>frame</title><p>frame
<audio id=a src="/tone.wav" loop muted></audio>
<script>
const a = document.getElementById("a");
const t0 = performance.now();
a.muted = true; a.play().catch((e) => fetch("/tick?src=frame-play-error-" + e.name));
const report = (src) => fetch("/tick?src=" + src + "&audio=" + a.currentTime.toFixed(2) + (a.paused ? "p" : "") + (a.error ? "e" + a.error.code : "") + "&t=" + ((performance.now() - t0) / 1000).toFixed(2));
setInterval(() => report("frame-timer"), 1000);
const w = new Worker(URL.createObjectURL(new Blob(['setInterval(() => fetch("' + location.origin + '/tick?src=frame-worker"), 1000);'])));
document.addEventListener("visibilitychange", () => report("frame-visibility-" + document.visibilityState));
document.addEventListener("resume", () => report("frame-resume"));
document.addEventListener("freeze", () => navigator.sendBeacon("/tick?src=frame-freeze-event"));
if (location.search.includes("rtc")) {
  (async () => {
    const p1 = new RTCPeerConnection(), p2 = new RTCPeerConnection();
    p1.onicecandidate = (e) => e.candidate && p2.addIceCandidate(e.candidate);
    p2.onicecandidate = (e) => e.candidate && p1.addIceCandidate(e.candidate);
    const ctx = new AudioContext();
    const osc = ctx.createOscillator(); const dst = ctx.createMediaStreamDestination();
    osc.connect(dst); osc.start();
    for (const t of dst.stream.getTracks()) p1.addTrack(t, dst.stream);
    const ch = p1.createDataChannel("c");
    p2.ondatachannel = (e) => { e.channel.onmessage = () => fetch("/tick?src=frame-rtc-message"); };
    ch.onopen = () => setInterval(() => ch.send("x"), 1000);
    await p1.setLocalDescription(await p1.createOffer());
    await p2.setRemoteDescription(p1.localDescription);
    await p2.setLocalDescription(await p2.createAnswer());
    await p1.setRemoteDescription(p2.localDescription);
    window.rtcStats = async () => { const s = await p2.getStats(); let b = 0; s.forEach((r) => { if (r.type === "inbound-rtp") b += r.bytesReceived; }); return b; };
    setInterval(async () => fetch("/tick?src=frame-rtc-bytes&bytes=" + await window.rtcStats()), 1000);
  })();
}
</script>`,
};
function handler(req, res) {
  const u = new URL(req.url, "http://x");
  if (u.pathname === "/tick") {
    ticks.push({ at: Date.now(), src: u.searchParams.get("src"), audio: u.searchParams.get("audio"),
                 t: u.searchParams.get("t"), bytes: u.searchParams.get("bytes") });
    res.writeHead(204, { "access-control-allow-origin": "*" }); res.end(); return;
  }
  if (u.pathname === "/tone.wav") { res.writeHead(200, { "content-type": "audio/wav" }); res.end(wav()); return; }
  const page = pages[u.pathname];
  if (!page) { res.writeHead(404); res.end(); return; }
  res.writeHead(200, { "content-type": "text/html" }); res.end(page());
}
const v4 = createServer(handler);
await new Promise((r) => v4.listen(0, "127.0.0.1", r));
serverPort = v4.address().port;
// localhost may resolve to ::1; serve the same port there too.
const v6 = createServer(handler);
await new Promise((r) => v6.listen(serverPort, "::1", r).on("error", () => r()));

// ------------------------------------------------------------------ /proc
function threads(pid) {
  const out = [];
  let tids = [];
  try { tids = readdirSync(`/proc/${pid}/task`); } catch { return out; }
  for (const tid of tids) {
    try {
      const st = readFileSync(`/proc/${pid}/task/${tid}/stat`, "utf8");
      const f = st.slice(st.lastIndexOf(")") + 2).split(" ");
      out.push({ tid: Number(tid), comm: st.slice(st.indexOf("(") + 1, st.lastIndexOf(")")).replace(/\d+/g, "N"),
                 minflt: Number(f[7]), majflt: Number(f[9]), ticks: Number(f[11]) + Number(f[12]) });
    } catch {}
  }
  return out;
}
function threadDelta(before, after) {
  const prev = new Map(before.map((t) => [t.tid, t]));
  const kinds = {};
  for (const t of after) {
    const p = prev.get(t.tid) ?? { minflt: 0, majflt: 0, ticks: 0 };
    const k = (kinds[t.comm] ??= { threads: 0, cpuMs: 0, minflt: 0, majflt: 0 });
    k.threads++; k.cpuMs += Math.round((t.ticks - p.ticks) / CLK_TCK * 1000);
    k.minflt += t.minflt - p.minflt; k.majflt += t.majflt - p.majflt;
  }
  return kinds;
}
function renderers(root) {
  const parent = new Map();
  for (const d of readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue;
    try { parent.set(Number(d), Number(/PPid:\s+(\d+)/.exec(readFileSync(`/proc/${d}/status`, "utf8"))[1])); } catch {}
  }
  const out = [];
  for (const pid of parent.keys()) {
    let mine = false;
    for (let p = pid; p > 1; p = parent.get(p) ?? 0) if (p === root) { mine = true; break; }
    if (!mine) continue;
    try { if (readFileSync(`/proc/${pid}/cmdline`, "utf8").includes("--type=renderer")) out.push(pid); } catch {}
  }
  return out;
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
  async send(method, params = {}, sessionId = undefined) {
    await this.open; const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  async trace(traceConfig, ms, sessionId) {
    const events = []; let done; const finished = new Promise((r) => { done = r; });
    const l = (m) => { if (m.sessionId !== sessionId) return;
      if (m.method === "Tracing.dataCollected") events.push(...m.params.value);
      if (m.method === "Tracing.tracingComplete") done(); };
    this.listeners.add(l);
    try { await this.send("Tracing.start", { traceConfig, transferMode: "ReportEvents" }, sessionId);
      await sleep(ms); await this.send("Tracing.end", {}, sessionId); await finished; }
    finally { this.listeners.delete(l); }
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

// ------------------------------------------------------------------ run
const profile = mkdtempSync(join(tmpdir(), "browser-oopif-"));
const unit = `browser-oopif-${Date.now()}`;
const top = `http://127.0.0.1:${serverPort}/top`;
const child = spawn("systemd-run", ["--user", "--scope", "--quiet", `--unit=${unit}`, "--",
  binary, `--user-data-dir=${profile}`, `--remote-debugging-port=${port}`, "--allow-ptrace", ...extra, top],
  { env: { ...process.env, LD_LIBRARY_PATH: dirname(binary) }, stdio: ["ignore", "ignore", "pipe"] });
let stderr = ""; child.stderr.on("data", (d) => { stderr += d; });
const result = { date: new Date().toISOString(), rtc, extraSwitches: extra, windowSec };
let ui;
const count = (from, to) => {
  const c = {};
  for (const t of ticks) if (t.at >= from && t.at < to) c[t.src] = (c[t.src] ?? 0) + 1;
  return c;
};
try {
  const uiTarget = await waitFor("UI target", async () =>
    (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.title === "Browser UI"));
  ui = new Session(uiTarget.webSocketDebuggerUrl);
  await waitFor("UI state", () => ui.eval("typeof state === 'object' && state.tabs.length === 1"));
  const command = (cmd) => ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
                                      onSuccess: r, onFailure: (c, m) => r("ERR " + m) }))`);
  const state = () => ui.eval("JSON.stringify(state)").then(JSON.parse);
  await waitFor("frame reports", () => ticks.some((t) => t.src === "frame-timer"), 30000);
  // Hide the tab only once the frame's media plays (and its call carries data), so the
  // check covers live players; what never started is recorded.
  result.liveBeforeHide = {
    audio: await waitFor("audio playing", () => ticks.some((t) => t.src === "frame-timer" && parseFloat(t.audio) > 0), 20000)
      .then(() => true, () => false),
    rtcMessages: rtc ? await waitFor("data channel", () => ticks.some((t) => t.src === "frame-rtc-message"), 20000)
      .then(() => true, () => false) : null,
    rtcBytes: rtc ? await waitFor("RTP bytes", () => ticks.some((t) => t.src === "frame-rtc-bytes" && Number(t.bytes) > 0), 20000)
      .then(() => true, () => false) : null,
    playErrors: [...new Set(ticks.filter((t) => t.src.startsWith("frame-play-error")).map((t) => t.src))],
  };
  const fixture = (await state()).tabs[0];
  await command({ cmd: "open_tab", url: "about:blank" });
  const hiddenAt = Date.now();
  await waitFor("governor freezes the fixture tab", async () => (await state()).tabs.find((t) => t.id === fixture.id)?.sleeping, 90000);
  const frozenAt = Date.now();
  result.secondsUntilFrozen = (frozenAt - hiddenAt) / 1000;
  result.hiddenBeforeFreeze = count(hiddenAt, frozenAt);
  await sleep(5000);
  // Which renderer hosts which frame.
  const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  const browser = new Session(version.webSocketDebuggerUrl);
  const target = (await browser.send("Target.getTargets")).targetInfos.find((t) => t.type === "page" && t.url === top);
  const { sessionId } = await browser.send("Target.attachToTarget", { targetId: target.targetId, flatten: true });
  const events = await browser.trace({ includedCategories: ["devtools.timeline", "disabled-by-default-devtools.timeline"],
                                        excludedCategories: ["*"] }, 100, sessionId);
  await browser.send("Target.detachFromTarget", { sessionId });
  const frames = events.find((e) => e.name === "TracingStartedInBrowser")?.args?.data?.frames ?? [];
  const pidTop = frames.find((f) => !f.parent)?.processId;
  const pidFrame = frames.find((f) => f.parent)?.processId;
  result.renderers = { top: pidTop, frame: pidFrame, sameProcess: pidTop === pidFrame, all: renderers(child.pid) };
  await sleep(5000);
  const from = Date.now();
  const before = { top: threads(pidTop), frame: threads(pidFrame) };
  log(`frozen; counting for ${windowSec} s`);
  await sleep(windowSec * 1000);
  const to = Date.now();
  result.frozenWindow = { ticks: count(from, to),
    threads: { top: threadDelta(before.top, threads(pidTop)), frame: threadDelta(before.frame, threads(pidFrame)) } };
  // Show the tab again and see how far the frame's audio and clock moved meanwhile.
  const lastFrame = [...ticks].reverse().find((t) => t.src === "frame-timer" && t.at < from);
  await command({ cmd: "activate", id: fixture.id, focus: true });
  const shownAt = Date.now();
  await sleep(5000);
  const firstAfter = ticks.find((t) => t.src === "frame-timer" && t.at >= shownAt);
  result.afterResume = { ticks: count(shownAt, Date.now()), lastFrameBefore: lastFrame, firstFrameAfter: firstAfter,
    wallSecondsBetween: firstAfter && lastFrame ? (firstAfter.at - lastFrame.at) / 1000 : null };
  if (rtc) result.rtcBytes = ticks.filter((t) => t.src === "frame-rtc-bytes").map((t) => [Math.round((t.at - from) / 1000), Number(t.bytes)]);
  browser.close();
} catch (e) {
  result.error = e.stack;
} finally {
  ui?.close();
  try { execFileSync("systemctl", ["--user", "stop", `${unit}.scope`]); } catch {}
  child.kill("SIGTERM");
  await sleep(1500);
  rmSync(profile, { recursive: true, force: true });
  v4.close(); v6.close();
}
result.stderrErrors = stderr.split("\n").filter((l) => /^error:|^warning:|:FATAL:/.test(l)).slice(0, 20);
writeFileSync(opts.out, JSON.stringify(result, null, 1));
log(`wrote ${opts.out}${result.error ? " (error: " + result.error.split("\n")[0] + ")" : ""}`);
process.exit(0);
