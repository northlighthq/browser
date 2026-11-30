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
  [`--user-data-dir=${profile}`, `--remote-debugging-port=${devtoolsPort}`, "--log-events", `${origin}/one.html`],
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
    if (await ui.eval("!!document.querySelector('.menu')")) throw new Error("menu stayed open");
    await command({ cmd: "set_pinned", id, pinned: false });
    await waitFor("unpinned", async () => (await uiState()).tabs.every((t) => !t.pinned));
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

  // ------------------------------------------------------------ events, keymap, gestures
  const loggedEvents = () => stderr.split("\n").filter((l) => l.startsWith("event: ")).map((l) => JSON.parse(l.slice(7)));
  // The active tab, showing a fixture page, for checks that send input to a page.
  const fixturePage = async () => {
    await command({ cmd: "navigate", input: `${origin}/one.html` });
    await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
    const target = await waitFor("its target", async () => (await targets()).find((t) => t.url.startsWith(origin)));
    return new Session(target.webSocketDebuggerUrl);
  };

  await check("events are logged, without addresses or titles", async () => {
    const events = loggedEvents();
    const kinds = new Set(events.map((e) => e.kind));
    for (const kind of ["browser.started", "tab.created", "tab.activated", "tab.closed", "navigation.committed", "tab.loaded", "workspace.created", "settings.changed"]) {
      if (!kinds.has(kind)) throw new Error(`no ${kind} event in ${[...kinds].join(", ")}`);
    }
    // The log holds low- and medium-grade capabilities only: locations are redacted.
    const located = events.filter((e) => e.location);
    if (!located.length || located.some((e) => e.location.url !== null || e.location.origin !== null || e.location.title !== null)) {
      throw new Error("an event carried a location");
    }
    const leaked = stderr.split("\n").filter((l) => l.startsWith("event: ") && l.includes("127.0.0.1"));
    if (leaked.length) throw new Error(`addresses in the event log: ${leaked[0]}`);
  });

  const key = async (target, type, windowsVirtualKeyCode, modifiers) =>
    target.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode, nativeVirtualKeyCode: windowsVirtualKeyCode, modifiers });
  // DevTools modifiers: Alt 1, Ctrl 2, Shift 8.
  const press = async (target, code, modifiers) => {
    await key(target, "rawKeyDown", code, modifiers);
    await key(target, "keyUp", code, modifiers);
  };
  const shortcutOf = async (action) => (await uiState()).shortcuts.find((x) => x.action === action);

  await check("shortcuts are recorded in the settings, run, conflict, and are saved", async () => {
    await command({ cmd: "set_settings_open", open: true });
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Shortcuts")).click(), 1`);
    await waitFor("shortcut rows", () => ui.eval("document.querySelectorAll('.shortcut').length >= 20"));
    if (!(await ui.eval(`[...document.querySelectorAll(".shortcut")].some((r) => r.textContent.includes("New tab") && r.querySelector("kbd"))`))) {
      throw new Error("New tab shows no key caps");
    }
    // The + button of "Compact sidebar on or off" waits for keys; Escape cancels.
    const plus = `[...document.querySelectorAll(".shortcut")].find((r) => r.textContent.includes("Compact sidebar")).querySelector(".chord-add")`;
    await ui.eval(`${plus}.click(), 1`);
    await waitFor("recording", async () => (await uiState()).recording === "toggle_compact" && (await ui.eval("!!document.querySelector('.chord-listening')")));
    await press(ui, 0x1b, 0);
    await waitFor("cancelled", async () => (await uiState()).recording === null);
    // Recorded keys are taken by the browser, even a chord that is already bound...
    const tabsBefore = (await uiState()).tabs.length;
    await ui.eval(`${plus}.click(), 1`);
    await waitFor("recording again", async () => (await uiState()).recording === "toggle_compact");
    await press(ui, 0x54, 2); // Ctrl+T, New tab's
    const notice = await waitFor("conflict", async () => (await uiState()).shortcutNotice);
    if (notice.conflict !== "new_tab" || notice.chord !== "Ctrl+T") throw new Error(`notice ${JSON.stringify(notice)}`);
    if ((await uiState()).tabs.length !== tabsBefore) throw new Error("Ctrl+T opened a tab while recording");
    // ...and a free chord is bound.
    await ui.eval(`${plus}.click(), 1`);
    await waitFor("recording a third time", async () => (await uiState()).recording === "toggle_compact");
    await press(ui, 0x4b, 3); // Ctrl+Alt+K
    await waitFor("bound", async () => (await shortcutOf("toggle_compact"))?.chords.includes("Ctrl+Alt+K"));
    await waitFor("saved", () => {
      try { return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).shortcuts?.toggle_compact?.includes("Ctrl+Alt+K"); } catch { return false; }
    });
    await command({ cmd: "set_settings_open", open: false });
    await waitFor("settings closed", async () => !(await uiState()).settingsOpen);
    // The new chord runs its action, in a page too.
    const page = await fixturePage();
    await press(page, 0x4b, 3);
    await waitFor("compact by shortcut", async () => (await uiState()).compact === true);
    await press(ui, 0x4b, 3);
    await waitFor("wide by shortcut", async () => (await uiState()).compact === false);
    page.close();
    // A typing key is refused; a chord taken from another action with replace moves it.
    await command({ cmd: "bind_shortcut", action: "home", chord: "Q", replace: false });
    await waitFor("refused", async () => (await uiState()).shortcutNotice?.reason?.includes("types text"));
    await command({ cmd: "bind_shortcut", action: "home", chord: "Ctrl+Alt+K", replace: true });
    await waitFor("moved", async () => (await shortcutOf("home"))?.chords.includes("Ctrl+Alt+K") && !(await shortcutOf("toggle_compact"))?.chords.includes("Ctrl+Alt+K"));
    await command({ cmd: "reset_shortcuts", action: null });
    await waitFor("defaults", async () => (await uiState()).shortcuts.every((x) => !x.customized));
    if ((await shortcutOf("new_tab")).chords.join() !== "Ctrl+T") throw new Error("New tab lost Ctrl+T");
    const events = loggedEvents().filter((e) => e.kind === "settings.changed" && e.setting === "shortcuts");
    if (!events.length) throw new Error("no settings.changed event for shortcuts");
  });

  // The list's empty space below the last row, in UI page coordinates.
  const emptySpace = () => ui.eval(`(() => {
    const list = document.querySelector(".list").getBoundingClientRect();
    const rows = [...document.querySelectorAll(".list .row")].map((r) => r.getBoundingClientRect().bottom);
    const bottom = Math.max(list.top, ...rows);
    return { x: list.left + list.width / 2, y: (bottom + list.bottom) / 2, room: list.bottom - bottom };
  })()`);
  const click = async (target, p, button, clickCount = 1) => {
    await target.send("Input.dispatchMouseEvent", { type: "mousePressed", x: p.x, y: p.y, button, clickCount, buttons: button === "middle" ? 4 : 1 });
    await target.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: p.x, y: p.y, button, clickCount, buttons: 0 });
  };
  // Puts text on the system clipboard from the UI page, inside a real (DevTools) input
  // event, as Chromium requires; the press lands on empty space, which a single left
  // click leaves alone. Other test runs may share the clipboard, so values are unique.
  const copy = async (text) => {
    await ui.eval(`document.addEventListener("mousedown", () => {
      const put = (e) => { e.clipboardData.setData("text/plain", ${JSON.stringify(text)}); e.preventDefault(); };
      document.addEventListener("copy", put, { once: true });
      window.__copied = document.execCommand("copy");
    }, { capture: true, once: true }), 1`);
    await click(ui, await emptySpace(), "left");
    if (!(await ui.eval("window.__copied"))) throw new Error("copy refused");
  };
  const marker = `clip-${devtoolsPort}`;
  let savedClipboard = null;

  // The gestures need empty space below the tabs: a workspace of its own has one tab.
  let gestureSpace = null;
  await check("middle-click on empty sidebar space opens the copied web address, or a blank tab", async () => {
    const known = new Set((await uiState()).workspaces.map((w) => w.id));
    await command({ cmd: "new_workspace" });
    gestureSpace = (await waitFor("a workspace for the gestures", async () => (await uiState()).workspaces.find((w) => !known.has(w.id)))).id;
    await waitFor("shown", async () => (await uiState()).activeWorkspace === gestureSpace);
    const room = (await emptySpace()).room;
    if (room < 40) throw new Error(`no empty space below the tabs (${room}px)`);
    // Keep the user's clipboard text, to put it back afterwards.
    await ui.eval(`document.addEventListener("mousedown", () => {
      const take = (e) => { window.__saved = e.clipboardData.getData("text/plain"); e.preventDefault(); };
      document.addEventListener("paste", take, { capture: true, once: true });
      document.execCommand("paste");
    }, { capture: true, once: true }), 1`);
    await click(ui, await emptySpace(), "left");
    savedClipboard = await ui.eval("window.__saved ?? null");
    const opened = async (want) => {
      const before = await uiState();
      await click(ui, await emptySpace(), "middle");
      return waitFor(`a new tab with ${want}`, async () => {
        const s = await uiState();
        return s.tabs.length === before.tabs.length + 1 && s.active !== before.active && s.url === want && s;
      });
    };
    const url = `${origin}/two.html#${marker}`;
    await copy(`  ${url}\n`);
    await opened(url);
    await waitFor("loaded", async () => (await activeTitle()) === "Fixture Two");
    await command({ cmd: "close_tab", id: null });
    for (const hostile of ["javascript:alert(1)", "file:///etc/passwd", `data:text/html,${marker}`, `https://user@127.0.0.1/${marker}`, `not a url ${marker}`]) {
      await copy(hostile);
      await opened("about:blank");
      await command({ cmd: "close_tab", id: null });
    }
    if (!loggedEvents().some((e) => e.kind === "gesture.sidebar_empty_middle_click")) throw new Error("no gesture event");
    if (stderr.includes(marker)) throw new Error("clipboard text reached stderr");
  });

  await check("the UI page gets the clipboard only while handling the user's input", async () => {
    await copy(`https://after.test/${marker}`);
    // Transient user activation lasts about 5 s after the last input.
    await sleep(6000);
    const late = await ui.eval(`new Promise((r) => { let got = null;
      document.addEventListener("paste", (e) => { got = e.clipboardData.getData("text/plain"); e.preventDefault(); }, { capture: true, once: true });
      document.execCommand("paste"); r(got ?? ""); })`);
    if (late !== "") throw new Error("the UI page read the clipboard without user input");
  });

  await check("web pages cannot read the clipboard, even in a click", async () => {
    await copy(`https://page.test/${marker}`);
    const page = await fixturePage();
    await page.eval(`window.__read = "none"; document.addEventListener("mousedown", () => { let got = null;
      document.addEventListener("paste", (e) => { got = e.clipboardData.getData("text/plain"); }, { once: true });
      const ok = document.execCommand("paste"); window.__read = ok + " " + got; }, { capture: true, once: true }), 1`);
    await click(page, { x: 50, y: 50 }, "left");
    const read = await waitFor("page handler ran", () => page.eval("window.__read !== 'none' && window.__read"));
    page.close();
    if (read !== "false null") throw new Error(`a page read the clipboard: ${read}`);
  });

  await check("double-click on empty sidebar space opens a new tab; gestures can be turned off", async () => {
    const before = (await uiState()).tabs.length;
    const p = await emptySpace();
    await click(ui, p, "left", 1);
    await click(ui, p, "left", 2);
    await waitFor("new tab", async () => (await uiState()).tabs.length === before + 1);
    await command({ cmd: "close_tab", id: null });
    await waitFor("closed", async () => (await uiState()).tabs.length === before);
    await command({ cmd: "set_gesture", gesture: "sidebar_empty_middle_click", action: null });
    await waitFor("off", async () => (await uiState()).gestures.find((g) => g.gesture === "sidebar_empty_middle_click").action === null);
    await click(ui, await emptySpace(), "middle");
    await sleep(500);
    if ((await uiState()).tabs.length !== before) throw new Error("a gesture that is off opened a tab");
    await command({ cmd: "set_gesture", gesture: "sidebar_empty_middle_click", action: "open_tab_from_clipboard" });
    await waitFor("default again", async () => !(await uiState()).gestures.find((g) => g.gesture === "sidebar_empty_middle_click").customized);
    if (!loggedEvents().some((e) => e.kind === "gesture.sidebar_empty_double_click")) throw new Error("no double-click event");
  });

  // Put the user's clipboard text back (other formats it held are not restored).
  if (savedClipboard !== null) await copy(savedClipboard).catch(() => {});
  if (gestureSpace !== null) await command({ cmd: "delete_workspace", id: gestureSpace });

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
