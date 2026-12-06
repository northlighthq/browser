// Privacy probe: what pages see and what servers receive.
//
// Starts tools/privacy/probe-server.mjs, launches target/debug/browser on a throwaway
// profile and a private Xvfb display with the probe page as start URL, waits for the
// page to report, closes the browser and prints one line per request: the privacy
// headers (Sec-GPC, DNT, Referer, the names of the cookies sent), and the page's report
// (navigator.globalPrivacyControl in the page, a cross-site frame and a worker,
// whether a third-party cookie was kept, the Privacy Sandbox APIs exposed, WebRTC ICE
// candidate kinds without addresses, and the usual fingerprinting values).
//
//   node tools/privacy/probe.mjs --out target/privacy/<name> [--prefs prefs.json]
//     [-- <switches>]
//
// --prefs seeds Default/Preferences before the first start, as netaudit.mjs does.
import { spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "../e2e/lib/devtools-endpoint.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, "../..");
const argv = process.argv.slice(2);
const dash = argv.indexOf("--");
const extra = dash >= 0 ? argv.slice(dash + 1) : [];
const opts = dash >= 0 ? argv.slice(0, dash) : argv;
const opt = (name) => {
  const i = opts.indexOf(`--${name}`);
  return i >= 0 ? opts[i + 1] : undefined;
};
const out = opt("out");
if (!out) {
  console.error("error: --out <directory> is required");
  process.exit(2);
}
mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const binary = join(repo, "target/debug/browser");
const profile = mkdtempSync(join(out, "profile-"));
if (opt("prefs")) {
  mkdirSync(join(profile, "Default"), { recursive: true });
  copyFileSync(opt("prefs"), join(profile, "Default", "Preferences"));
}
const port = 18000 + (process.pid % 1000);
const jsonl = join(out, "probe.jsonl");
const server = spawn(process.execPath, [join(here, "probe-server.mjs"), String(port), jsonl], { stdio: "ignore" });
let display = 140 + (process.pid % 40);
while (existsSync(`/tmp/.X11-unix/X${display}`) || existsSync(`/tmp/.X${display}-lock`)) display++;
const xvfb = spawn("Xvfb", [`:${display}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
for (let i = 0; i < 50 && !existsSync(`/tmp/.X11-unix/X${display}`); i++) await sleep(100);
const env = { ...process.env, LD_LIBRARY_PATH: dirname(binary), DISPLAY: `:${display}` };
delete env.WAYLAND_DISPLAY;
const child = spawn(binary, [`--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, "--ozone-platform=x11", ...extra, `http://127.0.0.1:${port}/page`], { env, stdio: ["ignore", "ignore", "pipe"] });
let stderr = "";
child.stderr.on("data", (d) => { stderr += d; });
const exited = new Promise((r) => child.on("exit", r));
// The page reports after about 4 s and then navigates to the third party.
await sleep(20000);
try {
  const { browserUrl } = await ownEndpoint(profile, { running: () => child.exitCode === null && child.signalCode === null });
  const ws = new WebSocket(browserUrl);
  await new Promise((r) => { ws.onopen = r; });
  ws.send(JSON.stringify({ id: 1, method: "Browser.close" }));
} catch (e) {
  console.error(`warning: cannot close the browser through DevTools: ${e}`);
  child.kill("SIGTERM");
}
await Promise.race([exited, sleep(20000)]);
child.kill("SIGKILL");
server.kill();
xvfb.kill();
writeFileSync(join(out, "stderr.txt"), stderr);
if (!existsSync(jsonl)) {
  console.error("error: no request reached the probe server");
  process.exit(1);
}
for (const line of readFileSync(jsonl, "utf8").trim().split("\n")) {
  const e = JSON.parse(line);
  if (e.path === "/favicon.ico") continue;
  const h = e.headers;
  console.log(JSON.stringify({
    host: e.host.replace(/:\d+$/, ""),
    path: e.path.replace(/\?.*/, ""),
    gpc: h["sec-gpc"] ?? null,
    dnt: h.dnt ?? null,
    referer: h.referer ? h.referer.replace(/:\d+/, "") : null,
    cookies: h.cookie ?? null,
    ...(e.report && typeof e.report === "object" ? { report: { ...e.report, ua: undefined, uaHigh: undefined, timezone: undefined } } : {}),
  }));
}
