// Surface latency: how long the menus, the address-bar suggestions, the password dropdown
// and the site cards (everything the UI page draws on the surface over the window) take
// to appear after the input that opens them.
//
// For each kind, `--samples` warm opens in one browser and `--samples` cold opens (the
// first use of the surface after a launch, one launch each). Every open is traced
// (Tracing over the browser's DevTools endpoint, all processes): the UI page and the
// surface mark the steps of the open with `console.timeStamp`, installed over DevTools
// by wrapping `JSON.stringify` and `JSON.parse` in the UI page (see ui-state.mjs), so nothing
// in the browser is changed for the measurement and any build can be compared.
//
// --display x11: on a private Xvfb display (through the e2e harness). The input is real
// (XTEST, sent by xgrab.py) and xgrab.py then reads the opened panel's rectangle of the
// composed screen every few milliseconds. Over the whole rectangle, corners included, it
// reports flashes: pixels showing the plain window background colour that showed
// another colour both before the input and once settled. "first change" is the first
// read whose difference from the screen before the input (inside the panel, 12 px in
// from its edges) reaches 2 % of the difference once settled; "visible" is the first
// read that reaches 20 % with less than 1 % of the rectangle flashing (a plain box is
// not the panel); "end" is the first read from which the rectangle no longer changes.
// --display wayland: on a private headless Weston, which has no input seat and no screen
// reader; the input is DevTools input (`Input.dispatch*Event` on the UI page or the page)
// and only the traced times are available. "visible (trace)" is the end of the first
// frame the window's compositor draws (viz `Display::DrawAndSwap`) after the step that
// lets the panel show (the veil going, or the surface moving onto the window when it has
// no veil); the X11 runs record it next to the pixel times, which calibrates it.
//
// Times are in ms from the input, on CLOCK_MONOTONIC (Chromium's trace clock on Linux,
// Node's hrtime and Python's monotonic clock).
//
// Usage:
//   node tools/bench/surface-latency.mjs [target/debug/browser] --display x11|wayland
//     [--samples 10] [--kinds menu,omnibox,password,shield,lock] [--label <name>]
//     [--out <directory>]
// Writes <directory>/run.json, by default results/<label>-<display>-<date>/run.json. Requires Node.js >= 22, Python 3 with
// numpy, libX11 and libXtst (x11), Xvfb (x11) or weston (wayland).

import { execFile, execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { cpus, loadavg, totalmem } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// ------------------------------------------------------------------ arguments
const args = process.argv.slice(2);
const binaryArg = args[0] && !args[0].startsWith("--") ? args.shift() : "target/debug/browser";
const opts = Object.fromEntries(args.reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []));
const mode = opts.display;
if (mode !== "x11" && mode !== "wayland") throw new Error("--display x11 or --display wayland is required");
const SAMPLES = Number(opts.samples ?? 10);
const KINDS = (opts.kinds ?? "menu,omnibox,password,shield,lock").split(",");
const label = opts.label ?? "surface-latency";
const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, "../..");
// The e2e harness takes the browser from argv[2].
process.argv = [process.argv[0], process.argv[1], resolve(binaryArg)];

const hrUs = () => Number(process.hrtime.bigint() / 1000n);
const median = (xs) => {
  const s = xs.filter((x) => x !== null && Number.isFinite(x)).sort((a, b) => a - b);
  if (!s.length) return null;
  const m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
};
const quantile = (xs, q) => {
  const s = xs.filter((x) => x !== null && Number.isFinite(x)).sort((a, b) => a - b);
  if (!s.length) return null;
  return s[Math.min(s.length - 1, Math.ceil(q * s.length) - 1)];
};
const round = (x) => (x === null || x === undefined ? null : Math.round(x * 10) / 10);

// ------------------------------------------------------------------ display
let weston = null;
let westonInfo = null;
if (mode === "wayland") {
  const runtimeDir = process.env.XDG_RUNTIME_DIR;
  if (!runtimeDir) throw new Error("XDG_RUNTIME_DIR is not set; Weston needs it for its socket");
  const socket = `browser-surface-latency-${process.pid}`;
  let log = "";
  weston = spawn("weston", ["--backend=headless", "--renderer=gl", "--width=1920", "--height=1080",
    "--refresh-rate=60000", `--socket=${socket}`, "--idle-time=0", "--no-config"], { stdio: ["ignore", "pipe", "pipe"] });
  weston.stdout.on("data", (d) => { log += d; });
  weston.stderr.on("data", (d) => { log += d; });
  const end = Date.now() + 15000;
  while (!(existsSync(join(runtimeDir, socket)) && /GL renderer:/.test(log))) {
    if (Date.now() > end) throw new Error(`weston did not start with the GL renderer:\n${log.split("\n").slice(-10).join("\n")}`);
    await new Promise((r) => setTimeout(r, 100));
  }
  // Only the process started here is ever stopped, by its PID.
  process.on("exit", () => { try { process.kill(weston.pid, "SIGTERM"); } catch {} });
  process.env.WAYLAND_DISPLAY = socket;
  delete process.env.DISPLAY;
  process.env.BROWSER_E2E_DISPLAY = "shared";
  westonInfo = {
    compositor: execFileSync("weston", ["--version"]).toString().trim(),
    glRenderer: /GL renderer: (.*)/.exec(log)?.[1].trim() ?? null,
    refreshMilliHz: 60000,
    eglVendorLibraryFilenames: process.env.__EGL_VENDOR_LIBRARY_FILENAMES ?? null,
  };
}

const H = await import("../e2e/lib/harness.mjs");
const F = await import("../e2e/lib/fixtures.mjs");
const { runSuite, check, step, waitFor, sleep, command, uiState, atRest, relaunch } = H;

// ------------------------------------------------------------------ tracing
const CATEGORIES = ["devtools.timeline", "viz", "benchmark", "-*"].join(",");

async function browserSession() {
  const res = await fetch(`http://127.0.0.1:${H.devtoolsPort}/json/version`);
  return new H.Session((await res.json()).webSocketDebuggerUrl);
}

async function startTrace(session) {
  const events = [];
  const onData = (p) => events.push(...p.value);
  const list = session.listeners.get("Tracing.dataCollected") ?? new Set();
  list.add(onData);
  session.listeners.set("Tracing.dataCollected", list);
  await session.send("Tracing.start", { categories: CATEGORIES, transferMode: "ReportEvents" });
  return async () => {
    const done = session.once("Tracing.tracingComplete", 30000);
    await session.send("Tracing.end");
    await done;
    list.delete(onData);
    return events;
  };
}

// ------------------------------------------------------------------ instrumentation
// Marks in the UI page: the input as its documents see it, every command it sends and
// every message it receives (type and length).
const INSTRUMENT_UI = `(() => {
  if (globalThis.__surfaceProbe) return true;
  globalThis.__surfaceProbe = true;
  const mark = (m) => console.timeStamp("sp:" + m);
  // Every command goes through JSON.stringify on its way to cefQuery (bridge.ts), whose
  // property CEF does not let a page replace.
  const stringify = JSON.stringify;
  JSON.stringify = function (value, ...rest) {
    if (value && typeof value.cmd === "string") mark("out:" + value.cmd);
    return stringify.call(this, value, ...rest);
  };
  const parse = JSON.parse;
  JSON.parse = function (text, ...rest) {
    if (typeof text === "string" && text.startsWith('{"type":"')) mark("in:" + text.slice(9, text.indexOf('"', 9)) + ":" + text.length);
    return parse.call(this, text, ...rest);
  };
  for (const t of ["pointerdown", "contextmenu", "keydown"]) document.addEventListener(t, () => mark("input:" + t), true);
  return true;
})()`;

// Marks in the surface: when it is shown (its animations may start) and when the
// animations that started then have finished.
const INSTRUMENT_SURFACE = `(() => {
  if (globalThis.__surfaceProbe) return true;
  globalThis.__surfaceProbe = true;
  const mark = (m) => console.timeStamp("sp:" + m);
  let shown = false;
  new MutationObserver(() => {
    const now = document.body.classList.contains("shown");
    if (now === shown) return;
    shown = now;
    if (!now) return;
    mark("shown");
    requestAnimationFrame(() => {
      mark("shown-frame");
      const running = document.getAnimations().filter((a) => a.playState === "running" && a.effect?.getTiming().iterations !== Infinity);
      Promise.all(running.map((a) => a.finished.catch(() => {}))).then(() => mark("anim-end"));
    });
  }).observe(document.body, { attributes: true, attributeFilter: ["class"] });
  return true;
})()`;

const INSTRUMENT_PAGE = `(() => {
  if (globalThis.__surfaceProbe) return true;
  globalThis.__surfaceProbe = true;
  for (const t of ["pointerdown", "keydown"]) document.addEventListener(t, () => console.timeStamp("sp:input:page-" + t), true);
  return true;
})()`;

async function instrument() {
  await H.ui.eval(INSTRUMENT_UI);
  await H.surf.eval(INSTRUMENT_SURFACE);
}

// ------------------------------------------------------------------ geometry
/** The UI page's view origin in the window and the window's origin on the screen. */
async function origins() {
  const [sx, sy, frame] = await H.ui.eval("[screenX, screenY, outerHeight - innerHeight]");
  return { screen: { x: sx, y: sy }, ui: { x: 0, y: frame } };
}

async function uiRect(selector) {
  await atRest(H.ui);
  const r = await H.ui.call((selector) => {
    const e = document.querySelector(selector);
    if (!e) return null;
    const b = e.getBoundingClientRect();
    return { x: b.x, y: b.y, width: b.width, height: b.height };
  }, selector);
  if (!r) throw new Error(`no ${selector} in the UI page`);
  const o = await origins();
  return { x: r.x + o.ui.x, y: r.y + o.ui.y, width: r.width, height: r.height };
}

/** The drawn panel of the current use, in window coordinates, once the surface is shown. */
const PANEL = {
  menu: ".menu-layer > .menu:not(.closing)",
  omnibox: ".dropdown-layer .suggestions",
  password: ".password-layer .password-card.placed:not(.closing)",
  shield: ".card-layer .site-card.placed:not(.closing)",
  lock: ".card-layer .site-card.placed:not(.closing)",
};
const panelRect = (kind) => H.surf.call((selector) => {
  const e = document.querySelector(selector), place = document.body.dataset.place;
  if (!e || !place || !document.body.classList.contains("shown")) return null;
  const [x, y] = JSON.parse(place), r = e.getBoundingClientRect();
  return { x: x + r.x, y: y + r.y, width: r.width, height: r.height };
}, PANEL[kind]);

const surfaceAway = () => waitFor("surface put away", () => H.surf.eval(`!document.body.dataset.place && !document.body.classList.contains("shown")`), 5000);

// ------------------------------------------------------------------ kinds
// Each kind: `setup` once per browser (puts the browser where the kind can open),
// `input` (where and what), `open` (DevTools input for Wayland), `close`.
let page = null;
let bar = null;
const pageTarget = async (prefix) => {
  page?.close();
  page = await H.shownTarget("the page", (t) => t.type === "page" && t.url.startsWith(prefix));
  await page.eval(INSTRUMENT_PAGE);
  return page;
};
const devtoolsClick = async (session, at, button = "left") => {
  for (const type of ["mousePressed", "mouseReleased"]) {
    await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button, buttons: type === "mousePressed" ? (button === "right" ? 2 : 1) : 0, clickCount: 1 });
  }
};
const devtoolsKey = async (session, key, text) => {
  await session.send("Input.dispatchKeyEvent", { type: "keyDown", key, text, code: key.length === 1 ? `Key${key.toUpperCase()}` : key });
  await session.send("Input.dispatchKeyEvent", { type: "keyUp", key, code: key.length === 1 ? `Key${key.toUpperCase()}` : key });
};
const escape = async () => {
  if (mode === "x11") xdo("key", "Escape");
  else await devtoolsKey(H.surf, "Escape");
};
const xdo = (...a) => execFileSync("xdotool", a.map(String), { env: { ...process.env, ...H.display.env } }).toString();
const focusWindow = () => {
  const [win] = xdo("search", "--onlyvisible", "--pid", H.child.pid).trim().split("\n");
  if (!win) throw new Error("no window of the browser on its display");
  xdo("windowfocus", "--sync", win);
};

const kinds = {
  menu: {
    url: () => `${F.origin}/one.html`,
    setup: async () => {},
    input: async () => {
      const row = await uiRect(".tab.active");
      return { at: { x: row.x + 40, y: row.y + row.height / 2 }, button: 3, exclude: [inflate(row, 2)] };
    },
    open: async (i) => devtoolsClick(H.ui, uiPoint(i.at), "right"),
    close: escape,
  },
  // The suggestions are drawn on the surface only from the top bar (in the sidebar they
  // are part of the UI page), so the address bar moves there for this kind.
  omnibox: {
    url: () => `${F.origin}/one.html`,
    setup: async () => {
      await command({ cmd: "set_address_bar", position: "top" });
      const t = await waitFor("top bar", async () => (await H.targets()).find((t) => t.title === "Browser top bar"));
      bar?.close();
      bar = new H.Session(t.webSocketDebuggerUrl);
      await waitFor("address bar in the top bar", () => bar.eval("!!document.querySelector('.topbar-row .omnibox input')"));
      await bar.eval(INSTRUMENT_PAGE);
    },
    teardown: async () => {
      bar?.close();
      bar = null;
      await command({ cmd: "set_address_bar", position: "sidebar" });
      await waitFor("address bar in the sidebar", () => H.ui.eval("!!document.querySelector('.omnibox input')"));
    },
    input: async () => {
      await command({ cmd: "focus_address_bar" });
      await waitFor("address bar focused", () => bar.eval("document.activeElement?.matches('.omnibox input') ?? false"));
      await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = ""; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
      if (mode === "x11") focusWindow();
      await atRest(bar);
      // The top bar spans the window from its top left corner.
      const field = await bar.eval(`(() => { const b = document.querySelector(".omnibox").getBoundingClientRect(); return { x: b.x, y: b.y, width: b.width, height: b.height }; })()`);
      return { at: { x: field.x + field.width / 2, y: field.y + field.height / 2 }, key: "f", exclude: [inflate(field, 3)], noMove: true };
    },
    open: async () => devtoolsKey(bar, "f", "f"),
    close: async () => {
      await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = ""; i.dispatchEvent(new Event("input", { bubbles: true })); i.blur(); return true; })()`);
    },
  },
  password: {
    url: () => `${F.origin}/signup.html`,
    setup: async () => { await pageTarget(`${F.origin}/signup.html`); },
    input: async () => {
      // Blurred first: the dropdown opens when the field takes the focus.
      await page.eval("document.activeElement?.blur(), true");
      const field = await fieldRect();
      return { at: { x: field.x + field.width / 2, y: field.y + field.height / 2 }, button: 1, exclude: [inflate(field, 4)] };
    },
    open: async () => devtoolsClick(page, await page.call(() => { const r = document.querySelector("#new1").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })),
    close: async () => {
      await escape();
      await page.eval("document.activeElement?.blur(), true");
    },
  },
  shield: {
    url: () => `${F.origin}/one.html`,
    setup: async () => {},
    input: async () => {
      const b = await uiRect(".omnibox .shield");
      return { at: { x: b.x + b.width / 2, y: b.y + b.height / 2 }, button: 1, exclude: [inflate(b, 3)] };
    },
    open: async (i) => devtoolsClick(H.ui, uiPoint(i.at)),
    close: escape,
  },
  lock: {
    url: () => `${F.origin}/one.html`,
    setup: async () => {},
    input: async () => {
      const b = await uiRect(".omnibox .site-button");
      return { at: { x: b.x + b.width / 2, y: b.y + b.height / 2 }, button: 1, exclude: [inflate(b, 3)] };
    },
    open: async (i) => devtoolsClick(H.ui, uiPoint(i.at)),
    close: escape,
  },
};
const inflate = (r, d) => ({ x: r.x - d, y: r.y - d, width: r.width + 2 * d, height: r.height + 2 * d });
let uiOrigin = { x: 0, y: 0 };
const uiPoint = (at) => ({ x: at.x - uiOrigin.x, y: at.y - uiOrigin.y });

/** The signup page's first new-password field, in window coordinates. */
async function fieldRect() {
  const r = await page.call(() => { const b = document.querySelector("#new1").getBoundingClientRect(); return { x: b.x, y: b.y, width: b.width, height: b.height }; });
  // The page's view origin in the window: the tab's view is placed by the browser; the
  // UI state's layout is not exposed, so it is found from the dropdown placed under the
  // field the first time (`pageOffset`, set by `scout`).
  if (!pageOffset) throw new Error("the page's place in the window is not known yet");
  return { x: r.x + pageOffset.x, y: r.y + pageOffset.y, width: r.width, height: r.height };
}
let pageOffset = null;

// ------------------------------------------------------------------ one open
const rects = {};

/** Opens `kind` once (DevTools input), records where its panel is drawn, closes it. */
async function scout(kind) {
  const k = kinds[kind];
  if (kind === "password") {
    await page.eval("document.activeElement?.blur(), true");
    await k.open();
    await waitFor("password dropdown", () => panelRect(kind));
    const field = await H.ui.eval("globalThis.passwordCard?.body?.field ?? null");
    if (!field) throw new Error("the password card has no field");
    const local = await page.call(() => { const b = document.querySelector("#new1").getBoundingClientRect(); return [b.x, b.y]; });
    pageOffset = { x: field[0] - local[0], y: field[1] - local[1] };
  } else {
    const i = await k.input();
    await k.open(i);
  }
  const r = await waitFor(`${kind} drawn`, () => panelRect(kind));
  await atRest(H.surf);
  rects[kind] = await panelRect(kind);
  await k.close();
  await surfaceAway();
  await sleep(300);
  return r;
}

async function openOnce(kind, cold) {
  const k = kinds[kind];
  const i = await k.input();
  const region = rects[kind];
  if (!region) throw new Error(`no place recorded for ${kind}`);
  // Panels have rounded corners and a hairline edge: the comparison leaves 12 px out.
  const inner = { x: region.x + 12, y: region.y + 12, width: region.width - 24, height: region.height - 24 };
  const ground = await H.surf.eval(`(() => { const e = document.createElement("div"); e.style.setProperty("color", "var(--ground)");
    document.body.append(e); const c = getComputedStyle(e).color; e.remove(); return c.match(/\\d+/g).slice(0, 3).map(Number); })()`);
  const stderrBefore = H.stderr.length;
  const session = await browserSession();
  const stop = await startTrace(session);
  await sleep(200);
  let grab = null;
  let t0;
  if (mode === "x11") {
    const s = H.display ? (await origins()).screen : { x: 0, y: 0 };
    const toScreen = (r) => [Math.round(r.x + s.x), Math.round(r.y + s.y), Math.round(r.width), Math.round(r.height)];
    const cfg = {
      display: H.display.env.DISPLAY,
      region: toScreen(region),
      inner: toScreen(inner),
      exclude: i.exclude.map(toScreen),
      ground,
      input: { ...(i.key ? { key: i.key } : { button: i.button }), x: Math.round(i.at.x + s.x), y: Math.round(i.at.y + s.y) },
      baseline_ms: 300,
      duration_ms: 1000,
    };
    if (i.noMove) delete cfg.input.x;
    grab = await new Promise((res, rej) => execFile("python3", ["-I", join(here, "xgrab.py"), JSON.stringify(cfg)],
      { env: { ...process.env, ...H.display.env }, maxBuffer: 64 << 20 }, (e, out, err) => (e ? rej(new Error(`xgrab: ${err || e.message}`)) : res(JSON.parse(out)))));
    t0 = grab.t0;
  } else {
    await sleep(300);
    t0 = hrUs();
    await k.open(i);
    await sleep(1000);
  }
  const drawn = await panelRect(kind);
  const events = await stop();
  session.close();
  const warnings = H.stderr.slice(stderrBefore).split("\n").filter((l) => /^warning:|^error:/.test(l));
  await k.close();
  await surfaceAway().catch(() => {});
  await sleep(400);
  return analyse({ kind, cold, t0, grab, events, warnings, drawn: !!drawn });
}

// ------------------------------------------------------------------ analysis
function analyse({ kind, cold, t0, grab, events, warnings, drawn }) {
  const ms = (ts) => (ts === null || ts === undefined ? null : round((ts - t0) / 1000));
  const marks = events
    .filter((e) => e.name === "TimeStamp" && e.args?.data?.message?.startsWith("sp:") && e.ts >= t0 - 5000)
    .map((e) => ({ m: e.args.data.message.slice(3), ts: e.ts }))
    .sort((a, b) => a.ts - b.ts);
  const first = (re, after = t0 - 5000) => marks.find((x) => re.test(x.m) && x.ts >= after) ?? null;
  const swaps = events
    .filter((e) => e.name === "Display::DrawAndSwap" && e.ph === "X")
    .map((e) => ({ start: e.ts, end: e.ts + (e.dur ?? 0) }))
    .sort((a, b) => a.start - b.start);
  const input = first(/^input:/);
  const surfaceMsg = first(/^in:surface:/);
  const surfaceBytes = surfaceMsg ? Number(surfaceMsg.m.split(":")[2]) : null;
  const showSurface = first(/^out:show_surface/);
  const shown = first(/^shown$/);
  const drawnMsg = first(/^out:surface_drawn/);
  const animEnd = first(/^anim-end$/, shown?.ts ?? t0);
  // The step that lets the panel be seen: the veil going (surface_drawn) when there is
  // one, else the surface moving onto the window (show_surface).
  const gate = drawnMsg ?? showSurface;
  // The browser takes the step in a task of its UI thread after the message arrives, and
  // its compositor commits it on the next BeginFrame: the first frame that can show it is
  // the one drawn for the first BeginFrame that starts after the step.
  const beginFrames = events.filter((e) => e.name === "DisplayScheduler::BeginFrame").map((e) => e.ts).sort((a, b) => a - b);
  const nextBegin = gate ? beginFrames.find((t) => t >= gate.ts) : undefined;
  const swapAfter = nextBegin !== undefined ? swaps.find((s) => s.start >= nextBegin) : null;
  const out = {
    kind, cold, drawn,
    stages: {
      inputInUi: ms(input?.ts),
      opened: ms(first(/^out:(open_menu|suggest|open_site_card)/)?.ts),
      cardIn: ms(first(/^in:(site_card|password_card):/)?.ts),
      stateIn: ms(first(/^in:state:/, input?.ts ?? t0)?.ts),
      layoutOut: ms(first(/^out:(layout_menu|place_dropdown|layout_site_card|layout_password_card)/, input?.ts ?? t0)?.ts),
      surfaceIn: ms(surfaceMsg?.ts),
      showSurfaceOut: ms(showSurface?.ts),
      shown: ms(shown?.ts),
      surfaceDrawnOut: ms(drawnMsg?.ts),
      visibleTrace: ms(swapAfter?.end),
      animEnd: ms(animEnd?.ts),
    },
    surfaceBytes,
    warnings,
  };
  if (grab) {
    const f = grab.frames;
    const settled = f.length ? f[f.length - 1] : null;
    const threshold = settled ? settled[1] * 0.2 : Infinity;
    const visible = settled && settled[1] >= 2 ? f.find((x) => x[1] >= threshold && (x[3] ?? 0) < 0.01) : null;
    const changed = settled && settled[1] >= 2 ? f.find((x) => x[1] >= settled[1] * 0.02) : null;
    let endIndex = f.length - 1;
    while (endIndex > 0 && f[endIndex - 1][2] === settled[2]) endIndex--;
    const readGap = f.length > 1 ? median(f.slice(1).map((x, n) => x[0] - f[n][0])) / 1000 : null;
    // The largest step back of the difference before the panel settles, relative to the
    // settled difference: an opening panel only ever moves towards its final look.
    let drop = 0;
    for (let n = 1; n <= endIndex; n++) drop = Math.max(drop, f[n - 1][1] - f[n][1]);
    out.pixels = {
      firstChange: ms(changed?.[0]),
      visible: ms(visible?.[0]),
      end: settled && settled[1] >= 2 ? ms(f[endIndex][0]) : null,
      settledDiff: settled?.[1] ?? null,
      flash: Math.max(0, ...f.map((x) => x[3] ?? 0)),
      stepBack: settled && settled[1] > 0 ? round((drop / settled[1]) * 100) : null,
      reads: f.length,
      readGapMs: round(readGap),
      inputSendMs: round((grab.t1 - grab.t0) / 1000),
    };
  }
  return out;
}

// ------------------------------------------------------------------ run
const samples = [];
const environment = () => ({
  kernel: execFileSync("uname", ["-r"]).toString().trim(),
  cpu: cpus()[0]?.model ?? null,
  cpus: cpus().length,
  ramGiB: Math.round(totalmem() / 2 ** 30),
  loadavg: loadavg(),
  commit: execFileSync("git", ["rev-parse", "HEAD"], { cwd: repo }).toString().trim(),
  dirty: execFileSync("git", ["status", "--porcelain", "--untracked-files=no"], { cwd: repo }).toString().trim() !== "",
  binary: binaryArg,
  display: mode === "x11" ? { mode, server: H.display?.name ?? null } : { mode, ...westonInfo },
  node: process.version,
});

/** Waits until the memory benchmark of other runs on this machine is not running. */
async function quietMachine() {
  for (;;) {
    try {
      execFileSync("pgrep", ["-x", "nlmeasure"]);
    } catch {
      return;
    }
    console.log("waiting for nlmeasure to finish");
    await sleep(30000);
  }
}

async function freshLaunch(url) {
  await quietMachine();
  if (H.child.exitCode === null && H.child.signalCode === null) {
    await command({ cmd: "close_window" }).catch(() => {});
    await Promise.race([H.exited, sleep(15000)]);
  }
  if (H.child.exitCode === null && H.child.signalCode === null) throw new Error("the browser did not exit");
  await relaunch(url);
  await waitFor("page loaded", async () => !(await uiState()).loading && (await uiState()).url.startsWith(url.split("?")[0]), 20000);
  // Startup work (filter lists, the first frames) settles before the open is timed.
  await sleep(3000);
  await instrument();
  uiOrigin = (await origins()).ui;
}

const env = {};
const plan = [
  step(async () => {
    env.before = environment();
    await instrument();
    uiOrigin = (await origins()).ui;
  }),
];
for (const kind of KINDS) {
  plan.push(check(`${kind}: warm x${SAMPLES}`, async () => {
    await command({ cmd: "navigate", input: kinds[kind].url() });
    await waitFor("page loaded", async () => !(await uiState()).loading && (await uiState()).url === kinds[kind].url(), 20000);
    await sleep(500);
    await kinds[kind].setup();
    await scout(kind);
    // One more open before the samples: the first use after a navigation is not warm.
    await scout(kind);
    for (let n = 0; n < SAMPLES; n++) {
      samples.push(await openOnce(kind, false));
      const s = samples.at(-1);
      console.log(`${kind} warm ${n + 1}: ${JSON.stringify({ ...s.stages, px: s.pixels?.visible, pxEnd: s.pixels?.end })}`);
    }
    await kinds[kind].teardown?.();
  }, 600000));
}
for (const kind of KINDS) {
  plan.push(check(`${kind}: cold x${SAMPLES}`, async () => {
    for (let n = 0; n < SAMPLES; n++) {
      await freshLaunch(kinds[kind].url());
      await kinds[kind].setup();
      samples.push(await openOnce(kind, true));
      const s = samples.at(-1);
      console.log(`${kind} cold ${n + 1}: ${JSON.stringify({ ...s.stages, px: s.pixels?.visible, pxEnd: s.pixels?.end })}`);
    }
    await kinds[kind].teardown?.();
  }, 1200000));
}
plan.push(step(async () => {
  env.after = { loadavg: loadavg() };
  const summary = {};
  for (const kind of KINDS) {
    for (const cold of [false, true]) {
      const set = samples.filter((s) => s.kind === kind && s.cold === cold);
      if (!set.length) continue;
      const fields = [...Object.keys(set[0].stages).map((k) => ["stages", k]), ...(set[0].pixels ? ["firstChange", "visible", "end", "flash", "stepBack"].map((k) => ["pixels", k]) : [])];
      summary[`${kind} ${cold ? "cold" : "warm"}`] = Object.fromEntries(fields.map(([g, k]) => {
        const xs = set.map((s) => s[g][k]);
        return [`${g === "pixels" ? "px." : ""}${k}`, { median: round(median(xs)), p90: round(quantile(xs, 0.9)), min: round(Math.min(...xs.filter((x) => x !== null))), max: round(Math.max(...xs.filter((x) => x !== null))), n: xs.filter((x) => x !== null).length }];
      }));
      summary[`${kind} ${cold ? "cold" : "warm"}`].surfaceBytes = median(set.map((s) => s.surfaceBytes));
      summary[`${kind} ${cold ? "cold" : "warm"}`].warnings = set.flatMap((s) => s.warnings).length;
    }
  }
  const date = new Date().toISOString().slice(0, 10);
  const dir = opts.out ? resolve(opts.out) : join(repo, "results", `${label}-${mode}-${date}`);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "run.json"), `${JSON.stringify({ label, mode, samplesPerKind: SAMPLES, kinds: KINDS, environment: env, rects, summary, samples }, null, 1)}\n`);
  console.log(`wrote ${join(dir, "run.json")}`);
  for (const [k, v] of Object.entries(summary)) {
    console.log(`${k}: visible(px) ${v["px.visible"]?.median ?? "-"} end(px) ${v["px.end"]?.median ?? "-"} flash(max) ${v["px.flash"]?.max ?? "-"} step-back(max %) ${v["px.stepBack"]?.max ?? "-"} visible(trace) ${v.visibleTrace.median} anim-end ${v.animEnd.median} warnings ${v.warnings}`);
  }
}));
await runSuite(plan);
