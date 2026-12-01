// Fixture server for tools/privacy/probe.mjs. First party: http://127.0.0.1:<port>;
// third party: http://localhost:<port>, which is another site. Records, one JSON line
// each, the request headers that matter for privacy (cookie names only, never values)
// and what the probe page reports about itself.
//
// usage: node tools/privacy/probe-server.mjs <port> <out.jsonl>
import { createServer } from "node:http";
import { appendFileSync } from "node:fs";

const [port, out] = process.argv.slice(2);
const keep = ["sec-gpc", "dnt", "referer", "cookie", "user-agent", "sec-ch-ua", "sec-ch-ua-platform", "sec-ch-ua-mobile", "accept-language", "sec-fetch-site", "sec-fetch-dest", "sec-fetch-mode", "save-data", "sec-ch-ua-full-version-list", "device-memory", "x-client-data"];
const third = `http://localhost:${port}`;
const record = (o) => appendFileSync(out, JSON.stringify(o) + "\n");

const page = `<!doctype html><meta charset=utf-8><title>probe</title>
<iframe src="${third}/frame"></iframe>
<script>
(async () => {
  const r = {};
  const n = navigator;
  r.gpc = n.globalPrivacyControl;
  r.dnt = n.doNotTrack;
  r.ua = n.userAgent;
  r.uaData = n.userAgentData ? { brands: n.userAgentData.brands, platform: n.userAgentData.platform, mobile: n.userAgentData.mobile } : null;
  try { r.uaHigh = n.userAgentData ? await n.userAgentData.getHighEntropyValues(["platformVersion","architecture","model","fullVersionList","bitness"]) : null; } catch (e) { r.uaHigh = String(e); }
  r.hardwareConcurrency = n.hardwareConcurrency;
  r.deviceMemory = n.deviceMemory;
  r.languages = n.languages;
  r.plugins = n.plugins.length;
  r.pdfViewerEnabled = n.pdfViewerEnabled;
  r.webdriver = n.webdriver;
  r.battery = "getBattery" in n;
  r.topics = "browsingTopics" in document;
  r.protectedAudience = "joinAdInterestGroup" in n;
  r.sharedStorage = "sharedStorage" in window;
  r.attributionReporting = typeof window.attributionReporting !== "undefined" || "attributionSrc" in document.createElement("a");
  r.fencedFrames = "HTMLFencedFrameElement" in window;
  r.privateAggregation = "privateAggregation" in window;
  r.sensors = ["Accelerometer", "Gyroscope", "AmbientLightSensor", "Magnetometer"].filter((s) => s in window);
  r.deviceMotion = "DeviceMotionEvent" in window;
  r.storageAccess = "requestStorageAccess" in document;
  r.screen = [screen.width, screen.height, devicePixelRatio, screen.colorDepth];
  r.timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  r.connection = n.connection ? { effectiveType: n.connection.effectiveType, rtt: n.connection.rtt, downlink: n.connection.downlink } : null;
  try {
    const gl = document.createElement("canvas").getContext("webgl");
    const ext = gl && gl.getExtension("WEBGL_debug_renderer_info");
    r.webglRenderer = ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : (gl ? "no debug info" : "no webgl");
  } catch (e) { r.webglRenderer = String(e); }
  try {
    const pc = new RTCPeerConnection({ iceServers: [] });
    pc.createDataChannel("x");
    const kinds = [];
    pc.onicecandidate = (e) => { if (e.candidate && e.candidate.candidate) { const c = e.candidate; kinds.push({ type: c.type, protocol: c.protocol, mdns: /\\.local$/.test(c.address || ""), ip: !!c.address && !/\\.local$/.test(c.address) }); } };
    await pc.setLocalDescription(await pc.createOffer());
    await new Promise((res) => setTimeout(res, 1500));
    r.webrtc = kinds;
    pc.close();
  } catch (e) { r.webrtc = String(e); }
  try {
    const w = new Worker("/worker.js");
    r.workerGpc = await new Promise((res) => { w.onmessage = (e) => res(e.data); setTimeout(() => res("timeout"), 2000); });
  } catch (e) { r.workerGpc = String(e); }
  await fetch("${third}/sub?from=fetch", { mode: "no-cors", credentials: "include" });
  await fetch("${third}/sub2?from=fetch", { mode: "no-cors", credentials: "include" });
  await fetch("/report", { method: "POST", body: JSON.stringify(r) });
  setTimeout(() => { location.href = "${third}/landing?nav=1"; }, 2500);
})();
</script>`;

const frame = `<!doctype html><script>
document.cookie = "tpjs=1; SameSite=None; Secure; path=/";
const got = document.cookie;
fetch("/report-frame", { method: "POST", body: JSON.stringify({ cookieEnabled: navigator.cookieEnabled, jsCookieKept: got.includes("tpjs=1"), gpc: navigator.globalPrivacyControl }) });
</script>`;

const handler = (req, res) => {
  const headers = Object.fromEntries(keep.filter((k) => req.headers[k] !== undefined).map((k) => [k, req.headers[k]]));
  if (headers.cookie) headers.cookie = headers.cookie.split(";").map((c) => c.trim().split("=")[0]).join(","); // names only
  let body = "";
  req.on("data", (d) => { body += d; });
  req.on("end", () => {
    const entry = { t: Date.now(), host: req.headers.host, method: req.method, path: req.url, headers };
    if (body) { try { entry.report = JSON.parse(body); } catch { entry.report = body.slice(0, 200); } }
    record(entry);
    const url = new URL(req.url, "http://x");
    if (url.pathname === "/page") { res.writeHead(200, { "content-type": "text/html" }); res.end(page); return; }
    if (url.pathname === "/frame") { res.writeHead(200, { "content-type": "text/html", "set-cookie": "tpframe=1; SameSite=None; Secure; Path=/" }); res.end(frame); return; }
    if (url.pathname === "/worker.js") { res.writeHead(200, { "content-type": "text/javascript" }); res.end("postMessage(String(self.navigator.globalPrivacyControl));"); return; }
    if (url.pathname === "/sub") { res.writeHead(200, { "content-type": "text/plain", "set-cookie": "tpsub=1; SameSite=None; Secure; Path=/" }); res.end("ok"); return; }
    if (url.pathname === "/.well-known/gpc.json") { res.writeHead(404); res.end(); return; }
    res.writeHead(200, { "content-type": "text/plain" });
    res.end("ok");
  });
};
createServer(handler).listen(Number(port), "127.0.0.1");
// localhost may resolve to ::1 first.
createServer(handler).listen(Number(port), "::1");
console.log(`listening on ${port}`);
