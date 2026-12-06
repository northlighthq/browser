// Search skin spike: what CEF 158 does with a stylesheet and a script registered in an
// isolated world at document start (`Page.addScriptToEvaluateOnNewDocument` with a
// world name), on a local page with a strict Content-Security-Policy like a search
// engine's. Questions:
//   1. Is a constructed stylesheet adopted from the isolated world in effect before the
//      page's first script runs (so before the first paint)?
//   2. Does its `@view-transition { navigation: auto; }` give same-origin navigations a
//      cross-document view transition, for a link and for a form POST?
//   3. Does `Runtime.addBinding` with `executionContextName` reach the world only?
// Nothing leaves the machine.
//
//   node tools/spike-metasearch/skin-experiments.mjs

import { createServer } from "node:http";
import { Session, waitFor, launch, newProfile, sleep, startDisplay } from "../spike-sitedata/lib.mjs";

const CSP = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; form-action 'self'";
const page = (n) => `<!doctype html><html><head><title>page ${n}</title>
<link rel="stylesheet" href="/site.css"><script src="/probe.js"></script></head>
<body><h1>Page ${n}</h1><a class="next" href="/page?n=${n + 1}">next</a>
<form method="post" action="/page?n=${n + 1}"><input type="hidden" name="s" value="${n * 10}"><input type="submit" value="Next"></form>
</body></html>`;
// Runs in the main world before the body is parsed: what the page sees of the skin.
const PROBE = `
document.documentElement.dataset.bgAtHead = getComputedStyle(document.documentElement).backgroundColor;
document.documentElement.dataset.mainSeesBinding = typeof globalThis.__nlSkinPainted;
document.documentElement.dataset.api = [typeof CSSViewTransitionRule, typeof document.startViewTransition, typeof PageRevealEvent].join(",");
addEventListener("pagereveal", (e) => { document.documentElement.dataset.revealVt = String(!!e.viewTransition); });
`;
const server = createServer((req, res) => {
  const url = new URL(req.url, "http://x");
  const headers = { "content-security-policy": CSP };
  if (url.pathname === "/site.css") {
    res.writeHead(200, { ...headers, "content-type": "text/css" });
    res.end(process.env.PAGE_VT ? "html { background: rgb(255, 255, 255); } @view-transition { navigation: auto; }" : "html { background: rgb(255, 255, 255); }");
  } else if (url.pathname === "/probe.js") {
    res.writeHead(200, { ...headers, "content-type": "text/javascript" });
    res.end(PROBE);
  } else if (url.pathname === "/page") {
    req.resume();
    req.on("end", () => {
      res.writeHead(200, { ...headers, "content-type": "text/html" });
      res.end(page(Number(url.searchParams.get("n") ?? 1)));
    });
  } else {
    res.writeHead(404);
    res.end();
  }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

const SKIN = `
(() => {
  const sheet = new CSSStyleSheet();
  sheet.replaceSync("html { background: rgb(1, 2, 3) !important; } @view-transition { navigation: auto; }");
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  const rules = sheet.cssRules.length;
  let vt = "none";
  addEventListener("pagereveal", (e) => { vt = String(!!e.viewTransition); });
  addEventListener("DOMContentLoaded", () => {
    document.documentElement.dataset.rules = String(rules);
    document.documentElement.dataset.skinRevealVt = vt;
    document.documentElement.dataset.bindingInWorld = typeof globalThis.__nlSkinPainted;
    requestAnimationFrame(() => requestAnimationFrame(() => globalThis.__nlSkinPainted?.(location.pathname)));
  });
})();`;

const { display } = await startDisplay();
const b = await launch({ binary: "target/debug/browser", profile: newProfile(), display, url: `${origin}/page?n=0`, extraArgs: process.env.VT_FLAG ? ["--enable-features=ViewTransitionOnNavigation"] : [] });
const tab = await waitFor("the tab", async () => (await b.all()).find((t) => t.type === "page" && t.title === "page 0"), 20000);
const s = new Session(tab.webSocketDebuggerUrl);
const bindings = [];
s.ws.addEventListener("message", (m) => {
  const msg = JSON.parse(m.data);
  if (msg.method === "Runtime.bindingCalled") bindings.push(msg.params.payload);
});
await s.send("Page.enable");
await s.send("Runtime.enable");
await s.send("Runtime.addBinding", { name: "__nlSkinPainted", executionContextName: "nl-search-skin" });
await s.send("Page.addScriptToEvaluateOnNewDocument", { source: SKIN, worldName: "nl-search-skin", runImmediately: true });
const read = async () => JSON.parse((await s.send("Runtime.evaluate", { expression: "JSON.stringify({ ...document.documentElement.dataset, url: location.pathname + location.search })", returnByValue: true })).result.value);

let loaded = s.once("Page.loadEventFired", 15000);
await s.send("Page.navigate", { url: `${origin}/page?n=1` });
await loaded;
await sleep(500);
console.log("first load", JSON.stringify(await read()));
loaded = s.once("Page.loadEventFired", 15000);
await s.send("Runtime.evaluate", { expression: "document.querySelector('a.next').click()", userGesture: true });
await loaded;
await sleep(800);
console.log("link", JSON.stringify(await read()));
loaded = s.once("Page.loadEventFired", 15000);
await s.send("Runtime.evaluate", { expression: "document.querySelector('input[type=submit]').click()", userGesture: true });
await loaded;
await sleep(800);
console.log("form post", JSON.stringify(await read()));
console.log("bindings", JSON.stringify(bindings));
b.child.kill("SIGTERM");
await sleep(2000);
server.close();
process.exit(0);
