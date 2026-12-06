// Drags a tab out of the browser window on Wayland, with real pointer input, on a
// compositor that never shows on the desktop, and reports what happened: whether the
// browser is still running, whether the tab moved to a new window, and the `dragend`
// the UI page saw. smoke.mjs runs on X11 (Xvfb), where drags behave differently.
//
// Usage: node tools/e2e/wayland-drag.mjs [path/to/browser] [--hyprland] [--down|--left]
//
// The compositor is a headless mutter (`mutter --headless --virtual-monitor 1400x900`)
// on a private session bus of its own; input goes through its RemoteDesktop interface
// (lib/wayland-pointer.py), so it reaches only that compositor's virtual seat. With
// --hyprland, Hyprland runs nested in that mutter and the browser runs in Hyprland. The
// nested Hyprland is kept away from the user's session: an environment of its own (HOME,
// XDG directories and a private runtime directory in a temporary directory), mutter's
// private bus, stubs in place of `systemctl` and `dbus-update-activation-environment`
// (Hyprland runs both at startup and exit, against the user's systemd), the
// HYPRLAND_NO_SD_* switches, and LIBSEAT_BACKEND=seatd so that its DRM backend does not
// ask logind to take control of the user's session.
//
// Requires mutter, python-gobject and Node.js >= 22; Hyprland for --hyprland. The
// browser runs on a throwaway profile with a DevTools port. Exits non-zero if the
// browser exited or the run could not be completed.
//
// Observed on CEF 158 (2026-12): `screenX` and `screenY` are 0 in every window, and the
// `dragend` point is in the coordinates of the window that last had the pointer. mutter
// reports the last point inside the window, so a drag let go outside ends "inside" and
// nothing moves; Hyprland reports the point past the window's edge, and the tab opens in
// a new window, which the compositor places.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { dirname, join, resolve } from "node:path";
import { DEVTOOLS_PORT_SWITCH, ownEndpoint } from "./lib/devtools-endpoint.mjs";

const args = process.argv.slice(2);
const binary = resolve(args.find((a) => !a.startsWith("--")) ?? "target/debug/browser");
const hyprland = args.includes("--hyprland");
const direction = args.includes("--left") ? "left" : "down";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log(...a);

async function waitFor(what, fn, timeout = 10000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try {
      last = await fn();
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${what} (last: ${last})`);
}

/** A DevTools session on one page target: evaluation and calls only. */
class Page {
  constructor(url) {
    this.ws = new WebSocket(url);
    this.id = 0;
    this.pending = new Map();
    this.ws.onmessage = (e) => {
      const msg = JSON.parse(e.data);
      const p = this.pending.get(msg.id);
      if (!p) return;
      this.pending.delete(msg.id);
      msg.error ? p.reject(new Error(msg.error.message)) : p.resolve(msg.result);
    };
    this.ws.onclose = () => {
      for (const p of this.pending.values()) p.reject(new Error("the DevTools connection closed"));
      this.pending.clear();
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

for (const [program, why] of [["mutter", "the headless compositor"], ["dbus-run-session", "mutter's private bus"], ["python3", "the input driver"], ...(hyprland ? [["Hyprland", "--hyprland"]] : [])]) {
  try {
    execFileSync("which", [program], { stdio: "ignore" });
  } catch {
    console.error(`error: ${program} is missing; it is needed for ${why}`);
    process.exit(2);
  }
}

// With seatd running, LIBSEAT_BACKEND=seatd would hand the nested Hyprland the real seat.
if (hyprland && existsSync("/run/seatd.sock")) {
  console.error("error: seatd runs on this machine; --hyprland is refused so that the nested Hyprland cannot reach the seat");
  process.exit(2);
}

// Short: Hyprland's sockets live under it and a socket path holds at most 107 bytes.
const temp = mkdtempSync("/tmp/nlwl-");
const runtime = process.env.XDG_RUNTIME_DIR;
const socket = `nlwl-${process.pid}`;
const stops = [];
const stopAll = () => { for (const f of stops.splice(0)) { try { f(); } catch {} } };
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => { stopAll(); rmSync(temp, { recursive: true, force: true }); process.exit(1); });

let failed = false;
let stderr = "";
try {
  if (!runtime) throw new Error("XDG_RUNTIME_DIR is not set");
  const busFile = join(temp, "bus");
  const desktopFree = { ...process.env, XDG_SESSION_TYPE: "wayland" };
  for (const k of ["WAYLAND_DISPLAY", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE"]) delete desktopFree[k];
  const mutter = spawn("dbus-run-session", ["--", "sh", "-c",
    `printf '%s' "$DBUS_SESSION_BUS_ADDRESS" > "${busFile}"; exec mutter --headless --wayland --no-x11 --virtual-monitor 1400x900 --wayland-display ${socket}`],
  { env: desktopFree, stdio: "ignore", detached: true });
  stops.push(() => process.kill(-mutter.pid, "SIGTERM"));
  await waitFor("mutter", () => existsSync(join(runtime, socket)) && existsSync(busFile) && readFileSync(busFile, "utf8"), 15000);
  const bus = readFileSync(busFile, "utf8");

  const driver = spawn("python3", ["-I", join(dirname(new URL(import.meta.url).pathname), "lib", "wayland-pointer.py"), bus], { stdio: ["pipe", "pipe", "inherit"] });
  stops.unshift(() => driver.kill("SIGTERM"));
  const answers = [];
  let wake = null;
  createInterface({ input: driver.stdout }).on("line", (l) => { answers.push(l); wake?.(); });
  const answer = async () => { while (!answers.length) await new Promise((r) => { wake = r; }); return answers.shift(); };
  if ((await answer()) !== "ready") throw new Error("the input driver did not start");
  const input = async (line) => {
    driver.stdin.write(line + "\n");
    const a = await answer();
    if (a !== "ok") throw new Error(`input "${line}": ${a}`);
  };

  let display = socket;
  if (hyprland) {
    const dirs = Object.fromEntries(["home", "run", "bin", "config", "data", "state", "cache"].map((d) => [d, join(temp, d)]));
    for (const d of Object.values(dirs)) mkdirSync(d, { recursive: true, mode: 0o700 });
    for (const stub of ["systemctl", "dbus-update-activation-environment"]) {
      writeFileSync(join(dirs.bin, stub), `#!/bin/sh\necho "${stub} $*" >> "${join(temp, "stubs.log")}"\n`, { mode: 0o755 });
    }
    const config = join(dirs.config, "hyprland.lua");
    writeFileSync(config, [
      `hl.monitor({ output = "", mode = "1400x900", position = "0x0", scale = "1" })`,
      `hl.config({`,
      `  general = { gaps_in = 5, gaps_out = 80, border_size = 2, layout = "dwindle" },`,
      `  decoration = { rounding = 0, shadow = { enabled = false }, blur = { enabled = false } },`,
      `  animations = { enabled = false },`,
      `  xwayland = { enabled = false },`,
      `  ecosystem = { no_update_news = true, no_donation_nag = true },`,
      `  misc = { force_default_wallpaper = 0, disable_hyprland_logo = true },`,
      `})`,
    ].join("\n"));
    const hypr = spawn("Hyprland", ["--config", config], {
      env: {
        HOME: dirs.home, PATH: `${dirs.bin}:/usr/bin`, XDG_RUNTIME_DIR: dirs.run, XDG_CONFIG_HOME: dirs.config,
        XDG_DATA_HOME: dirs.data, XDG_STATE_HOME: dirs.state, XDG_CACHE_HOME: dirs.cache, XDG_DATA_DIRS: "/usr/share",
        DBUS_SESSION_BUS_ADDRESS: bus, WAYLAND_DISPLAY: join(runtime, socket), LIBSEAT_BACKEND: "seatd",
        HYPRLAND_NO_SD_VARS: "1", HYPRLAND_NO_SD_NOTIFY: "1", HYPRLAND_NO_SD_TARGET: "1", HYPRLAND_NO_CRASHREPORTER: "1",
        XCURSOR_PATH: "/usr/share/icons", XCURSOR_THEME: "Adwaita", XCURSOR_SIZE: "24",
      },
      stdio: "ignore",
    });
    stops.unshift(() => hypr.kill("SIGTERM"));
    display = join(dirs.run, "wayland-1");
    await waitFor("Hyprland", () => existsSync(display), 15000);
    await sleep(1500);
  }

  const profile = join(temp, "profile");
  mkdirSync(profile);
  // Past the first-run flow.
  writeFileSync(join(profile, "settings.json"), JSON.stringify({ onboarded: true }));
  const env = { ...desktopFree, LD_LIBRARY_PATH: dirname(binary), WAYLAND_DISPLAY: display };
  const browser = spawn(binary, [`--user-data-dir=${profile}`, DEVTOOLS_PORT_SWITCH, "--ozone-platform=wayland", "about:blank"], { env, stdio: ["ignore", "ignore", "pipe"] });
  browser.stderr.on("data", (d) => { stderr += d; });
  const exited = new Promise((r) => browser.on("exit", (code, signal) => r({ code, signal })));
  stops.unshift(() => { if (browser.exitCode === null && browser.signalCode === null) browser.kill("SIGTERM"); });
  const { port } = await ownEndpoint(profile, { running: () => browser.exitCode === null && browser.signalCode === null });
  const uiPages = async () => (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).filter((t) => t.type === "page" && t.title === "Browser UI");
  const ui = new Page((await waitFor("the UI page", async () => (await uiPages())[0], 30000)).webSocketDebuggerUrl);
  await waitFor("the UI state", () => ui.eval("typeof state !== 'undefined' && state.tabs.length === 1"), 15000);
  await ui.eval(`new Promise((r) => cefQuery({ request: JSON.stringify({ cmd: "open_tab", url: "about:blank#second" }), onSuccess: r, onFailure: r }))`);
  await waitFor("a second tab", () => ui.eval("state.tabs.length === 2"), 10000);
  await sleep(1000);

  // Where the window is: the client coordinates the UI page sees under the pointer.
  await ui.eval(`window.__seen = null; document.addEventListener("pointermove", (e) => { window.__seen = [e.clientX, e.clientY]; }, true)`);
  let offset = null;
  for (let y = 100; y <= 800 && !offset; y += 50) {
    for (let x = 20; x <= 1380 && !offset; x += 40) {
      await input(`move ${x} ${y}`);
      await sleep(30);
      const seen = await ui.eval("window.__seen");
      if (seen) offset = [x - seen[0], y - seen[1]];
    }
  }
  if (!offset) throw new Error("the UI page never saw the pointer");
  const second = await ui.eval("state.tabs[1].id");
  const grip = await ui.eval(`(() => { const r = document.querySelector('.list .tab[data-id="${second}"]').getBoundingClientRect(); return [r.left + 16, r.top + r.height / 2]; })()`);
  const from = [Math.round(offset[0] + grip[0]), Math.round(offset[1] + grip[1])];
  // To the edge of the virtual monitor, outside the window.
  const to = direction === "left" ? [1, from[1]] : [from[0], 899];
  await ui.eval(`window.__end = null; document.addEventListener("dragend", (e) => { window.__end = { screen: [e.screenX, e.screenY], window: [screenX, screenY, outerWidth, outerHeight], dropEffect: e.dataTransfer?.dropEffect }; }, true)`);
  const windowsBefore = (await uiPages()).length;
  await input(`move ${from[0]} ${from[1]}`);
  await sleep(200);
  await input("down");
  await sleep(150);
  for (let i = 1; i <= 25; i++) {
    await input(`move ${Math.round(from[0] + ((to[0] - from[0]) * i) / 25)} ${Math.round(from[1] + ((to[1] - from[1]) * i) / 25)}`);
    await sleep(30);
  }
  await sleep(300);
  await input("up");
  const gone = await Promise.race([exited, sleep(4000).then(() => null)]);
  log(`compositor: ${hyprland ? "Hyprland nested in headless mutter" : "headless mutter"}; drag ${direction} from ${from} to ${to} (window's client area at ${offset})`);
  if (gone) {
    failed = true;
    log(`FAIL: the browser exited (${JSON.stringify(gone)})`);
  } else {
    const end = await ui.eval("window.__end");
    const tabs = await ui.eval("state.tabs.length");
    const windows = (await uiPages()).length;
    log(`dragend: ${JSON.stringify(end)}`);
    log(`windows: ${windowsBefore} -> ${windows}; tabs in the first window: ${tabs}`);
    log(windows > windowsBefore && tabs === 1 ? "torn off: the tab moved to a new window" : "not torn off: the tab stayed in its window");
  }
} catch (e) {
  failed = true;
  console.error(`error: ${e.message}`);
} finally {
  stopAll();
  await sleep(1000);
  const lines = stderr.split("\n").filter((l) => /FATAL|Check failed|panicked|error:/.test(l));
  if (lines.length) log(`browser stderr:\n${lines.join("\n")}`);
  // What the nested Hyprland's session setup did: libseat must not have reached logind.
  const hyprLogs = join(temp, "run", "hypr");
  for (const instance of existsSync(hyprLogs) ? readdirSync(hyprLogs) : []) {
    const file = join(hyprLogs, instance, "hyprland.log");
    if (!existsSync(file)) continue;
    const seat = readFileSync(file, "utf8").split("\n").filter((l) => /libseat|logind|take control/i.test(l));
    log(`Hyprland's seat lines:\n${seat.join("\n") || "(none)"}`);
  }
  if (existsSync(join(temp, "stubs.log"))) log(`stubbed commands Hyprland ran:\n${readFileSync(join(temp, "stubs.log"), "utf8")}`);
  rmSync(temp, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
