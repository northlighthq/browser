// Metasearch spike: DuckDuckGo's own results page loaded in an ordinary tab, to choose
// between its HTML endpoint (`html.duckduckgo.com/html/`) and its main page
// (`duckduckgo.com/`) for the browser's "Search" engine: how fast each shows results,
// how much it loads, whether its documented URL parameters (theme, colours, redirect)
// apply, and what it looks like. Three queries per variant, seconds apart.
//
//   node tools/spike-metasearch/ddg-page.mjs <output directory>

import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createServer } from "node:http";
import { Session, waitFor, callMain, launch, newProfile, sleep, startDisplay } from "../spike-sitedata/lib.mjs";

const out = process.argv[2];
if (!out) throw new Error("usage: ddg-page.mjs <output directory>");
mkdirSync(out, { recursive: true });

const QUERIES = ["rust programming language", "eiffel tower height", "sqlite foreign key"];
// Documented parameters (duckduckgo.com/duckduckgo-help-pages/settings/params): dark
// theme, an odd background colour to see whether colours apply, redirect off.
const PARAMS = "&kae=d&k7=%23203040&kd=-1";
const VARIANTS = [
  ["html", (q) => `https://html.duckduckgo.com/html/?q=${encodeURIComponent(q)}`],
  ["html-params", (q) => `https://html.duckduckgo.com/html/?q=${encodeURIComponent(q)}${PARAMS}`],
  ["main-params", (q) => `https://duckduckgo.com/?q=${encodeURIComponent(q)}${PARAMS}`],
];

// Runs in the page: timings, size, results and their links, the page's colours.
function measure() {
  const nav = performance.getEntriesByType("navigation")[0];
  const fcp = performance.getEntriesByName("first-contentful-paint")[0];
  const resources = performance.getEntriesByType("resource");
  const results = document.querySelectorAll("div.result:not(.result--ad), article[data-testid='result']");
  const links = [...results].slice(0, 5).map((r) => {
    const a = r.querySelector("a.result__a, a[data-testid='result-title-a']");
    if (!a) return null;
    const u = new URL(a.href);
    return { host: u.host, path: u.pathname.slice(0, 24), wrapped: u.pathname === "/l/" };
  });
  const body = getComputedStyle(document.body);
  return {
    responseStart: Math.round(nav.responseStart),
    domContentLoaded: Math.round(nav.domContentLoadedEventEnd),
    load: Math.round(nav.loadEventEnd),
    fcp: fcp ? Math.round(fcp.startTime) : null,
    documentBytes: nav.transferSize,
    requests: resources.length,
    resourceBytes: resources.reduce((n, r) => n + r.transferSize, 0),
    scripts: document.scripts.length,
    results: results.length,
    ads: document.querySelectorAll(".result--ad, [data-testid='ad']").length,
    links,
    background: body.backgroundColor,
    color: body.color,
    resultsAt: Math.round(performance.now()),
  };
}

// A local start page, so that the tab is told apart from the interface's own targets.
const start = createServer((req, res) => {
  res.writeHead(200, { "content-type": "text/html" });
  res.end("<title>spike start</title>");
});
await new Promise((r) => start.listen(0, "127.0.0.1", r));
const { display } = await startDisplay();
const b = await launch({ binary: "target/debug/browser", profile: newProfile(), display, url: `http://127.0.0.1:${start.address().port}/` });
const tab = await waitFor("the tab", async () => (await b.all()).find((t) => t.type === "page" && t.title === "spike start"), 20000);
const s = new Session(tab.webSocketDebuggerUrl);
await s.send("Page.enable");
const rows = [];
for (const [name, url] of VARIANTS) {
  for (const [i, q] of QUERIES.entries()) {
    const loaded = s.once("Page.loadEventFired", 20000);
    await s.send("Page.navigate", { url: url(q) });
    await loaded.catch(() => null);
    // The main page draws its results with script after load; wait for them.
    let m = null;
    for (let t = 0; t < 40; t++) {
      m = await callMain(s, measure);
      if (m.results > 0) break;
      await sleep(200);
    }
    if (name === "html" && i === 0) {
      // The page's structure for a hand-written fixture: forms and the element tree
      // (tags and classes only, no text).
      const structure = await callMain(s, () => {
        const forms = [...document.forms].map((f) => ({
          id: f.id, className: f.className, action: f.getAttribute("action"), method: f.method,
          inputs: [...f.elements].map((e) => ({ tag: e.tagName, type: e.type, name: e.name, className: e.className })),
        }));
        const tree = (el, depth) => depth > 5 ? "" : [...el.children].filter((c) => !["SCRIPT", "STYLE"].includes(c.tagName) && !c.closest(".result:not(:first-of-type)"))
          .map((c) => `${"  ".repeat(depth)}${c.tagName.toLowerCase()}${c.id ? "#" + c.id : ""}${c.className && typeof c.className === "string" ? "." + c.className.trim().split(/\s+/).join(".") : ""}\n${tree(c, depth + 1)}`).join("");
        const sheets = [...document.styleSheets].map((x) => x.href ? new URL(x.href).pathname : "inline");
        const csp = document.querySelector("meta[http-equiv='Content-Security-Policy']")?.content ?? null;
        return { forms, tree: tree(document.documentElement, 0), sheets, metaCsp: csp };
      });
      writeFileSync(join(out, "html-structure.json"), JSON.stringify(structure, null, 2) + "\n");
    }
    // A snapshot can time out on a loaded machine; the measurement does not need it.
    const shot = await s.send("Page.captureScreenshot", { format: "png" }).catch((e) => (console.log(`no screenshot: ${e.message}`), null));
    if (shot) writeFileSync(join(out, `${name}-${i}.png`), Buffer.from(shot.data, "base64"));
    rows.push({ variant: name, query: i, ...m });
    console.log(name, i, JSON.stringify(m));
    await sleep(6000);
  }
}
writeFileSync(join(out, "ddg-page.json"), JSON.stringify(rows, null, 2) + "\n");
b.child.kill("SIGTERM");
await sleep(2000);
process.exit(0);
