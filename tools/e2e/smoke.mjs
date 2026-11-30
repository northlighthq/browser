// End-to-end smoke test: launches the browser on a throwaway profile, drives the
// UI page and the tabs through the DevTools protocol, and checks the results.
//
// Usage: node tools/e2e/smoke.mjs [path/to/browser]
// On Windows pass the bundled browser.exe (see tools/windows/bundle.sh).
// Requires Node.js >= 22 (built-in WebSocket and fetch).

import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";

const binary = resolve(process.argv[2] ?? "target/debug/browser");
const devtoolsPort = 9300 + Math.floor(Math.random() * 500);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---------------------------------------------------------------- fixtures
const pages = {
  "/one.html": "<!doctype html><title>Fixture One</title><p>one</p>",
  "/two.html": "<!doctype html><title>Fixture Two</title><p>two</p>",
  "/form.html": "<!doctype html><title>Fixture Form</title><input id=f>",
  "/find.html": "<!doctype html><title>Fixture Find</title><p>needle hay needle hay needle</p>",
  "/menu.html": `<!doctype html><title>Fixture Menu</title><style>body{margin:0;font:16px sans-serif}
    a,textarea,p{display:block;margin:12px}</style><a id=l href="/two.html">a link</a>
    <textarea id=t rows=2></textarea><p id=p>plain words</p>`,
  // An ad-network ping that EasyList blocks (adsbygoogle.js itself has an exception).
  // A blocked request rejects at once; an allowed one resolves with an opaque response.
  "/ads.html": `<!doctype html><title>Fixture Ads</title><script>window.adState = "pending";
    fetch("https://pagead2.googlesyndication.com/pagead/ping?e=1", { method: "POST", mode: "no-cors" })
      .then(() => { window.adState = "loaded"; }, () => { window.adState = "blocked"; });</script>`,
};
const server = createServer((req, res) => {
  if (req.url === "/report.txt") {
    res.writeHead(200, { "content-type": "text/plain", "content-disposition": 'attachment; filename="../report.txt"' });
    res.end("downloaded content");
    return;
  }
  if (req.url === "/doc.pdf") {
    res.writeHead(200, { "content-type": "application/pdf" });
    res.end("%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n" +
      "3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n");
    return;
  }
  const body = pages[req.url];
  res.writeHead(body ? 200 : 404, { "content-type": "text/html" });
  res.end(body ?? "not found");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

// ---------------------------------------------------------------- browser
const profile = mkdtempSync(join(tmpdir(), "browser-e2e-"));
// On Windows the browser saves to the user's Downloads known folder, which no environment
// variable redirects; the test then uses that folder and removes only what it downloaded.
const windows = process.platform === "win32";
const downloads = windows ? join(homedir(), "Downloads") : mkdtempSync(join(tmpdir(), "browser-e2e-downloads-"));
const downloadsBefore = new Set(existsSync(downloads) ? readdirSync(downloads) : []);
const child = spawn(
  binary,
  [`--user-data-dir=${profile}`, `--remote-debugging-port=${devtoolsPort}`, `${origin}/one.html`],
  { env: { ...process.env, LD_LIBRARY_PATH: dirname(binary), XDG_DOWNLOAD_DIR: downloads }, stdio: ["ignore", "ignore", "pipe"] },
);
let stderr = "";
child.stderr.on("data", (d) => { stderr += d; });
const exited = new Promise((r) => child.on("exit", (code, signal) => r({ code, signal })));
const launchedAt = Date.now();

async function allTargets() {
  const res = await fetch(`http://127.0.0.1:${devtoolsPort}/json/list`);
  return res.json();
}

async function targets() {
  return (await allTargets()).filter((t) => t.type === "page");
}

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

class Session {
  constructor(url) {
    this.ws = new WebSocket(url);
    this.id = 0;
    this.pending = new Map();
    this.listeners = new Map();
    this.ws.onmessage = (e) => {
      const msg = JSON.parse(e.data);
      if (msg.method) for (const f of [...(this.listeners.get(msg.method) ?? [])]) f(msg.params);
      const p = this.pending.get(msg.id);
      if (p) {
        this.pending.delete(msg.id);
        msg.error ? p.reject(new Error(msg.error.message)) : p.resolve(msg.result);
      }
    };
    this.open = new Promise((r, j) => { this.ws.onopen = r; this.ws.onerror = j; });
  }
  async send(method, params = {}) {
    await this.open;
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  async eval(expression, userGesture = false) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
    return r.result.value;
  }
  /** The next event `method`. */
  once(method) {
    return new Promise((resolve) => {
      const list = this.listeners.get(method) ?? new Set();
      const f = (params) => { list.delete(f); resolve(params); };
      list.add(f);
      this.listeners.set(method, list);
    });
  }
  close() { this.ws.close(); }
}

const results = [];
async function check(name, fn) {
  try {
    await fn();
    results.push([name, "PASS"]);
  } catch (e) {
    results.push([name, `FAIL: ${e.message}`]);
  }
}

let ui;
let adDiagnostic = "";
const uiState = async () => JSON.parse(await ui.eval("JSON.stringify(state)"));
const command = (cmd) =>
  ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
            onSuccess: r, onFailure: (c, m) => r("ERR " + c + " " + m) }))`);
// Context menus: the open menu is part of the state, whether the UI page draws it or it
// is native (pages, the divider, the compact sidebar). DevTools cannot click native
// menus, so their items are chosen through the command the UI page sends.
const findItem = (items, label) => {
  for (const item of items) {
    if (item.kind === "action" && item.label === label) return item;
    const found = item.kind === "submenu" && findItem(item.items, label);
    if (found) return found;
  }
  return null;
};
const labelsOf = (items) => items.flatMap((i) => (i.kind === "separator" ? [] : i.kind === "submenu" ? [i.label, ...labelsOf(i.items)] : [i.label]));
const openMenu = (context) => waitFor(`${context} menu`, async () => { const m = (await uiState()).menu; return m?.context === context ? m : null; });
const menuClosed = () => waitFor("menu closed", async () => (await uiState()).menu === null);
const chooseItem = async (menu, label) => {
  const item = findItem(menu.items, label);
  if (!item) throw new Error(`no "${label}" in ${JSON.stringify(labelsOf(menu.items))}`);
  if (!item.enabled) throw new Error(`"${label}" is disabled`);
  await command({ cmd: "choose_menu_item", menu: menu.token, item: item.id });
  await menuClosed();
};
/** The centre of the first element matching `selector` in a session's page, scrolled into view. */
const centerOf = (session, selector) => session.eval(`(() => { const e = document.querySelector(${JSON.stringify(selector)});
  if (!e) return null; e.scrollIntoView({ block: "nearest" });
  const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
const rightClick = async (session, at) => {
  if (!at) throw new Error("nothing to right-click");
  for (const type of ["mousePressed", "mouseReleased"]) {
    await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "right", buttons: type === "mousePressed" ? 2 : 0, clickCount: 1 });
  }
};
const KEY_CODES = { Escape: 27, ArrowDown: 40, ArrowRight: 39, t: 84 };
const press = async (session, key) => {
  for (const type of ["keyDown", "keyUp"]) {
    await session.send("Input.dispatchKeyEvent", { type, key, code: key.length === 1 ? `Key${key.toUpperCase()}` : key, windowsVirtualKeyCode: KEY_CODES[key] });
  }
};

const activeTitle = async () => {
  const s = await uiState();
  return s.tabs.find((t) => t.id === s.active)?.title;
};

try {
  const uiTarget = await waitFor("UI target", async () => (await targets()).find((t) => t.title === "Browser UI"));
  ui = new Session(uiTarget.webSocketDebuggerUrl);

  await check("first tab loads the start URL", async () => {
    await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
  });

  await check("no component extension worker runs (Gemini in Chrome)", async () => {
    // Without the switch the worker starts within seconds and stops after 30 s idle.
    await sleep(Math.max(0, launchedAt + 6000 - Date.now()));
    const workers = (await allTargets()).filter((t) => t.url.startsWith("chrome-extension://") && t.type !== "iframe");
    if (workers.length) throw new Error(`running: ${workers.map((t) => `${t.type} ${t.url}`).join(", ")}`);
  });

  await check("address bar input navigates and enables back", async () => {
    await command({ cmd: "navigate", input: `127.0.0.1:${server.address().port}/two.html` });
    await waitFor("title Two", async () => (await activeTitle()) === "Fixture Two");
    await waitFor("canGoBack", async () => (await uiState()).canGoBack === true);
  });

  await check("back and forward", async () => {
    await command({ cmd: "back" });
    await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
    await command({ cmd: "forward" });
    await waitFor("title Two", async () => (await activeTitle()) === "Fixture Two");
  });

  await check("new tab opens next to the active tab and becomes active", async () => {
    const before = await uiState();
    await command({ cmd: "new_tab" });
    // The tab is added and then activated; states pushed in between show it inactive.
    await waitFor("the new tab, active", async () => {
      const s = await uiState();
      return s.tabs.length === 2 && s.active !== before.active;
    });
    await command({ cmd: "navigate", input: `${origin}/one.html` });
    await waitFor("title One in new tab", async () => (await activeTitle()) === "Fixture One");
  });

  await check("switching tabs", async () => {
    const s = await uiState();
    const other = s.tabs.find((t) => t.id !== s.active);
    await command({ cmd: "activate", id: other.id, focus: true });
    await waitFor("activation", async () => (await uiState()).active === other.id);
    await command({ cmd: "next_tab" });
    await waitFor("cycled", async () => (await uiState()).active === s.active);
  });

  // A press on a tab row activates it at once but must not move the keyboard focus to
  // the page until the button is released: moving it releases the press's mouse capture
  // and cancels a drag that starts with it. (DevTools input bypasses native capture, so
  // the drag check below passes either way; this check catches the focus change.)
  const tabRows = () => ui.eval(`[...document.querySelectorAll(".tab")].map((e) => {
    const r = e.getBoundingClientRect(); return { id: +e.dataset.id, x: r.x + r.width / 2, y: r.y + r.height / 2, h: r.height }; })`);
  const mouse = (type, x, y) => ui.send("Input.dispatchMouseEvent",
    { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });

  // Tab drags are native (HTML drag and drop). DevTools intercepts the drag the press
  // starts and replays it as drag events, so no system drag session is needed.
  // A point may carry `rest` (ms) to stay there, for actions that run on resting, or be
  // a function that finds it when the drag gets there (after such an action).
  const nativeDrag = async (from, to, { via = [] } = {}) => {
    await ui.send("Input.setInterceptDrags", { enabled: true });
    const intercepted = ui.once("Input.dragIntercepted");
    await mouse("mousePressed", from.x, from.y);
    for (let i = 1; i <= 4; i++) await mouse("mouseMoved", from.x, from.y + i * 3);
    const { data } = await Promise.race([intercepted, sleep(3000).then(() => { throw new Error("no drag started"); })]);
    const dragEvent = (type, p) => ui.send("Input.dispatchDragEvent", { type, x: p.x, y: p.y, data });
    await dragEvent("dragEnter", from);
    let last = from;
    for (const step of [...via, to]) {
      last = typeof step === "function" ? await step() : step;
      await dragEvent("dragOver", last);
      if (last.rest) await sleep(last.rest);
    }
    await dragEvent("dragOver", last);
    await dragEvent("drop", last);
    await mouse("mouseReleased", last.x, last.y);
    await ui.send("Input.setInterceptDrags", { enabled: false });
  };

  await check("pressing a tab keeps the focus in the UI until release", async () => {
    const s = await uiState();
    const other = (await tabRows()).find((r) => r.id !== s.active);
    // Focus changes requested by earlier checks are applied asynchronously; start from a
    // UI focus that has held for a while.
    let settled = false;
    for (let attempt = 0; attempt < 5 && !settled; attempt++) {
      await command({ cmd: "focus_address_bar" });
      await waitFor("UI focused", () => ui.eval("document.hasFocus()"));
      await sleep(500);
      settled = await ui.eval("document.hasFocus()");
    }
    if (!settled) throw new Error("the UI never kept the focus for 500 ms");
    await mouse("mousePressed", other.x, other.y);
    await waitFor("activated on press", async () => (await uiState()).active === other.id);
    await sleep(300);
    const focusedWhilePressed = await ui.eval("document.hasFocus()");
    await mouse("mouseReleased", other.x, other.y);
    if (!focusedWhilePressed) throw new Error("the page took the focus while the button was still down");
    await waitFor("page focused after release", async () => !(await ui.eval("document.hasFocus()")));
    // Later checks rely on the previously active tab.
    await command({ cmd: "activate", id: s.active, focus: true });
    await waitFor("previous tab active", async () => (await uiState()).active === s.active);
  });

  await check("dragging a tab reorders it", async () => {
    const start = await uiState();
    const before = start.tabs.map((t) => t.id);
    const rows = await tabRows();
    const [first, last] = [rows[0], rows.at(-1)];
    if (rows.length < 2) throw new Error("needs two tabs");
    await nativeDrag(first, { x: last.x, y: last.y + last.h * 0.3 });
    const want = [...before.slice(1), before[0]].join(",");
    await waitFor(`order ${want}`, async () => (await uiState()).tabs.map((t) => t.id).join(",") === want);
    // Later checks rely on the original order and active tab (the press activated the
    // dragged one).
    await command({ cmd: "move_tab", id: before[0], before: before[1], workspace: null, group: null });
    await waitFor("order restored", async () => (await uiState()).tabs.map((t) => t.id).join(",") === before.join(","));
    await command({ cmd: "activate", id: start.active, focus: true });
    await waitFor("previous tab active", async () => (await uiState()).active === start.active);
  });

  await check("rows hold still while a dragged tab rests over them", async () => {
    // The landing place comes from the layout, not from the element under the pointer,
    // so the row that makes room does not slide away and back (flicker) on every event.
    const startActive = (await uiState()).active;
    const rows = await tabRows();
    const [first, last] = [rows[0], rows.at(-1)];
    if (rows.length < 2) throw new Error("needs two tabs");
    await ui.send("Input.setInterceptDrags", { enabled: true });
    const intercepted = ui.once("Input.dragIntercepted");
    await mouse("mousePressed", first.x, first.y);
    for (let i = 1; i <= 4; i++) await mouse("mouseMoved", first.x, first.y + i * 3);
    const { data } = await intercepted;
    const point = { x: last.x, y: last.y - last.h * 0.25 };
    const seen = [];
    await ui.send("Input.dispatchDragEvent", { type: "dragEnter", x: first.x, y: first.y, data });
    for (let i = 0; i < 6; i++) {
      await ui.send("Input.dispatchDragEvent", { type: "dragOver", x: point.x, y: point.y, data });
      await sleep(60);
      seen.push(await ui.eval(`[...document.querySelectorAll(".tabs > .row.shift-down")].map((e) => e.dataset.id ?? e.dataset.group).join()`));
    }
    await ui.send("Input.dispatchDragEvent", { type: "dragCancel", x: point.x, y: point.y, data });
    await mouse("mouseReleased", point.x, point.y);
    await ui.send("Input.setInterceptDrags", { enabled: false });
    // Later checks rely on the previously active tab (the press activated the dragged one).
    await command({ cmd: "activate", id: startActive, focus: true });
    await waitFor("previous tab active", async () => (await uiState()).active === startActive);
    if (new Set(seen).size !== 1 || seen[0] === "") throw new Error(`rows moved between events: ${JSON.stringify(seen)}`);
  });

  await check("a tab can be pinned and unpinned", async () => {
    const id = (await uiState()).active;
    const pinned = (want) => async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === want;
    await command({ cmd: "set_pinned", id, pinned: true });
    await waitFor("pinned", pinned(true));
    await command({ cmd: "set_pinned", id, pinned: false });
    await waitFor("not pinned", pinned(false));
  });

  await check("tabs can be reordered and pinned tabs stay first", async () => {
    const ids = async () => (await uiState()).tabs.map((t) => t.id);
    const [a, b] = await ids();
    await command({ cmd: "move_tab", id: b, before: a, workspace: null, group: null });
    await waitFor("b before a", async () => (await ids()).join() === [b, a].join());
    await command({ cmd: "move_tab", id: b, before: null, workspace: null, group: null });
    await waitFor("b last", async () => (await ids()).join() === [a, b].join());
    // Pinning the last tab moves it to the front; it cannot be moved behind unpinned tabs.
    await command({ cmd: "set_pinned", id: b, pinned: true });
    await waitFor("pinned b first", async () => (await ids()).join() === [b, a].join());
    await command({ cmd: "move_tab", id: b, before: null, workspace: null, group: null });
    await sleep(300);
    if ((await ids()).join() !== [b, a].join()) throw new Error("a pinned tab moved behind an unpinned one");
    await command({ cmd: "set_pinned", id: b, pinned: false });
    await waitFor("b unpinned", async () => (await uiState()).tabs.every((t) => !t.pinned));
  });

  await check("closing the active tab selects a neighbour", async () => {
    await command({ cmd: "close_tab", id: null });
    await waitFor("1 tab", async () => (await uiState()).tabs.length === 1);
    await waitFor("title Two", async () => (await activeTitle()) === "Fixture Two");
  });

  await check("window.open from a page opens a tab", async () => {
    const page = (await targets()).find((t) => t.url.startsWith(`${origin}/two.html`));
    const s = new Session(page.webSocketDebuggerUrl);
    await s.eval(`window.open("${origin}/one.html"); true`, true);
    s.close();
    await waitFor("2 tabs", async () => (await uiState()).tabs.length === 2);
    await waitFor("popup title", async () => (await activeTitle()) === "Fixture One");
  });

  await check("unreachable address shows the error page and keeps the URL", async () => {
    await command({ cmd: "navigate", input: "http://127.0.0.1:1/" });
    await waitFor("url kept", async () => (await uiState()).url === "http://127.0.0.1:1/");
    await waitFor("error page", async () =>
      (await targets()).some((t) => t.title === "Page not available"));
  });

  await check("web content cannot reach the UI bridge", async () => {
    const page = (await targets()).find((t) => t.url.startsWith(origin));
    const s = new Session(page.webSocketDebuggerUrl);
    const type = await s.eval("typeof window.cefQuery");
    s.close();
    if (type !== "undefined") throw new Error(`cefQuery is ${type} in web content`);
  });

  await check("known ad scripts are blocked (downloads EasyList)", async () => {
    // The filter lists are fetched on first start; reload until the engine is ready.
    await waitFor("ad script blocked", async () => {
      await command({ cmd: "navigate", input: `${origin}/ads.html` });
      await sleep(1500);
      const page = (await targets()).find((t) => t.url === `${origin}/ads.html`);
      if (!page) return false;
      const s = new Session(page.webSocketDebuggerUrl);
      const state = await s.eval("window.adState");
      s.close();
      if (state !== "blocked") {
        adDiagnostic = `adState=${state}, engine cache ${
          existsSync(join(profile, "filter-lists", "engine.dat")) ? "present" : "missing"}`;
      }
      return state === "blocked";
    }, 45000).catch((e) => { throw new Error(`${e.message}; ${adDiagnostic}`); });
  });

  const adState = async () => {
    await command({ cmd: "navigate", input: `${origin}/ads.html` });
    await sleep(1500);
    const page = (await targets()).find((t) => t.url === `${origin}/ads.html`);
    const s = new Session(page.webSocketDebuggerUrl);
    const state = await s.eval("window.adState");
    s.close();
    return state;
  };

  await check("turning ad blocking off lets the ad through, and on blocks it again", async () => {
    await command({ cmd: "set_ad_blocking", enabled: false });
    await waitFor("loaded with blocking off", async () => (await adState()) === "loaded", 15000);
    await command({ cmd: "set_ad_blocking", enabled: true });
    await waitFor("blocked again", async () => (await adState()) === "blocked", 15000);
  });

  await check("settings open over the window, change the search engine and the download folder", async () => {
    await command({ cmd: "set_settings_open", open: true });
    await waitFor("settings shown", async () => (await uiState()).settingsOpen && (await ui.eval("!!document.querySelector('.settings')")));
    await command({ cmd: "set_search_engine", engine: "startpage" });
    await waitFor("engine", async () => (await uiState()).settings.search === "startpage");
    const dir = join(profile, "my-downloads");
    await command({ cmd: "set_download_dir", path: dir });
    await waitFor("folder", async () => { const st = (await uiState()).settings; return st.customDownloadDir && st.downloadDir === dir; });
    // A relative folder is refused (commands run asynchronously; the refusal is logged).
    await command({ cmd: "set_download_dir", path: "relative/dir" });
    await waitFor("refusal logged", () => stderr.includes("cannot save downloads in relative/dir"));
    if ((await uiState()).settings.downloadDir !== dir) throw new Error("folder changed after a refusal");
    const saved = await waitFor("saved", () => {
      try { const j = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); return j.search === "startpage" && j.download_dir === dir && j; } catch { return null; }
    });
    if (!saved.ad_blocking) throw new Error("ad blocking saved as off");
    await command({ cmd: "set_settings_open", open: false });
    await waitFor("settings closed", async () => !(await uiState()).settingsOpen && (await ui.eval("!!document.querySelector('.tabs')")));
    await command({ cmd: "navigate", input: "settings test" });
    await waitFor("searched with the chosen engine", async () => (await uiState()).url.startsWith("https://www.startpage.com/do/search?q=settings+test"));
    await command({ cmd: "set_download_dir", path: null });
    await command({ cmd: "set_search_engine", engine: "duck_duck_go" });
    await waitFor("restored", async () => { const st = (await uiState()).settings; return st.search === "duck_duck_go" && !st.customDownloadDir; });
  });

  await check("federated sign-in (FedCM) is not exposed to pages", async () => {
    const page = (await targets()).find((t) => t.url.startsWith(origin));
    const s = new Session(page.webSocketDebuggerUrl);
    const type = await s.eval("typeof window.IdentityCredential");
    s.close();
    if (type !== "undefined") throw new Error(`IdentityCredential is ${type}`);
  });

  await check("PDFs open in the built-in viewer", async () => {
    await command({ cmd: "navigate", input: `${origin}/doc.pdf` });
    await waitFor("PDF viewer frame", async () =>
      (await allTargets()).some((t) => t.url.startsWith("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/")));
  });

  await check("new tabs show the new tab page with an empty address", async () => {
    const before = (await uiState()).tabs.length;
    await command({ cmd: "new_tab" });
    await waitFor("new tab page", async () => (await targets()).some((t) => t.title === "New tab"));
    const s = await uiState();
    if (s.tabs.length !== before + 1) throw new Error("no tab was added");
    if (s.url !== "about:blank") throw new Error(`address is ${s.url}`);
    await command({ cmd: "close_tab", id: null });
    await waitFor("tab closed", async () => (await uiState()).tabs.length === before);
  });

  await check("find in page counts and steps through matches", async () => {
    await command({ cmd: "navigate", input: `${origin}/find.html` });
    await waitFor("find page", async () => (await activeTitle()) === "Fixture Find");
    await command({ cmd: "find", text: "needle", forward: true, next: false });
    await waitFor("3 matches", async () => (await uiState()).find?.count === 3);
    const first = (await uiState()).find.current;
    await command({ cmd: "find", text: "needle", forward: true, next: true });
    await waitFor("next match", async () => (await uiState()).find?.current === (first % 3) + 1);
    await command({ cmd: "stop_find" });
    await waitFor("find closed", async () => (await uiState()).find === null);
  });

  await check("zoom steps through presets and resets", async () => {
    await command({ cmd: "zoom_in" });
    await waitFor("110%", async () => (await uiState()).zoom === 110);
    await command({ cmd: "zoom_out" });
    await command({ cmd: "zoom_out" });
    await waitFor("90%", async () => (await uiState()).zoom === 90);
    await command({ cmd: "zoom_reset" });
    await waitFor("100%", async () => (await uiState()).zoom === 100);
  });

  await check("a closed tab can be reopened", async () => {
    const url = `${origin}/one.html`;
    await command({ cmd: "open_tab", url });
    await waitFor("tab opened", async () => (await uiState()).tabs.some((t) => t.url === url));
    const id = (await uiState()).tabs.find((t) => t.url === url).id;
    await command({ cmd: "close_tab", id });
    await waitFor("tab closed", async () => !(await uiState()).tabs.some((t) => t.url === url));
    await command({ cmd: "reopen_closed_tab" });
    await waitFor("tab reopened", async () => (await uiState()).tabs.some((t) => t.url === url));
    await command({ cmd: "close_tab", id: (await uiState()).tabs.find((t) => t.url === url).id });
    await waitFor("reopened tab closed", async () => !(await uiState()).tabs.some((t) => t.url === url));
  });

  await check("page dialogs are asked in the browser UI and answered", async () => {
    await command({ cmd: "navigate", input: `${origin}/one.html` });
    await waitFor("page", async () => (await activeTitle()) === "Fixture One");
    const page = (await targets()).find((t) => t.url === `${origin}/one.html`);
    const s = new Session(page.webSocketDebuggerUrl);
    // confirm() blocks the page until answered, so it runs after this call returns.
    await s.eval(`setTimeout(() => { window.answer = confirm("Proceed?"); }, 0); true`);
    const prompt = await waitFor("confirm shown", async () => (await uiState()).prompt);
    if (prompt.kind !== "confirm" || prompt.message !== "Proceed?" || prompt.origin !== origin) {
      throw new Error(`unexpected prompt ${JSON.stringify(prompt)}`);
    }
    await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "" });
    await waitFor("prompt gone", async () => (await uiState()).prompt === null);
    const answer = await waitFor("answer", async () => (await s.eval("window.answer")) !== undefined && s.eval("window.answer"));
    s.close();
    if (answer !== true) throw new Error(`confirm returned ${answer}`);
  });

  await check("permission requests are asked and can be blocked", async () => {
    const page = (await targets()).find((t) => t.url === `${origin}/one.html`);
    const s = new Session(page.webSocketDebuggerUrl);
    await s.eval(`navigator.geolocation.getCurrentPosition(
      () => { window.geo = "granted"; }, (e) => { window.geo = "error " + e.code; }); true`);
    const prompt = await waitFor("permission shown", async () => (await uiState()).prompt);
    if (prompt.kind !== "permission" || prompt.message !== "know your location") {
      throw new Error(`unexpected prompt ${JSON.stringify(prompt)}`);
    }
    await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "" });
    // PERMISSION_DENIED is error code 1.
    const geo = await waitFor("denied", async () => s.eval("window.geo"));
    s.close();
    if (geo !== "error 1") throw new Error(`geolocation ended with ${geo}`);
  });

  await check("the sidebar can be compacted and widened", async () => {
    await command({ cmd: "set_compact", compact: true });
    await waitFor("compact", async () => (await uiState()).compact === true);
    if (!(await ui.eval("document.body.classList.contains('compact')"))) throw new Error("UI not compact");
    await command({ cmd: "set_compact", compact: false });
    await waitFor("wide", async () => (await uiState()).compact === false);
  });

  await check("workspaces keep their own tabs", async () => {
    const first = (await uiState()).activeWorkspace;
    const before = (await uiState()).tabs.length;
    await command({ cmd: "new_workspace" });
    // As above, wait for the state in which the new tab is active in the new workspace.
    const s = await waitFor("new workspace with its new tab active", async () => {
      const st = await uiState();
      const active = st.tabs.find((t) => t.id === st.active);
      return st.activeWorkspace !== first && st.tabs.length === before + 1 && active?.workspace === st.activeWorkspace ? st : null;
    });
    const fresh = s.tabs.find((t) => t.id === s.active);
    await command({ cmd: "next_tab" });
    await sleep(300);
    if ((await uiState()).active !== fresh.id) throw new Error("Ctrl+Tab left the workspace");
    await command({ cmd: "rename_workspace", id: s.activeWorkspace, name: "  Re\nsearch  " });
    await waitFor("renamed", async () =>
      (await uiState()).workspaces.find((w) => w.id === s.activeWorkspace)?.name === "Re search");
    // Alt+1 is the first workspace; an index past the last one does nothing.
    await command({ cmd: "switch_workspace_at", index: 99 });
    await sleep(300);
    if ((await uiState()).activeWorkspace !== s.activeWorkspace) throw new Error("index 99 switched workspace");
    await command({ cmd: "switch_workspace_at", index: 0 });
    await waitFor("back to first", async () => {
      const st = await uiState();
      return st.activeWorkspace === first && st.tabs.find((t) => t.id === st.active)?.workspace === first;
    });
    await command({ cmd: "close_tab", id: fresh.id });
    await waitFor("tab closed", async () => (await uiState()).tabs.length === before);
  });

  await check("built-in widgets show the clock and the session", async () => {
    const labels = await ui.eval(
      "[...document.querySelectorAll('.widgets .widget')].map((w) => w.getAttribute('aria-label')).join()");
    if (!labels.includes("Clock") || !labels.includes("Session")) throw new Error(`widgets: ${labels}`);
    const time = await ui.eval("document.querySelector('.widgets .clock-time').textContent");
    if (!/\d/.test(time)) throw new Error(`clock shows ${time}`);
  });

  await check("a tab's context menu pins it into the tile grid", async () => {
    const id = (await uiState()).active;
    await ui.eval(`document.querySelector('.tab[data-id="${id}"]').dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, clientX: 40, clientY: 200 })); true`);
    await waitFor("menu", async () => ui.eval("!!document.querySelector('.menu')"));
    await ui.eval(`[...document.querySelectorAll('.menu-item')].find((b) => b.textContent === "Pin tab").click(); true`);
    await waitFor("pinned", async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === true);
    await waitFor("tile", async () => ui.eval("!!document.querySelector('.pinned-grid .tile')"));
    await waitFor("menu closed", async () => !(await ui.eval("!!document.querySelector('.menu')")), 1000);
    await command({ cmd: "set_pinned", id, pinned: false });
    await waitFor("unpinned", async () => (await uiState()).tabs.every((t) => !t.pinned));
  });

  await check("every part of the sidebar opens its own menu, inside the window", async () => {
    const surfaces = [
      [".tab.active", "tab"],
      [".new-tab", "new_tab_row"],
      [".switch", "workspace"],
      [".switch.more", "switcher"],
      [".omnibox input", "address_bar"],
      [".footer", "sidebar_empty"],
    ];
    for (const [selector, context] of surfaces) {
      await rightClick(ui, await centerOf(ui, selector));
      const menu = await openMenu(context);
      if (menu.native) throw new Error(`the ${context} menu is native in the wide sidebar`);
      const drawn = await waitFor(`${context} menu drawn`, () => ui.eval(`(() => { const m = document.querySelector(".menu:not(.closing)");
        if (!m) return null; const r = m.getBoundingClientRect();
        return r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight ? m.getAttribute("role") : "cut off"; })()`));
      if (drawn !== "menu") throw new Error(`${context} menu: ${drawn}`);
      await press(ui, "Escape");
      await menuClosed();
      await waitFor(`${context} menu gone`, async () => !(await ui.eval("!!document.querySelector('.menu')")));
    }
  });

  await check("menus are driven from the keyboard, with submenus", async () => {
    // No pointer position: opened as with the menu key, the first row highlighted.
    await ui.eval(`document.querySelector(".footer").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); true`);
    await openMenu("sidebar_empty");
    const activeLabel = (panel) => ui.eval(`document.querySelector(${JSON.stringify(panel)} + " .menu-item.active .menu-text")?.textContent ?? null`);
    if ((await waitFor("first row", () => activeLabel(".menu"))) !== "New tab") throw new Error("first row not highlighted");
    if (!(await ui.eval("document.activeElement.matches('.menu')"))) throw new Error("focus did not move into the menu");
    await press(ui, "t");
    if ((await activeLabel(".menu")) !== "Theme") throw new Error("type-ahead did not reach Theme");
    await press(ui, "ArrowRight");
    const sub = await waitFor("submenu", () => ui.eval(`(() => { const s = document.querySelector(".menu.sub"); if (!s) return null;
      return [...s.querySelectorAll(".menu-item")].map((i) => i.getAttribute("role") + ":" + i.getAttribute("aria-checked")); })()`));
    if (sub.length !== 3 || !sub.every((r) => r.startsWith("menuitemradio:")) || sub.filter((r) => r.endsWith("true")).length !== 1) {
      throw new Error(`theme choices: ${JSON.stringify(sub)}`);
    }
    if ((await activeLabel(".menu.sub")) !== "Follow the system") throw new Error("submenu opened without its first row");
    await press(ui, "Escape");
    await waitFor("submenu closed", async () => !(await ui.eval("!!document.querySelector('.menu.sub')")) && (await activeLabel(".menu")) === "Theme");
    await press(ui, "Escape");
    await menuClosed();
  });

  await check("menus in the compact sidebar are native, so nothing cuts them off", async () => {
    await command({ cmd: "set_compact", compact: true });
    await waitFor("compact", async () => (await uiState()).compact && (await ui.eval("innerWidth")) < 100);
    const id = (await uiState()).active;
    await rightClick(ui, await centerOf(ui, `.tab[data-id="${id}"]`));
    const menu = await openMenu("tab");
    if (!menu.native) throw new Error("drawn inside the 52 px sidebar");
    // Give the UI page time to draw it, which it must not do.
    await sleep(300);
    if (await ui.eval("!!document.querySelector('.menu:not(.closing)')")) throw new Error("the UI page drew it as well");
    if (!(await ui.eval(`document.querySelector('.tab[data-id="${id}"]').classList.contains("menu-target")`))) throw new Error("its tab is not marked");
    await chooseItem(menu, "Pin tab");
    await waitFor("pinned", async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === true);
    await command({ cmd: "set_pinned", id, pinned: false });
    await command({ cmd: "set_compact", compact: false });
    await waitFor("wide again", async () => !(await uiState()).compact && (await ui.eval("innerWidth")) > 100);
  });

  await check("settings items have menus with their choices", async () => {
    try {
      await settingsMenus();
    } finally {
      // Leave the window as the next checks expect it, whatever failed.
      await command({ cmd: "set_settings_open", open: false });
      await command({ cmd: "set_search_engine", engine: "duck_duck_go" });
    }
  });
  async function settingsMenus() {
    await command({ cmd: "set_settings_open", open: true });
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Search")).click(); true`);
    await waitFor("engine item", () => ui.eval(`!!document.querySelector('[data-setting="search/engine"] > *')`));
    await rightClick(ui, await centerOf(ui, '[data-setting="search/engine"] > *'));
    const menu = await openMenu("setting");
    const brave = findItem(menu.items, "Brave Search");
    if (!brave?.radio || menu.native) throw new Error(`engine menu: ${JSON.stringify(labelsOf(menu.items))}`);
    // Chosen with a click on the drawn menu, as a user does.
    await waitFor("drawn", () => ui.eval(`!!document.querySelector(".menu")`));
    await ui.eval(`[...document.querySelectorAll(".menu .menu-item")].find((i) => i.textContent === "Brave Search").click(); true`);
    await waitFor("engine chosen", async () => (await uiState()).settings.search === "brave");
    await rightClick(ui, await centerOf(ui, ".settings-title"));
    const view = await openMenu("settings");
    await chooseItem(view, "Close settings");
    await waitFor("settings closed", async () => !(await uiState()).settingsOpen);
  }

  await check("pages get the browser's menus, never Chromium's", async () => {
    const url = `${origin}/menu.html`;
    await command({ cmd: "open_tab", url });
    const target = await waitFor("menu page", async () => (await targets()).find((x) => x.url === url));
    const tab = await waitFor("menu tab active", async () => { const st = await uiState(); return st.url === url && st.active; });
    const page = new Session(target.webSocketDebuggerUrl);
    try {
      await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
      const linked = async () => (await uiState()).tabs.filter((x) => x.url === `${origin}/two.html`).length;
      const before = await linked();
      await rightClick(page, await centerOf(page, "#l"));
      let menu = await openMenu("link");
      if (!menu.native) throw new Error("page menus are native");
      const placeholder = findItem(menu.items, "Open link in private tab");
      if (!placeholder || placeholder.enabled) throw new Error("the private tab entry is missing or enabled");
      if (!findItem(menu.items, "Inspect")) throw new Error("no Inspect on a throwaway profile");
      await chooseItem(menu, "Open link in new tab");
      await waitFor("link opened in a new tab", async () => (await linked()) === before + 1);
      await command({ cmd: "activate", id: tab, focus: true });
      await waitFor("back on the menu page", async () => (await uiState()).active === tab);

      // "Copy link address" goes through the UI page to the clipboard; pasting it into
      // the page's text field proves it arrived.
      await rightClick(page, await centerOf(page, "#l"));
      await chooseItem(await openMenu("link"), "Copy link address");
      await page.eval("document.getElementById('t').focus(); true");
      for (const type of ["keyDown", "keyUp"]) {
        await page.send("Input.dispatchKeyEvent", { type, key: "v", code: "KeyV", windowsVirtualKeyCode: 86, modifiers: 2, commands: type === "keyDown" ? ["paste"] : [] });
      }
      await waitFor("link address pasted", async () => (await page.eval("document.getElementById('t').value")) === `${origin}/two.html`);

      // A text field: editing entries, run on the page by the browser.
      await rightClick(page, await centerOf(page, "#t"));
      menu = await openMenu("editable");
      for (const label of ["Undo", "Cut", "Copy", "Paste", "Select all"]) {
        if (!findItem(menu.items, label)) throw new Error(`no ${label}: ${JSON.stringify(labelsOf(menu.items))}`);
      }
      await chooseItem(menu, "Select all");
      await waitFor("all selected", () => page.eval("(() => { const t = document.getElementById('t'); return t.selectionStart === 0 && t.selectionEnd === t.value.length && t.value.length > 0; })()"));

      // Selected text offers a search with the chosen engine.
      await page.eval("getSelection().selectAllChildren(document.getElementById('p')); true");
      await rightClick(page, await centerOf(page, "#p"));
      menu = await openMenu("selection");
      if (!findItem(menu.items, "Search DuckDuckGo for “plain words”")) throw new Error(JSON.stringify(labelsOf(menu.items)));
      await command({ cmd: "close_menu", menu: menu.token });
      await menuClosed();

      // The page itself.
      await page.eval("getSelection().removeAllRanges(); true");
      await rightClick(page, { x: 300, y: 5 });
      menu = await openMenu("page");
      for (const label of ["Back", "Forward", "Reload", "Copy page address"]) {
        if (!findItem(menu.items, label)) throw new Error(`no ${label}: ${JSON.stringify(labelsOf(menu.items))}`);
      }
      await command({ cmd: "close_menu", menu: menu.token });
      await menuClosed();
    } finally {
      page.close();
    }
    for (const t of (await uiState()).tabs.filter((x) => x.url === url || x.url === `${origin}/two.html`)) await command({ cmd: "close_tab", id: t.id });
  });

  await check("the address bar's menu copies the address and pastes it to go there", async () => {
    const url = `${origin}/one.html`;
    await command({ cmd: "navigate", input: url });
    await waitFor("fixture shown", async () => (await uiState()).url === url);
    await rightClick(ui, await centerOf(ui, ".omnibox input"));
    await chooseItem(await openMenu("address_bar"), "Copy page address");
    await command({ cmd: "navigate", input: `${origin}/two.html` });
    await waitFor("elsewhere", async () => (await uiState()).url === `${origin}/two.html`);
    // Paste and go: the browser pastes into the focused address bar, then the UI page
    // goes to what was pasted.
    await rightClick(ui, await centerOf(ui, ".omnibox input"));
    await chooseItem(await openMenu("address_bar"), "Paste and go");
    await waitFor("back at the copied address", async () => (await uiState()).url === url);
  });

  await check("split view shows a second tab and can be closed", async () => {
    const url = `${origin}/two.html?split`;
    await command({ cmd: "open_tab", url });
    const other = await waitFor("second tab", async () => (await uiState()).tabs.find((t) => t.url === url));
    const main = (await uiState()).tabs.find((t) => t.id !== other.id && t.workspace === other.workspace);
    await command({ cmd: "activate", id: main.id, focus: true });
    await command({ cmd: "split_with", id: other.id });
    await waitFor("split", async () => {
      const st = await uiState();
      return st.split === other.id && st.active === main.id;
    });
    // The divider is a small browser that exists only in split view.
    const dividerTarget = await waitFor("divider", async () => (await targets()).find((t) => t.title === "Split divider"));
    const divider = new Session(dividerTarget.webSocketDebuggerUrl);
    const ask = (request) => divider.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(request))},
      onSuccess: () => r("ok"), onFailure: (c) => r("ERR " + c) }))`);
    const width = async (u) => {
      const t = (await targets()).find((x) => x.url === u);
      const page = new Session(t.webSocketDebuggerUrl);
      const w = await page.eval("innerWidth");
      page.close();
      return w;
    };
    const mainUrl = (await uiState()).tabs.find((t) => t.id === main.id).url;
    // Dragging the divider far to the left gives the left page the smallest share.
    if ((await ask({ cmd: "drag_split", screen_x: -100000 })) !== "ok") throw new Error("drag refused");
    await waitFor("left page narrower", async () => (await width(mainUrl)) < (await width(url)) * 0.5);
    // Double-click (null) puts it back in the middle.
    await ask({ cmd: "drag_split", screen_x: null });
    await waitFor("halves", async () => Math.abs((await width(mainUrl)) - (await width(url))) <= 4);
    // The divider's menu is opened by the browser: its own bridge may only move the split.
    await ask({ cmd: "drag_split", screen_x: -100000 });
    await waitFor("left page narrower again", async () => (await width(mainUrl)) < (await width(url)) * 0.5);
    await rightClick(divider, await divider.eval("({ x: innerWidth / 2, y: innerHeight / 2 })"));
    const dividerMenu = await openMenu("divider");
    if (!dividerMenu.native) throw new Error("the divider menu is not native");
    await chooseItem(dividerMenu, "Center the divider");
    await waitFor("halves from the menu", async () => Math.abs((await width(mainUrl)) - (await width(url))) <= 4);
    // The divider may only move the split: anything else is refused.
    const tabs = (await uiState()).tabs.length;
    const refused = await ask({ cmd: "new_tab" });
    divider.close();
    if (refused !== "ERR 403") throw new Error(`divider sent another command: ${refused}`);
    await sleep(300);
    if ((await uiState()).tabs.length !== tabs) throw new Error("the divider opened a tab");
    await command({ cmd: "close_split" });
    await waitFor("no split", async () => (await uiState()).split === null);
    await waitFor("divider gone", async () => !(await targets()).some((t) => t.title === "Split divider"));
    await command({ cmd: "close_tab", id: other.id });
    await waitFor("tab closed", async () => !(await uiState()).tabs.some((t) => t.id === other.id));
  });

  await check("address-bar suggestions come from this session's pages", async () => {
    await command({ cmd: "suggest", input: "fixture find" });
    const found = await waitFor("suggestion", async () => (await uiState()).suggestions.find((s) => s.url === `${origin}/find.html`));
    if (found.title !== "Fixture Find") throw new Error(`unexpected suggestion ${JSON.stringify(found)}`);
    await command({ cmd: "suggest", input: "" });
    await waitFor("no suggestions", async () => (await uiState()).suggestions.length === 0);
  });

  await check("the light theme can be switched on and off and is saved", async () => {
    const file = join(profile, "settings.json");
    await command({ cmd: "set_theme", light: true });
    await waitFor("light", async () => (await uiState()).light === true);
    if (!(await ui.eval("document.body.classList.contains('light')"))) throw new Error("UI not light");
    await waitFor("settings saved", async () => existsSync(file) && JSON.parse(readFileSync(file, "utf8")).light === true);
    await command({ cmd: "set_theme", light: false });
    await waitFor("dark", async () => (await uiState()).light === false);
  });

  await check("the UI page cannot be navigated away", async () => {
    await ui.eval(`location.href = "${origin}/one.html"; true`);
    await sleep(800);
    const uiTargets = (await targets()).filter((t) => t.title === "Browser UI");
    if (uiTargets.length !== 1) throw new Error("UI page was replaced");
  });

  await check("javascript: in the address bar becomes a search", async () => {
    await command({ cmd: "navigate", input: "javascript:alert(1)" });
    await waitFor("search url", async () => (await uiState()).url.includes("duckduckgo.com/?q=javascript"));
  });

  await check("downloads are saved with a sanitized name", async () => {
    await command({ cmd: "navigate", input: `${origin}/report.txt` });
    const file = await waitFor("downloaded file", async () => {
      const done = readdirSync(downloads).filter((f) => !f.endsWith(".crdownload") && !downloadsBefore.has(f));
      return done.length ? join(downloads, done[0]) : null;
    });
    if (!file.endsWith("_report.txt") && !file.endsWith("report.txt")) throw new Error(`unexpected name ${file}`);
    if (existsSync(join(downloads, "..", "report.txt"))) throw new Error("file escaped the download directory");
    if (readFileSync(file, "utf8") !== "downloaded content") throw new Error("wrong content");
    const name = basename(file);
    await waitFor("download listed in the UI", async () =>
      (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
    // Each download has a menu in the downloads sheet.
    await ui.eval(`document.querySelector('.footer button[aria-label="Downloads"]').click(); true`);
    await waitFor("sheet", () => ui.eval("!!document.querySelector('[data-download]')"));
    // The sheet slides in: aim at the row once it has arrived.
    await waitFor("sheet in place", () => ui.eval("!document.querySelector('.sheet.downloads').getAnimations({ subtree: true }).length"));
    await rightClick(ui, await centerOf(ui, "[data-download]"));
    const menu = await openMenu("download");
    for (const label of ["Copy file name", "Show in folder"]) {
      if (!findItem(menu.items, label)) throw new Error(`no ${label}: ${JSON.stringify(labelsOf(menu.items))}`);
    }
    if (findItem(menu.items, "Cancel download")) throw new Error("a finished download offers to cancel");
    await press(ui, "Escape");
    await menuClosed();
    await press(ui, "Escape");
    await waitFor("sheet closed", async () => !(await ui.eval("!!document.querySelector('.sheet.downloads')")));
  });

  // Groups and workspaces, driven through commands and real pointer drags.
  const shownIn = (st, w) => st.tabs.filter((t) => t.workspace === w && !t.pinned);
  // The element is scrolled into view first: DevTools only delivers input inside the
  // viewport, and a tiling compositor may give the window little room.
  const rectOf = (selector) => ui.eval(`(() => { const e = document.querySelector(${JSON.stringify(selector)});
    if (!e) return null; e.scrollIntoView({ block: "nearest" });
    const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2, h: r.height }; })()`);

  await check("tabs can be grouped, renamed, collapsed and ungrouped", async () => {
    let st = await uiState();
    if (shownIn(st, st.activeWorkspace).length < 2) await command({ cmd: "open_tab", url: `${origin}/two.html` });
    st = await waitFor("two tabs", async () => { const x = await uiState(); return shownIn(x, x.activeWorkspace).length >= 2 ? x : null; });
    const [a, b] = shownIn(st, st.activeWorkspace);
    await command({ cmd: "new_group", tab: a.id });
    const g = await waitFor("group", async () => { const x = await uiState(); const t = x.tabs.find((t) => t.id === a.id); return t.group !== null && x.groups.find((gr) => gr.id === t.group); });
    await command({ cmd: "rename_group", id: g.id, name: "  Research\n\t notes " });
    await waitFor("cleaned name", async () => (await uiState()).groups.find((x) => x.id === g.id)?.name === "Research notes");
    await waitFor("header drawn", () => ui.eval(`!!document.querySelector('.group-header[data-group="${g.id}"]')`));
    // Drag the other tab onto the lower half of the header: it joins the group.
    const header = await rectOf(`.group-header[data-group="${g.id}"]`);
    const row = await rectOf(`.tab[data-id="${b.id}"]`);
    await nativeDrag(row, { x: header.x, y: header.y + header.h * 0.3 });
    await waitFor("joined by drag", async () => (await uiState()).tabs.find((t) => t.id === b.id)?.group === g.id);
    // Rows below a group glide when it collapses instead of jumping (captureRows).
    await command({ cmd: "open_tab", url: `${origin}/one.html` });
    await waitFor("a tab below the group", async () => shownIn(await uiState(), st.activeWorkspace).length >= 3);
    await sleep(500);
    await command({ cmd: "set_group_collapsed", id: g.id, collapsed: true });
    await waitFor("collapsed", async () => (await uiState()).groups.find((x) => x.id === g.id)?.collapsed === true);
    await waitFor("rows glide", () => ui.eval(`document.getAnimations().some((a) => a.effect?.target?.matches?.(".tabs > .row"))`), 2000);
    // The header's menu changes the colour (an item of its Color submenu).
    await rightClick(ui, await rectOf(`.group-header[data-group="${g.id}"]`));
    const groupMenu = await openMenu("group");
    const color = g.color === "purple" ? "blue" : "purple";
    await chooseItem(groupMenu, color === "purple" ? "Purple" : "Blue");
    await waitFor("coloured from the menu", async () => (await uiState()).groups.find((x) => x.id === g.id)?.color === color);
    await command({ cmd: "ungroup", id: g.id });
    await waitFor("ungrouped", async () => { const x = await uiState(); return x.groups.length === 0 && x.tabs.every((t) => t.group === null); });
  });

  let reading;
  await check("workspaces can be created, restyled, renamed and reordered, and are kept on disk", async () => {
    const before = await uiState();
    await command({ cmd: "new_workspace" });
    const id = await waitFor("new workspace", async () => { const x = await uiState(); return x.workspaces.length === before.workspaces.length + 1 && x.activeWorkspace; });
    await command({ cmd: "style_workspace", id, icon: "code", color: "purple" });
    await command({ cmd: "rename_workspace", id, name: "Reading" });
    await command({ cmd: "move_workspace", id, before: before.workspaces[0].id });
    reading = await waitFor("styled, renamed, first", async () => {
      const w = (await uiState()).workspaces;
      return w[0].id === id && w[0].name === "Reading" && w[0].icon === "code" && w[0].color === "purple" && w[0];
    });
    const saved = await waitFor("settings.json", () => {
      try { return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); } catch { return null; }
    });
    const kept = saved.workspaces?.find((w) => w.name === "Reading");
    if (!kept || kept.icon !== "code" || kept.color !== "purple") throw new Error(`not kept: ${JSON.stringify(saved)}`);
    if (JSON.stringify(saved).includes("http")) throw new Error("settings.json holds browsing data");
    // "Rename workspace…" in its menu opens the workspaces sheet with the name editable.
    await rightClick(ui, await rectOf(`.switch[data-workspace="${id}"]`));
    await chooseItem(await openMenu("workspace"), "Rename workspace…");
    await waitFor("name editable", () => ui.eval(`!!document.querySelector('.space-row[data-workspace="${id}"] .inline-edit')`));
    await press(ui, "Escape");
    await press(ui, "Escape");
    await waitFor("sheet closed", async () => !(await ui.eval("!!document.querySelector('.spaces-sheet')")));
  });

  await check("a dragged tab moves to the workspace it is dropped on, or the one it rests on", async () => {
    if (!reading) throw new Error("needs the workspace from the previous check");
    const main = (await uiState()).workspaces.find((w) => w.id !== reading.id);
    await command({ cmd: "switch_workspace", id: main.id, focus: true });
    let st = await waitFor("main shown", async () => { const x = await uiState(); return x.activeWorkspace === main.id && shownIn(x, main.id).length >= 2 ? x : null; });
    const [first, second] = shownIn(st, main.id);
    // Drop on the workspace button: the tab moves there and the workspace stays.
    await nativeDrag(await rectOf(`.tab[data-id="${first.id}"]`), await rectOf(`.switch[aria-label="Reading"]`));
    await waitFor("moved by drop", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === first.id)?.workspace === reading.id && x.activeWorkspace === main.id; });
    // Rest on it: the workspace opens during the drag, then the tab lands in its list.
    const from = await rectOf(`.tab[data-id="${second.id}"]`);
    const sw = await rectOf(`.switch[aria-label="Reading"]`);
    // Resting shows Reading's tabs in the sidebar; the tab lands on one of its rows.
    const readingRow = async () => {
      const ids = (await uiState()).tabs.filter((t) => t.workspace === reading.id).map((t) => t.id);
      const row = await rectOf(`.tab[data-id="${ids[0]}"]`);
      if (!row) throw new Error("resting on the workspace did not show its tabs");
      return { x: row.x, y: row.y + row.h * 0.3 };
    };
    await nativeDrag(from, readingRow, { via: [{ ...sw, rest: 900 }] });
    await waitFor("landed in the list, and the workspace opened", async () => {
      const x = await uiState();
      return x.tabs.find((t) => t.id === second.id)?.workspace === reading.id && x.activeWorkspace === reading.id;
    });
  });

  await check("deleting a workspace closes its tabs", async () => {
    if (!reading) throw new Error("needs the workspace from the previous checks");
    await command({ cmd: "delete_workspace", id: reading.id });
    await waitFor("gone with its tabs", async () => {
      const x = await uiState();
      return !x.workspaces.some((w) => w.id === reading.id) && !x.tabs.some((t) => t.workspace === reading.id) && x.active !== null;
    });
  });

  await check("closing every tab exits the browser cleanly", async () => {
    for (const tab of (await uiState()).tabs) await command({ cmd: "close_tab", id: tab.id });
    const { code, signal } = await Promise.race([exited, sleep(8000).then(() => ({ code: "timeout" }))]);
    if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
  });
} catch (e) {
  results.push(["harness", `FAIL: ${e.message}`]);
} finally {
  ui?.close();
  if (child.exitCode === null) child.kill("SIGTERM");
  server.close();
  rmSync(profile, { recursive: true, force: true });
  if (windows) {
    for (const f of readdirSync(downloads).filter((f) => !downloadsBefore.has(f))) rmSync(join(downloads, f), { force: true });
  } else {
    rmSync(downloads, { recursive: true, force: true });
  }
}

let failed = 0;
for (const [name, status] of results) {
  if (status !== "PASS") failed++;
  console.log(`${status.padEnd(6).slice(0, 4)}  ${name}${status === "PASS" ? "" : `\n      ${status}`}`);
}
const errors = stderr.split("\n").filter((l) => /^error:|^warning:|:ERROR:/.test(l) && !/portal\.Secret/.test(l));
if (errors.length) console.log(`\nstderr errors:\n  ${errors.join("\n  ")}`);
console.log(`\n${results.length - failed}/${results.length} passed`);
process.exit(failed ? 1 : 0);
