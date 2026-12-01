// Driver of the site-data sealing spike (see docs/spikes/site-data-sealing.md).
//
//   node drive.mjs disk <memory|default> <out dir> [binary] [--strace]
//     Q1: writes every storage type from a page in a memory-only context (a private
//     tab, empty cache_path, like a protected container at level "cookies") or, as the
//     positive control, in the on-disk default context; then searches the profile and
//     the temporary directories for the markers, live and after exit, and lists the
//     files the browser opened for writing (strace).
//
//   node drive.mjs roundtrip <out dir> [binary] [--origins N] [--bulk B] [--blob B] [--ab B] [--big B]
//     Q2-Q5: fills N origins in one memory-only context, probes the DevTools storage
//     domains, exports every origin through an isolated world of a browser-served
//     document, restores into a fresh memory-only context, compares fingerprints, probes
//     service worker interception and same-origin reach, and scans process memory for
//     the markers before and after both contexts are gone.
//
// Prints and records only paths, counts, sizes, timings and pass/fail; never a stored
// value, cookie or URL with a query.

import { readFileSync, writeFileSync, mkdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { homedir, tmpdir } from "node:os";
import {
  here, sleep, rand, waitFor, startOrigins, startDisplay, newProfile, launch, attach, callMain,
  scanTree, descendants, scanMemory, Session,
} from "./lib.mjs";

const args = process.argv.slice(2);
const mode = args[0];
const flag = (name, dflt) => { const i = args.indexOf(`--${name}`); return i >= 0 ? Number(args[i + 1]) : dflt; };
// Appended to the result file's name, so repeated runs do not overwrite each other.
const label = args.includes("--label") ? `-${args[args.indexOf("--label") + 1]}` : "";
const siteSource = readFileSync(join(here, "site.js"), "utf8");
const codecSource = readFileSync(join(here, "codec.js"), "utf8");
const report = { mode, started: new Date().toISOString() };
const say = (...a) => console.log(...a);

const on = (session, method, f) => {
  const list = session.listeners.get(method) ?? new Set();
  list.add(f);
  session.listeners.set(method, list);
};
const markersFor = () => ({
  ls: `nlls${rand()}`, ss: `nlss${rand()}`, idb: `nlidb${rand()}`, blob: `nlblob${rand()}`, cache: `nlcache${rand()}`, opfs: `nlopfs${rand()}`,
});

const pageIds = async (b) => new Set((await b.all()).filter((t) => t.type === "page").map((t) => t.id));
const newTarget = (b, before) => waitFor("new page target", async () => (await b.all()).find((t) => t.type === "page" && !before.has(t.id)));

async function closeAll(b) {
  for (const tab of (await b.uiState()).tabs) {
    await b.command({ cmd: "close_tab", id: tab.id }).catch(() => {});
  }
  return Promise.race([b.exited, sleep(15000).then(() => ({ code: "timeout" }))]);
}

async function openPrivate(b, url) {
  await b.command({ cmd: "new_private_tab" });
  await waitFor("private tab", async () => { const s = await b.uiState(); return s.tabs.find((t) => t.id === s.active)?.session.kind === "private"; });
  await b.command({ cmd: "navigate", input: url });
  const id = (await b.uiState()).active;
  return id;
}

// ---------------------------------------------------------------- Q1
async function disk() {
  const kind = args[1];
  const outDir = resolve(args[2]);
  const binary = args[3] && !args[3].startsWith("--") ? args[3] : "target/debug/browser";
  mkdirSync(outDir, { recursive: true });
  const o = await startOrigins(2);
  const { xvfb, display } = await startDisplay();
  const profile = newProfile();
  const since = Date.now();
  const strace = args.includes("--strace") ? join(outDir, `strace-${kind}.log`) : null;
  const b = await launch({ binary, profile, display, strace });
  const m = { ...markersFor(), host1: o.hosts[0], host2: o.hosts[1], http1: o.httpMarkers[o.hosts[0]] };
  const page = `${o.origins[0]}/page.html`;
  if (kind === "memory") await openPrivate(b, page);
  else await b.command({ cmd: "navigate", input: page });
  const s = await attach(b, page);
  await s.send("Runtime.evaluate", { expression: siteSource });
  const sizes = { bulk: 200_000, blob: 100_000, ab: 100_000, bigBlob: flag("big", 64 * 1024 * 1024) };
  const t0 = Date.now();
  report.write = await callMain(s, "(m, o) => nlWrite(m, o)", m, sizes);
  report.writeMs = Date.now() - t0;
  // Read back: the large Blob's size and digest prove it was stored, not just accepted.
  const back = await callMain(s, "() => nlFingerprint()");
  report.readBack = { bigBlobBytes: Number(String(back.bigBlob).split(" ")[0]), blob: back.blob.split(" ")[0], opfs: back.opfs.startsWith("missing") ? back.opfs : "present", caches: back.caches, serviceWorkers: back.serviceWorkers };
  report.tab = (await b.uiState()).tabs.find((t) => t.url.startsWith(o.origins[0]))?.session;
  report.usage = await s.send("Storage.getUsageAndQuota", { origin: o.origins[0] }).catch((e) => `error ${e.message}`);
  report.usage = typeof report.usage === "string" ? report.usage : { usage: report.usage.usage, breakdown: report.usage.usageBreakdown.filter((x) => x.usage > 0) };
  say("write", JSON.stringify(report.write), "usage", JSON.stringify(report.usage));
  // LevelDB-backed stores commit on a timer; give an on-disk context time to flush.
  await sleep(15000);
  const scanAll = () => ({
    profile: scanTree(profile, m),
    tmp: scanTree(tmpdir(), m, { since }),
    runtime: scanTree(process.env.XDG_RUNTIME_DIR ?? "/run/user/1000", m, { since }),
    shm: scanTree("/dev/shm", m, { since }),
    cache: scanTree(join(homedir(), ".cache"), m, { since }),
  });
  report.live = scanAll();
  s.close();
  report.exit = await closeAll(b);
  report.afterExit = scanAll();
  report.profileFiles = scanTree(profile, {}).files;
  if (strace) report.strace = straceSummary(strace, profile);
  for (const [when, r] of [["live", report.live], ["after exit", report.afterExit]]) {
    for (const [where, x] of Object.entries(r)) say(`${when} ${where}: ${x.files} files, hits: ${x.hits.map((h) => `${h.marker}@${h.path}`).join(" ") || "none"}`);
  }
  if (report.strace) say("strace written paths:", JSON.stringify(report.strace, null, 1));
  writeFileSync(join(outDir, `disk-${kind}${strace ? "-strace" : ""}${label}.json`), JSON.stringify(report, null, 1));
  xvfb.kill();
  o.server.close();
  say("profile", profile, "exit", JSON.stringify(report.exit));
}

/** Paths the browser opened for writing, created or renamed, grouped by directory. */
function straceSummary(file, profile) {
  const lines = readFileSync(file, "utf8").split("\n");
  const written = new Map();
  for (const l of lines) {
    const m = /^(\d+)\s+(\w+)\((.*)\)\s+=\s+(-?\d+)/.exec(l);
    if (!m || Number(m[4]) < 0) continue;
    const [, , call, rest] = m;
    let path = /"([^"]*)"/.exec(rest)?.[1];
    if (!path) continue;
    const writes = call === "memfd_create" || call.startsWith("mkdir") || call.startsWith("rename") || call.startsWith("link") || call === "creat" || call.startsWith("truncate")
      || /O_WRONLY|O_RDWR|O_CREAT/.test(rest);
    if (!writes) continue;
    if (call === "memfd_create") path = `memfd:${path}`;
    if (/^\/(dev\/(null|dri|tty|urandom|shm\/\.org)|proc|sys)\b/.test(path)) continue;
    let key = path.startsWith(profile) ? `<profile>${path.slice(profile.length)}` : path;
    // Collapse numbered files (LevelDB logs, journals) and random names.
    key = key.replace(/\d{6}\.(log|ldb)$/, "N.$1").replace(/\.org\.chromium\.Chromium\.\w+/, ".org.chromium.Chromium.X");
    written.set(key, (written.get(key) ?? 0) + 1);
  }
  return Object.fromEntries([...written].sort());
}

// ---------------------------------------------------------------- Q2-Q5
async function roundtrip() {
  const outDir = resolve(args[1]);
  const binary = args[2] && !args[2].startsWith("--") ? args[2] : "target/debug/browser";
  mkdirSync(outDir, { recursive: true });
  const n = flag("origins", 5);
  const sizes = { bulk: flag("bulk", 300_000), blob: flag("blob", 150_000), ab: flag("ab", 150_000), bigBlob: flag("big", 0) };
  report.sizes = sizes;
  const o = await startOrigins(Math.max(n, 2));
  const { xvfb, display } = await startDisplay();
  const profile = newProfile();
  const b = await launch({ binary, profile, display });
  const per = Array.from({ length: n }, () => markersFor());
  const markers = Object.fromEntries(per.flatMap((m, i) => Object.entries(m).map(([k, v]) => [`${k}${i + 1}`, v])));
  const mk = (i) => per[i];

  // Fill: one private tab (memory-only context A) visits every origin.
  const tabA = await openPrivate(b, `${o.origins[0]}/page.html`);
  let s = await attach(b, `${o.origins[0]}/page.html`);
  const source = {};
  report.write = {};
  for (let i = 0; i < n; i++) {
    if (i > 0) {
      await s.send("Page.enable");
      const loaded = s.once("Page.loadEventFired");
      await s.send("Page.navigate", { url: `${o.origins[i]}/page.html` });
      await loaded;
    }
    await s.send("Runtime.evaluate", { expression: siteSource });
    const w = await callMain(s, "(m, o) => nlWrite(m, o)", mk(i), sizes);
    report.write[i + 1] = Object.fromEntries(Object.entries(w).filter(([, v]) => v !== "ok"));
    source[i] = await callMain(s, "() => nlFingerprint()");
    if (i === 0) {
      // A cross-site iframe (127.0.0.1 is another site than *.localhost) writes local
      // storage: its storage key is partitioned by the top-level site.
      markers.thirdParty = `nl3p${rand()}`;
      await callMain(s, "(src) => new Promise((ok) => { const f = document.createElement('iframe'); f.src = src; f.onload = () => ok(1); document.body.append(f); })", `http://127.0.0.1:${o.port}/frame.html#${markers.thirdParty}`);
      await sleep(500);
      const tree = await s.send("Page.getFrameTree");
      const child = tree.frameTree.childFrames?.[0]?.frame;
      report.thirdPartyFrame = child
        ? await s.send("Storage.getStorageKeyForFrame", { frameId: child.id }).then((x) => x.storageKey.replace(/\d{4,5}/g, "<port>").replace(/sd\w+-1/, "<site 1>"), (e) => `error ${e.message}`)
        : `not in this target's frame tree (${(await b.all()).filter((t) => t.type === "iframe").length} iframe targets)`;
      const q = await s.send("Storage.getUsageAndQuota", { origin: o.origins[0] });
      report.quota = { usage: q.usage, quota: q.quota };
    }
  }
  say("written", JSON.stringify(report.write));

  // Q2: the DevTools storage domains, for an origin without a frame in this page and
  // for the page's own origin.
  report.cdp = {};
  const probe = async (label, origin) => {
    const storageKey = `${origin}/`;
    const r = {};
    const tryIt = async (name, method, params, pick) => {
      try { r[name] = await pick(await s.send(method, params)); } catch (e) { r[name] = `error: ${e.message}`; }
    };
    const tree = await s.send("Page.getFrameTree");
    await tryIt("Storage.getStorageKeyForFrame", "Storage.getStorageKeyForFrame", { frameId: tree.frameTree.frame.id }, (x) => (x.storageKey === `${o.origins[n - 1]}/` ? "the page's origin" : "other"));
    await tryIt("Storage.getUsageAndQuota", "Storage.getUsageAndQuota", { origin }, (x) => `usage ${x.usage}`);
    await tryIt("DOMStorage.getDOMStorageItems", "DOMStorage.getDOMStorageItems", { storageId: { storageKey, isLocalStorage: true } }, (x) => `${x.entries.length} entries`);
    await tryIt("DOMStorage.setDOMStorageItem", "DOMStorage.setDOMStorageItem", { storageId: { storageKey, isLocalStorage: true }, key: "nl-cdp", value: "1" }, () => "set");
    await s.send("DOMStorage.removeDOMStorageItem", { storageId: { storageKey, isLocalStorage: true }, key: "nl-cdp" }).catch(() => {});
    await s.send("IndexedDB.enable").catch(() => {});
    await tryIt("IndexedDB.requestDatabaseNames", "IndexedDB.requestDatabaseNames", { storageKey }, (x) => `${x.databaseNames.length} databases`);
    await tryIt("IndexedDB.requestDatabase", "IndexedDB.requestDatabase", { storageKey, databaseName: "nl-db" }, (x) => `version ${x.databaseWithObjectStores.version}, stores ${x.databaseWithObjectStores.objectStores.map((st) => `${st.name}(${st.indexes.length} idx, auto=${st.autoIncrement})`).join(" ")}`);
    await tryIt("IndexedDB.requestData", "IndexedDB.requestData", { storageKey, databaseName: "nl-db", objectStoreName: "kv", skipCount: 0, pageSize: 1000 }, async (x) => {
      const shapes = [];
      for (const e of x.objectStoreDataEntries) {
        const v = e.value;
        let props = "";
        if (v.objectId && shapes.length < 6) {
          const p = await s.send("Runtime.getProperties", { objectId: v.objectId, ownProperties: true });
          props = p.result.slice(0, 40).map((q) => `${q.name}:${q.value?.subtype ?? q.value?.type}${q.value?.className ? `/${q.value.className}` : ""}`).join(",");
        }
        shapes.push(`${e.key.type}${e.key.subtype ? `/${e.key.subtype}` : ""} -> ${v.type}${v.subtype ? `/${v.subtype}` : ""}${v.className ? `/${v.className}` : ""}${props ? ` {${props}}` : ""}`);
      }
      return { count: x.objectStoreDataEntries.length, hasMore: x.hasMore, shapes: [...new Set(shapes)] };
    });
    await tryIt("CacheStorage.requestCacheNames", "CacheStorage.requestCacheNames", { storageKey }, (x) => x.caches.map((c) => c.cacheName));
    try {
      const names = await s.send("CacheStorage.requestCacheNames", { storageKey });
      const c = names.caches.find((x) => x.cacheName === "nl-cache");
      const entries = await s.send("CacheStorage.requestEntries", { cacheId: c.cacheId, skipCount: 0, pageSize: 50 });
      r["CacheStorage.requestEntries"] = [];
      for (const e of entries.cacheDataEntries) {
        const body = await s.send("CacheStorage.requestCachedResponse", { cacheId: c.cacheId, requestURL: e.requestURL, requestHeaders: e.requestHeaders }).catch((err) => ({ err }));
        r["CacheStorage.requestEntries"].push(`${new URL(e.requestURL).origin === origin ? "same-origin" : "cross-origin"} ${e.responseType} status ${e.responseStatus} headers ${e.responseHeaders.length} body ${body.err ? `error ${body.err.message}` : `${Buffer.from(body.response.body, "base64").length} bytes`}`);
      }
    } catch (e) {
      r["CacheStorage.requestEntries"] = `error: ${e.message}`;
    }
    report.cdp[label] = r;
  };
  await probe("other origin, no frame of it in the page", o.origins[0]);
  await probe("the page's own origin", o.origins[n - 1]);
  say("cdp", JSON.stringify(report.cdp, null, 1));

  // Q3: the internal document. Requests for /__nl_* in this target are answered by the
  // DevTools Fetch domain (in the browser process; the real browser would use
  // execute_dev_tools_method or a CEF resource handler the same way).
  const internal = (session) => {
    const served = [];
    on(session, "Fetch.requestPaused", (p) => {
      const url = new URL(p.request.url);
      const nonce = rand(16);
      served.push({ path: url.pathname.split("_").slice(0, 3).join("_"), nonce });
      const body = `<!doctype html><meta charset=utf-8><title>nl internal</title><meta name=nl-nonce content=${nonce}>`;
      session.send("Fetch.fulfillRequest", {
        requestId: p.requestId, responseCode: 200,
        responseHeaders: [{ name: "content-type", value: "text/html" }, { name: "content-security-policy", value: "default-src 'none'" }, { name: "cache-control", value: "no-store" }],
        body: Buffer.from(body).toString("base64"),
      }).catch(() => {});
    });
    return served;
  };
  const openInternal = async (session, served, origin, what) => {
    const before = served.length;
    await session.send("Page.enable");
    const loaded = session.once("Page.loadEventFired");
    const t0 = Date.now();
    await session.send("Page.navigate", { url: `${origin}/__nl_${what}_${rand(16)}` });
    await loaded;
    const tree = await session.send("Page.getFrameTree");
    const frameId = tree.frameTree.frame.id;
    const { executionContextId } = await session.send("Page.createIsolatedWorld", { frameId, worldName: "nl-sealer", grantUniveralAccess: false });
    const nonce = (await session.send("Runtime.evaluate", { expression: "document.querySelector('meta[name=nl-nonce]')?.content ?? null", contextId: executionContextId, returnByValue: true })).result.value;
    const ours = served.length > before && nonce === served.at(-1).nonce;
    return { executionContextId, ours, nonce: nonce === "sw" ? "service worker's" : ours ? "ours" : "other", navMs: Date.now() - t0 };
  };
  const inWorld = async (session, contextId, expression) => {
    const r = await session.send("Runtime.evaluate", { expression, contextId, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };

  await s.send("Fetch.enable", { patterns: [{ urlPattern: "*/__nl_*", requestStage: "Request" }] });
  const servedA = internal(s);
  // Origin 1 has a service worker that answers /__nl_* itself.
  report.swInterception = {};
  report.swInterception.withoutBypass = await openInternal(s, servedA, o.origins[0], "probe");
  await s.send("Network.enable");
  await s.send("Network.setBypassServiceWorker", { bypass: true });
  report.swInterception.withBypass = await openInternal(s, servedA, o.origins[0], "probe");
  say("service worker interception", JSON.stringify(report.swInterception));

  // Export every origin.
  const exported = [];
  report.export = [];
  const exportStart = Date.now();
  for (let i = 0; i < n; i++) {
    const t0 = Date.now();
    const doc = await openInternal(s, servedA, o.origins[i], "export");
    if (!doc.ours) throw new Error(`origin ${i + 1}: the internal document is not ours (${doc.nonce})`);
    await inWorld(s, doc.executionContextId, codecSource);
    const t1 = Date.now();
    const data = await inWorld(s, doc.executionContextId, "nlExport()");
    const json = JSON.stringify(data);
    exported.push(data);
    report.export.push({ origin: i + 1, navMs: doc.navMs, exportMs: Date.now() - t1, totalMs: Date.now() - t0, jsonBytes: json.length, lost: data.lost });
  }
  report.exportTotalMs = Date.now() - exportStart;
  {
    // The cross-site iframe's partitioned storage, seen from a top-level document of
    // its origin.
    const doc = await openInternal(s, servedA, `http://127.0.0.1:${o.port}`, "export");
    await inWorld(s, doc.executionContextId, codecSource);
    const data = await inWorld(s, doc.executionContextId, "nlExport()");
    report.thirdPartyExport = { ours: doc.ours, localStorageKeys: data.localStorage.map(([k]) => k), found: JSON.stringify(data).includes(markers.thirdParty) };
    say("third-party", JSON.stringify(report.thirdPartyFrame), JSON.stringify(report.thirdPartyExport), "quota", JSON.stringify(report.quota));
  }
  const plaintext = Buffer.byteLength(JSON.stringify(exported));
  report.sealed = { plaintextBytes: plaintext, paddedTo4KiB: Math.ceil(plaintext / 4096) * 4096, limit16MiB: plaintext <= 16 * 1024 * 1024 };
  say("export", JSON.stringify(report.export), "total ms", report.exportTotalMs, JSON.stringify(report.sealed));

  // Same-origin reach while an internal document is open: a site page of origin 1 in
  // the same context (a popup tab, so the same session) and its service worker.
  await s.send("Network.setBypassServiceWorker", { bypass: false });
  await s.send("Fetch.disable");
  await s.send("Page.navigate", { url: `${o.origins[0]}/page.html` });
  await waitFor("site page", async () => (await callMain(s, "() => document.readyState")) === "complete");
  await callMain(s, `() => { window.observed = []; addEventListener("storage", (e) => observed.push("storage event " + e.key)); new BroadcastChannel("nl").onmessage = (e) => observed.push("broadcast " + e.data); }`);
  const beforePop = await pageIds(b);
  await s.send("Runtime.evaluate", { expression: "window.open('about:blank', '_blank', 'noopener'); 1", userGesture: true });
  const pop = await newTarget(b, beforePop);
  const ps = new Session(pop.webSocketDebuggerUrl);
  await ps.send("Fetch.enable", { patterns: [{ urlPattern: "*/__nl_*", requestStage: "Request" }] });
  await ps.send("Network.enable");
  await ps.send("Network.setBypassServiceWorker", { bypass: true });
  const servedPop = internal(ps);
  const pdoc = await openInternal(ps, servedPop, o.origins[0], "reach");
  await inWorld(ps, pdoc.executionContextId, `localStorage.setItem("nl-reach", "1"); globalThis.nlSecret = "isolated"; new BroadcastChannel("nl").postMessage("from isolated world"); 1`);
  await sleep(500);
  report.reach = {
    internalDocument: pdoc.nonce,
    sitePageObserved: await callMain(s, "() => observed"),
    siteServiceWorker: await callMain(s, "async () => (await fetch('/__sw_report')).json()"),
    siteSeesIsolatedGlobal: await callMain(s, "() => { try { return [...Array(window.length)].length + ' frames; opener ' + (window.opener === null ? 'null' : 'set'); } catch (e) { return e.name; } }"),
    mainWorldOfInternalDoc: (await ps.send("Runtime.evaluate", { expression: "typeof nlSecret", returnByValue: true })).result.value,
  };
  await callMain(s, "() => localStorage.removeItem('nl-reach')");
  say("reach", JSON.stringify(report.reach));
  const popId = (await b.uiState()).tabs.find((t) => t.url.includes("__nl_reach"))?.id;
  ps.close();
  if (popId) await b.command({ cmd: "close_tab", id: popId });

  // Restore into a fresh memory-only context B. Its first document is the internal one;
  // no site page of these origins exists in B until the restore is done.
  const beforeB = await pageIds(b);
  await b.command({ cmd: "new_private_tab" });
  const tabB = (await b.uiState()).active;
  const tB = await newTarget(b, beforeB);
  const r = new Session(tB.webSocketDebuggerUrl);
  await r.send("Fetch.enable", { patterns: [{ urlPattern: "*/__nl_*", requestStage: "Request" }] });
  await r.send("Network.enable");
  await r.send("Network.setBypassServiceWorker", { bypass: true });
  const servedB = internal(r);
  report.restore = [];
  const restoreStart = Date.now();
  for (let i = 0; i < n; i++) {
    const t0 = Date.now();
    const doc = await openInternal(r, servedB, o.origins[i], "restore");
    if (!doc.ours) throw new Error(`restore ${i + 1}: the internal document is not ours`);
    await inWorld(r, doc.executionContextId, codecSource);
    const counts = await inWorld(r, doc.executionContextId, `nlRestore(${JSON.stringify(exported[i])})`);
    report.restore.push({ origin: i + 1, ms: Date.now() - t0, counts });
  }
  report.restoreTotalMs = Date.now() - restoreStart;
  say("restore", JSON.stringify(report.restore), "total ms", report.restoreTotalMs);

  // Compare: the restored context, seen from site pages of each origin.
  await r.send("Fetch.disable");
  report.compare = {};
  for (let i = 0; i < n; i++) {
    await r.send("Page.enable");
    const loaded = r.once("Page.loadEventFired");
    await r.send("Page.navigate", { url: `${o.origins[i]}/page.html` });
    await loaded;
    await r.send("Runtime.evaluate", { expression: siteSource });
    const restored = await callMain(r, "() => nlFingerprint()");
    const diff = {};
    const flat = (x, p = "") => Object.entries(x).flatMap(([k, v]) => (v && typeof v === "object" && !Array.isArray(v) ? flat(v, `${p}${k}.`) : [[`${p}${k}`, JSON.stringify(v)]]));
    const a = Object.fromEntries(flat(source[i]));
    for (const [k, v] of flat(restored)) if (a[k] !== v) diff[k] = { source: a[k], restored: v };
    report.compare[i + 1] = diff;
  }
  say("differences after restore", JSON.stringify(report.compare, null, 1));
  report.networkSawInternalPaths = Object.values(o.seen).flat().filter((p) => p.startsWith("/__nl_"));

  // Q5: residue in process memory. Positive control while both contexts live, then
  // after both are closed (the default tab stays, so the browser keeps running).
  const scanAllProcs = (label) => {
    const procs = [{ pid: b.child.pid, type: "browser" }, ...descendants(b.child.pid).filter((p) => p.type !== "strace")];
    const out = procs.map((p) => ({ ...p, ...scanMemory(p.pid, markers) }));
    report.memory ??= {};
    report.memory[label] = out.map((x) => ({ type: x.type, readable: x.readable, mb: Math.round(x.bytes / 1e6), found: x.found?.length ?? 0, kinds: [...new Set((x.found ?? []).map((f) => f.replace(/\d+$/, "")))], error: x.error }));
    say(`memory ${label}:`, report.memory[label].map((x) => `${x.type}${x.readable ? ` ${x.found}/${Object.keys(markers).length} [${x.kinds}]` : ` unreadable ${x.error}`}`).join("; "));
  };
  scanAllProcs("both contexts live");
  s.close();
  r.close();
  for (const id of [tabA, tabB]) await b.command({ cmd: "close_tab", id }).catch(() => {});
  await sleep(3000);
  report.tabsLeft = (await b.uiState()).tabs.map((t) => t.session.kind);
  scanAllProcs("3 s after both contexts closed");
  await sleep(40000);
  scanAllProcs("43 s after both contexts closed");

  report.exit = await closeAll(b);
  report.profileHits = scanTree(profile, markers).hits;
  say("profile hits after exit", JSON.stringify(report.profileHits), "exit", JSON.stringify(report.exit));
  writeFileSync(join(outDir, `roundtrip-${n}x${sizes.bulk + sizes.blob + sizes.ab + sizes.bigBlob}${label}.json`), JSON.stringify(report, null, 1));
  xvfb.kill();
  o.server.close();
}

if (mode === "disk") await disk();
else if (mode === "roundtrip") await roundtrip();
else throw new Error("usage: node drive.mjs disk <memory|default> <out dir> | roundtrip <out dir>");
process.exit(0);
