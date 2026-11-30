// End-to-end smoke test: launches the browser on a throwaway profile, drives the
// UI page and the tabs through the DevTools protocol, and checks the results.
//
// Usage: node tools/e2e/smoke.mjs [path/to/browser]
// On Windows pass the bundled browser.exe (see tools/windows/bundle.sh).
// Requires Node.js >= 22 (built-in WebSocket and fetch).
//
// On Linux the browser runs on a display of its own when Xvfb is installed (X11, with
// --ozone-platform=x11). The clipboard checks then use that display's clipboard, never
// the desktop's, and no tiling compositor resizes the window during a check. A headless
// Weston is not used: it has no input seat, so focus and drag checks cannot pass there.
// BROWSER_E2E_DISPLAY=shared uses the desktop instead; the clipboard checks then put
// back only the text the clipboard held.
//
// Every DevTools call and every check has a time limit, so a stuck check fails with a
// message and the run goes on.

import { execFileSync, spawn } from "node:child_process";
import { createHash, createPublicKey, X509Certificate } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { connect } from "node:net";
import { createServer as createSecureServer } from "node:https";
import { homedir, tmpdir, userInfo } from "node:os";
import { basename, dirname, join, resolve } from "node:path";

const binary = resolve(process.argv[2] ?? "target/debug/browser");
const devtoolsPort = 9300 + Math.floor(Math.random() * 500);
// Marks what only private tabs see; the profile is searched for it after exit.
const privateToken = `private${Math.random().toString(16).slice(2, 12)}`;
// The value of the cookie the lock card must never show.
const secretCookieValue = `cardvalue${Math.random().toString(16).slice(2, 12)}`;
// A saved login's password and the Passwords keyring's own password: unique, so a search
// of the profile for them finds nothing else.
const loginPassword = `Login-${Math.random().toString(16).slice(2, 14)}-pw!`;
const vaultPassword = `Vault-${Math.random().toString(16).slice(2, 14)}-key`;
// The saved login's user name, unique like the passwords.
const loginUser = `alice.${Math.random().toString(16).slice(2, 12)}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/** Longest a DevTools call or event wait may take, in ms. */
const CALL_TIMEOUT_MS = 15000;
/** Longest a check may take, in ms; above the slowest one (the ad engine's 20 s start). */
const CHECK_TIMEOUT_MS = 90000;

// ---------------------------------------------------------------- fixtures
const pages = {
  "/one.html": "<!doctype html><title>Fixture One</title><p>one</p>",
  "/two.html": "<!doctype html><title>Fixture Two</title><p>two</p>",
  "/form.html": "<!doctype html><title>Fixture Form</title><input id=f>",
  "/find.html": "<!doctype html><title>Fixture Find</title><p>needle hay needle hay needle</p>",
  // Reports in its title whether the seeded list's ping was blocked and which cosmetic
  // fixture elements are shown, for tabs whose pages DevTools may not list.
  "/probe.html": `<!doctype html><title>probe</title>${cosmeticElements()}<script>
    let ad = "pending";
    fetch("/e2e-ad-ping?probe=1", { method: "POST" }).then(() => { ad = "loaded"; }, () => { ad = "blocked"; });
    const shown = () => ["generic", "attribute", "site"].filter((id) => getComputedStyle(document.getElementById(id)).display !== "none");
    setInterval(() => { document.title = "probe ad=" + ad + " shown=" + (shown().join(",") || "none"); }, 100);</script>`,
  "/menu.html": `<!doctype html><title>Fixture Menu</title><style>body{margin:0;font:16px sans-serif}
    a,textarea,p{display:block;margin:12px}</style><a id=l href="/two.html">a link</a>
    <textarea id=t rows=2></textarea><p id=p>plain words</p>`,
  // A ping the seeded list blocks, served locally so that nothing reaches the network
  // with blocking off. A blocked request rejects at once; an allowed one resolves. A
  // second ping goes to another site (localhost), for the shield card's third-party hosts.
  "/ads.html": `<!doctype html><title>Fixture Ads</title><script>window.adState = "pending";
    fetch("/e2e-ad-ping?e=1", { method: "POST" })
      .then(() => { window.adState = "loaded"; }, () => { window.adState = "blocked"; });
    fetch("http://localhost:" + location.port + "/e2e-ad-ping?third=1", { method: "POST", mode: "no-cors" }).catch(() => {});</script>`,
  // Elements for the cosmetic rules of the seeded list (see `filterList`). No script: the
  // rules must apply to pages that run none.
  "/cosmetic.html": `<!doctype html><title>Fixture Cosmetic</title>${cosmeticElements()}`,
  "/csp.html": `<!doctype html><title>Fixture CSP</title>${cosmeticElements()}`,
  "/frame.html": `<!doctype html><title>Fixture Frame</title><iframe src="/cosmetic.html"></iframe>`,
  // Pages that change their address without loading a new document, early and after load.
  "/history.html": `<!doctype html><title>Fixture History</title>${cosmeticElements()}
    <script>history.replaceState(null, "", "?x=1")</script>`,
  "/history-late.html": `<!doctype html><title>Fixture History Late</title>${cosmeticElements()}
    <script>addEventListener("load", () => history.replaceState(null, "", "?y=1"))</script>`,
};
function cosmeticElements() {
  return `<div id="generic" class="e2e-generic-ad">generic</div><div id="attribute" data-e2e-ad>attribute</div>
    <div id="site" class="e2e-site-ad">site</div><div id="content" class="content">content</div>`;
}
// Served as the stored EasyList of the profile before launch, so blocking is tested with
// known rules and no download. Expected outcomes are in the cosmetic checks below.
function filterList() {
  const rules = [
    "[Adblock Plus 2.0]",
    "! Title: end-to-end test list",
    "/e2e-ad-ping^",
    "! Generic class rule (applied through the classes a loaded page has)",
    "##.e2e-generic-ad",
    "! Generic rule that is not keyed by a class or id (applied at document start)",
    "##div[data-e2e-ad]",
    "! Site-specific rule, and a site exception for the generic class rule",
    "127.0.0.1##.e2e-site-ad",
    "localhost#@#.e2e-generic-ad",
  ];
  // A stored list needs at least 100 rules (see `shield::lists::MIN_RULES`).
  for (let i = 0; i < 120; i++) rules.push(`||e2e-padding-${i}.invalid^`);
  return rules.join("\n") + "\n";
}
const server = createServer((req, res) => {
  // Sessions: /set-cookie?k=v sets cookie k=v; /echo?tag shows the cookies it was sent
  // in its title, so each tab's cookie jar can be read from the UI state.
  const [path, query = ""] = req.url.split("?");
  if (path === "/set-cookie") {
    res.writeHead(200, { "content-type": "text/html", "set-cookie": `${query}; Path=/` });
    res.end(`<!doctype html><title>set ${query}</title>`);
    return;
  }
  // A cookie whose value appears nowhere else (not in the URL or the title), for the
  // check that the lock card never shows a cookie's value.
  if (path === "/secret-cookie") {
    res.writeHead(200, { "content-type": "text/html", "set-cookie": `cardcookie=${secretCookieValue}; Path=/; HttpOnly; SameSite=Lax` });
    res.end("<!doctype html><title>secret cookie set</title>");
    return;
  }
  if (path === "/echo") {
    res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
    res.end(`<!doctype html><title>echo ${query}: ${req.headers.cookie ?? ""}</title>`);
    return;
  }
  // /store.html?token keeps the token in every kind of site storage, in a cacheable
  // response, and titles itself once all writes are done.
  if (path === "/store.html") {
    res.writeHead(200, { "content-type": "text/html", "cache-control": "max-age=3600" });
    res.end(`<!doctype html><title>storing</title><p>${query}</p><script>
      (async () => {
        const token = ${JSON.stringify(query)};
        localStorage.setItem("token", token);
        sessionStorage.setItem("token", token);
        await new Promise((resolve, reject) => {
          const open = indexedDB.open("store", 1);
          open.onupgradeneeded = () => open.result.createObjectStore("tokens");
          open.onerror = () => reject(open.error);
          open.onsuccess = () => {
            const tx = open.result.transaction("tokens", "readwrite");
            tx.objectStore("tokens").put(token, "token");
            tx.oncomplete = resolve;
            tx.onerror = () => reject(tx.error);
          };
        });
        const cache = await caches.open("store");
        await cache.put("/cached-" + token, new Response(token));
        document.title = "stored " + token;
      })().catch((e) => { document.title = "store failed: " + e; });
    </script>`);
    return;
  }
  // Login forms: a sign-in form posting to /welcome, a sign-up form, and a page on this
  // origin framing the sign-in form from another origin (localhost).
  if (path === "/login.html") {
    res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
    res.end(`<!doctype html><title>Login</title><form method="post" action="/welcome">
      <input id="user" name="user" autocomplete="username">
      <input id="pass" name="pass" type="password" autocomplete="current-password">
      <button id="go">Sign in</button></form>`);
    return;
  }
  if (path === "/signup.html") {
    res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
    res.end(`<!doctype html><title>Sign up</title><form method="post" action="/welcome">
      <input id="user" name="user" autocomplete="username">
      <input id="new1" type="password" autocomplete="new-password">
      <input id="new2" type="password" autocomplete="new-password">
      <button id="go">Create account</button></form>`);
    return;
  }
  if (path === "/frame-login.html") {
    res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
    res.end(`<!doctype html><title>Framed login</title>
      <iframe id="frame" style="width:600px;height:200px" src="http://localhost:${server.address().port}/login.html"></iframe>`);
    return;
  }
  if (path === "/welcome") {
    req.resume();
    req.on("end", () => {
      res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
      res.end("<!doctype html><title>Welcome</title><p>Signed in");
    });
    return;
  }
  if (req.url === "/csp.html") {
    // The strictest policy: no script, no style, nothing loads.
    res.writeHead(200, { "content-type": "text/html", "content-security-policy": "default-src 'none'" });
    res.end(pages[req.url]);
    return;
  }
  if (req.url.startsWith("/e2e-ad-ping")) {
    res.writeHead(200, { "content-type": "text/plain" });
    res.end("ping");
    return;
  }
  if (req.url === "/xframe.html") {
    // A frame from another site (localhost), which site isolation puts in another renderer.
    res.writeHead(200, { "content-type": "text/html" });
    res.end(`<!doctype html><title>Fixture Cross-site Frame</title>
      <iframe src="http://localhost:${server.address().port}/cosmetic.html"></iframe>`);
    return;
  }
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

// An HTTPS search engine for custom engines and remote suggestions, which accept https
// only. Its certificate is made for this run with openssl; the browser trusts it
// through --ignore-certificate-errors-spki-list, which the startup guard allows only on
// a throwaway profile.
const suggestLog = [];
const escapeHtml = (t) => t.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const certDir = mkdtempSync(join(tmpdir(), "browser-e2e-cert-"));
let secure = null;
let secureServer = null;
let spki = null;
let certFingerprint = null;
let certProblem = "";
try {
  execFileSync("openssl", ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes",
    "-keyout", join(certDir, "key.pem"), "-out", join(certDir, "cert.pem"), "-days", "1",
    "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1"], { stdio: "ignore" });
  const cert = readFileSync(join(certDir, "cert.pem"));
  spki = createHash("sha256").update(createPublicKey(cert).export({ type: "spki", format: "der" })).digest("base64");
  certFingerprint = new X509Certificate(cert).fingerprint256;
  secureServer = createSecureServer({ key: readFileSync(join(certDir, "key.pem")), cert }, (req, res) => {
    const url = new URL(req.url, "https://127.0.0.1");
    const q = url.searchParams.get("q") ?? "";
    if (url.pathname === "/search") {
      res.writeHead(200, { "content-type": "text/html" });
      res.end(`<!doctype html><title>Results: ${escapeHtml(q)}</title><p>results</p>`);
      return;
    }
    if (url.pathname !== "/suggest") {
      res.writeHead(404);
      res.end();
      return;
    }
    suggestLog.push({ q, headers: req.headers });
    // A cookie the browser must neither store nor send back.
    const head = { "content-type": "application/x-suggestions+json", "set-cookie": "tracker=1; Path=/; Secure; SameSite=None; Max-Age=3600" };
    const answers = {
      huge: JSON.stringify([q, ["x".repeat(100 * 1024)]]),
      broken: `)]}'\n${JSON.stringify([q, ["a"]])}`,
      hostile: JSON.stringify([q, ["\u202eevil", "<img src=x onerror=alert(1)>", "fine one", "evil"]]),
    };
    res.writeHead(200, head);
    res.end(answers[q] ?? JSON.stringify([q, [`${q} one`, `${q} two`]]));
  });
  await new Promise((r) => secureServer.listen(0, "127.0.0.1", r));
  secure = `https://127.0.0.1:${secureServer.address().port}`;
} catch (e) {
  certProblem = `cannot create the HTTPS fixture (openssl is needed): ${e.message}`;
}

// ---------------------------------------------------------------- browser
const profile = mkdtempSync(join(tmpdir(), "browser-e2e-"));
// A protected container, which must stay locked; the data of a deleted container (id 99),
// which the browser must remove at start; the data of container 42, which nothing
// defines or deleted (as after settings that could not be read), which must stay; and
// "notes", which is not the browser's.
const lockedKeyring = "0123456789abcdef0123456789abcdef";
writeFileSync(join(profile, "settings.json"), JSON.stringify({
  containers: [{ id: 7, name: "Bank", color: "green", keyring: lockedKeyring }],
  deleted_containers: [99],
}));
mkdirSync(join(profile, "containers", "99"), { recursive: true });
writeFileSync(join(profile, "containers", "99", "Cookies"), "cookies of a deleted container");
mkdirSync(join(profile, "containers", "42"), { recursive: true });
writeFileSync(join(profile, "containers", "42", "Cookies"), "cookies of an undefined container");
mkdirSync(join(profile, "containers", "notes"));
// The default lists, stored and fresh: the browser compiles them and downloads nothing.
mkdirSync(join(profile, "filter-lists"));
writeFileSync(join(profile, "filter-lists", "easylist.txt"), filterList());
writeFileSync(join(profile, "filter-lists", "easyprivacy.txt"), filterList().replace("end-to-end test list", "second list"));
// On Windows the browser saves to the user's Downloads known folder, which no environment
// variable redirects; the test then uses that folder and removes only what it downloaded.
const windows = process.platform === "win32";
const downloads = windows ? join(homedir(), "Downloads") : mkdtempSync(join(tmpdir(), "browser-e2e-downloads-"));
const downloadsBefore = new Set(existsSync(downloads) ? readdirSync(downloads) : []);

// A display of the browser's own (see the header). Returns the environment and switches
// for the browser, and the server process to stop at the end.
const findProgram = (name) => {
  try {
    return execFileSync("which", [name], { encoding: "utf8" }).trim() || null;
  } catch {
    return null;
  }
};
async function isolatedDisplay() {
  if (windows || process.platform !== "linux" || process.env.BROWSER_E2E_DISPLAY === "shared") return null;
  if (!findProgram("Xvfb")) return null;
  for (let n = 90 + (process.pid % 50); n < 190; n++) {
    if (existsSync(`/tmp/.X11-unix/X${n}`) || existsSync(`/tmp/.X${n}-lock`)) continue;
    const server = spawn("Xvfb", [`:${n}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
    const ready = await waitFor("Xvfb", () => existsSync(`/tmp/.X11-unix/X${n}`), 5000).catch(() => false);
    if (ready) {
      return { name: `Xvfb :${n}`, server, env: { DISPLAY: `:${n}`, WAYLAND_DISPLAY: undefined }, args: ["--ozone-platform=x11"] };
    }
    server.kill("SIGTERM");
    return null;
  }
  return null;
}
const display = await isolatedDisplay();
if (display) {
  console.log(`display: ${display.name}`);
} else if (!windows) {
  console.log("display: shared desktop (Xvfb is not installed or BROWSER_E2E_DISPLAY=shared); "
    + "the clipboard checks use the desktop's clipboard and restore only its text");
}
const childEnv = { ...process.env, LD_LIBRARY_PATH: dirname(binary), XDG_DOWNLOAD_DIR: downloads, ...display?.env };
for (const [k, v] of Object.entries(childEnv)) if (v === undefined) delete childEnv[k];
const child = spawn(
  binary,
  [
    `--user-data-dir=${profile}`,
    `--remote-debugging-port=${devtoolsPort}`,
    "--log-events",
    // The TPM access card is checked against a simulated system: a user outside group
    // tss and a fake in place of pkexec, so no administrator command ever runs.
    "--simulate-missing-tpm-access",
    ...(spki ? [`--ignore-certificate-errors-spki-list=${spki}`] : []),
    ...(display?.args ?? []),
    `${origin}/one.html`,
  ],
  { env: childEnv, stdio: ["ignore", "ignore", "pipe"] },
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
    // A closed connection (the browser exited) answers nothing: fail what waits at once.
    this.ws.onclose = () => {
      for (const p of this.pending.values()) p.reject(new Error("the DevTools connection closed"));
      this.pending.clear();
    };
  }
  async send(method, params = {}) {
    await this.open;
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`DevTools ${method} got no answer within ${CALL_TIMEOUT_MS} ms`));
      }, CALL_TIMEOUT_MS);
      const done = (f) => (v) => { clearTimeout(timer); f(v); };
      this.pending.set(id, { resolve: done(resolve), reject: done(reject) });
    });
  }
  async eval(expression, userGesture = false) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
    return r.result.value;
  }
  /** The next event `method`, or an error after `timeout` ms. */
  once(method, timeout = CALL_TIMEOUT_MS) {
    const event = new Promise((resolve, reject) => {
      const list = this.listeners.get(method) ?? new Set();
      const timer = setTimeout(() => {
        list.delete(f);
        reject(new Error(`no ${method} event within ${timeout} ms`));
      }, timeout);
      const f = (params) => { clearTimeout(timer); list.delete(f); resolve(params); };
      list.add(f);
      this.listeners.set(method, list);
    });
    // Waited for later, or not at all if the check fails first: a timeout then must not
    // end the run as an unhandled rejection.
    event.catch(() => {});
    return event;
  }
  close() { this.ws.close(); }
}

const results = [];
// A check that does not finish within `timeout` fails with a message and the run goes
// on; what it left running may disturb later checks, which the message says.
async function check(name, fn, timeout = CHECK_TIMEOUT_MS) {
  // BROWSER_E2E_ONLY=<regular expression> runs only the checks whose name matches it
  // (for working on a group of checks; the full run is what counts).
  if (process.env.BROWSER_E2E_ONLY && !new RegExp(process.env.BROWSER_E2E_ONLY).test(name)) return;
  let timer;
  const limit = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`did not finish within ${timeout} ms (later checks may be affected)`)), timeout);
  });
  try {
    await Promise.race([fn(), limit]);
    results.push([name, "PASS"]);
  } catch (e) {
    results.push([name, `FAIL: ${e.message}`]);
  } finally {
    clearTimeout(timer);
  }
}

let ui;
let adDiagnostic = "";
const uiState = async () => JSON.parse(await ui.eval("JSON.stringify(state)"));
const command = (cmd) =>
  ui.eval(`new Promise((r) => cefQuery({ request: ${JSON.stringify(JSON.stringify(cmd))},
            onSuccess: r, onFailure: (c, m) => r("ERR " + c + " " + m) }))`);
// Context menus: the open menu is part of the state. The UI page draws every menu on
// the surface over the window (a popup of the UI page, a DevTools target of its own),
// where its rows are clicked as a user does; items are also chosen through the command
// the UI page sends.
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
let surf;
/** The open menu's root panel as drawn on the surface, in window coordinates, once shown. */
const drawnMenu = (selector = ".menu-layer > .menu:not(.closing)") => surf.eval(`(() => {
  const m = document.querySelector(${JSON.stringify(selector)}), place = document.body.dataset.place;
  if (!m || !place || !document.body.classList.contains("shown")) return null;
  const [x, y, , , ww, wh] = JSON.parse(place), r = m.getBoundingClientRect();
  // On the surface itself too: what lies outside it is not shown.
  const onSurface = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
  if (!onSurface) return null;
  return { left: x + r.left, top: y + r.top, right: x + r.right, bottom: y + r.bottom, ww, wh, onSurface, role: m.getAttribute("role") }; })()`);
const insideWindow = (r) => r.onSurface && r.left >= 0 && r.top >= 0 && r.right <= r.ww && r.bottom <= r.wh;
/** The surface is put away: nothing drawn on it, no snapshot kept. */
const surfaceAway = () => waitFor("surface put away", () => surf.eval(`!document.body.dataset.place && !document.body.classList.contains("shown")
  && !document.querySelector(".menu-layer > .menu, .dropdown-layer .suggestions")`));
/** Clicks the row labelled `label` of the menu drawn on the surface, with mouse input. */
const clickRow = async (label) => {
  const at = await surf.eval(`(() => { const row = [...document.querySelectorAll(".menu-layer > .menu:not(.closing) .menu-item")]
    .find((r) => r.querySelector(".menu-text")?.textContent === ${JSON.stringify(label)});
    if (!row) return null; const r = row.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!at) return false;
  for (const type of ["mousePressed", "mouseReleased"]) {
    await surf.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
  }
  return true;
};
const chooseItem = async (menu, label) => {
  const item = findItem(menu.items, label);
  if (!item) throw new Error(`no "${label}" in ${JSON.stringify(labelsOf(menu.items))}`);
  if (!item.enabled) throw new Error(`"${label}" is disabled`);
  await command({ cmd: "choose_menu_item", menu: menu.token, item: item.id });
  await menuClosed();
};
/** The centre of the first element matching `selector` in a session's page, scrolled into view. */
/**
 * Waits until the page's finite animations (rows gliding, items sliding in) are over, so
 * a position read next is where the element stays; endless ones (spinners) are ignored.
 */
const atRest = (session) => waitFor("the page at rest", () => session.eval(`document.getAnimations()
  .every((a) => a.playState !== "running" || a.effect?.getTiming().iterations === Infinity)`), 3000);
const centerOf = async (session, selector) => {
  await atRest(session);
  return session.eval(`(() => { const e = document.querySelector(${JSON.stringify(selector)});
    if (!e) return null; e.scrollIntoView({ block: "nearest" });
    const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
};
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
  // The surface menus are drawn on: opened once, when the UI page is ready.
  const surfaceTarget = await waitFor("surface target", async () => (await targets()).find((t) => t.title === "Browser surface"));
  surf = new Session(surfaceTarget.webSocketDebuggerUrl);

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
    const intercepted = ui.once("Input.dragIntercepted", 3000);
    await mouse("mousePressed", from.x, from.y);
    for (let i = 1; i <= 4; i++) await mouse("mouseMoved", from.x, from.y + i * 3);
    const { data } = await intercepted;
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
    // The previous check's rows are still gliding back to their places.
    await atRest(ui);
    const rows = await tabRows();
    const [first, last] = [rows[0], rows.at(-1)];
    if (rows.length < 2) throw new Error("needs two tabs");
    // Where it rests is measured once the dragged row has folded away (see below).
    let point = { x: last.x, y: last.y };
    const seen = [];
    await ui.send("Input.setInterceptDrags", { enabled: true });
    try {
      const intercepted = ui.once("Input.dragIntercepted");
      await mouse("mousePressed", first.x, first.y);
      for (let i = 1; i <= 4; i++) await mouse("mouseMoved", first.x, first.y + i * 3);
      const { data } = await intercepted;
      await ui.send("Input.dispatchDragEvent", { type: "dragEnter", x: first.x, y: first.y, data });
      // The dragged row folds away, so the landing is found from the layout without it
      // (offsetTop, which ignores the rows' slide into the gap): rest on the upper part
      // of the last row's place there, which lands before it and opens the gap above it.
      await atRest(ui);
      point = await ui.eval(`(() => { const list = document.querySelector(".list");
        const row = document.querySelector('.tabs > .row[data-id="${last.id}"]');
        return { x: ${last.x}, y: list.getBoundingClientRect().top - list.scrollTop + row.offsetTop + row.offsetHeight * 0.25 }; })()`);
      for (let i = 0; i < 6; i++) {
        await ui.send("Input.dispatchDragEvent", { type: "dragOver", x: point.x, y: point.y, data });
        await sleep(60);
        seen.push(await ui.eval(`[...document.querySelectorAll(".tabs > .row.shift-down")].map((e) => e.dataset.id ?? e.dataset.group).join()`));
      }
      await ui.send("Input.dispatchDragEvent", { type: "dragCancel", x: point.x, y: point.y, data });
    } finally {
      // Leave no button down and the previously active tab shown for later checks, even
      // when the drag never started (the press activated the dragged tab).
      await mouse("mouseReleased", point.x, point.y);
      await ui.send("Input.setInterceptDrags", { enabled: false });
      await command({ cmd: "activate", id: startActive, focus: true });
      await waitFor("previous tab active", async () => (await uiState()).active === startActive);
    }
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

  await check("known ad requests are blocked (stored filter list)", async () => {
    // The stored lists are compiled on start; reload until the engine is ready.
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
    }, 20000).catch((e) => { throw new Error(`${e.message}; ${adDiagnostic}`); });
  });

  await check("blocked requests are counted for the active tab", async () => {
    await waitFor("a blocked request counted", async () => (await uiState()).shield.blocked >= 1);
    const st = await uiState();
    if (!st.shield.applies || st.shield.allowed) throw new Error(`shield ${JSON.stringify(st.shield)}`);
  });

  await check("clicking the address bar's icons does not start editing the address", async () => {
    // Real mouse input on the lock and the shield, and beside the shield, in the sidebar
    // and in the top bar: the address field must not take the focus (it did while the
    // icons sat in its label).
    const bar = async () => {
      const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
      return new Session(t.webSocketDebuggerUrl);
    };
    const clickAt = async (session, at) => {
      for (const type of ["mousePressed", "mouseReleased"]) {
        await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
      }
    };
    for (const where of ["sidebar", "top"]) {
      await command({ cmd: "set_address_bar", position: where });
      const session = where === "top" ? await bar() : ui;
      await waitFor(`address bar in the ${where}`, () => session.eval("!!document.querySelector('.omnibox input')"));
      // As after typing an address: the field had the focus, then the page took it.
      // Chromium gives the focus back to a view's last focused element on a press there.
      const fieldThenPage = async () => {
        await command({ cmd: "focus_address_bar" });
        await waitFor("field focused", () => session.eval("document.activeElement?.matches('.omnibox input') ?? false"));
        const active = (await uiState()).active;
        await command({ cmd: "activate", id: active, focus: true });
        await waitFor("page focused", async () => !(await session.eval("document.hasFocus()")));
        await sleep(100);
      };
      for (const icon of [".omnibox .site-button", ".omnibox .shield"]) {
        await fieldThenPage();
        await waitFor(`${icon} shown`, () => session.eval(`!!document.querySelector(${JSON.stringify(icon)})`));
        await clickAt(session, await centerOf(session, icon));
        await sleep(200);
        const focused = await session.eval("document.activeElement?.matches('.omnibox input') ?? false");
        if (focused) throw new Error(`clicking ${icon} in the ${where} focused the address field`);
        // The icons open site cards (checked below); this one is closed again.
        await waitFor(`${icon}'s card`, async () => (await uiState()).card);
        await press(surf, "Escape");
        await waitFor("card closed", async () => (await uiState()).card === null);
      }
      // Just left of the shield, in the gap between it and the field.
      await fieldThenPage();
      const beside = await session.eval(`(() => { const r = document.querySelector(".omnibox .shield").getBoundingClientRect();
        return { x: r.left - 3, y: r.top + r.height / 2 }; })()`);
      await clickAt(session, beside);
      await sleep(200);
      if (await session.eval("document.activeElement?.matches('.omnibox input') ?? false")) {
        throw new Error(`clicking beside the shield in the ${where} focused the address field`);
      }
      if (session !== ui) session.close();
    }
    await command({ cmd: "set_address_bar", position: "sidebar" });
  });

  // Which fixture elements are shown, in the page at `url` or in its first frame.
  const visibility = async (url, inFrame = false) => {
    const page = (await allTargets()).find((t) => t.url === url && (t.type === "page" || t.type === "iframe"));
    if (!page) return null;
    const s = new Session(page.webSocketDebuggerUrl);
    const doc = inFrame ? "document.querySelector('iframe')?.contentDocument" : "document";
    try {
      return await s.eval(`(() => { const d = ${doc}; if (!d || d.readyState !== "complete") return null;
        return JSON.stringify(Object.fromEntries(["generic", "attribute", "site", "content"]
          .map((id) => [id, getComputedStyle(d.getElementById(id)).display !== "none"]))); })()`);
    } finally {
      s.close();
    }
  };
  const expectVisibility = async (url, expected, inFrame = false) => {
    const want = JSON.stringify(expected);
    let last;
    await waitFor(`${url} showing ${want}`, async () => (last = await visibility(url, inFrame)) === want, 8000)
      .catch((e) => { throw new Error(`${e.message}; shown: ${last}`); });
  };
  const hiddenAt127 = { generic: false, attribute: false, site: false, content: true };

  await check("cosmetic rules hide matched elements; site rules only on their site", async () => {
    await command({ cmd: "navigate", input: `${origin}/cosmetic.html` });
    await expectVisibility(`${origin}/cosmetic.html`, hiddenAt127);
    // One rule each for the attribute, site and class rules, even when the document-start
    // rules arrive after the page has loaded and are asked for again.
    const page = (await targets()).find((t) => t.url === `${origin}/cosmetic.html`);
    const s = new Session(page.webSocketDebuggerUrl);
    const rules = await s.eval("document.adoptedStyleSheets.reduce((n, sheet) => n + sheet.cssRules.length, 0)");
    s.close();
    if (rules !== 3) throw new Error(`${rules} rules added, expected 3`);
  });

  await check("a site exception (#@#) keeps a generic rule from hiding there", async () => {
    const url = `http://localhost:${server.address().port}/cosmetic.html`;
    await command({ cmd: "navigate", input: url });
    await expectVisibility(url, { generic: true, attribute: false, site: true, content: true });
  });

  await check("cosmetic rules apply under a strict Content-Security-Policy", async () => {
    await command({ cmd: "navigate", input: `${origin}/csp.html` });
    await expectVisibility(`${origin}/csp.html`, hiddenAt127);
  });

  await check("cosmetic rules apply in frames", async () => {
    await command({ cmd: "navigate", input: `${origin}/frame.html` });
    await expectVisibility(`${origin}/frame.html`, hiddenAt127, true);
  });

  await check("cosmetic rules apply in frames from another site, by the frame's site", async () => {
    await command({ cmd: "navigate", input: `${origin}/xframe.html` });
    const frame = `http://localhost:${server.address().port}/cosmetic.html`;
    await expectVisibility(frame, { generic: true, attribute: false, site: true, content: true });
  });

  await check("cosmetic rules survive address changes without a new document", async () => {
    await command({ cmd: "navigate", input: `${origin}/history.html` });
    await expectVisibility(`${origin}/history.html?x=1`, hiddenAt127);
    await command({ cmd: "navigate", input: `${origin}/history-late.html` });
    await expectVisibility(`${origin}/history-late.html?y=1`, hiddenAt127);
  });

  await check("cosmetic filtering adds nothing pages can call", async () => {
    await command({ cmd: "navigate", input: `${origin}/cosmetic.html` });
    await expectVisibility(`${origin}/cosmetic.html`, hiddenAt127);
    const page = (await targets()).find((t) => t.url === `${origin}/cosmetic.html`);
    const s = new Session(page.webSocketDebuggerUrl);
    const found = await s.eval(`Object.getOwnPropertyNames(window).filter((n) => /shield|cosmetic|adblock|cef/i.test(n)).join()`);
    s.close();
    if (found) throw new Error(`globals visible to the page: ${found}`);
  });

  await check("allowing ads on a site shows them until blocked again", async () => {
    const url = `${origin}/cosmetic.html`;
    await command({ cmd: "navigate", input: url });
    await expectVisibility(url, hiddenAt127);
    await command({ cmd: "set_site_allowed", allowed: true });
    await waitFor("allowed", async () => (await uiState()).shield.allowed);
    await expectVisibility(url, { generic: true, attribute: true, site: true, content: true });
    await command({ cmd: "set_site_allowed", allowed: false });
    await waitFor("blocked again", async () => !(await uiState()).shield.allowed);
    await expectVisibility(url, hiddenAt127);
    const settingsFile = join(profile, "settings.json");
    if (existsSync(settingsFile) && readFileSync(settingsFile, "utf8").includes("127.0.0.1")) {
      throw new Error("the allowed site was written to settings.json");
    }
  });

  await check("filter lists are listed in the settings and can be turned off", async () => {
    const lists = (await uiState()).settings.filters.lists;
    const easylist = lists.find((l) => l.list === "easy_list");
    if (lists.length !== 8 || !easylist?.enabled || easylist.updated === null || easylist.error) {
      throw new Error(`lists: ${JSON.stringify(lists)}`);
    }
    const url = `${origin}/cosmetic.html`;
    await command({ cmd: "set_filter_list", list: "easy_list", enabled: false });
    await command({ cmd: "set_filter_list", list: "easy_privacy", enabled: false });
    await waitFor("both off", async () => (await uiState()).settings.filters.lists.every((l) => !l.enabled));
    const saved = await waitFor("saved", () => {
      try { const j = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); return j.filter_lists?.length === 0 && j; } catch { return null; }
    });
    if (!saved) throw new Error("filter lists not saved");
    await waitFor("rules dropped", async () => {
      await command({ cmd: "reload" });
      await sleep(500);
      return (await visibility(url)) === JSON.stringify({ generic: true, attribute: true, site: true, content: true });
    });
    await command({ cmd: "set_filter_list", list: "easy_list", enabled: true });
    await command({ cmd: "set_filter_list", list: "easy_privacy", enabled: true });
    await waitFor("rules back", async () => {
      await command({ cmd: "reload" });
      await sleep(500);
      return (await visibility(url)) === JSON.stringify(hiddenAt127);
    });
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

  // Site cards: the shield and the lock open cards drawn on the surface over the window.
  /** The open site card as drawn on the surface, in window coordinates, once shown. */
  const drawnCard = () => surf.eval(`(() => {
    const c = document.querySelector(".card-layer .site-card.placed:not(.closing)"), place = document.body.dataset.place;
    if (!c || !place || !document.body.classList.contains("shown")) return null;
    const [x, y, , , ww, wh] = JSON.parse(place), r = c.getBoundingClientRect();
    const onSurface = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
    if (!onSurface) return null;
    return { left: x + r.left, top: y + r.top, right: x + r.right, bottom: y + r.bottom, ww, wh, onSurface, text: c.innerText }; })()`);
  const cardClosed = async () => {
    await waitFor("card closed", async () => (await uiState()).card === null);
    await surfaceAway();
  };
  const leftClick = async (session, at) => {
    if (!at) throw new Error("nothing to click");
    for (const type of ["mousePressed", "mouseReleased"]) {
      await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
    }
  };
  /** Clicks the button labelled `label` in the card on the surface, with mouse input. */
  const clickCardButton = async (label) => {
    // The card settles first: a section folding resizes it and the surface follows.
    await atRest(surf);
    await sleep(250);
    const at = await surf.eval(`(() => { const b = [...document.querySelectorAll(".site-card button")]
      .find((b) => b.textContent.trim() === ${JSON.stringify(label)});
      if (!b) return null; b.scrollIntoView({ block: "nearest" });
      const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    if (!at) throw new Error(`no "${label}" button in the card`);
    await leftClick(surf, at);
  };

  await check("clicking the shield opens its card with the blocked hosts, not the address field", async () => {
    await waitFor("ads blocked", async () => {
      await command({ cmd: "navigate", input: `${origin}/ads.html` });
      await sleep(800);
      return (await uiState()).shield.blocked >= 2;
    }, 15000);
    // The count is shown: the shield has its final width.
    await waitFor("count shown", async () => (await ui.eval(`document.querySelector(".omnibox .shield-count")?.textContent`)) === String((await uiState()).shield.blocked));
    await leftClick(ui, await centerOf(ui, ".omnibox .shield"));
    const ref = await waitFor("shield card", async () => (await uiState()).card);
    if (ref.card !== "shield") throw new Error(`opened ${JSON.stringify(ref)}`);
    const drawn = await waitFor("shield card drawn", drawnCard);
    if (!insideWindow(drawn)) throw new Error(`the card is cut off: ${JSON.stringify(drawn)}`);
    if (await ui.eval("document.activeElement?.matches('.omnibox input') ?? false")) throw new Error("the address field took the focus");
    // The hosts are drawn from the browser's own section through the component model.
    const hosts = JSON.parse(await surf.eval(`JSON.stringify([...document.querySelectorAll(
      ".site-card [data-section='browser.hosts'] .cm-meter")].map((m) => ({
        host: m.querySelector(".cm-meter-label").textContent,
        tags: [...m.querySelectorAll(".cm-tag")].map((t) => t.textContent) })))`));
    if (!hosts.some((h) => h.host === "127.0.0.1")) throw new Error(`blocked hosts: ${JSON.stringify(hosts)}`);
    if (!hosts.some((h) => h.host === "localhost" && h.tags.includes("third-party"))) {
      throw new Error(`no third-party host: ${JSON.stringify(hosts)}`);
    }
    // Hosts only: no path or query of a blocked request reaches the card.
    if (/e2e-ad-ping|third=1/.test(drawn.text)) throw new Error("a blocked URL is shown");
    // The keyboard is in the card: Escape closes it.
    await press(surf, "Escape");
    await cardClosed();
    // A tab switch closes it too.
    await leftClick(ui, await centerOf(ui, ".omnibox .shield"));
    await waitFor("shield card drawn again", drawnCard);
    const s = await uiState();
    const other = s.tabs.find((t) => t.id !== s.active);
    await command({ cmd: "activate", id: other.id, focus: true });
    await cardClosed();
    await command({ cmd: "activate", id: s.active, focus: true });
    await waitFor("back", async () => (await uiState()).active === s.active);
  });

  // Cookies for the cards are set on localhost, so that no other check sees them in
  // 127.0.0.1's jar.
  const cardOrigin = `http://localhost:${server.address().port}`;

  await check("the lock card says an http page is not secure and lists cookie names, never values", async () => {
    const value = secretCookieValue;
    await command({ cmd: "navigate", input: `${cardOrigin}/secret-cookie` });
    await waitFor("cookie set", async () => (await activeTitle()) === "secret cookie set");
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("lock card", async () => (await uiState()).card?.card === "lock");
    const drawn = await waitFor("lock card with its cookies", async () => {
      const d = await drawnCard();
      return d && d.text.includes("cardcookie") ? d : null;
    });
    if (!insideWindow(drawn)) throw new Error(`the card is cut off: ${JSON.stringify(drawn)}`);
    if (!drawn.text.includes("Not secure")) throw new Error(`no "Not secure" in: ${drawn.text}`);
    // The value is in neither the card's document, the card's data nor the state.
    const html = await surf.eval("document.documentElement.outerHTML");
    const data = await ui.eval("JSON.stringify(globalThis.siteCard ?? null)");
    const state = await ui.eval("JSON.stringify(state)");
    for (const [where, text] of [["the card", html], ["the card's data", data], ["the state", state]]) {
      if (text.includes(value)) throw new Error(`the cookie value reached ${where}`);
    }
    if (!data.includes("cardcookie")) throw new Error("the card's data has no cookie names");
    // A press outside the card (on the surface's shadow margin) closes it.
    await leftClick(surf, { x: 2, y: 2 });
    await cardClosed();
  });

  await check("Clear site data in the lock card removes the site's cookie", async () => {
    await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?clearme=1` });
    await waitFor("cookie set", async () => (await activeTitle()) === "set clearme=1");
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("lock card with the cookie", async () => (await drawnCard())?.text.includes("clearme"));
    await clickCardButton("Clear site data…");
    await waitFor("confirmation", async () => (await drawnCard())?.text.includes("You may be signed out"));
    await clickCardButton("Clear");
    await waitFor("cleared", async () => {
      const text = (await drawnCard())?.text ?? "";
      return text.includes("Site data cleared") && !text.includes("clearme") && !text.includes("cardcookie");
    });
    await press(surf, "Escape");
    await cardClosed();
    // The jar no longer sends it.
    await command({ cmd: "navigate", input: `${cardOrigin}/echo?cleared` });
    const title = await waitFor("echo", async () => {
      const t = await activeTitle();
      return t?.startsWith("echo cleared") ? t : null;
    });
    if (title.includes("clearme") || title.includes("cardcookie")) throw new Error(`still sent: ${title}`);
  });

  await check("a private tab's lock card shows and clears its own cookies, never the default jar's", async () => {
    await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?keepme=1` });
    await waitFor("default cookie", async () => (await activeTitle()) === "set keepme=1");
    const normalTab = (await uiState()).active;
    await command({ cmd: "new_private_tab" });
    await waitFor("private tab", async () => (await uiState()).active !== normalTab);
    const privateTab = (await uiState()).active;
    try {
      await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?privcookie=1` });
      await waitFor("private cookie", async () => (await activeTitle()) === "set privcookie=1");
      await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
      const drawn = await waitFor("private lock card", async () => {
        const d = await drawnCard();
        return d && d.text.includes("privcookie") ? d : null;
      });
      if (drawn.text.includes("keepme")) throw new Error("the private card lists the default jar's cookie");
      if (!(await surf.eval(`document.querySelector(".site-card .card-session")?.textContent.includes("Private")`))) {
        throw new Error("the card does not say the tab is private");
      }
      await clickCardButton("Clear site data…");
      await waitFor("confirmation", async () => (await drawnCard())?.text.includes("You may be signed out"));
      await clickCardButton("Clear");
      await waitFor("cleared", async () => {
        const text = (await drawnCard())?.text ?? "";
        return text.includes("Site data cleared") && !text.includes("privcookie");
      });
      await press(surf, "Escape");
      await cardClosed();
    } finally {
      await command({ cmd: "close_tab", id: privateTab });
    }
    await command({ cmd: "activate", id: normalTab, focus: true });
    await command({ cmd: "navigate", input: `${cardOrigin}/echo?default` });
    const title = await waitFor("echo", async () => {
      const t = await activeTitle();
      return t?.startsWith("echo default") ? t : null;
    });
    if (!title.includes("keepme=1")) throw new Error(`the default jar lost its cookie: ${title}`);
  });

  await check("the shield card's switch stops hiding elements on the site while requests stay blocked", async () => {
    const url = `${origin}/cosmetic.html`;
    const toggleHide = async () => {
      await leftClick(ui, await centerOf(ui, ".omnibox .shield"));
      await waitFor("shield card", drawnCard);
      const at = await surf.eval(`(() => { const s = document.querySelector(".site-card [data-key='hide'] input");
        if (!s) return null; s.scrollIntoView({ block: "nearest" }); const r = s.getBoundingClientRect();
        return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
      await leftClick(surf, at);
      // The page reloads with the new rule, which closes the card.
      await waitFor("card closed by the reload", async () => (await uiState()).card === null);
    };
    await command({ cmd: "navigate", input: url });
    await expectVisibility(url, hiddenAt127);
    await toggleHide();
    await expectVisibility(url, { generic: true, attribute: true, site: true, content: true });
    if ((await uiState()).shield.allowed) throw new Error("turning hiding off allowed the site's requests");
    if ((await adState()) !== "blocked") throw new Error("requests are no longer blocked on the site");
    // Loaded first: a navigation still starting would close the card it opens.
    await command({ cmd: "navigate", input: url });
    await expectVisibility(url, { generic: true, attribute: true, site: true, content: true });
    await toggleHide();
    await expectVisibility(url, hiddenAt127);
  });

  await check("each site card opens from its own icon, in the sidebar and the top bar", async () => {
    await command({ cmd: "navigate", input: `${origin}/ads.html` });
    await waitFor("ads loaded and blocked", async () => {
      const st = await uiState();
      return st.url === `${origin}/ads.html` && !st.loading && st.shield.blocked >= 1;
    }, 15000);
    await ui.eval(`window.__presses = []; for (const t of ["pointerdown", "click"]) document.addEventListener(t, (e) =>
      window.__presses.push(t + ":" + (e.target.closest?.("button")?.className ?? e.target.tagName)), true); 1`);
    const icons = { lock: ".omnibox .site-button .icon-face", shield: ".omnibox .shield .icon-face" };
    const controls = { lock: ".omnibox .site-button", shield: ".omnibox .shield" };
    for (const where of ["sidebar", "top"]) {
      await command({ cmd: "set_address_bar", position: where });
      let session = ui;
      try {
        if (where === "top") {
          const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
          session = new Session(t.webSocketDebuggerUrl);
        }
        await waitFor(`icons in the ${where}`, () => session.eval(`!!document.querySelector(${JSON.stringify(icons.shield)})
          && !!document.querySelector(${JSON.stringify(icons.lock)})`));
        let viewOrigin = null;
        // Both directions, and straight from one card to the other without closing it.
        for (const kind of ["lock", "shield", "lock", "shield"]) {
          // Measured at rest: the top bar slides in when it appears.
          await atRest(session);
          const face = await session.eval(`(() => { const r = document.querySelector(${JSON.stringify(icons[kind])}).getBoundingClientRect();
            return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
          await leftClick(session, await centerOf(session, controls[kind]));
          const seen = new Set();
          const drawn = await waitFor(`${kind} card from the ${where}`, async () => {
            seen.add(JSON.stringify((await uiState()).card));
            const ref = (await uiState()).card;
            const d = ref?.card === kind ? await drawnCard() : null;
            const data = d && JSON.parse(await ui.eval("JSON.stringify(globalThis.siteCard ?? null)"));
            return data?.card === kind ? { ...d, anchor: data.anchor } : null;
          }).catch(async (e) => {
            const presses = await ui.eval("JSON.stringify(window.__presses?.slice(-6))");
            throw new Error(`${e.message}; cards seen: ${[...seen].join(" ")}; presses ${presses}`);
          });
          // The browser's record of the icon is this icon: the view's origin it implies
          // is the same for both icons of the bar.
          const implied = { x: drawn.anchor[0] - Math.round(face.x), y: drawn.anchor[1] - Math.round(face.y) };
          viewOrigin ??= implied;
          if (Math.abs(implied.x - viewOrigin.x) > 1 || Math.abs(implied.y - viewOrigin.y) > 1) {
            throw new Error(`the ${kind} card in the ${where} is anchored elsewhere: ${JSON.stringify({ implied, viewOrigin, anchor: drawn.anchor, face })}`);
          }
          // The card spans its icon and hangs from it.
          const center = viewOrigin.x + face.x + face.w / 2;
          const inside = center >= drawn.left + 12 && center <= drawn.right - 12;
          const near = Math.min(center - drawn.left, drawn.right - center) <= 64;
          if (!inside || !near) {
            throw new Error(`the ${kind} card in the ${where} does not hang from its icon: ${JSON.stringify({ center, left: drawn.left, right: drawn.right })}`);
          }
        }
        // A click on the open card's own icon closes it rather than opening it again.
        await leftClick(session, await centerOf(session, controls.shield));
        await cardClosed();
        await sleep(300);
        if ((await uiState()).card !== null) throw new Error("the shield's second click opened its card again");
      } finally {
        if (session !== ui) session.close();
        if ((await uiState()).card) {
          await press(surf, "Escape");
          await cardClosed().catch(() => {});
        }
        await command({ cmd: "set_address_bar", position: "sidebar" });
      }
    }
  });

  await check("using a site card never plays the address bar's focus animation", async () => {
    await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?popcheck=1` });
    await waitFor("cookie set", async () => (await activeTitle()) === "set popcheck=1");
    await ui.eval(`window.__pops = 0; document.addEventListener("animationstart", (e) => {
      if (e.animationName === "focus-pop") window.__pops += 1; }, true); 1`);
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("lock card", async () => (await drawnCard())?.text.includes("popcheck"));
    // Fold and unfold a section, open the confirmation and cancel it.
    const foldAt = await surf.eval(`(() => { const b = document.querySelector(".site-card [data-section='lock.cookies'] .card-fold");
      const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await leftClick(surf, foldAt);
    await leftClick(surf, foldAt);
    await clickCardButton("Clear site data…");
    await clickCardButton("Cancel");
    await press(surf, "Escape");
    await cardClosed();
    await sleep(300);
    const pops = await ui.eval("window.__pops");
    const looks = await ui.eval(`document.querySelector(".omnibox").matches(":has(input:focus)")`);
    if (pops !== 0 || looks) throw new Error(`the address bar animated ${pops} times (focused look: ${looks})`);
  });

  await check("a cookie can be deleted from the lock card, and a certificate copied as PEM", async () => {
    await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?dropme=1` });
    await waitFor("cookie set", async () => (await activeTitle()) === "set dropme=1");
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("lock card with the cookie", async () => (await drawnCard())?.text.includes("dropme"));
    const at = await surf.eval(`(() => { const b = [...document.querySelectorAll(".site-card .cookie")]
      .find((c) => c.querySelector(".cookie-name").textContent === "dropme")?.querySelector("button");
      if (!b) return null; b.scrollIntoView({ block: "nearest" }); const r = b.getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await leftClick(surf, at);
    await waitFor("cookie gone from the card", async () => {
      const d = await drawnCard();
      return d && !d.text.includes("dropme") && d.text.includes("Cookies");
    });
    await press(surf, "Escape");
    await cardClosed();
    await command({ cmd: "navigate", input: `${cardOrigin}/echo?dropped` });
    const title = await waitFor("echo", async () => {
      const t = await activeTitle();
      return t?.startsWith("echo dropped") ? t : null;
    });
    if (title.includes("dropme")) throw new Error(`still sent: ${title}`);
    // Copy as PEM, on the https fixture: the text put on the clipboard is the certificate.
    if (!secure) throw new Error(certProblem);
    await command({ cmd: "navigate", input: `${secure}/search?q=pem` });
    await waitFor("secure page", async () => (await uiState()).url.startsWith(secure));
    await ui.eval(`window.__copied = null; window.addEventListener("copy", (e) => {
      window.__copied = e.clipboardData?.getData("text/plain") ?? null; }); 1`);
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("certificate section", async () => (await drawnCard())?.text.includes("Certificate"));
    const fold = await surf.eval(`(() => { const b = document.querySelector(".site-card [data-section='lock.certificate'] .card-fold");
      const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    if (!(await surf.eval(`!!document.querySelector(".site-card [data-section='lock.certificate'].open")`))) await leftClick(surf, fold);
    const copyAt = await surf.eval(`(() => { const b = document.querySelector(".site-card .card-chain button");
      if (!b) return null; b.scrollIntoView({ block: "nearest" }); const r = b.getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await leftClick(surf, copyAt);
    const copied = await waitFor("copied", () => ui.eval("window.__copied"));
    const der = Buffer.from(copied.replace(/-----[^-]+-----/g, "").replace(/\s+/g, ""), "base64");
    if (new X509Certificate(der).fingerprint256 !== certFingerprint) throw new Error("the copied PEM is not the site's certificate");
    await press(surf, "Escape");
    await cardClosed();
  });

  await check("the lock card shows an https page's certificate with its real fingerprint", async () => {
    if (!secure) throw new Error(certProblem);
    await command({ cmd: "navigate", input: `${secure}/search?q=card` });
    await waitFor("secure page", async () => (await uiState()).url.startsWith(secure));
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("certificate section", async () => (await drawnCard())?.text.includes("Certificate"));
    if (!(await surf.eval(`!!document.querySelector(".site-card [data-section='lock.certificate'].open")`))) {
      const fold = await surf.eval(`(() => { const b = document.querySelector(".site-card [data-section='lock.certificate'] .card-fold");
        const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
      await leftClick(surf, fold);
    }
    const drawn = await waitFor("certificate", async () => {
      const d = await drawnCard();
      return d && d.text.includes("SHA-256") ? d : null;
    });
    const hash = await surf.eval(`document.querySelector(".site-card .card-hash").textContent.replace(/\\s+/g, "")`);
    if (hash !== certFingerprint) throw new Error(`fingerprint ${hash}, expected ${certFingerprint}`);
    if (!/127\.0\.0\.1/.test(drawn.text)) throw new Error(`the certificate's names are missing: ${drawn.text}`);
    await press(surf, "Escape");
    await cardClosed();
  });

  await check("site cards open from the top bar too, below its address field", async () => {
    await command({ cmd: "set_address_bar", position: "top" });
    const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
    const bar = new Session(t.webSocketDebuggerUrl);
    try {
      await waitFor("address bar in the top bar", () => bar.eval("!!document.querySelector('.omnibox .site-button')"));
      await leftClick(bar, await centerOf(bar, ".omnibox .site-button"));
      const drawn = await waitFor("lock card from the top bar", drawnCard);
      if (!insideWindow(drawn)) throw new Error(`the card is cut off: ${JSON.stringify(drawn)}`);
      const field = await bar.eval(`(() => { const r = document.querySelector(".omnibox").getBoundingClientRect(); return { left: r.left, bottom: r.bottom }; })()`);
      if (drawn.top < field.bottom) throw new Error(`the card covers the address field: ${drawn.top} < ${field.bottom}`);
      if (await bar.eval("document.activeElement?.matches('.omnibox input') ?? false")) throw new Error("the address field took the focus");
      await press(surf, "Escape");
      await cardClosed();
    } finally {
      bar.close();
      await command({ cmd: "set_address_bar", position: "sidebar" });
    }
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

  // Renderer processes of the browser (Linux: the process tree in /proc).
  const renderers = () => {
    const all = readdirSync("/proc").filter((p) => /^\d+$/.test(p)).flatMap((pid) => {
      try {
        const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
        const ppid = +stat.slice(stat.lastIndexOf(")") + 2).split(" ")[1];
        return [{ pid: +pid, ppid, cmd: readFileSync(`/proc/${pid}/cmdline`, "utf8") }];
      } catch { return []; }
    });
    const tree = new Set([child.pid]);
    for (let grew = true; grew;) {
      grew = false;
      for (const p of all) if (!tree.has(p.pid) && tree.has(p.ppid)) { tree.add(p.pid); grew = true; }
    }
    return all.filter((p) => tree.has(p.pid) && p.cmd.includes("--type=renderer")).length;
  };

  await check("the address bar moves to a top bar above the page, and the sidebar to the right", async () => {
    const url = `${origin}/one.html?layout`;
    await command({ cmd: "open_tab", url });
    const tab = await waitFor("layout tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url); });
    const pageTarget = await waitFor("layout tab target", async () => (await targets()).find((t) => t.url === url));
    const page = new Session(pageTarget.webSocketDebuggerUrl);
    // Sizes are compared with the sidebar's height (the window's) and the top bar's width
    // read at the same moment, as a tiling compositor may resize the window at any time.
    // The top bar is the window's title bar (TOP_BAR_HEIGHT, 40) across the whole width,
    // with the address field in it or in the sidebar. Below it the page sits under the
    // bar with a margin of 8 at the bottom and on the side away from the sidebar, the
    // same with the address field in either place, so its corners sit at its edges.
    const barTarget = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
    const bar = new Session(barTarget.webSocketDebuggerUrl);
    const layout = async () => {
      const [[w, h], [uiWidth, uiHeight], barWidth] = await Promise.all([
        page.eval("[innerWidth, innerHeight]"), ui.eval("[innerWidth, innerHeight]"), bar.eval("innerWidth")]);
      return { w, h, uiWidth, uiHeight, barWidth };
    };
    const belowBar = async () => { const l = await layout(); return l.h === l.uiHeight - 8 && l.w === l.barWidth - l.uiWidth - 8; };
    const inSidebar = belowBar;
    await waitFor("page with margins", inSidebar);
    const before = windows ? 0 : renderers();
    await command({ cmd: "set_address_bar", position: "top" });
    await waitFor("address bar in the top bar only", async () =>
      (await bar.eval("!!document.querySelector('.topbar-row .omnibox')")) && !(await ui.eval("!!document.querySelector('.omnibox')")));
    await waitFor("page below the bar", belowBar);
    // The bar is a popup of the UI page: no renderer process of its own, and no bridge.
    if (!windows && renderers() !== before) throw new Error(`renderers: ${before} before, ${renderers()} with the top bar`);
    if ((await bar.eval("typeof window.cefQuery")) !== "undefined") throw new Error("the top bar has the bridge");
    // Ctrl+L focuses the address bar where it is.
    await command({ cmd: "focus_address_bar" });
    await waitFor("focused in the top bar", async () => (await bar.eval("document.activeElement?.getAttribute('aria-label')")) === "Address and search bar");
    // Suggestions float over the page on the surface, below the field: the page never
    // moves, and the field keeps the focus.
    await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.focus(); i.value = "fixture";
      i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    const dropdown = await waitFor("suggestions over the page", () => surf.eval(`(() => {
      const l = document.querySelector(".dropdown-layer .suggestions"), place = document.body.dataset.place;
      if (!l || !place || !document.body.classList.contains("shown") || !l.querySelector(".suggestion")) return null;
      const [x, y] = JSON.parse(place), r = l.getBoundingClientRect();
      // The surface follows the list as it grows: wait until it holds all of it.
      const onSurface = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
      return onSurface && { top: y + r.top, rows: l.querySelectorAll(".suggestion").length }; })()`));
    if (!(await belowBar())) throw new Error("the page moved for the suggestions");
    if (dropdown.top < 40) throw new Error(`suggestions at ${dropdown.top}, over the address field`);
    if ((await bar.eval("document.activeElement?.getAttribute('aria-label')")) !== "Address and search bar") throw new Error("the field lost the focus");
    // The keyboard still walks the list from the field.
    await press(bar, "ArrowDown");
    await waitFor("first suggestion selected", () => surf.eval("!!document.querySelector('.dropdown-layer .suggestion.selected')"));
    await press(bar, "Escape");
    await surfaceAway();
    await bar.eval(`document.querySelector(".omnibox input").blur()`);
    // The top bar's address field gets the browser's menu on the surface, which leaves
    // the keyboard in the field; its edit entries act on the top bar's field.
    await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.focus(); i.value = "menu words";
      i.setSelectionRange(0, 0); })()`);
    await rightClick(bar, await centerOf(bar, ".omnibox input"));
    const fieldMenu = await openMenu("address_bar");
    if (fieldMenu.native) throw new Error("the top bar's menu is native");
    const fieldDrawn = await waitFor("field menu drawn", () => drawnMenu());
    if (!insideWindow(fieldDrawn)) throw new Error(`the field menu is cut off: ${JSON.stringify(fieldDrawn)}`);
    await chooseItem(fieldMenu, "Select all");
    await waitFor("selected in the top bar", () => bar.eval(`(() => { const i = document.querySelector(".omnibox input");
      return i.selectionStart === 0 && i.selectionEnd === i.value.length; })()`));
    await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = "";
      i.dispatchEvent(new Event("input", { bubbles: true })); i.blur(); })()`);
    await surfaceAway();
    if (!(await belowBar())) throw new Error("the page moved for the menu");
    // The sidebar moves to the other side: the page keeps its size.
    await command({ cmd: "set_sidebar_side", side: "right" });
    await waitFor("right", async () => (await uiState()).settings.sidebarSide === "right" && (await ui.eval("document.body.classList.contains('right')")));
    await waitFor("page below the bar, sidebar on the right", belowBar);
    const saved = await waitFor("layout saved", () => {
      try { const j = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); return j.address_bar === "top" && j.sidebar_side === "right" && j; } catch { return null; }
    });
    if (!saved) throw new Error("layout not saved");
    // Back to the sidebar: the address field leaves the bar, which stays as the title bar.
    await command({ cmd: "set_address_bar", position: "sidebar" });
    await command({ cmd: "set_sidebar_side", side: "left" });
    await waitFor("page back", inSidebar);
    await waitFor("address bar back in the sidebar", async () => (await ui.eval("!!document.querySelector('.omnibox')")) && !(await bar.eval("!!document.querySelector('.omnibox')")));
    await command({ cmd: "set_address_bar", position: "top" });
    await waitFor("shown again", belowBar);
    const bars = (await targets()).filter((t) => t.title === "Browser top bar").length;
    if (bars !== 1) throw new Error(`${bars} top bars`);
    await command({ cmd: "set_address_bar", position: "sidebar" });
    await waitFor("page back again", inSidebar);
    bar.close();
    page.close();
    await command({ cmd: "close_tab", id: tab.id });
    await waitFor("layout tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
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

  await check("a tab's context menu pins it into the tile grid", async () => {
    const id = (await uiState()).active;
    await ui.eval(`document.querySelector('.tab[data-id="${id}"]').dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, clientX: 40, clientY: 200 })); true`);
    await waitFor("menu", () => drawnMenu());
    if (!(await clickRow("Pin tab"))) throw new Error("no Pin tab row");
    await waitFor("pinned", async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === true);
    await waitFor("tile", async () => ui.eval("!!document.querySelector('.pinned-grid .tile')"));
    await surfaceAway();
    await command({ cmd: "set_pinned", id, pinned: false });
    await waitFor("unpinned", async () => (await uiState()).tabs.every((t) => !t.pinned));
  });

  await check("every part of the sidebar opens its own menu, inside the window", async () => {
    const surfaces = [
      [".tab.active", "tab"],
      [".new-tab", "new_tab_row"],
      [".switch", "workspace"],
      [".switch-caret", "switcher"],
      [".omnibox input", "address_bar"],
      // The footer's middle is the workspace switcher; the empty space below the tabs
      // is the sidebar's own.
      [".list", "sidebar_empty"],
    ];
    for (const [selector, context] of surfaces) {
      await rightClick(ui, await centerOf(ui, selector));
      const menu = await openMenu(context);
      if (menu.native) throw new Error(`the ${context} menu is native in the wide sidebar`);
      const drawn = await waitFor(`${context} menu drawn`, () => drawnMenu());
      if (drawn.role !== "menu" || !insideWindow(drawn)) throw new Error(`${context} menu: ${JSON.stringify(drawn)}`);
      // A text field's menu leaves the keyboard in the field; the others take it.
      await press(context === "address_bar" ? ui : surf, "Escape");
      await menuClosed();
      await surfaceAway();
    }
  });

  await check("menus are driven from the keyboard, with submenus", async () => {
    // No pointer position: opened as with the menu key, the first row highlighted.
    await ui.eval(`document.querySelector(".footer").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); true`);
    await openMenu("sidebar_empty");
    const activeLabel = (panel) => surf.eval(`document.querySelector(".menu-layer > " + ${JSON.stringify(panel)} + " .menu-item.active .menu-text")?.textContent ?? null`);
    if ((await waitFor("first row", () => activeLabel(".menu"))) !== "New tab") throw new Error("first row not highlighted");
    await waitFor("focus in the menu", () => surf.eval("document.hasFocus() && document.activeElement.matches('.menu')"));
    await press(surf, "t");
    if ((await activeLabel(".menu")) !== "Theme") throw new Error("type-ahead did not reach Theme");
    await press(surf, "ArrowRight");
    const sub = await waitFor("submenu", () => surf.eval(`(() => { const s = document.querySelector(".menu-layer > .menu.sub"); if (!s) return null;
      return [...s.querySelectorAll(".menu-item")].map((i) => i.getAttribute("role") + ":" + i.getAttribute("aria-checked")); })()`));
    if (sub.length !== 3 || !sub.every((r) => r.startsWith("menuitemradio:")) || sub.filter((r) => r.endsWith("true")).length !== 1) {
      throw new Error(`theme choices: ${JSON.stringify(sub)}`);
    }
    if ((await activeLabel(".menu.sub")) !== "Follow the system") throw new Error("submenu opened without its first row");
    const subDrawn = await drawnMenu(".menu-layer > .menu.sub");
    if (!subDrawn || !insideWindow(subDrawn)) throw new Error(`submenu cut off: ${JSON.stringify(subDrawn)}`);
    await press(surf, "Escape");
    await waitFor("submenu closed", async () => !(await surf.eval("!!document.querySelector('.menu-layer > .menu.sub')")) && (await activeLabel(".menu")) === "Theme");
    await press(surf, "Escape");
    await menuClosed();
    await surfaceAway();
    // The focus went back to the sidebar.
    await waitFor("focus back in the sidebar", () => ui.eval("document.hasFocus()"));
  });

  await check("a menu is shown at its final size from its first frame", async () => {
    // The surface gets its size only on the window (CEF clips overlays to it); the menu
    // must not be shown before it has that size, nor ever be drawn larger than it ends.
    const url = `${origin}/menu.html`;
    await command({ cmd: "navigate", input: url });
    await waitFor("menu page", async () => (await uiState()).url === url);
    const pageTarget = await waitFor("menu page target", async () => (await targets()).find((t) => t.url === url));
    const page = new Session(pageTarget.webSocketDebuggerUrl);
    try {
      for (const at of [{ x: 300, y: 120 }, { x: 500, y: 200 }]) {
        await surf.eval(`(() => { window.__frames = []; const f = () => { const m = document.querySelector(".menu-layer > .menu");
          const r = m?.getBoundingClientRect(); __frames.push([innerWidth, innerHeight, document.body.classList.contains("shown"),
          document.body.dataset.place ?? null, r ? [r.width, r.height] : null]); if (__frames.length < 120) requestAnimationFrame(f); };
          requestAnimationFrame(f); return true; })()`);
        await rightClick(page, at);
        await waitFor("menu drawn", () => drawnMenu());
        await sleep(400);
        const frames = await surf.eval("JSON.stringify(__frames)").then(JSON.parse);
        const place = JSON.parse(await surf.eval("document.body.dataset.place"));
        const final = await surf.eval(`(() => { const r = document.querySelector(".menu-layer > .menu").getBoundingClientRect(); return [r.width, r.height]; })()`);
        for (const [w, h, shown, , rect] of frames) {
          if (shown && (w !== place[2] || h !== place[3])) throw new Error(`shown at ${w}x${h} for a ${place[2]}x${place[3]} surface`);
          // One pixel for the spring's overshoot.
          if (shown && rect && (rect[0] > final[0] + 1 || rect[1] > final[1] + 1)) {
            throw new Error(`panel drawn at ${rect[0]}x${rect[1]}, larger than its ${final[0]}x${final[1]}`);
          }
        }
        if (!frames.some(([, , shown]) => shown)) throw new Error("no frame was recorded while shown");
        await press(surf, "Escape");
        await menuClosed();
        await surfaceAway();
      }
    } finally {
      page.close();
    }
  });

  await check("the sidebar and the top bar take clicks after every way a menu closes", async () => {
    // Native input: DevTools input goes straight to a page and would miss a view that no
    // longer gets the window's clicks (an overlay off the window took them once).
    if (!display) throw new Error("needs the isolated display: native clicks would go to the desktop");
    if (!findProgram("xdotool")) throw new Error("needs xdotool to click on the isolated display");
    const xdo = (...args) => execFileSync("xdotool", args.map(String), { env: { ...process.env, ...display.env } });
    const [wx, wy] = await ui.eval("[screenX, screenY]");
    const nativeClick = async (x, y, button = 1) => {
      xdo("mousemove", Math.round(wx + x), Math.round(wy + y));
      await sleep(60);
      xdo("click", button);
      await sleep(250);
    };
    // Counts presses in a document without letting them do anything.
    const swallow = (session) => session.eval(`(() => { window.__presses = 0;
      window.__swallow ??= (e) => { if (e.type === "pointerdown") window.__presses++; e.preventDefault(); e.stopImmediatePropagation(); };
      for (const t of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) addEventListener(t, window.__swallow, true); return true; })()`);
    const release = (session) => session.eval(`(() => { for (const t of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) removeEventListener(t, window.__swallow, true); return true; })()`);
    const takesClicks = async (session, points, origin) => {
      await swallow(session);
      for (const [x, y] of points) await nativeClick(origin[0] + x, origin[1] + y);
      const presses = await session.eval("window.__presses");
      await release(session);
      return presses === points.length;
    };
    const sidebarPoints = [[120, 60], [120, 200], [40, 400]];
    const url = `${origin}/menu.html`;
    await command({ cmd: "navigate", input: url });
    await waitFor("menu page", async () => (await uiState()).url === url);
    const pageTarget = await waitFor("menu page target", async () => (await targets()).find((t) => t.url === url));
    const page = new Session(pageTarget.webSocketDebuggerUrl);
    const sidebarWidth = await ui.eval("innerWidth");
    try {
      if (!(await takesClicks(ui, sidebarPoints, [0, 0]))) throw new Error("the sidebar takes no clicks before any menu");
      const ways = {
        escape: async () => { xdo("key", "Escape"); await sleep(300); },
        choice: async (place) => {
          const at = await surf.eval(`(() => { const row = [...document.querySelectorAll(".menu-layer > .menu:not(.closing) .menu-item")]
            .find((r) => r.querySelector(".menu-text")?.textContent.startsWith("Copy")); const r = row.getBoundingClientRect();
            return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
          await nativeClick(place[0] + at[0], place[1] + at[1]);
        },
        "click outside": async () => nativeClick(sidebarWidth + 40, (await ui.eval("innerHeight")) - 40),
        "focus leaving": async () => { await command({ cmd: "focus_address_bar" }); await sleep(300); },
      };
      for (const [opener, open] of [
        ["sidebar", async () => rightClick(ui, await centerOf(ui, ".tab.active"))],
        ["page", async () => rightClick(page, { x: 300, y: 120 })],
      ]) {
        for (const [way, close] of Object.entries(ways)) {
          await open();
          const drawn = await waitFor(`${opener} menu drawn`, () => drawnMenu());
          if (!drawn) throw new Error(`no ${opener} menu`);
          await close(JSON.parse(await surf.eval("document.body.dataset.place")));
          await menuClosed();
          await surfaceAway();
          await ui.eval("document.activeElement?.blur?.(); true");
          if (!(await takesClicks(ui, sidebarPoints, [0, 0]))) throw new Error(`the sidebar takes no clicks after a ${opener} menu closed by ${way}`);
        }
      }
      // The top bar, after a menu of its own field.
      await command({ cmd: "set_address_bar", position: "top" });
      const barTarget = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
      const bar = new Session(barTarget.webSocketDebuggerUrl);
      try {
        await waitFor("bar laid out", async () => (await bar.eval("innerWidth")) > 100 && !!(await bar.eval("document.querySelector('.omnibox input')")));
        const barWidth = await bar.eval("innerWidth");
        // The bar's empty space is the window's title bar (a drag region, ADR 0015) and
        // takes no clicks by design: press the address field and a navigation button.
        const centerIn = (selector) => bar.eval(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
          return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
        const barPoints = [await centerIn(".omnibox input"), await centerIn(".topbar-row .nav button:last-of-type")];
        await rightClick(bar, await centerOf(bar, ".omnibox input"));
        await waitFor("field menu drawn", () => drawnMenu());
        await nativeClick(sidebarWidth + barWidth / 2, (await ui.eval("innerHeight")) - 40);
        await menuClosed();
        await surfaceAway();
        // The bar spans the window above the sidebar (ADR 0015): place its points from
        // its own position on screen, not the sidebar's.
        const [bx, by] = await bar.eval("[screenX, screenY]");
        if (!(await takesClicks(bar, barPoints, [bx - wx, by - wy]))) throw new Error("the top bar takes no clicks after its menu closed");
        if (!(await takesClicks(ui, sidebarPoints, [0, 0]))) throw new Error("the sidebar takes no clicks after the top bar's menu closed");
      } finally {
        bar.close();
        await command({ cmd: "set_address_bar", position: "sidebar" });
      }
    } finally {
      page.close();
    }
  });

  await check("menus in the compact sidebar are drawn over the page, so nothing cuts them off", async () => {
    await command({ cmd: "set_compact", compact: true });
    await waitFor("compact", async () => (await uiState()).compact && (await ui.eval("innerWidth")) < 100);
    const id = (await uiState()).active;
    await rightClick(ui, await centerOf(ui, `.tab[data-id="${id}"]`));
    const menu = await openMenu("tab");
    if (menu.native) throw new Error("the compact sidebar's menu is native");
    const drawn = await waitFor("drawn", () => drawnMenu());
    const sidebarWidth = await ui.eval("innerWidth");
    if (!insideWindow(drawn) || drawn.right <= sidebarWidth) throw new Error(`not over the page: ${JSON.stringify(drawn)}, sidebar ${sidebarWidth}`);
    if (!(await ui.eval(`document.querySelector('.tab[data-id="${id}"]').classList.contains("menu-target")`))) throw new Error("its tab is not marked");
    if (!(await clickRow("Pin tab"))) throw new Error("no Pin tab row");
    await menuClosed();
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
      await command({ cmd: "set_follow_system_theme", follow: false });
      await command({ cmd: "set_theme", light: false });
    }
  });
  // The search engine is a list of its own (custom engines); the theme is a choice item.
  async function settingsMenus() {
    await command({ cmd: "set_settings_open", open: true });
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Appearance")).click(); true`);
    await waitFor("theme item", () => ui.eval(`!!document.querySelector('[data-setting="appearance/theme"] > *')`));
    await rightClick(ui, await centerOf(ui, '[data-setting="appearance/theme"] > *'));
    const menu = await openMenu("setting");
    const light = findItem(menu.items, "Light");
    if (!light?.radio || menu.native) throw new Error(`theme menu: ${JSON.stringify(labelsOf(menu.items))}`);
    // Chosen with a click on the drawn menu, as a user does.
    await waitFor("drawn", () => drawnMenu());
    if (!(await clickRow("Light"))) throw new Error("no Light row");
    await waitFor("theme chosen", async () => (await uiState()).light === true);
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
      if (menu.native) throw new Error("the page's menu is native");
      const privateEntry = findItem(menu.items, "Open link in private tab");
      if (!privateEntry?.enabled) throw new Error("the private tab entry is missing or disabled");
      if (!findItem(menu.items, "Inspect")) throw new Error("no Inspect on a throwaway profile");
      // Drawn over the page, inside the window, and chosen with a click.
      const drawn = await waitFor("page menu drawn", () => drawnMenu());
      const sidebarWidth = await ui.eval("innerWidth");
      if (!insideWindow(drawn) || drawn.left < sidebarWidth) throw new Error(`not over the page: ${JSON.stringify(drawn)}`);
      if (!(await clickRow("Open link in new tab"))) throw new Error("no Open link in new tab row");
      await menuClosed();
      await surfaceAway();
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
      await surfaceAway();

      // A web page cannot reach the surface's document by its window name.
      const tabsBefore = new Set((await uiState()).tabs.map((t) => t.id));
      const reached = await page.eval(`(() => { const w = window.open("", "browser-surface");
        if (!w) return "blocked"; let title; try { title = w.document.title; } catch { title = "cross-origin"; } w.close(); return title; })()`, true);
      if (reached === "Browser surface") throw new Error("a web page reached the surface");
      for (const t of (await uiState()).tabs.filter((x) => !tabsBefore.has(x.id))) await command({ cmd: "close_tab", id: t.id });
      await command({ cmd: "activate", id: tab, focus: true });
      await waitFor("back on the menu page again", async () => (await uiState()).active === tab);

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

  await check("Inspect docks DevTools in the window; they follow their tab and close with it", async () => {
    const url = `${origin}/menu.html#inspect`;
    await command({ cmd: "open_tab", url });
    const target = await waitFor("page to inspect", async () => (await targets()).find((x) => x.url === url));
    const tab = await waitFor("its tab active", async () => { const st = await uiState(); return st.url === url && st.active; });
    const page = new Session(target.webSocketDebuggerUrl);
    const devtoolsTargets = async () => (await allTargets()).filter((x) => x.url.startsWith("devtools://"));
    // Top-level windows on the browser's own X display; null when that cannot be told.
    const topWindows = () => {
      if (!display?.env.DISPLAY || !findProgram("xdotool")) return null;
      try {
        const env = { ...process.env, DISPLAY: display.env.DISPLAY };
        delete env.WAYLAND_DISPLAY;
        return execFileSync("xdotool", ["search", "--maxdepth", "1", "--onlyvisible", "--name", ""], { env })
          .toString().trim().split("\n").filter(Boolean).length;
      } catch (e) {
        return e.status === 1 ? 0 : null;
      }
    };
    const key = async (session, code, modifiers) => {
      for (const type of ["rawKeyDown", "keyUp"]) {
        await session.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode: code, nativeVirtualKeyCode: code, modifiers });
      }
    };
    const docked = async () => { const st = await uiState(); return st.dockOpen && st.tabs.find((x) => x.id === tab)?.devtools; };
    let devtools;
    try {
      await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
      const windowsBefore = topWindows();
      await rightClick(page, await centerOf(page, "#p"));
      await chooseItem(await openMenu("page"), "Inspect");
      await waitFor("DevTools in the dock", docked);
      const found = await waitFor("a DevTools target", async () => (await devtoolsTargets())[0]);
      devtools = new Session(found.webSocketDebuggerUrl);
      // They show the element under the pointer: the selected row is the paragraph's.
      const selected = `(() => { const out = []; const walk = (root) => { for (const e of root.querySelectorAll("*")) {
        if (e.shadowRoot) walk(e.shadowRoot); if (e.matches("li.selected")) out.push(e.textContent); } }; walk(document); return out.join(" | "); })()`;
      // DevTools put zero-width spaces between the parts of a tag.
      await waitFor("the paragraph selected in DevTools", async () => (await devtools.eval(selected)).replaceAll("\u200b", "").includes('id="p"'), 15000);
      // In the browser window: the same outer bounds as the UI page's, and narrower inside.
      const bounds = "JSON.stringify([screenX, screenY, outerWidth, outerHeight])";
      const [own, window] = [await devtools.eval(bounds), await ui.eval(bounds)];
      if (own !== window) throw new Error(`DevTools window ${own}, browser window ${window}`);
      if ((await devtools.eval("innerWidth")) >= (await ui.eval("outerWidth")) - (await ui.eval("innerWidth"))) {
        throw new Error("DevTools take the whole page area");
      }
      if (windowsBefore !== null && topWindows() !== windowsBefore) throw new Error(`top-level windows ${windowsBefore} -> ${topWindows()}`);
      if (windowsBefore === null) console.log("note: no xdotool or own display; the window count was not checked");

      // They have the browser's appearance (ui/devtools-theme.css), in its light and its
      // dark theme, switched live. Read from what DevTools draw with the tokens (their
      // root view's background, their text's font), so that a CEF bump that renames the
      // tokens fails here; Chromium's own dark background is rgb(40, 40, 40).
      const look = () => devtools.eval(`(() => { const view = document.querySelector(".root-view");
        return (view ? getComputedStyle(view).backgroundColor : "no root view") + " " + getComputedStyle(document.body).fontFamily; })()`);
      const expected = (light) => `${light ? "rgb(255, 255, 255)" : "rgb(31, 31, 34)"} "Inter Variable", system-ui, sans-serif`;
      const light = (await uiState()).light;
      await waitFor("DevTools in the browser's appearance", async () => (await look()) === expected(light));
      await command({ cmd: "set_theme", light: !light });
      await waitFor("DevTools in the other theme", async () => (await look()) === expected(!light));
      await command({ cmd: "set_theme", light });
      await waitFor("DevTools back in the first theme", async () => (await look()) === expected(light));

      // A menu opened at the page's edge reaches over the dock: it is drawn on the
      // surface, with a snapshot of DevTools under it rather than a plain edge.
      const failedBefore = stderr.split("snapshot under the menu failed").length;
      const edge = await page.eval("({ x: innerWidth - 4, y: 60 })");
      await rightClick(page, edge);
      const overDock = await openMenu("page");
      if (overDock.native) throw new Error("the menu over the dock is native");
      const drawnOver = await waitFor("menu over the dock drawn", () => drawnMenu());
      if (!insideWindow(drawnOver)) throw new Error(`menu over the dock cut off: ${JSON.stringify(drawnOver)}`);
      await sleep(600);
      await command({ cmd: "close_menu", menu: overDock.token, refocus: false });
      await menuClosed();
      await surfaceAway();
      if (stderr.split("snapshot under the menu failed").length !== failedBefore) {
        throw new Error("a snapshot under the menu over the dock failed");
      }

      // Keys in DevTools open nothing: no tab, no window, no dialog.
      const tabsBefore = (await uiState()).tabs.length;
      const pagesBefore = (await targets()).length;
      for (const code of [0x4e, 0x54, 0x53, 0x50, 0x4f]) await key(devtools, code, 2); // Ctrl+N, T, S, P, O
      await sleep(500);
      if ((await uiState()).tabs.length !== tabsBefore) throw new Error("a key in DevTools opened a tab");
      if ((await targets()).length !== pagesBefore) throw new Error("a key in DevTools opened a page");
      if (windowsBefore !== null && topWindows() !== windowsBefore) throw new Error("a key in DevTools opened a window");

      // Their WebSocket server takes only DevTools' own connection: not one from a
      // program (no DevTools origin), nor one to another path.
      const bridge = new URL(found.url).searchParams.get("ws");
      const refused = (url) => new Promise((resolve) => {
        const ws = new WebSocket(url);
        ws.onopen = () => { ws.close(); resolve(false); };
        ws.onerror = () => resolve(true);
      });
      if (!(await refused(`ws://${bridge}`))) throw new Error("a connection without DevTools' origin was accepted");
      if (!(await refused(`ws://${bridge.replace(/\/[0-9a-f]+$/, "/0")}`))) throw new Error("a connection to another path was accepted");
      if (!bridge.startsWith("127.0.0.1:")) throw new Error(`the bridge listens on ${bridge}`);

      // Another tab hides them; coming back shows them again, still open.
      const other = (await uiState()).tabs.find((x) => x.id !== tab).id;
      await command({ cmd: "activate", id: other, focus: true });
      await waitFor("dock put away", async () => !(await uiState()).dockOpen);
      if ((await devtoolsTargets()).length !== 1) throw new Error("switching tabs closed DevTools");
      await command({ cmd: "activate", id: tab, focus: true });
      await waitFor("dock back", docked);

      // F12 in the page closes them once the dock has slid out; the command opens them again.
      await key(page, 0x7b, 0);
      await waitFor("DevTools closed", async () => !(await uiState()).dockOpen && (await devtoolsTargets()).length === 0);
      // Their server is gone with them: nothing listens on its port any more.
      const port = Number(bridge.split("/")[0].split(":")[1]);
      const listening = () => new Promise((resolve) => {
        const socket = connect(port, "127.0.0.1", () => { socket.destroy(); resolve(true); });
        socket.on("error", () => resolve(false));
      });
      await waitFor("their server stopped", async () => !(await listening()));
      // What they turned on in the page ended with them: a debugger statement does not
      // pause the page (DevTools enable the debugger), so it answers at once.
      const answer = await Promise.race([page.eval("(() => { debugger; return 1; })()"), sleep(3000).then(() => "paused")]);
      if (answer !== 1) throw new Error(`the page ${answer} after DevTools closed`);
      await command({ cmd: "toggle_dev_tools" });
      await waitFor("DevTools open again", docked);
      await waitFor("their target", async () => (await devtoolsTargets()).length === 1);
    } finally {
      devtools?.close();
      page.close();
    }
    // Closing the tab closes its DevTools, and only them: the window stays.
    await command({ cmd: "close_tab", id: tab });
    await waitFor("DevTools gone with their tab", async () => (await devtoolsTargets()).length === 0);
    const st = await uiState();
    if (st.dockOpen || st.tabs.some((x) => x.id === tab)) throw new Error("the dock or the tab is still there");
    // The window's overlays outlive DevTools: a menu is still drawn on the surface.
    await rightClick(ui, await centerOf(ui, ".tab.active"));
    const menu = await openMenu("tab");
    if (menu.native) throw new Error("menus became native after DevTools closed");
    await waitFor("menu drawn", () => drawnMenu());
    await command({ cmd: "close_menu", menu: menu.token });
    await menuClosed();
    await surfaceAway();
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
    if (dividerMenu.native) throw new Error("the divider menu is native");
    const dividerDrawn = await waitFor("divider menu drawn", () => drawnMenu());
    if (!insideWindow(dividerDrawn)) throw new Error(`divider menu cut off: ${JSON.stringify(dividerDrawn)}`);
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
    // Shown in the sidebar, the list floats over the tabs instead of pushing them down.
    const listTop = () => ui.eval(`document.querySelector(".list").getBoundingClientRect().top`);
    const top = await listTop();
    await command({ cmd: "focus_address_bar" });
    await waitFor("address bar focused", async () => (await ui.eval("document.activeElement?.getAttribute('aria-label')")) === "Address and search bar");
    await ui.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = "fixture find";
      i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    await waitFor("suggestions shown", async () => (await ui.eval("document.querySelectorAll('.suggestion').length")) > 0);
    if ((await listTop()) !== top) throw new Error(`the tab list moved from ${top} to ${await listTop()}`);
    const covered = await ui.eval(`(() => { const s = document.querySelector(".suggestions").getBoundingClientRect();
      const e = document.elementFromPoint(s.left + s.width / 2, s.bottom - 4); return !!e?.closest(".suggestions"); })()`);
    if (!covered) throw new Error("the suggestions are drawn under the tab list");
    await ui.eval(`document.querySelector(".omnibox input").blur()`);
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

  await check("credentials typed in the address bar are neither opened nor searched", async () => {
    // A local page, whose address nothing changes behind the test's back.
    const before = `${origin}/one.html?credentials`;
    await command({ cmd: "navigate", input: before });
    await waitFor("on the local page", async () => (await uiState()).url === before);
    for (const input of ["user:hunter2@127.0.0.1", `http://user:hunter2@127.0.0.1:${server.address().port}/one.html`]) {
      const answer = await command({ cmd: "navigate", input });
      if (!String(answer).startsWith("ok")) throw new Error(`navigate answered ${answer}`);
      const notice = await waitFor("notice", async () => (await uiState()).notice);
      if (!notice.includes("user name or password") || notice.includes("hunter2")) throw new Error(`notice: ${notice}`);
      await sleep(300);
      if ((await uiState()).url !== before) throw new Error(`went to ${(await uiState()).url}`);
      await command({ cmd: "dismiss_notice" });
      await waitFor("notice dismissed", async () => (await uiState()).notice === null);
    }
    if (stderr.includes("hunter2")) throw new Error("the password reached the log");
  });

  let fixtureEngine = null;
  await check("custom search engines are validated, saved and searched by keyword", async () => {
    if (!secure) throw new Error(certProblem);
    const file = join(profile, "settings.json");
    const engine = (fields) => command({ cmd: "save_search_engine", id: null, suggest_url: null, keyword: null, ...fields });
    for (const search_url of ["http://127.0.0.1/?q=%s", "javascript:alert(%s)", `${secure}/search?q=`, `${secure}/search?q=%s&r=%s`]) {
      const refused = await engine({ name: "Bad", search_url });
      if (!String(refused).startsWith("ERR 400")) throw new Error(`accepted ${search_url}: ${refused}`);
    }
    const added = await engine({ name: "Fixture", search_url: `${secure}/search?q=%s`, suggest_url: `${secure}/suggest?q=%s`, keyword: "fx" });
    if (added !== "ok") throw new Error(`not added: ${added}`);
    fixtureEngine = await waitFor("engine listed", async () => (await uiState()).settings.customEngines.find((e) => e.name === "Fixture"));
    const twin = await engine({ name: "Twin", search_url: `${secure}/search?q=%s`, keyword: "FX" });
    if (!String(twin).includes("keyword")) throw new Error(`duplicate keyword accepted: ${twin}`);
    await command({ cmd: "navigate", input: "fx hello world" });
    await waitFor("keyword search", async () => (await activeTitle()) === "Results: hello world");
    await command({ cmd: "set_search_engine", engine: { custom: fixtureEngine.id } });
    await command({ cmd: "navigate", input: "plain words" });
    await waitFor("default search", async () => (await activeTitle()) === "Results: plain words");
    await waitFor("engine saved", async () => {
      const saved = existsSync(file) && JSON.parse(readFileSync(file, "utf8"));
      return saved && saved.search?.custom === fixtureEngine.id && saved.custom_engines?.some((e) => e.keyword === "fx");
    });
  });

  await check("search suggestions are opt-in, cookieless, filtered and shown as searches", async () => {
    if (!secure || !fixtureEngine) throw new Error(certProblem || "no fixture engine");
    const suggest = (input) => command({ cmd: "suggest", input });
    const searches = async () => (await uiState()).suggestions.filter((s) => s.kind === "search");
    // Off by default: nothing leaves the browser.
    if ((await uiState()).settings.remoteSuggestions) throw new Error("on by default");
    await suggest("alpha");
    await sleep(800);
    if (suggestLog.length) throw new Error(`sent while off: ${suggestLog.map((l) => l.q)}`);

    await command({ cmd: "set_remote_suggestions", enabled: true });
    await waitFor("on", async () => (await uiState()).settings.remoteSuggestions);
    // Typed quickly: only the last input is sent.
    await ui.eval(`["g", "ga", "gam", "game"].forEach((input) => cefQuery({ request: JSON.stringify({ cmd: "suggest", input }),
      onSuccess() {}, onFailure() {} })); true`);
    const game = await waitFor("game suggestions", async () => {
      const found = await searches();
      return found.length === 2 && found;
    });
    if (game[0].title !== "game one" || game[0].url !== `${secure}/search?q=game+one`) throw new Error(`unexpected ${JSON.stringify(game)}`);
    if (suggestLog.map((l) => l.q).join() !== "game") throw new Error(`sent ${suggestLog.map((l) => l.q)}`);

    // The answer set a cookie; the next request must not carry it.
    await suggest("beta");
    await waitFor("beta suggestions", async () => (await searches())[0]?.title === "beta one");
    const allowed = ["accept", "accept-encoding", "accept-language", "connection", "host", "sec-fetch-dest", "sec-fetch-mode", "sec-fetch-site", "user-agent"];
    for (const { q, headers } of suggestLog) {
      const names = Object.keys(headers).sort();
      if (names.join() !== allowed.join()) throw new Error(`request for ${q} sent headers ${names}`);
      if (headers.accept !== "application/x-suggestions+json, application/json") throw new Error(`accept: ${headers.accept}`);
    }

    // Addresses, credentials, paths and numbers are never sent; neither is the keyword.
    const before = suggestLog.length;
    for (const input of ["user:hunter2@example.org", "https://example.org/?token=1", "EXAMPLE.org/private",
      "alice@example.org", "/etc/passwd", "4111 1111 1111 1111", "password=hunter2", "fx example.org", "x".repeat(81)]) {
      await suggest(input);
    }
    await sleep(800);
    if (suggestLog.length !== before) throw new Error(`sent ${suggestLog.slice(before).map((l) => l.q)}`);
    await suggest("fx keyword query");
    await waitFor("keyword suggestions", async () => (await searches())[0]?.title === "keyword query one");
    if (suggestLog.at(-1).q !== "keyword query") throw new Error(`sent ${suggestLog.at(-1).q}`);

    // Nothing typed in a private tab is sent, although suggestions are on and the same
    // input is sent from a normal tab.
    const normalTab = (await uiState()).active;
    await command({ cmd: "new_private_tab" });
    const privateTab = await waitFor("a private tab for suggestions", async () => {
      const s = await uiState();
      const t = s.tabs.find((x) => x.id === s.active);
      return t?.session.kind === "private" && t;
    });
    const sentBefore = suggestLog.length;
    for (const input of ["puppies", "fx puppies"]) await suggest(input);
    await sleep(800);
    if (suggestLog.length !== sentBefore) throw new Error(`sent from a private tab: ${suggestLog.slice(sentBefore).map((l) => l.q)}`);
    if ((await searches()).length) throw new Error("search suggestions shown in a private tab");
    await command({ cmd: "close_tab", id: privateTab.id });
    await waitFor("private tab closed", async () => !(await uiState()).tabs.some((t) => t.id === privateTab.id));
    await command({ cmd: "activate", id: normalTab, focus: true });
    await suggest("puppies");
    await waitFor("sent from the normal tab", async () => suggestLog.at(-1)?.q === "puppies");

    // Oversized and malformed answers show nothing.
    for (const input of ["huge", "broken"]) {
      await suggest(input);
      await waitFor(`request for ${input}`, async () => suggestLog.some((l) => l.q === input));
      await sleep(400);
      if ((await searches()).length) throw new Error(`${input} answer shown`);
    }

    // Suggestions are cleaned and shown as text.
    await ui.send("Emulation.setFocusEmulationEnabled", { enabled: true });
    await ui.eval(`(() => { const a = document.querySelector(".omnibox input"); a.focus(); a.value = "hostile";
      a.dispatchEvent(new InputEvent("input", { bubbles: true })); return true; })()`);
    const shown = await waitFor("hostile suggestions shown", async () => {
      const titles = await ui.eval(`[...document.querySelectorAll(".suggestion.search .suggestion-title")].map((e) => e.textContent)`);
      return titles.length === 3 && titles;
    });
    if (shown.join("|") !== "evil|<img src=x onerror=alert(1)>|fine one") throw new Error(`shown ${JSON.stringify(shown)}`);
    if (await ui.eval(`document.querySelectorAll(".suggestions img").length`)) throw new Error("markup was interpreted");
    await ui.eval(`document.querySelector(".omnibox input").blur(); true`);
    await ui.send("Emulation.setFocusEmulationEnabled", { enabled: false });

    // Turned off again: nothing is sent.
    await command({ cmd: "set_remote_suggestions", enabled: false });
    const sent = suggestLog.length;
    await suggest("delta");
    await sleep(800);
    if (suggestLog.length !== sent) throw new Error("sent after turning suggestions off");
    await suggest("");
  });

  await check("removing the default search engine falls back to the built-in one", async () => {
    if (!fixtureEngine) throw new Error(certProblem || "no fixture engine");
    await command({ cmd: "remove_search_engine", id: fixtureEngine.id });
    await waitFor("removed", async () => {
      const s = await uiState();
      return s.settings.customEngines.length === 0 && s.settings.search === "duck_duck_go";
    });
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
    // The menu has the keyboard; Escape closes it and gives the focus back to the sheet.
    await waitFor("download menu drawn", () => drawnMenu());
    await press(surf, "Escape");
    await menuClosed();
    await press(ui, "Escape");
    await waitFor("sheet closed", async () => !(await ui.eval("!!document.querySelector('.sheet.downloads')")));
  });

  // Groups and workspaces, driven through commands and real pointer drags.
  const shownIn = (st, w) => st.tabs.filter((t) => t.workspace === w && !t.pinned);
  // The element is scrolled into view first: DevTools only delivers input inside the
  // viewport, and a tiling compositor may give the window little room. Rows glide after
  // every change, so the point is only taken once the element itself is under it (a row
  // gliding past would otherwise take the press).
  const rectOf = async (selector) => {
    await atRest(ui);
    const found = await waitFor(`${selector} under its own centre`, () => ui.eval(`(() => {
      const e = document.querySelector(${JSON.stringify(selector)});
      if (!e) return { missing: true };
      e.scrollIntoView({ block: "nearest" });
      const r = e.getBoundingClientRect(); const x = r.x + r.width / 2, y = r.y + r.height / 2;
      return e.contains(document.elementFromPoint(x, y)) && { x, y, h: r.height }; })()`), 3000);
    return found.missing ? null : found;
  };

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

  // Makes a group of the last two unpinned tabs of the workspace on screen (opening tabs
  // until it has `count`) and returns the group with the workspace's tab ids before it.
  const groupOfLastTwo = async (count) => {
    let st = await uiState();
    for (let n = shownIn(st, st.activeWorkspace).length; n < count; n++) await command({ cmd: "open_tab", url: `${origin}/two.html` });
    st = await waitFor(`${count} tabs`, async () => { const x = await uiState(); return shownIn(x, x.activeWorkspace).length >= count ? x : null; });
    const ids = shownIn(st, st.activeWorkspace).map((t) => t.id);
    const [x, y] = ids.slice(-2);
    await command({ cmd: "new_group", tab: x });
    const g = await waitFor("group", async () => (await uiState()).tabs.find((t) => t.id === x)?.group);
    await command({ cmd: "move_tab", id: y, before: null, workspace: null, group: g });
    await waitFor("two tabs in the group", async () => (await uiState()).tabs.filter((t) => t.group === g).length === 2);
    await waitFor("header drawn", () => ui.eval(`!!document.querySelector('.group-header[data-group="${g}"]')`));
    return { g, ids };
  };
  const shownOrder = async () => { const x = await uiState(); return shownIn(x, x.activeWorkspace).map((t) => t.id).join(","); };

  await check("a group is dragged by its header and lands whole between ungrouped tabs", async () => {
    const { g, ids } = await groupOfLastTwo(4);
    const [t0, t1, x, y] = ids.slice(-4);
    const rest = ids.slice(0, -4);
    const header = () => rectOf(`.group-header[data-group="${g}"]`);
    // The upper half of a tab's row where the layout puts it once the drag has folded
    // the group's rows, without the transform of a row making room.
    const upperHalf = (id) => () => ui.eval(`(() => { const e = document.querySelector('.tab[data-id="${id}"]');
      const r = e.getBoundingClientRect(); const dy = new DOMMatrix(getComputedStyle(e).transform).m42;
      return { x: r.x + r.width / 2, y: r.y - dy + r.height * 0.25 }; })()`);
    const drag = async (to) => { const from = await header(); await nativeDrag(from, upperHalf(to), { via: [{ ...from, rest: 300 }] }); };
    // To the start of these four: above the first tab.
    await drag(t0);
    let want = [...rest, x, y, t0, t1].join(",");
    await waitFor(`order ${want}`, async () => (await shownOrder()) === want);
    // The moved rows glide to their new places (captureRows).
    await waitFor("rows glide", () => ui.eval(`document.getAnimations().some((a) => a.id === "glide")`), 2000);
    // Between two ungrouped tabs.
    await sleep(400);
    await drag(t1);
    want = [...rest, t0, x, y, t1].join(",");
    await waitFor(`order ${want}`, async () => (await shownOrder()) === want);
    const st = await uiState();
    if (st.tabs.find((t) => t.id === x)?.group !== g || st.tabs.find((t) => t.id === y)?.group !== g) throw new Error("the group lost a tab");
    if (st.groups.find((gr) => gr.id === g)?.collapsed) throw new Error("dragging the header toggled the group");
    await command({ cmd: "ungroup", id: g });
    await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
  });

  await check("rows hold still while a dragged group rests over them", async () => {
    const { g, ids } = await groupOfLastTwo(4);
    const first = await rectOf(`.tab[data-id="${ids.at(-4)}"]`);
    const from = await rectOf(`.group-header[data-group="${g}"]`);
    await ui.send("Input.setInterceptDrags", { enabled: true });
    const intercepted = ui.once("Input.dragIntercepted");
    await mouse("mousePressed", from.x, from.y);
    for (let i = 1; i <= 4; i++) await mouse("mouseMoved", from.x, from.y + i * 3);
    const { data } = await Promise.race([intercepted, sleep(3000).then(() => { throw new Error("no drag started"); })]);
    const point = { x: first.x, y: first.y + first.h * 0.25 };
    const seen = [];
    await ui.send("Input.dispatchDragEvent", { type: "dragEnter", x: from.x, y: from.y, data });
    for (let i = 0; i < 6; i++) {
      await ui.send("Input.dispatchDragEvent", { type: "dragOver", x: point.x, y: point.y, data });
      await sleep(60);
      seen.push(await ui.eval(`[...document.querySelectorAll(".tabs > .row.shift-down")].map((e) => e.dataset.id ?? e.dataset.group).join()`));
    }
    const lifted = await ui.eval(`[...document.querySelectorAll(".tabs > .row.drag-source")].length`);
    await ui.send("Input.dispatchDragEvent", { type: "dragCancel", x: point.x, y: point.y, data });
    await mouse("mouseReleased", point.x, point.y);
    await ui.send("Input.setInterceptDrags", { enabled: false });
    await command({ cmd: "ungroup", id: g });
    await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
    if (lifted !== 3) throw new Error(`expected the header and both tabs lifted, got ${lifted} rows`);
    if (new Set(seen).size !== 1 || seen[0] === "") throw new Error(`rows moved between events: ${JSON.stringify(seen)}`);
  });

  // A native drag held step by step, to look at the list between events.
  const heldDrag = async (from) => {
    await ui.send("Input.setInterceptDrags", { enabled: true });
    const intercepted = ui.once("Input.dragIntercepted");
    await mouse("mousePressed", from.x, from.y);
    for (let i = 1; i <= 4; i++) await mouse("mouseMoved", from.x, from.y + i * 3);
    const { data } = await Promise.race([intercepted, sleep(3000).then(() => { throw new Error("no drag started"); })]);
    const event = (type, p) => ui.send("Input.dispatchDragEvent", { type, x: p.x, y: p.y, data });
    await event("dragEnter", from);
    const end = async (type, p) => {
      await event(type, p);
      await mouse("mouseReleased", p.x, p.y);
      await ui.send("Input.setInterceptDrags", { enabled: false });
    };
    return { over: (p) => event("dragOver", p), drop: (p) => end("drop", p), cancel: (p) => end("dragCancel", p) };
  };
  // The highlight shape and the active row: where each is seen, and whether the shape shows.
  const highlightAndActive = () => ui.eval(`(() => {
    const h = document.querySelector(".list > .highlight"), row = document.querySelector('.tab[data-id="' + state.active + '"]');
    if (!h || !row) return null;
    const a = h.getBoundingClientRect(), b = row.getBoundingClientRect();
    return { opacity: getComputedStyle(h).opacity, dy: a.top - b.top, dh: a.height - b.height,
      rowFill: getComputedStyle(row).backgroundColor, rowShifted: row.classList.contains("shift-down") }; })()`);
  const highlightSettles = () => waitFor("the highlight on the active row", async () => {
    const h = await highlightAndActive();
    return h && h.opacity === "1" && Math.abs(h.dy) < 1 && Math.abs(h.dh) < 1;
  }, 3000);

  await check("the selection highlight goes with a dragged tab and settles into its new slot", async () => {
    // The active tab's drag image carries the highlight, opaque.
    const [image, fill] = await ui.eval(`(() => { const e = document.createElement("div"); e.className = "row tab active drag-image";
      document.body.append(e); const s = getComputedStyle(e); const r = [s.backgroundImage, s.backgroundColor]; e.remove(); return r; })()`);
    if (!image.includes("gradient") || !fill.startsWith("rgb(")) throw new Error(`the drag image is not opaque: ${image} over ${fill}`);
    const start = await uiState();
    const order = start.tabs.map((t) => t.id);
    const rows = await tabRows();
    if (rows.length < 3) throw new Error("needs three tabs");
    const [first, second, last] = [rows[0], rows[1], rows.at(-1)];
    // Record where each glide starts (the row's final top plus its first offset).
    await ui.eval(`window.glides = []; window.realAnimate = Element.prototype.animate;
      Element.prototype.animate = function (keys, options) {
        const dy = Number(/translate\\([^,]+,\\s*(-?[\\d.]+)px/.exec(keys?.[0]?.transform ?? "")?.[1] ?? NaN);
        glides.push({ id: Number(this.dataset.id), start: this.getBoundingClientRect().top + dy });
        return realAnimate.call(this, keys, options); }; true`);
    try {
      // The press makes the first tab active; dragging it lifts its row, and the
      // highlight goes with it instead of staying at its slot.
      const held = await heldDrag(first);
      await waitFor("first tab active", async () => (await uiState()).active === first.id);
      await held.over(first);
      await sleep(250);
      // The lower half of the last row where the layout puts it once the dragged row has
      // folded: the end of the list.
      const point = await ui.eval(`(() => { const e = document.querySelector('.tab[data-id="${last.id}"]');
        const r = e.getBoundingClientRect(); const dy = new DOMMatrix(getComputedStyle(e).transform).m42;
        return { x: r.x + r.width / 2, y: r.y - dy + r.height * 0.75 }; })()`);
      await held.over(point);
      await sleep(150);
      await held.over(point);
      const during = await ui.eval(`({ shape: getComputedStyle(document.querySelector(".list > .highlight")).opacity,
        lifted: document.querySelector('.tab[data-id="${first.id}"]').classList.contains("drag-source") })`);
      await held.drop(point);
      if (during.shape !== "0" || !during.lifted) throw new Error(`while dragged: ${JSON.stringify(during)}`);
      await waitFor("moved to the end", async () => (await uiState()).tabs.filter((t) => !t.pinned).at(-1)?.id === first.id);
      // It glides into place from where it was dropped, not from its old slot.
      const glide = await waitFor("the dropped row's glide", () => ui.eval(`glides.find((g) => g.id === ${first.id} && Number.isFinite(g.start))`), 2000);
      if (Math.abs(glide.start + first.h / 2 - point.y) > first.h) throw new Error(`glided from ${glide.start}, dropped at ${point.y}`);
      await highlightSettles();
    } finally {
      await ui.eval(`Element.prototype.animate = realAnimate; true`);
    }
    await command({ cmd: "move_tab", id: first.id, before: second.id, workspace: null, group: null });
    await waitFor("order restored", async () => (await uiState()).tabs.map((t) => t.id).join(",") === order.join(","));
    await command({ cmd: "activate", id: start.active, focus: true });
    await waitFor("previous tab active", async () => (await uiState()).active === start.active);
  });

  await check("the active row keeps the highlight while it makes room for a dragged group", async () => {
    const { g, ids } = await groupOfLastTwo(4);
    const t0 = ids.at(-4);
    await command({ cmd: "activate", id: t0, focus: true });
    await waitFor("tab active", async () => (await uiState()).active === t0);
    await highlightSettles();
    const from = await rectOf(`.group-header[data-group="${g}"]`);
    const row = await rectOf(`.tab[data-id="${t0}"]`);
    const held = await heldDrag(from);
    // The group's rows fold below the active tab, which keeps its place.
    const point = { x: row.x, y: row.y - row.h * 0.25 };
    for (let i = 0; i < 3; i++) { await held.over(point); await sleep(80); }
    const during = await highlightAndActive();
    await held.drop(point);
    if (!during?.rowShifted) throw new Error(`the active row did not make room: ${JSON.stringify(during)}`);
    if (during.opacity !== "0" || /rgba\(0, 0, 0, 0\)|transparent/.test(during.rowFill)) throw new Error(`the highlight stayed at the slot: ${JSON.stringify(during)}`);
    await waitFor("group before the active tab", async () => {
      const x = await uiState();
      const shown = shownIn(x, x.activeWorkspace).map((t) => t.group === g ? "g" : t.id);
      return shown.indexOf("g") === shown.indexOf(t0) - 2;
    });
    await highlightSettles();
    await command({ cmd: "ungroup", id: g });
    await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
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

  await check("a dragged group moves with its tabs to the workspace it is dropped on", async () => {
    if (!reading) throw new Error("needs the workspace from the previous checks");
    const main = (await uiState()).workspaces.find((w) => w.id !== reading.id);
    await command({ cmd: "switch_workspace", id: main.id, focus: true });
    await waitFor("main shown", async () => (await uiState()).activeWorkspace === main.id);
    const { g } = await groupOfLastTwo(3);
    await command({ cmd: "set_group_collapsed", id: g, collapsed: true });
    await waitFor("collapsed", async () => (await uiState()).groups.find((x) => x.id === g)?.collapsed === true);
    await nativeDrag(await rectOf(`.group-header[data-group="${g}"]`), await rectOf(`.switch[aria-label="Reading"]`));
    await waitFor("group and tabs in Reading, Main still shown, still collapsed", async () => {
      const x = await uiState();
      const group = x.groups.find((gr) => gr.id === g);
      const members = x.tabs.filter((t) => t.group === g);
      return group?.workspace === reading.id && group.collapsed && members.length === 2
        && members.every((t) => t.workspace === reading.id) && x.activeWorkspace === main.id;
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

  // Sessions. Cookie jars are read through /echo titles in the UI state, which works
  // whatever DevTools lists for other request contexts.
  const tabWith = (st, part) => st.tabs.find((t) => t.url.includes(part));
  const echoed = (part) => waitFor(`echo ${part}`, async () => {
    const title = tabWith(await uiState(), part)?.title;
    return title?.startsWith("echo ") && title;
  });
  const activeTab = async () => { const s = await uiState(); return s.tabs.find((t) => t.id === s.active); };
  const closeAndWait = async (id) => {
    await command({ cmd: "close_tab", id });
    await waitFor(`tab ${id} closed`, async () => !(await uiState()).tabs.some((t) => t.id === id));
  };

  await check("a private tab keeps its cookies from other tabs, and they end with its session", async () => {
    await command({ cmd: "open_tab", url: `${origin}/set-cookie?normal=1` });
    await waitFor("normal cookie", async () => tabWith(await uiState(), "set-cookie?normal=1")?.title === "set normal=1");
    await command({ cmd: "new_private_tab" });
    const priv = await waitFor("private tab active", async () => { const t = await activeTab(); return t?.session.kind === "private" && t; });
    await command({ cmd: "navigate", input: `${origin}/set-cookie?secret=${privateToken}` });
    await waitFor("private cookie", async () => (await activeTab())?.title === `set secret=${privateToken}`);
    await command({ cmd: "navigate", input: `${origin}/echo?private` });
    const inside = await echoed("echo?private");
    if (inside !== `echo private: secret=${privateToken}`) throw new Error(`the private tab sees ${inside}`);
    // Web storage, IndexedDB, the Cache API and the HTTP cache, searched for after exit.
    await command({ cmd: "navigate", input: `${origin}/store.html?${privateToken}` });
    await waitFor("private storage written", async () => {
      const title = (await activeTab())?.title ?? "";
      if (title.startsWith("store failed")) throw new Error(title);
      return title === `stored ${privateToken}`;
    });
    await waitFor("private glyph where the close button is", () =>
      ui.eval(`!!document.querySelector('.tab[data-id="${priv.id}"] .private-close .incognito')`));
    await command({ cmd: "open_tab", url: `${origin}/echo?normal` });
    const outside = await echoed("echo?normal");
    if (outside !== "echo normal: normal=1") throw new Error(`a normal tab sees ${outside}`);
    if (await ui.eval(`!!document.querySelector('.tab[data-id="${(await activeTab()).id}"] .private-close')`)) {
      throw new Error("a normal tab shows the private glyph");
    }
    // Private pages leave no suggestions, and closing the tab leaves nothing to reopen.
    await command({ cmd: "suggest", input: privateToken });
    await sleep(300);
    if ((await uiState()).suggestions.length) throw new Error("a private page is suggested");
    await command({ cmd: "suggest", input: "" });
    await closeAndWait(priv.id);
    const before = new Set((await uiState()).tabs.map((t) => t.id));
    await command({ cmd: "reopen_closed_tab" });
    await sleep(500);
    for (const t of (await uiState()).tabs.filter((t) => !before.has(t.id))) {
      if (t.url.includes("echo?private") || t.session.kind !== "default") throw new Error(`reopened ${t.url}`);
      await closeAndWait(t.id);
    }
    // A new private session starts empty: the closed one's cookie is gone.
    await command({ cmd: "new_private_tab" });
    await waitFor("second private tab", async () => (await activeTab())?.session.kind === "private");
    await command({ cmd: "navigate", input: `${origin}/echo?fresh` });
    const fresh = await echoed("echo?fresh");
    if (fresh.trim() !== "echo fresh:") throw new Error(`a new private session sees ${fresh}`);
    await closeAndWait((await activeTab()).id);
  });

  await check("a private group shares one session that other tabs do not see", async () => {
    await command({ cmd: "new_private_group" });
    const first = await waitFor("private group tab", async () => {
      const t = await activeTab();
      return t?.session.kind === "private" && t.group !== null && t;
    });
    const group = (await uiState()).groups.find((g) => g.id === first.group);
    if (group?.private !== first.session.id) throw new Error(`group ${JSON.stringify(group)} for ${JSON.stringify(first.session)}`);
    await waitFor("glyph in the group header", () =>
      ui.eval(`!!document.querySelector('.group-header[data-group="${group.id}"] .group-glyph')`));
    await command({ cmd: "navigate", input: `${origin}/set-cookie?grp=1` });
    await waitFor("group cookie", async () => (await activeTab())?.title === "set grp=1");
    await command({ cmd: "new_tab_in_group", group: group.id });
    const second = await waitFor("second group tab", async () => { const t = await activeTab(); return t?.id !== first.id && t; });
    if (second.group !== group.id || second.session.id !== first.session.id) throw new Error(`joined as ${JSON.stringify(second)}`);
    await command({ cmd: "navigate", input: `${origin}/echo?group` });
    const shared = await echoed("echo?group");
    if (shared !== "echo group: grp=1") throw new Error(`the group's second tab sees ${shared}`);
    // A page opened from the group stays in its session and group.
    const page = await waitFor("group tab target", async () => (await targets()).find((t) => t.url.includes("/echo?group")));
    const s = new Session(page.webSocketDebuggerUrl);
    await s.eval(`window.open("${origin}/echo?popup"); true`, true);
    s.close();
    const popupTitle = await echoed("echo?popup");
    const popup = tabWith(await uiState(), "echo?popup");
    if (popupTitle !== "echo popup: grp=1" || popup.session.id !== first.session.id || popup.group !== group.id) {
      throw new Error(`popup ${JSON.stringify(popup)}`);
    }
    // A tab of another session cannot join the group.
    const normal = (await uiState()).tabs.find((t) => t.session.kind === "default" && !t.pinned);
    await command({ cmd: "move_tab", id: normal.id, before: null, workspace: null, group: group.id });
    await sleep(300);
    if ((await uiState()).tabs.find((t) => t.id === normal.id)?.group === group.id) {
      throw new Error("a normal tab joined a private group");
    }
    // A standalone private tab is a session of its own.
    await command({ cmd: "new_private_tab" });
    await waitFor("standalone private tab", async () => { const t = await activeTab(); return t?.session.kind === "private" && t.group === null; });
    await command({ cmd: "navigate", input: `${origin}/echo?alone` });
    const alone = await echoed("echo?alone");
    if (alone.trim() !== "echo alone:") throw new Error(`a standalone private tab sees ${alone}`);
    await closeAndWait((await activeTab()).id);
    await command({ cmd: "close_group", id: group.id });
    await waitFor("group closed", async () => !(await uiState()).groups.some((g) => g.id === group.id));
  });

  await check("menus open links in the page's session, a private tab or a container", async () => {
    // Each page has its own fragment, so its DevTools target is told apart from others.
    const privateUrl = `${origin}/menu.html#private`;
    const boxUrl = `${origin}/menu.html#container`;
    const linkTabs = async () => (await uiState()).tabs.filter((t) => t.url === `${origin}/two.html`);
    // Right-clicks the link of the menu page at `url` and chooses `label` in its menu.
    const openLinkWith = async (url, label) => {
      const target = await waitFor(`target of ${url}`, async () => (await targets()).find((x) => x.url === url));
      const page = new Session(target.webSocketDebuggerUrl);
      try {
        await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
        const before = new Set((await linkTabs()).map((t) => t.id));
        await rightClick(page, await centerOf(page, "#l"));
        await chooseItem(await openMenu("link"), label);
        return await waitFor(`link opened with "${label}"`, async () => (await linkTabs()).find((t) => !before.has(t.id)));
      } finally {
        page.close();
      }
    };
    await command({ cmd: "new_private_tab" });
    const priv = await waitFor("private tab", async () => { const t = await activeTab(); return t?.session.kind === "private" && t; });
    await command({ cmd: "navigate", input: privateUrl });
    await waitFor("menu page in the private tab", async () => (await activeTab())?.url === privateUrl);
    const inside = await openLinkWith(privateUrl, "Open link in new tab");
    if (inside.session.kind !== "private" || inside.session.id !== priv.session.id) {
      throw new Error(`a link from a private tab opened in ${JSON.stringify(inside.session)}`);
    }
    await closeAndWait(inside.id);
    await command({ cmd: "activate", id: priv.id, focus: true });
    await waitFor("back on the private tab", async () => (await uiState()).active === priv.id);
    const fresh = await openLinkWith(privateUrl, "Open link in private tab");
    if (fresh.session.kind !== "private" || fresh.session.id === priv.session.id) {
      throw new Error(`"Open link in private tab" opened in ${JSON.stringify(fresh.session)}`);
    }
    await closeAndWait(fresh.id);
    await closeAndWait(priv.id);
    // From a normal page into a container, through the container submenu.
    const known = new Set((await uiState()).containers.map((c) => c.id));
    await command({ cmd: "new_container" });
    const box = await waitFor("a new container", async () => (await uiState()).containers.find((c) => !known.has(c.id)));
    await command({ cmd: "open_tab", url: boxUrl });
    await waitFor("menu page", async () => (await activeTab())?.url === boxUrl);
    const boxed = await openLinkWith(boxUrl, box.name);
    if (boxed.session.kind !== "container" || boxed.session.id !== box.id) {
      throw new Error(`the container entry opened in ${JSON.stringify(boxed.session)}`);
    }
    await closeAndWait(boxed.id);
    await closeAndWait(tabWith(await uiState(), boxUrl).id);
    await command({ cmd: "delete_container", id: box.id });
    await waitFor("container deleted", async () => !(await uiState()).containers.some((c) => c.id === box.id));
  });

  await check("data of deleted containers is removed at start, other data is left", async () => {
    if (existsSync(join(profile, "containers", "99"))) throw new Error("containers/99 is still there");
    if (!existsSync(join(profile, "containers", "42", "Cookies"))) throw new Error("containers/42 was removed without a deletion");
    if (!existsSync(join(profile, "containers", "notes"))) throw new Error("containers/notes was removed");
    const bank = (await uiState()).containers.find((c) => c.id === 7);
    if (bank?.keyring !== lockedKeyring) throw new Error(`protected container ${JSON.stringify(bank)}`);
  });

  let work;
  await check("containers keep separate cookies, reopen in place and are kept in the profile", async () => {
    await command({ cmd: "new_container" });
    await command({ cmd: "new_container" });
    const [a, b] = await waitFor("two containers", async () => {
      const c = (await uiState()).containers.filter((c) => c.id !== 7);
      return c.length === 2 && c;
    });
    if (a.id <= 7 || b.id <= a.id) throw new Error(`ids ${a.id}, ${b.id} reuse an earlier one`);
    work = a;
    await command({ cmd: "rename_container", id: a.id, name: "  Work\n" });
    await waitFor("renamed", async () => (await uiState()).containers.find((c) => c.id === a.id)?.name === "Work");
    await command({ cmd: "new_container_tab", container: a.id });
    const tab = await waitFor("container tab", async () => { const t = await activeTab(); return t?.session.kind === "container" && t.session.id === a.id && t; });
    await command({ cmd: "navigate", input: `${origin}/set-cookie?work=1` });
    await waitFor("container cookie", async () => (await activeTab())?.title === "set work=1");
    await command({ cmd: "navigate", input: `${origin}/echo?worka` });
    const inside = await echoed("echo?worka");
    if (inside !== "echo worka: work=1") throw new Error(`the container tab sees ${inside}`);
    await waitFor("container colour on the tab", () =>
      ui.eval(`!!document.querySelector('.tab[data-id="${tab.id}"] .container-mark[data-color="${a.color}"]')`));
    await command({ cmd: "new_container_tab", container: b.id });
    await waitFor("second container tab", async () => (await activeTab())?.session.id === b.id);
    await command({ cmd: "navigate", input: `${origin}/echo?workb` });
    const other = await echoed("echo?workb");
    if (other.trim() !== "echo workb:") throw new Error(`another container sees ${other}`);
    await command({ cmd: "open_tab", url: `${origin}/echo?plain` });
    const plain = await echoed("echo?plain");
    if (plain.includes("work=1")) throw new Error(`the default session sees ${plain}`);
    // A closed container tab reopens in its container.
    await closeAndWait(tab.id);
    await command({ cmd: "reopen_closed_tab" });
    const back = await waitFor("reopened", async () => tabWith(await uiState(), "echo?worka"));
    if (back.session.kind !== "container" || back.session.id !== a.id) throw new Error(`reopened in ${JSON.stringify(back.session)}`);
    const saved = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8"));
    const names = saved.containers?.map((c) => `${c.id}:${c.name}:${c.keyring ?? ""}`).sort();
    const expected = [`${a.id}:Work:`, `${b.id}:${b.name}:`, `7:Bank:${lockedKeyring}`].sort();
    if (JSON.stringify(names) !== JSON.stringify(expected)) throw new Error(`settings.json containers ${JSON.stringify(saved.containers)}`);
    if (!existsSync(join(profile, "containers", String(a.id)))) throw new Error("no data directory for the container");
    for (const t of (await uiState()).tabs.filter((t) => /echo\?(worka|workb|plain)/.test(t.url))) await closeAndWait(t.id);
  });

  await check("a workspace can open its new tabs in a container, never a locked one", async () => {
    if (!work) throw new Error("needs the container from the previous check");
    const ws = (await uiState()).activeWorkspace;
    const bound = async () => (await uiState()).workspaces.find((w) => w.id === ws).container;
    await command({ cmd: "set_workspace_container", id: ws, container: work.id });
    await waitFor("bound", async () => (await bound()) === work.id);
    await command({ cmd: "new_tab" });
    const t = await waitFor("new tab in the container", async () => { const t = await activeTab(); return t?.session.kind === "container" && t; });
    if (t.session.id !== work.id) throw new Error(`opened in ${JSON.stringify(t.session)}`);
    await closeAndWait(t.id);
    await command({ cmd: "set_workspace_container", id: ws, container: 7 });
    await sleep(300);
    if ((await bound()) !== work.id) throw new Error("bound to a locked container");
    await command({ cmd: "set_workspace_container", id: ws, container: null });
    await waitFor("unbound", async () => (await bound()) === null);
  });

  await check("a protected container is not opened, and the UI says why", async () => {
    const before = (await uiState()).tabs.length;
    await command({ cmd: "new_container_tab", container: 7 });
    // Its keyring is not in the profile (the fixture names a made-up id), so nothing can
    // open it.
    const notice = await waitFor("notice", async () => (await uiState()).notice);
    if (!notice.includes("Bank") || !notice.includes("keyring")) throw new Error(`notice: ${notice}`);
    await waitFor("notice shown", () => ui.eval(`!!document.querySelector('.notice')`));
    if ((await uiState()).tabs.length !== before) throw new Error("a tab was opened");
    if (existsSync(join(profile, "containers", "7"))) throw new Error("the locked container got a directory");
    await command({ cmd: "dismiss_notice" });
    await waitFor("notice dismissed", async () => (await uiState()).notice === null);
  });

  await check("deleting a container closes its tabs and forgets it", async () => {
    if (!work) throw new Error("needs the container from the earlier check");
    await command({ cmd: "new_container_tab", container: work.id });
    await waitFor("container tab", async () => (await activeTab())?.session.id === work.id);
    await command({ cmd: "delete_container", id: work.id });
    await waitFor("gone with its tabs", async () => {
      const s = await uiState();
      return !s.containers.some((c) => c.id === work.id) && !s.tabs.some((t) => t.session.kind === "container" && t.session.id === work.id);
    });
    // Forgotten, and recorded as deleted: its data goes at the next start.
    await waitFor("forgotten on disk", () => {
      const saved = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8"));
      return !saved.containers.some((c) => c.id === work.id) && saved.deleted_containers.includes(work.id);
    });
    if (!existsSync(join(profile, "containers", String(work.id)))) throw new Error("its data went before the next start");
  });
  await check("ad blocking and cosmetic rules apply in private and container tabs", async () => {
    const probe = async (label) => {
      await command({ cmd: "navigate", input: `${origin}/probe.html` });
      let last;
      await waitFor(`${label} tab blocks`, async () => (last = (await activeTab())?.title) === "probe ad=blocked shown=none", 10000)
        .catch((e) => { throw new Error(`${e.message}; the ${label} tab shows ${last}`); });
    };
    await command({ cmd: "new_private_tab" });
    const priv = await waitFor("private tab", async () => { const t = await activeTab(); return t?.session.kind === "private" && t; });
    await probe("private");
    await closeAndWait(priv.id);
    const known = new Set((await uiState()).containers.map((c) => c.id));
    await command({ cmd: "new_container" });
    const box = await waitFor("a new container", async () => (await uiState()).containers.find((c) => !known.has(c.id)));
    await command({ cmd: "new_container_tab", container: box.id });
    await waitFor("container tab", async () => (await activeTab())?.session.id === box.id);
    await probe("container");
    await command({ cmd: "delete_container", id: box.id });
    await waitFor("container deleted", async () => !(await uiState()).containers.some((c) => c.id === box.id));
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

  const keyCode = async (target, type, windowsVirtualKeyCode, modifiers) =>
    target.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode, nativeVirtualKeyCode: windowsVirtualKeyCode, modifiers });
  // DevTools modifiers: Alt 1, Ctrl 2, Shift 8.
  const pressCode = async (target, code, modifiers) => {
    await keyCode(target, "rawKeyDown", code, modifiers);
    await keyCode(target, "keyUp", code, modifiers);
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
    await pressCode(ui, 0x1b, 0);
    await waitFor("cancelled", async () => (await uiState()).recording === null);
    // Recorded keys are taken by the browser, even a chord that is already bound...
    const tabsBefore = (await uiState()).tabs.length;
    await ui.eval(`${plus}.click(), 1`);
    await waitFor("recording again", async () => (await uiState()).recording === "toggle_compact");
    await pressCode(ui, 0x54, 2); // Ctrl+T, New tab's
    const notice = await waitFor("conflict", async () => (await uiState()).shortcutNotice);
    if (notice.conflict !== "new_tab" || notice.chord !== "Ctrl+T") throw new Error(`notice ${JSON.stringify(notice)}`);
    if ((await uiState()).tabs.length !== tabsBefore) throw new Error("Ctrl+T opened a tab while recording");
    // ...and a free chord is bound.
    await ui.eval(`${plus}.click(), 1`);
    await waitFor("recording a third time", async () => (await uiState()).recording === "toggle_compact");
    await pressCode(ui, 0x4b, 3); // Ctrl+Alt+K
    await waitFor("bound", async () => (await shortcutOf("toggle_compact"))?.chords.includes("Ctrl+Alt+K"));
    await waitFor("saved", () => {
      try { return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).shortcuts?.toggle_compact?.includes("Ctrl+Alt+K"); } catch { return false; }
    });
    await command({ cmd: "set_settings_open", open: false });
    await waitFor("settings closed", async () => !(await uiState()).settingsOpen);
    // The new chord runs its action, in a page too.
    const page = await fixturePage();
    await pressCode(page, 0x4b, 3);
    await waitFor("compact by shortcut", async () => (await uiState()).compact === true);
    await pressCode(ui, 0x4b, 3);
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

  await check("middle-clicking a tab closes only that tab, and double-clicking its close button opens nothing", async () => {
    // The row leaves under the pointer, so the release or second click lands on the
    // empty space it left; that must not count as a gesture there.
    const rowOf = (id) => ui.eval(`(() => { const r = document.querySelector('.list .tab[data-id="${id}"]')?.getBoundingClientRect();
      return r && { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
    const closeOf = (id) => ui.eval(`(() => { const r = document.querySelector('.list .tab[data-id="${id}"] .close')?.getBoundingClientRect();
      return r && { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
    for (const how of ["middle", "close button"]) {
      await command({ cmd: "open_tab", url: `${origin}/one.html?${how.replace(" ", "-")}` });
      const s = await waitFor("a tab to close", async () => { const x = await uiState(); return x.tabs.length >= 2 && x; });
      const before = s.tabs.length;
      const id = s.active;
      await atRest(ui);
      if (how === "middle") {
        await click(ui, await waitFor("its row", () => rowOf(id)), "middle");
      } else {
        await ui.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...(await waitFor("its row", () => rowOf(id))) });
        const p = await waitFor("its close button", () => closeOf(id));
        await click(ui, p, "left", 1);
        await click(ui, p, "left", 2);
      }
      await waitFor("closed", async () => !(await uiState()).tabs.some((t) => t.id === id));
      await sleep(600);
      const after = (await uiState()).tabs.length;
      if (after !== before - 1) throw new Error(`${how}: ${before} tabs before, ${after} after`);
    }
  });

  // On the shared desktop, put the user's clipboard text back (other formats it held are
  // not restored); an isolated display's clipboard is the display's own.
  if (!display && savedClipboard !== null) await copy(savedClipboard).catch(() => {});
  if (gestureSpace !== null) await command({ cmd: "delete_workspace", id: gestureSpace });

  // Saved passwords: cards and the login dropdown are drawn on the surface; pages are
  // driven with real input over DevTools.
  const loginUrl = `${origin}/login.html`;
  /** The password card or dropdown as drawn on the surface, once shown. */
  const drawnPassword = () => surf.eval(`(() => {
    const c = document.querySelector(".password-layer .password-card.placed:not(.closing)"), place = document.body.dataset.place;
    if (!c || !place || !document.body.classList.contains("shown")) return null;
    return { text: c.innerText, dropdown: c.classList.contains("dropdown") }; })()`);
  const passwordCardGone = () => waitFor("password card closed", async () => {
    const open = await surf.eval(`document.querySelector(".password-layer .password-card:not(.closing)")?.innerText ?? null`);
    // The card's text says why it is still open.
    if (open !== null) throw new Error(`still shows: ${JSON.stringify(open)}`);
    return true;
  });
  /** Clicks the element of the password card matching `selector` whose text includes `label`. */
  const clickInPasswordCard = async (selector, label) => {
    await atRest(surf);
    const at = await surf.eval(`(() => { const e = [...document.querySelectorAll(".password-card " + ${JSON.stringify(selector)})]
      .find((e) => e.textContent.includes(${JSON.stringify(label)}));
      if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    if (!at) throw new Error(`no "${label}" in the password card`);
    await leftClick(surf, at);
  };
  /** Types `text` into the `index`th field of the password card, as keyboard input. */
  const typeInPasswordCard = async (index, text) => {
    // Once the card is on screen: before, the surface is inert and takes no focus.
    await waitFor(`field ${index} of the password card`, async () => {
      if (!(await drawnPassword())) return false;
      return surf.eval(`(() => { const f = document.querySelectorAll(".password-card input")[${index}];
        if (!f) return false; f.focus(); return document.activeElement === f; })()`);
    });
    await surf.send("Input.insertText", { text });
  };
  /** A DevTools session for the page target whose URL starts with `url`. */
  const pageSession = async (url) => {
    const target = await waitFor(`page ${url}`, async () => (await allTargets()).find((t) => t.url.startsWith(url) && (t.type === "page" || t.type === "iframe")));
    return new Session(target.webSocketDebuggerUrl);
  };
  /** Clicks a field of a page and types into it, as a user does. */
  const typeInPage = async (page, selector, text) => {
    await leftClick(page, await centerOf(page, selector));
    await page.send("Input.insertText", { text });
  };
  const openLogin = async (url = loginUrl, title = "Login") => {
    await command({ cmd: "navigate", input: url });
    await waitFor(title, async () => (await activeTitle()) === title);
    return pageSession(url);
  };
  const passwordsKeyring = async () => (await uiState()).passwords.keyrings.find((k) => k.passwords);
  /** Nothing is drawn for `ms`: no card, no dropdown. */
  const staysQuiet = async (ms, what) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (await drawnPassword()) throw new Error(`${what}: ${JSON.stringify(await drawnPassword())}`);
      await sleep(100);
    }
  };

  await check("the browser process's memory is closed to other programs of the user", async () => {
    if (windows) return;
    try {
      readFileSync(`/proc/${child.pid}/environ`);
    } catch (e) {
      if (e.code === "EACCES") return;
      throw e;
    }
    throw new Error("another process of the user could read the browser process's /proc files");
  });

  await check("a submitted login offers to save, and the first save sets up the Passwords keyring", async () => {
    const page = await openLogin();
    try {
      await typeInPage(page, "#user", loginUser);
      await typeInPage(page, "#pass", loginPassword);
      await leftClick(page, await centerOf(page, "#go"));
      const card = await waitFor("save card", async () => {
        const c = await drawnPassword();
        return c?.text.includes("Save password?") ? c : null;
      });
      if (!card.text.includes(loginUser) || !card.text.includes("127.0.0.1")) throw new Error(`card: ${card.text}`);
      if (card.text.includes(loginPassword)) throw new Error("the save card shows the password");
      await clickInPasswordCard("button", "Save");
      // No keyring yet: the card asks how it should unlock.
      await waitFor("method choice", async () => (await drawnPassword())?.text.includes("Choose how to unlock"));
      await clickInPasswordCard(".vault-method", "Password");
      await waitFor("password fields", () => surf.eval(`document.querySelectorAll(".password-card input").length === 2`));
      await typeInPasswordCard(0, vaultPassword);
      await typeInPasswordCard(1, vaultPassword);
      await clickInPasswordCard("button", "Continue");
      await passwordCardGone();
      await waitFor("keyring created and unlocked", async () => (await passwordsKeyring())?.unlocked);
      if (JSON.stringify(await uiState()).includes(loginPassword)) throw new Error("the password reached the UI state");
    } finally {
      page.close();
    }
  });

  await check("a saved login is offered on its site and fills both fields only when chosen", async () => {
    const page = await openLogin();
    try {
      // Nothing is filled when the page loads.
      await sleep(500);
      const loaded = await page.eval(`[user.value, pass.value]`);
      if (loaded.join("") !== "") throw new Error(`filled on load: ${loaded}`);
      await leftClick(page, await centerOf(page, "#user"));
      await waitFor("dropdown with the user name", async () => {
        const c = await drawnPassword();
        return c?.dropdown && c.text.includes("alice");
      });
      await sleep(600);
      const shown = await page.eval(`[user.value, pass.value]`);
      if (shown.join("") !== "") throw new Error(`filled without a choice: ${shown}`);
      // A choice that arrives before the dropdown has been on screen for a moment (a
      // click the page lured there) fills nothing: focus the field again and choose at
      // once, as soon as the browser has sent the dropdown.
      // Away from the field: the dropdown closes.
      await leftClick(page, { x: 5, y: 5 });
      await passwordCardGone();
      const before = await ui.eval(`globalThis.passwordCard?.token ?? -1`);
      await leftClick(page, await centerOf(page, "#pass"));
      const early = await waitFor("dropdown sent", () => ui.eval(`(() => { const c = globalThis.passwordCard;
        return c && c.body && c.body.card === "dropdown" && c.token !== ${before} ? c.token : null; })()`), 5000);
      await command({ cmd: "password_card", token: early, action: { do: "fill", row: 0 } });
      await sleep(500);
      const rushed = await page.eval(`[user.value, pass.value]`);
      if (rushed.join("") !== "") throw new Error(`filled by an immediate choice: ${rushed}`);
      await waitFor("dropdown with the user name again", async () => {
        const c = await drawnPassword();
        return c?.dropdown && c.text.includes("alice");
      });
      await sleep(400);
      // A real click once it has been on screen fills.
      await clickInPasswordCard(".login-row", "alice");
      await waitFor("both fields filled", async () => {
        const [user, pass] = await page.eval(`[user.value, pass.value]`);
        return user === loginUser && pass === loginPassword;
      });
      await passwordCardGone();
    } finally {
      page.close();
    }
  });

  await check("a sign-up form gets a strong generated password", async () => {
    const page = await openLogin(`${origin}/signup.html`, "Sign up");
    try {
      await leftClick(page, await centerOf(page, "#new1"));
      await waitFor("generator row", async () => (await drawnPassword())?.text.includes("Use a strong password"));
      await sleep(400);
      await clickInPasswordCard(".login-row", "Use a strong password");
      const [a, b] = await waitFor("generated password", async () => {
        const values = await page.eval(`[new1.value, new2.value]`);
        return values[0] ? values : null;
      });
      if (a !== b || a.length !== 20) throw new Error(`generated: ${a.length} chars, fields equal: ${a === b}`);
      if (!/[a-z]/.test(a) || !/[A-Z]/.test(a) || !/[0-9]/.test(a) || !/[-_.!@#%+]/.test(a)) throw new Error("missing a character class");
      await passwordCardGone();
    } finally {
      page.close();
    }
  });

  await check("a cross-origin frame's login form gets nothing and saves nothing", async () => {
    await command({ cmd: "navigate", input: `${origin}/frame-login.html` });
    await waitFor("framed login", async () => (await activeTitle()) === "Framed login");
    const top = await pageSession(`${origin}/frame-login.html`);
    const frame = await pageSession(`http://localhost:${new URL(origin).port}/login.html`);
    try {
      await waitFor("frame laid out", () => frame.eval(`!!document.querySelector("#user")`));
      const box = await top.eval(`(() => { const r = frame.getBoundingClientRect(); return { x: r.x, y: r.y }; })()`);
      const field = async (sel) => {
        const r = await frame.eval(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
        return { x: box.x + r.x, y: box.y + r.y };
      };
      await leftClick(top, await field("#user"));
      await top.send("Input.insertText", { text: "mallory" });
      await staysQuiet(1000, "a dropdown for a cross-origin frame");
      await leftClick(top, await field("#pass"));
      await top.send("Input.insertText", { text: loginPassword });
      await leftClick(top, await field("#go"));
      await staysQuiet(1500, "a save card for a cross-origin frame");
    } finally {
      top.close();
      frame.close();
    }
  });

  await check("private tabs never offer to save or fill a password", async () => {
    const before = (await uiState()).active;
    await command({ cmd: "new_private_tab" });
    await waitFor("private tab", async () => (await uiState()).active !== before);
    const privateTab = (await uiState()).active;
    try {
      const page = await openLogin();
      try {
        await leftClick(page, await centerOf(page, "#user"));
        await staysQuiet(1000, "a dropdown in a private tab");
        await page.send("Input.insertText", { text: "private-user" });
        await typeInPage(page, "#pass", "private-only-password");
        await leftClick(page, await centerOf(page, "#go"));
        await waitFor("welcome", async () => (await activeTitle()) === "Welcome");
        await staysQuiet(1500, "a save card in a private tab");
      } finally {
        page.close();
      }
    } finally {
      await command({ cmd: "close_tab", id: privateTab });
    }
  });

  await check("a locked keyring is unlocked from the dropdown with its password", async () => {
    await command({ cmd: "passwords", action: { do: "lock" } });
    await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
    const page = await openLogin();
    try {
      await leftClick(page, await centerOf(page, "#user"));
      await waitFor("unlock row", async () => (await drawnPassword())?.text.includes("Unlock saved passwords"));
      await sleep(400);
      await clickInPasswordCard(".login-row", "Unlock saved passwords");
      await waitFor("password prompt", () => surf.eval(`document.querySelectorAll(".password-card input").length === 1`));
      await typeInPasswordCard(0, "not the password");
      await clickInPasswordCard("button", "Unlock");
      await waitFor("wrong password said", async () => (await drawnPassword())?.text.includes("not right"));
      await typeInPasswordCard(0, vaultPassword);
      await clickInPasswordCard("button", "Unlock");
      await waitFor("dropdown after unlocking", async () => {
        const c = await drawnPassword();
        return c?.dropdown && c.text.includes("alice");
      });
      if (!(await passwordsKeyring())?.unlocked) throw new Error("not unlocked");
      // The dropdown's keys reach the browser before the page (raw key events, as a
      // keyboard sends them): Down chooses the first row, Escape closes the dropdown.
      const key = async (code, name) => {
        for (const type of ["rawKeyDown", "keyUp"]) {
          await page.send("Input.dispatchKeyEvent", { type, key: name, code: name, windowsVirtualKeyCode: code, nativeVirtualKeyCode: code });
        }
      };
      await key(40, "ArrowDown");
      await waitFor("row highlighted", () => surf.eval(`!!document.querySelector(".password-card .login-row.highlighted")`));
      await key(27, "Escape");
      await passwordCardGone();
      const values = await page.eval(`[user.value, pass.value]`);
      if (values.join("") !== "") throw new Error(`filled by keys without Enter: ${values}`);
    } finally {
      page.close();
    }
  });

  await check("a recovery code is shown once and unlocks the keyring", async () => {
    const keyring = await passwordsKeyring();
    await command({ cmd: "passwords", action: { do: "add_method", keyring: keyring.id, method: "recovery_code" } });
    const code = await waitFor("recovery code", () => surf.eval(`document.querySelector(".password-card .vault-code-text")?.textContent ?? null`));
    if (!/^([0-9A-Z]{4}-){6}[0-9A-Z]{4}$/.test(code)) throw new Error(`code: ${code}`);
    if (JSON.stringify(await uiState()).includes(code)) throw new Error("the code is in the UI state");
    await clickInPasswordCard("button", "I saved it");
    await passwordCardGone();
    await waitFor("listed", async () => (await passwordsKeyring()).methods.some((m) => m.method === "recovery_code"));
    await command({ cmd: "passwords", action: { do: "lock" } });
    await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
    await command({ cmd: "passwords", action: { do: "unlock", keyring: keyring.id } });
    await waitFor("password prompt", async () => (await drawnPassword())?.text.includes("Use a recovery code instead"));
    await clickInPasswordCard("button", "Use a recovery code instead");
    await waitFor("code field", () => surf.eval(`!!document.querySelector(".password-card input.code")`));
    // Typed as people do: lowercase, without some hyphens.
    await typeInPasswordCard(0, code.toLowerCase().replace(/-/g, (m, i) => (i % 2 ? "" : m)));
    await clickInPasswordCard("button", "Unlock");
    await passwordCardGone();
    await waitFor("unlocked with the code", async () => (await passwordsKeyring())?.unlocked);
  });

  await check("picking the TPM without access explains it, and Grant access asks the system", async () => {
    // Simulated (`--simulate-missing-tpm-access`): the user is not in group tss, and
    // pkexec is replaced by a fake that logs the command it would have run.
    if (windows) return;
    const user = userInfo().username;
    const keyring = await passwordsKeyring();
    await command({ cmd: "passwords", action: { do: "add_method", keyring: keyring.id, method: "tpm" } });
    const text = await waitFor("access card", async () => {
      const c = await drawnPassword();
      return c?.text.includes("Grant access") ? c.text : null;
    });
    if (!text.includes("/dev/tpmrm0") || !text.includes("tss")) throw new Error(`card: ${text}`);
    // The browser never asks for the system's password itself.
    if (await surf.eval(`document.querySelectorAll(".password-card input").length`)) throw new Error("the access card has a text field");
    const step = await ui.eval(`globalThis.passwordCard?.body?.step`);
    const command_ = `sudo gpasswd -a ${user} tss`;
    if (step?.step !== "access" || step.state !== "missing" || !step.can_grant || step.command !== command_) {
      throw new Error(`step: ${JSON.stringify(step)}`);
    }
    await clickInPasswordCard("button", "Show the command");
    const shown = await waitFor("command", () => surf.eval(`document.querySelector(".password-card .vault-command code")?.textContent ?? null`));
    if (shown !== command_) throw new Error(`command shown: ${shown}`);
    await clickInPasswordCard(".vault-command button", "");
    const logged = stderr.length;
    await clickInPasswordCard("button", "Grant access");
    await waitFor("granted", async () => (await drawnPassword())?.text.includes("You are in the tss group now"));
    const ran = stderr.slice(logged).split("\n").filter((l) => l.includes("TPM access (simulated): would run "));
    const expected = `/usr/bin/pkexec --disable-internal-agent /usr/bin/gpasswd -a ${user} tss`;
    if (ran.length !== 1 || !ran[0].endsWith(`would run ${expected}`)) throw new Error(`fake executor calls: ${JSON.stringify(ran)}`);
    await clickInPasswordCard("button", "Done");
    await passwordCardGone();
    // The copy button put the command on the clipboard, read as Chromium allows a page
    // to: while it handles a real press (on empty sidebar space, which a single left click
    // leaves alone).
    const pasted = async () => {
      await ui.eval(`window.__clip = undefined; document.addEventListener("mousedown", () => {
        const take = (e) => { window.__clip = e.clipboardData.getData("text/plain"); e.preventDefault(); };
        document.addEventListener("paste", take, { capture: true, once: true });
        document.execCommand("paste");
      }, { capture: true, once: true }), 1`);
      await click(ui, await emptySpace(), "left");
      return ui.eval("window.__clip ?? null");
    };
    const clip = await pasted();
    if (clip !== command_) throw new Error(`clipboard after copying the command: ${JSON.stringify(clip)}`);
    // Now listed in the group but not in this session: a new login, never another grant.
    await command({ cmd: "passwords", action: { do: "add_method", keyring: keyring.id, method: "tpm" } });
    const again = await waitFor("relogin", async () => {
      const c = await drawnPassword();
      return c?.text.includes("Log out and back in") ? c.text : null;
    });
    if (again.includes("Grant access")) throw new Error(`asked again: ${again}`);
    await clickInPasswordCard("button", "Close");
    await passwordCardGone();
    if (stderr.slice(logged).split("would run ").length !== 2) throw new Error("the fake executor ran again");
  });

  await check("a protected container opens once its keyring is unlocked", async () => {
    const before = (await uiState()).containers.map((c) => c.id);
    await command({ cmd: "passwords", action: { do: "new_protected_container" } });
    await waitFor("method choice", async () => (await drawnPassword())?.text.includes("New protected container"));
    await clickInPasswordCard(".vault-method", "Password");
    await typeInPasswordCard(0, "container-only-passphrase");
    await typeInPasswordCard(1, "container-only-passphrase");
    await clickInPasswordCard("button", "Continue");
    await passwordCardGone();
    const added = await waitFor("protected container", async () => (await uiState()).containers.find((c) => !before.includes(c.id) && c.keyring));
    const keyrings = (await uiState()).passwords.keyrings;
    if (!keyrings.some((k) => k.id === added.keyring && !k.passwords)) throw new Error("its keyring is not listed");
    await command({ cmd: "passwords", action: { do: "lock" } });
    await waitFor("locked", async () => (await uiState()).passwords.keyrings.every((k) => !k.unlocked));
    const tabs = (await uiState()).tabs.length;
    await command({ cmd: "new_container_tab", container: added.id });
    await waitFor("unlock prompt", async () => (await drawnPassword())?.text.includes(added.name));
    if ((await uiState()).tabs.length !== tabs) throw new Error("a tab opened before the keyring was unlocked");
    if (existsSync(join(profile, "containers", String(added.id)))) throw new Error("the locked container got a directory");
    // The Passwords keyring's password does not open it.
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await waitFor("refused", async () => (await drawnPassword())?.text.includes("not right"));
    await typeInPasswordCard(0, "container-only-passphrase");
    await clickInPasswordCard("button", "Unlock");
    await passwordCardGone();
    await waitFor("container tab", async () => {
      const s = await uiState();
      return s.tabs.some((t) => t.session.kind === "container" && t.session.id === added.id);
    });
    const tab = (await uiState()).tabs.find((t) => t.session.kind === "container" && t.session.id === added.id);
    await command({ cmd: "close_tab", id: tab.id });
    await command({ cmd: "delete_container", id: added.id });
    // The checks after this one use the Passwords keyring.
    await command({ cmd: "passwords", action: { do: "unlock", keyring: (await passwordsKeyring()).id } });
    await waitFor("password prompt", async () => (await drawnPassword())?.text.includes("Use a recovery code instead"));
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await passwordCardGone();
  });

  await check("revealing and copying a saved password ask again, and a copied one leaves the clipboard after 30 s", async () => {
    await command({ cmd: "set_settings_open", open: true });
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Passwords")).click(), 1`);
    const logins = await waitFor("logins listed", async () => {
      const list = (await uiState()).passwords.logins;
      return list?.length ? list : null;
    });
    const alice = logins.find((l) => l.username === loginUser);
    const confirm = async () => {
      await waitFor("confirmation asked", async () => (await drawnPassword())?.text.includes("Confirm it is you"));
      await typeInPasswordCard(0, vaultPassword);
      await clickInPasswordCard("button", "Unlock");
      await passwordCardGone();
    };
    await command({ cmd: "passwords", action: { do: "reveal", id: alice.id } });
    await confirm();
    await waitFor("revealed", async () => (await ui.eval(`document.querySelector(".login-revealed")?.textContent ?? null`)) === loginPassword);
    // The clipboard is read as Chromium allows a page to: while it handles a real press.
    const clipboard = async () => {
      await ui.eval(`window.__clip = undefined; document.addEventListener("mousedown", () => {
        const take = (e) => { window.__clip = e.clipboardData.getData("text/plain"); e.preventDefault(); };
        document.addEventListener("paste", take, { capture: true, once: true });
        document.execCommand("paste");
      }, { capture: true, once: true }), 1`);
      await leftClick(ui, await centerOf(ui, ".login-search"));
      return ui.eval("window.__clip ?? null");
    };
    await command({ cmd: "passwords", action: { do: "copy", id: alice.id } });
    await confirm();
    await waitFor("copied", async () => (await clipboard()) === loginPassword);
    await sleep(31000);
    const after = await clipboard();
    if (after === loginPassword) throw new Error("the password is still on the clipboard after 30 s");
    const hidden = await ui.eval(`document.querySelector(".login-revealed")?.textContent ?? null`);
    if (hidden !== null) throw new Error("the revealed password is still shown");
    await command({ cmd: "set_settings_open", open: false });
  }, 90000);

  await check("saved logins are listed in the settings and never exported", async () => {
    await command({ cmd: "passwords", action: { do: "show_logins", open: true } });
    const logins = await waitFor("logins listed", async () => {
      const list = (await uiState()).passwords.logins;
      return list?.length ? list : null;
    });
    if (!logins.some((l) => l.site === "127.0.0.1" && l.username === loginUser)) throw new Error(JSON.stringify(logins));
    if (JSON.stringify(logins).includes(loginPassword)) throw new Error("the list carries a password");
    const refused = await command({ cmd: "passwords", action: { do: "export" } });
    if (!String(refused).startsWith("ERR")) throw new Error("an export command was accepted");
    await command({ cmd: "passwords", action: { do: "show_logins", open: false } });
  });

  await check("closing every tab exits the browser cleanly", async () => {
    // With DevTools open, which close with their tab.
    await command({ cmd: "toggle_dev_tools" });
    await waitFor("DevTools open", async () => (await uiState()).dockOpen);
    // Closing the last tab ends the browser, and with it the connection that would answer.
    for (const tab of (await uiState()).tabs) {
      await command({ cmd: "close_tab", id: tab.id }).catch((e) => {
        if (!e.message.includes("connection closed")) throw e;
      });
    }
    const { code, signal } = await Promise.race([exited, sleep(8000).then(() => ({ code: "timeout" }))]);
    if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
  });

  await check("nothing a private tab saw was written to the profile", async () => {
    if (child.exitCode === null) throw new Error("the browser is still running");
    // The token was only ever in private tabs: in a URL, a cookie and page titles.
    const needles = [Buffer.from(privateToken), Buffer.from(privateToken, "utf16le")];
    const hits = [];
    const walk = (dir) => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        const path = join(dir, e.name);
        if (e.isDirectory()) walk(path);
        else if (e.isFile() && needles.some((n) => readFileSync(path).includes(n))) hits.push(path.slice(profile.length + 1));
      }
    };
    walk(profile);
    if (hits.length) throw new Error(`found in ${hits.join(", ")}`);
  });

  await check("the profile holds no saved password and no keyring password in plain form", async () => {
    if (child.exitCode === null) throw new Error("the browser is still running");
    // Not the user name: Chromium's own form history keeps typed user names in "Web Data"
    // (see ADR 0014).
    const needles = [loginPassword, vaultPassword].flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
    const hits = [];
    const walk = (dir) => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        const path = join(dir, e.name);
        if (e.isDirectory()) walk(path);
        else if (e.isFile() && needles.some((n) => readFileSync(path).includes(n))) hits.push(path.slice(profile.length + 1));
      }
    };
    walk(profile);
    if (hits.length) throw new Error(`found in ${hits.join(", ")}`);
    if (!existsSync(join(profile, "passwords")) || !readdirSync(join(profile, "passwords")).some((f) => f.endsWith(".logins"))) {
      throw new Error("no saved-logins file was written, so the search proves nothing");
    }
  });
} catch (e) {
  results.push(["harness", `FAIL: ${e.message}`]);
} finally {
  ui?.close();
  if (child.exitCode === null) child.kill("SIGTERM");
  server.close();
  secureServer?.close();
  rmSync(certDir, { recursive: true, force: true });
  // A browser killed just now may still be writing into it.
  rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
  display?.server.kill("SIGTERM");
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
