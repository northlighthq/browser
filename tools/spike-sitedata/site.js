// Page-side fixture of the site-data spike, evaluated in the main world of a site page.
// nlWrite stores data of every kind the spike checks; nlFingerprint describes what the
// origin holds with native APIs only (digests, types, schema), so a restored copy can be
// compared with the original without trusting the export/restore code. Neither returns
// stored values.

/* exported nlWrite, nlFingerprint */

const nlReq = (r) => new Promise((ok, fail) => { r.onsuccess = () => ok(r.result); r.onerror = () => fail(r.error); });
const nlDone = (tx) => new Promise((ok, fail) => { tx.oncomplete = ok; tx.onerror = () => fail(tx.error); tx.onabort = () => fail(tx.error ?? new Error("aborted")); });
const nlRandom = (n) => {
  const out = new Uint8Array(n);
  for (let i = 0; i < n; i += 65536) crypto.getRandomValues(out.subarray(i, Math.min(n, i + 65536)));
  return out;
};
const nlHex = async (data) => [...new Uint8Array(await crypto.subtle.digest("SHA-256", data))].map((b) => b.toString(16).padStart(2, "0")).join("").slice(0, 16);
const nlText = (n) => {
  // Printable, not trivially compressible: base64 of random bytes.
  const bytes = nlRandom(Math.ceil((n * 3) / 4));
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
  return btoa(s).slice(0, n);
};

/**
 * Writes the fixture data. `m` holds marker strings (ls, ss, idb, blob, cache, opfs);
 * `o` sizes in bytes (bulk: IndexedDB strings, blob: one Blob, ab: ArrayBuffers), and
 * `bigBlob` an optional extra Blob size. Returns which writes succeeded, never values.
 */
async function nlWrite(m, o) {
  const result = { secure: isSecureContext, webSQL: typeof openDatabase };
  const step = async (name, fn) => {
    try { await fn(); result[name] = "ok"; } catch (e) { result[name] = `error ${e.name}: ${e.message}`; }
  };
  await step("localStorage", () => localStorage.setItem("nl-ls", m.ls));
  await step("sessionStorage", () => sessionStorage.setItem("nl-ss", m.ss));
  await step("indexedDB", async () => {
    const open = indexedDB.open("nl-db", 3);
    open.onupgradeneeded = () => {
      const db = open.result;
      db.createObjectStore("kv");
      const people = db.createObjectStore("people", { keyPath: "id" });
      people.createIndex("byName", "name");
      people.createIndex("byNameAge", ["name", "age"], { unique: true });
      people.createIndex("byTag", "tags", { multiEntry: true });
      db.createObjectStore("auto", { autoIncrement: true });
      db.createObjectStore("autoInline", { keyPath: "k", autoIncrement: true });
    };
    const db = await nlReq(open);
    const ab = nlRandom(64).buffer;
    const rich = {
      s: m.idb, n: 42.5, t: true, nul: null, undef: undefined, nan: NaN, negz: -0, inf: -Infinity,
      big: 10n ** 20n, date: new Date(1767225600000), badDate: new Date(NaN), re: /n[l]+/gi,
      map: new Map([[1, "one"], [{ k: 2 }, [2]]]), set: new Set(["a", 3]),
      ab, u8: new Uint8Array(ab, 8, 16), dv: new DataView(ab, 4, 8), f64: new Float64Array([1.5, -2]),
      blob: new Blob([m.blob], { type: "text/x-nl" }), file: new File(["file body"], "notes.txt", { type: "text/plain", lastModified: 1767225600000 }),
      sparse: Object.assign([1, , 3], { extra: "x" }), boxed: new String("boxed"), err: new RangeError("bad range"),
    };
    rich.self = rich;
    rich.twice = [rich.map, rich.map];
    const keyX = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt", "decrypt"]);
    const keyNx = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
    const iv = new Uint8Array(12);
    const sealedX = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, keyX, new TextEncoder().encode("crypto check"));
    const sealedNx = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, keyNx, new TextEncoder().encode("crypto check"));
    const tx = db.transaction(["kv", "people", "auto", "autoInline"], "readwrite");
    const kv = tx.objectStore("kv");
    kv.put(rich, "rich");
    kv.put({ key: keyX, sealed: sealedX }, "key-extractable");
    kv.put({ key: keyNx, sealed: sealedNx }, "key-not-extractable");
    kv.put(new Blob([nlRandom(o.blob)]), "blob");
    for (let i = 0, left = o.bulk; left > 0; i++, left -= 16384) kv.put(nlText(Math.min(16384, left)), ["bulk", i]);
    for (let i = 0, left = o.ab; left > 0; i++, left -= 65536) kv.put(nlRandom(Math.min(65536, left)).buffer, [new Date(1767225600000 + i), i]);
    kv.put("binary key", new Uint8Array([1, 2, 3]).buffer);
    for (let i = 0; i < 50; i++) tx.objectStore("people").put({ id: `p${i}`, name: `name${i % 7}`, age: i, tags: [`t${i % 3}`, `u${i % 5}`] });
    for (let i = 0; i < 20; i++) tx.objectStore("auto").add({ i });
    for (let i = 16; i <= 20; i++) tx.objectStore("auto").delete(i);
    for (let i = 0; i < 5; i++) tx.objectStore("autoInline").add({ v: i });
    await nlDone(tx);
    if (o.bigBlob) {
      const t2 = db.transaction("kv", "readwrite");
      t2.objectStore("kv").put(new Blob([m.blob, nlRandom(o.bigBlob)]), "big-blob");
      await nlDone(t2);
    }
    db.close();
    // A second database at version 1, empty.
    (await nlReq(indexedDB.open("nl-empty", 1))).close();
  });
  await step("cacheStorage", async () => {
    const cache = await caches.open("nl-cache");
    await cache.put(new Request("/cached-item", { headers: { "x-variant": "a" } }), new Response(m.cache, { status: 201, statusText: "Made", headers: { "content-type": "text/plain", "x-nl": "1", vary: "x-variant" } }));
    await cache.add("/hello.txt");
    // A cross-origin no-cors response: opaque, its body unreadable by the page.
    const other = location.origin.replace(/-\d+\.localhost/, (s) => s.replace(/\d+/, (d) => String(Number(d) === 1 ? 2 : 1)));
    await cache.put(`${other}/hello.txt`, await fetch(`${other}/hello.txt`, { mode: "no-cors" }));
    await (await caches.open("nl-empty-cache")).keys();
  });
  await step("opfs", async () => {
    const root = await navigator.storage.getDirectory();
    const dir = await root.getDirectoryHandle("nl-dir", { create: true });
    const w = await (await dir.getFileHandle("nl.txt", { create: true })).createWritable();
    await w.write(m.opfs);
    await w.close();
  });
  await step("serviceWorker", async () => {
    await navigator.serviceWorker.register("/sw.js");
    await navigator.serviceWorker.ready;
  });
  await step("httpCache", () => new Promise((ok, fail) => {
    const s = document.createElement("script");
    s.src = "/cached.js";
    s.onload = ok;
    s.onerror = () => fail(new Error("cached.js failed"));
    document.head.append(s);
  }));
  result.usage = (await navigator.storage.estimate()).usage;
  return result;
}

/** What the origin holds, as digests and structure; no stored value is returned. */
async function nlFingerprint() {
  const f = {};
  f.localStorage = await nlHex(new TextEncoder().encode(JSON.stringify(Object.keys(localStorage).sort().map((k) => [k, localStorage.getItem(k)]))));
  f.databases = (await indexedDB.databases()).map((d) => `${d.name}@${d.version}`).sort();
  const db = await nlReq(indexedDB.open("nl-db"));
  f.stores = [...db.objectStoreNames].map((n) => {
    const s = db.transaction(n).objectStore(n);
    return `${n} keyPath=${JSON.stringify(s.keyPath)} auto=${s.autoIncrement} idx=${[...s.indexNames].map((i) => { const x = s.index(i); return `${i}:${JSON.stringify(x.keyPath)}:${x.unique}:${x.multiEntry}`; }).join(",")}`;
  });
  const tx = db.transaction(["kv", "people", "auto", "autoInline"]);
  const kv = tx.objectStore("kv");
  const rich = await nlReq(kv.get("rich"));
  const keys = await nlReq(kv.getAllKeys());
  const bulk = [];
  for (const k of keys) if (Array.isArray(k) && k[0] === "bulk") bulk.push(await nlReq(kv.get(k)));
  const abs = [];
  for (const k of keys) if (Array.isArray(k) && k[0] instanceof Date) abs.push(new Uint8Array(await nlReq(kv.get(k))));
  const blob = await nlReq(kv.get("blob"));
  const bigBlob = await nlReq(kv.get("big-blob"));
  const kx = await nlReq(kv.get("key-extractable"));
  const knx = await nlReq(kv.get("key-not-extractable"));
  const byNameAge = await nlReq(tx.objectStore("people").index("byNameAge").getAllKeys(IDBKeyRange.bound(["name3", 0], ["name3", 99])));
  const byTag = await nlReq(tx.objectStore("people").index("byTag").count("t1"));
  const autoKeys = await nlReq(tx.objectStore("auto").getAllKeys());
  f.kvKeys = await nlHex(new TextEncoder().encode(JSON.stringify(keys.map((k) => (k instanceof ArrayBuffer ? `ab${k.byteLength}` : k)))));
  f.bulk = `${bulk.length} ${await nlHex(new TextEncoder().encode(bulk.join("")))}`;
  f.abs = `${abs.length} ${await nlHex(new Uint8Array(abs.flatMap((a) => [...a])))}`;
  f.blob = blob instanceof Blob ? `${blob.size} ${await nlHex(await blob.arrayBuffer())}` : String(blob);
  f.bigBlob = bigBlob instanceof Blob ? `${bigBlob.size} ${await nlHex(await bigBlob.arrayBuffer())}` : String(bigBlob);
  const r = rich ?? {};
  f.rich = {
    s: await nlHex(new TextEncoder().encode(String(r.s))), n: r.n === 42.5, t: r.t === true, nul: r.nul === null,
    undef: "undef" in r && r.undef === undefined, nan: Number.isNaN(r.nan), negz: Object.is(r.negz, -0), inf: r.inf === -Infinity,
    big: r.big === 10n ** 20n, date: r.date instanceof Date && r.date.getTime() === 1767225600000,
    badDate: r.badDate instanceof Date && Number.isNaN(r.badDate.getTime()), re: r.re instanceof RegExp && r.re.source === "n[l]+" && r.re.flags === "gi",
    map: r.map instanceof Map && r.map.get(1) === "one" && [...r.map.keys()][1]?.k === 2,
    set: r.set instanceof Set && r.set.has("a") && r.set.has(3),
    ab: r.ab instanceof ArrayBuffer && r.ab.byteLength === 64,
    u8: r.u8 instanceof Uint8Array && r.u8.buffer === r.ab && r.u8.byteOffset === 8 && r.u8.length === 16,
    dv: r.dv instanceof DataView && r.dv.buffer === r.ab && r.dv.byteOffset === 4,
    f64: r.f64 instanceof Float64Array && r.f64[1] === -2,
    blob: r.blob instanceof Blob && r.blob.type === "text/x-nl" && (await nlHex(await r.blob.arrayBuffer())),
    file: r.file instanceof File && r.file.name === "notes.txt" && r.file.lastModified === 1767225600000 && (await r.file.text()) === "file body",
    sparse: Array.isArray(r.sparse) && r.sparse.length === 3 && !(1 in r.sparse) && r.sparse.extra === "x",
    boxed: r.boxed instanceof String && String(r.boxed) === "boxed",
    err: r.err instanceof RangeError && r.err.message === "bad range",
    self: r.self === r, twice: Array.isArray(r.twice) && r.twice[0] === r.twice[1] && r.twice[0] === r.map,
  };
  const iv = new Uint8Array(12);
  const tryKey = async (x) => {
    if (!x) return "missing";
    if (!(x.key instanceof CryptoKey)) return `not a key (${Object.prototype.toString.call(x.key)})`;
    try { return new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv }, x.key, x.sealed)) === "crypto check" ? `works extractable=${x.key.extractable}` : "wrong"; } catch (e) { return `fails ${e.name}`; }
  };
  f.keyExtractable = await tryKey(kx);
  f.keyNotExtractable = await tryKey(knx);
  f.byNameAge = JSON.stringify(byNameAge);
  f.byTag = byTag;
  f.autoKeys = JSON.stringify(autoKeys);
  db.close();
  // The key generators: what the next add gets (in a transaction that is aborted).
  const db2 = await nlReq(indexedDB.open("nl-db"));
  const probe = db2.transaction(["auto", "autoInline"], "readwrite");
  f.nextAuto = await nlReq(probe.objectStore("auto").add({ probe: 1 }));
  f.nextAutoInline = await nlReq(probe.objectStore("autoInline").add({ probe: 1 }));
  probe.abort();
  db2.close();
  f.caches = (await caches.keys()).sort();
  const cache = await caches.open("nl-cache");
  f.cacheEntries = (await cache.keys()).map((r) => new URL(r.url).pathname + (r.url.startsWith(location.origin) ? "" : " (cross-origin)")).sort();
  const item = await cache.match("/cached-item", { headers: { "x-variant": "a" } });
  f.cacheItem = item ? `${item.status} ${item.statusText} ${item.headers.get("x-nl")} ${item.type} url=${item.url ? "set" : "empty"} ${await nlHex(await item.arrayBuffer())}` : "missing";
  const varyMiss = await cache.match(new Request("/cached-item", { headers: { "x-variant": "b" } }));
  f.cacheVary = varyMiss ? "matched other variant" : "vary respected";
  const hello = await cache.match("/hello.txt");
  f.cacheHello = hello ? `${hello.status} ${hello.type} url=${hello.url ? "set" : "empty"} ${await hello.text()}` : "missing";
  const opaque = (await cache.keys()).find((r) => !r.url.startsWith(location.origin));
  const opaqueRes = opaque && (await cache.match(opaque));
  f.cacheOpaque = opaqueRes ? `${opaqueRes.type} status=${opaqueRes.status}` : "missing";
  try {
    const root = await navigator.storage.getDirectory();
    const file = await (await (await root.getDirectoryHandle("nl-dir")).getFileHandle("nl.txt")).getFile();
    f.opfs = await nlHex(await file.arrayBuffer());
  } catch (e) {
    f.opfs = `missing ${e.name}`;
  }
  f.serviceWorkers = (await navigator.serviceWorker.getRegistrations()).length;
  f.sessionStorageKeys = sessionStorage.length;
  return f;
}
