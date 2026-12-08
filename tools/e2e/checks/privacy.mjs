// Privacy: Global Privacy Control, Do Not Track, third-party cookies and tracking
// parameters (see docs/privacy.md), against a fixture server of their own that records
// the headers each request arrives with.
//
// Order: anywhere after the first tab loads. Every check closes the tabs it opens and
// "privacy settings apply at once" puts the default choices back.

import { createServer } from "node:http";
import { waitFor, check, ui, uiState, command } from "../lib/harness.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

/** What the server received: path with query, and the headers that matter here. */
const received = [];
let site = null; // http://127.0.0.1:<port>
let other = null; // http://localhost:<port>: another site

const pages = {
  // Reports navigator.globalPrivacyControl of the page, a cross-site frame and a worker
  // in its title, after a subresource request.
  "/gpc.html": () => `<!doctype html><title>gpc waiting</title>
    <iframe src="${other}/gpc-frame.html"></iframe><script>
    const frame = new Promise((r) => addEventListener("message", (e) => r(e.data)));
    const worker = new Promise((r) => { new Worker("/gpc-worker.js").onmessage = (e) => r(e.data); });
    Promise.all([frame, worker, fetch("/gpc-sub")]).then(([f, w]) => {
      document.title = "gpc page=" + navigator.globalPrivacyControl + " frame=" + f + " worker=" + w;
    });
    </script>`,
  "/gpc-frame.html": () => `<!doctype html><script>parent.postMessage(String(navigator.globalPrivacyControl), "*");</script>`,
  // A cross-site frame that sets a cookie by header and by script, then says whether
  // the script's cookie stuck; the page then asks that site whether cookies come back.
  "/cookies.html": () => `<!doctype html><title>cookies waiting</title>
    <iframe src="${other}/tp-frame.html"></iframe><script>
    document.cookie = "firstparty=1; path=/";
    addEventListener("message", async (e) => {
      await fetch("${other}/tp-check", { mode: "no-cors", credentials: "include" });
      document.title = "cookies frame=" + e.data + " own=" + document.cookie;
      // Cookies are kept per host, not per port: the fixtures' pages on 127.0.0.1 must
      // not see this one.
      document.cookie = "firstparty=; max-age=0; path=/";
    });
    </script>`,
  "/tp-frame.html": () => `<!doctype html><script>
    document.cookie = "tpscript=1; SameSite=None; Secure; path=/";
    parent.postMessage(document.cookie.includes("tpscript=1") ? "kept" : "refused", "*");
    </script>`,
  // Follows a link (a navigation the page starts) to `?to=`.
  "/link.html": (query) => `<!doctype html><title>link</title><a id="go" href="${decodeURIComponent(query)}">go</a>
    <script>document.getElementById("go").click();</script>`,
  "/landing": () => "<!doctype html><title>landed</title>",
};

const server = createServer((req, res) => {
  const [path, query = ""] = req.url.split("?");
  received.push({ host: req.headers.host, url: req.url, gpc: req.headers["sec-gpc"], dnt: req.headers.dnt, cookie: req.headers.cookie });
  const extra = path === "/tp-frame.html" ? { "set-cookie": "tpheader=1; SameSite=None; Secure; Path=/" } : {};
  if (path === "/gpc-worker.js") {
    res.writeHead(200, { "content-type": "text/javascript" });
    res.end("postMessage(String(self.navigator.globalPrivacyControl));");
    return;
  }
  const page = pages[path];
  res.writeHead(page ? 200 : 204, { "content-type": "text/html", "cache-control": "no-store", ...extra });
  res.end(page ? page(query) : "");
});

async function start() {
  if (site) return;
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  site = `http://127.0.0.1:${server.address().port}`;
  other = `http://localhost:${server.address().port}`;
  server.unref();
}

const tabAt = async (part) => (await uiState()).tabs.find((t) => t.url.includes(part));
const titled = (part, prefix) => waitFor(`${part} reports`, async () => {
  const title = (await tabAt(part))?.title ?? "";
  return title.startsWith(prefix) && !title.endsWith("waiting") && title;
});
const closeTab = async (part) => {
  const tab = await tabAt(part);
  if (tab) await command({ cmd: "close_tab", id: tab.id });
};
const requests = (part) => received.filter((r) => r.url.includes(part));

/** Opens `/gpc.html?tag` in a new tab (or navigates the active one) and returns its report. */
async function gpcReport(tag, privateTab = false) {
  const url = `${site}/gpc.html?${tag}`;
  if (privateTab) {
    await command({ cmd: "new_private_tab" });
    await waitFor("private tab", async () => {
      const s = await uiState();
      return s.tabs.find((t) => t.id === s.active)?.session.kind === "private";
    });
    await command({ cmd: "navigate", input: url });
  } else {
    await command({ cmd: "open_tab", url });
  }
  const title = await titled(`gpc.html?${tag}`, "gpc ");
  await closeTab(`gpc.html?${tag}`);
  return title;
}

export const gpcEverywhere = check("Global Privacy Control reaches every request, the page, a cross-site frame and a worker; DNT is not sent", async () => {
  await start();
  const title = await gpcReport("default");
  if (title !== "gpc page=true frame=true worker=true") throw new Error(title);
  // The page, its frame from another site, its worker script and its subresource.
  const seen = received.filter((r) => /gpc(\.html\?default|-frame|-worker|-sub)/.test(r.url));
  if (seen.length < 4) throw new Error(`only ${seen.map((r) => r.url).join(", ")}`);
  for (const r of seen) {
    if (r.gpc !== "1") throw new Error(`${r.url} came without Sec-GPC`);
    if (r.dnt !== undefined) throw new Error(`${r.url} came with DNT`);
  }
});

export const privacySettingsApply = check("privacy settings apply at once, and private tabs keep GPC", async () => {
  await start();
  const defaults = (await uiState()).settings.privacy;
  try {
    await command({ cmd: "set_privacy", privacy: { ...defaults, gpc: false, do_not_track: true } });
    await waitFor("settings changed", async () => !(await uiState()).settings.privacy.gpc);
    const off = await gpcReport("off");
    if (off !== "gpc page=false frame=false worker=false") throw new Error(`with GPC off: ${off}`);
    const page = requests("gpc.html?off")[0];
    if (page.gpc !== undefined || page.dnt !== "1") throw new Error(`with GPC off and DNT on: ${JSON.stringify(page)}`);
    const priv = await gpcReport("private", true);
    if (priv !== "gpc page=true frame=true worker=true") throw new Error(`in a private tab: ${priv}`);
    if (requests("gpc.html?private")[0].gpc !== "1") throw new Error("a private tab's request came without Sec-GPC");
  } finally {
    await command({ cmd: "set_privacy", privacy: defaults });
  }
  await waitFor("defaults back", async () => (await uiState()).settings.privacy.gpc);
});

export const thirdPartyCookiesBlocked = check("third-party cookies are neither stored nor sent; first-party cookies work", async () => {
  await start();
  await command({ cmd: "open_tab", url: `${site}/cookies.html` });
  const title = await titled("cookies.html", "cookies ");
  await closeTab("cookies.html");
  if (title !== "cookies frame=refused own=firstparty=1") throw new Error(title);
  const back = requests("/tp-check");
  if (!back.length) throw new Error("the page never asked the other site");
  if (back.some((r) => r.cookie)) throw new Error(`the other site got cookies back: ${back.map((r) => r.cookie).join("; ")}`);
});

export const trackingParametersStripped = check("tracking parameters leave links to other sites, not links within a site", async () => {
  await start();
  const target = `${other}/landing?id=7&fbclid=e2e&utm_source=e2e&Gclid=x`;
  await command({ cmd: "open_tab", url: `${site}/link.html?${encodeURIComponent(target)}` });
  await waitFor("cross-site landing", () => requests("/landing?id=7").some((r) => r.host.startsWith("localhost")));
  const landed = requests("/landing?id=7").find((r) => r.host.startsWith("localhost"));
  if (landed.url !== "/landing?id=7") throw new Error(`arrived as ${landed.url}`);
  await closeTab("/landing");
  const within = `${site}/landing?id=8&fbclid=kept`;
  await command({ cmd: "open_tab", url: `${site}/link.html?${encodeURIComponent(within)}` });
  await waitFor("same-site landing", () => requests("/landing?id=8").length);
  const kept = requests("/landing?id=8")[0];
  if (kept.url !== "/landing?id=8&fbclid=kept") throw new Error(`a same-site link arrived as ${kept.url}`);
  await closeTab("/landing");
});

export const privacySettingsPage = check("Settings › Privacy shows every privacy option and its switches change them", async () => {
  await command({ cmd: "set_settings_open", open: true });
  try {
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await openSettingsPage("privacy");
    const ids = ["gpc", "do-not-track", "third-party-cookies", "strip-tracking", "strip-campaign", "webrtc", "components-status", "component-crl-set", "component-pki-metadata", "component-hyphenation", "component-widevine", "spellcheck", "update-check"];
    await waitFor("privacy rows", () => ui.eval(`${JSON.stringify(ids)}.every((id) => document.querySelector("[data-setting='privacy/" + id + "']"))`));
    const before = (await uiState()).settings.privacy;
    const toggle = (id) => ui.eval(`document.querySelector("[data-setting='privacy/${id}'] input").click()`);
    await toggle("do-not-track");
    await waitFor("DNT on", async () => (await uiState()).settings.privacy.do_not_track === !before.do_not_track);
    await toggle("do-not-track");
    await waitFor("DNT back", async () => (await uiState()).settings.privacy.do_not_track === before.do_not_track);
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});
