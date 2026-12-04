// Export and restore of one origin's site data, evaluated by the browser in an isolated
// world of a document of that origin (Page.createIsolatedWorld): it shares the origin's
// storage with the page but none of its JavaScript objects, so page scripts can neither
// read these functions' data nor replace the built-ins they call.
//
// Values are encoded as JSON with tagged arrays for what JSON cannot hold, keeping the
// object identity and cycles structured clone keeps (per stored value). What cannot be
// encoded (a CryptoKey that is not extractable, file system handles, opaque responses)
// is listed in `lost` by kind and place, never by value.

/* exported nlExport, nlRestore */

async function nlExport() {
  const b64 = (u8) => {
    if (u8.toBase64) return u8.toBase64();
    let s = "";
    for (let i = 0; i < u8.length; i += 0x8000) s += String.fromCharCode.apply(null, u8.subarray(i, i + 0x8000));
    return btoa(s);
  };
  const req = (r) => new Promise((ok, fail) => { r.onsuccess = () => ok(r.result); r.onerror = () => fail(r.error); });
  const lost = [];
  const pending = [];
  // Encodes one stored value; `ids` is per value, like structured clone's memory.
  const encoder = (where) => {
    const ids = new Map();
    const enc = (v) => {
      switch (typeof v) {
        case "string": case "boolean": return v;
        case "number": return Number.isFinite(v) && !Object.is(v, -0) ? v : ["num", String(Object.is(v, -0) ? "-0" : v)];
        case "undefined": return ["undef"];
        case "bigint": return ["bigint", v.toString()];
        case "object": break;
        default: lost.push(`${where}: ${typeof v}`); return ["lost", typeof v];
      }
      if (v === null) return null;
      if (ids.has(v)) return ["ref", ids.get(v)];
      const id = ids.size;
      ids.set(v, id);
      const tag = Object.prototype.toString.call(v).slice(8, -1);
      if (Array.isArray(v)) return ["array", id, v.length, Object.keys(v).map((k) => [k, enc(v[k])])];
      if (ArrayBuffer.isView(v)) return ["view", id, tag, enc(v.buffer), v.byteOffset, tag === "DataView" ? v.byteLength : v.length];
      switch (tag) {
        case "Object": return ["object", id, Object.keys(v).map((k) => [k, enc(v[k])])];
        case "Date": return ["date", id, String(v.getTime())];
        case "RegExp": return ["regexp", id, v.source, v.flags];
        case "Map": return ["map", id, [...v].map(([k, x]) => [enc(k), enc(x)])];
        case "Set": return ["set", id, [...v].map(enc)];
        case "ArrayBuffer": return ["ab", id, b64(new Uint8Array(v))];
        case "Boolean": case "Number": case "String": case "BigInt": return ["boxed", id, tag, enc(v.valueOf())];
        case "Error": return ["error", id, v.name, v.message, v.stack ?? ""];
        case "Blob": case "File": {
          const out = tag === "File" ? ["file", id, v.type, null, v.name, v.lastModified] : ["blob", id, v.type, null];
          pending.push(v.arrayBuffer().then((buf) => { out[3] = b64(new Uint8Array(buf)); }));
          return out;
        }
        case "CryptoKey": {
          if (!v.extractable) { lost.push(`${where}: CryptoKey (not extractable)`); return ["lost", "CryptoKey"]; }
          const out = ["cryptokey", id, v.algorithm, v.usages, null];
          pending.push(crypto.subtle.exportKey("jwk", v).then((jwk) => { out[4] = jwk; }));
          return out;
        }
        default:
          lost.push(`${where}: ${tag}`);
          return ["lost", tag];
      }
    };
    return enc;
  };

  const out = { origin: location.origin, localStorage: [], indexedDB: [], caches: [], opfs: [], lost };
  for (let i = 0; i < localStorage.length; i++) {
    const k = localStorage.key(i);
    out.localStorage.push([k, localStorage.getItem(k)]);
  }

  for (const info of await indexedDB.databases()) {
    const open = indexedDB.open(info.name);
    // A database listed but gone meanwhile would be created by open: undo that.
    let created = false;
    open.onupgradeneeded = () => { created = true; open.transaction.abort(); };
    let db;
    try { db = await req(open); } catch (e) { if (created) continue; throw e; }
    const names = [...db.objectStoreNames];
    const entry = { name: db.name, version: db.version, stores: [] };
    if (names.length) {
      // One transaction over every store: the database is read as one consistent state.
      const tx = db.transaction(names, "readonly");
      const reads = names.map(async (name) => {
        const store = tx.objectStore(name);
        const meta = {
          name, keyPath: store.keyPath, autoIncrement: store.autoIncrement,
          indexes: [...store.indexNames].map((n) => { const i = store.index(n); return { name: n, keyPath: i.keyPath, unique: i.unique, multiEntry: i.multiEntry }; }),
        };
        const [keys, values] = await Promise.all([req(store.getAllKeys()), req(store.getAll())]);
        meta.records = keys.map((k, i) => [encoder(`${db.name}/${name} key`)(k), encoder(`${db.name}/${name}`)(values[i])]);
        return meta;
      });
      entry.stores = await Promise.all(reads);
      // Key generators: the key the next add would get, read in a transaction that is
      // aborted, which (per the IndexedDB specification) reverts the generator.
      const auto = entry.stores.filter((s) => s.autoIncrement);
      if (auto.length) {
        const probe = db.transaction(auto.map((s) => s.name), "readwrite");
        for (const s of auto) {
          try { s.nextKey = await req(probe.objectStore(s.name).add(s.keyPath === null ? 0 : {})); } catch { s.nextKey = null; }
        }
        probe.abort();
      }
    }
    db.close();
    out.indexedDB.push(entry);
  }

  for (const name of await caches.keys()) {
    const cache = await caches.open(name);
    const entry = { name, entries: [] };
    for (const request of await cache.keys()) {
      const response = await cache.match(request, { ignoreVary: true, ignoreSearch: false });
      if (!response) continue;
      if (response.type === "opaque" || response.type === "opaqueredirect") {
        // Unreadable to the page, and a readable copy would hand the origin another
        // site's response: dropped.
        lost.push(`cache ${name}: ${response.type} response`);
        continue;
      }
      entry.entries.push({
        url: request.url, method: request.method, requestHeaders: [...request.headers],
        status: response.status, statusText: response.statusText, headers: [...response.headers],
        type: response.type, responseUrl: response.url, redirected: response.redirected,
        body: b64(new Uint8Array(await response.arrayBuffer())),
      });
    }
    out.caches.push(entry);
  }

  try {
    const walk = async (dir, path) => {
      for await (const [name, handle] of dir.entries()) {
        const p = `${path}/${name}`;
        if (handle.kind === "directory") { out.opfs.push({ path: p, dir: true }); await walk(handle, p); } else {
          const file = await handle.getFile();
          out.opfs.push({ path: p, lastModified: file.lastModified, body: b64(new Uint8Array(await file.arrayBuffer())) });
        }
      }
    };
    await walk(await navigator.storage.getDirectory(), "");
  } catch (e) {
    lost.push(`opfs: ${e.name}`);
  }

  await Promise.all(pending);
  return out;
}

async function nlRestore(data) {
  const bytes = (s) => (Uint8Array.fromBase64 ? Uint8Array.fromBase64(s) : Uint8Array.from(atob(s), (c) => c.charCodeAt(0)));
  const req = (r) => new Promise((ok, fail) => { r.onsuccess = () => ok(r.result); r.onerror = () => fail(r.error); });
  const done = (tx) => new Promise((ok, fail) => { tx.oncomplete = ok; tx.onerror = () => fail(tx.error); tx.onabort = () => fail(tx.error ?? new Error("aborted")); });
  if (data.origin !== location.origin) throw new Error("the data belongs to another origin");
  const pending = [];
  const decoder = () => {
    const refs = [];
    const dec = (x) => {
      if (!Array.isArray(x)) return x;
      const [tag, id] = x;
      const keep = (v) => { refs[id] = v; return v; };
      switch (tag) {
        case "num": return Number(x[1]);
        case "undef": return undefined;
        case "bigint": return BigInt(x[1]);
        case "lost": return undefined;
        case "ref": return refs[id];
        case "array": { const a = keep(new Array(x[2])); for (const [k, v] of x[3]) a[k] = dec(v); return a; }
        case "object": { const o = keep({}); for (const [k, v] of x[2]) o[k] = dec(v); return o; }
        case "view": {
          const placeholder = {};
          keep(placeholder);
          const buffer = dec(x[3]);
          const Ctor = globalThis[x[2]];
          const view = new Ctor(buffer, x[4], x[5]);
          refs[id] = view;
          return view;
        }
        case "date": return keep(new Date(Number(x[2])));
        case "regexp": return keep(new RegExp(x[2], x[3]));
        case "map": { const m = keep(new Map()); for (const [k, v] of x[2]) m.set(dec(k), dec(v)); return m; }
        case "set": { const s = keep(new Set()); for (const v of x[2]) s.add(dec(v)); return s; }
        case "ab": return keep(bytes(x[2]).buffer);
        case "boxed": return keep(Object(x[2] === "BigInt" ? BigInt(dec(x[3])) : dec(x[3])));
        case "error": { const E = globalThis[x[2]] ?? Error; const e = keep(new E(x[3])); e.stack = x[4]; return e; }
        case "blob": return keep(new Blob([bytes(x[3])], { type: x[2] }));
        case "file": return keep(new File([bytes(x[3])], x[4], { type: x[2], lastModified: x[5] }));
        case "cryptokey": {
          // Imported later (asynchronous); the holder is patched in place.
          const holder = { pendingKey: true };
          keep(holder);
          pending.push(crypto.subtle.importKey("jwk", x[4], x[2], true, x[3]).then((k) => { refs[id] = k; holder.key = k; }));
          return holder;
        }
        default: throw new Error(`unknown tag ${tag}`);
      }
    };
    return dec;
  };
  // CryptoKeys import asynchronously: decode twice, the second time with the keys ready.
  const hasKeys = JSON.stringify(data.indexedDB).includes('["cryptokey"');
  const counts = { localStorage: 0, records: 0, caches: 0, files: 0 };
  for (const [k, v] of data.localStorage) { localStorage.setItem(k, v); counts.localStorage++; }

  for (const entry of data.indexedDB) {
    const open = indexedDB.open(entry.name, entry.version);
    open.onupgradeneeded = () => {
      const db = open.result;
      for (const s of entry.stores) {
        const store = db.createObjectStore(s.name, { keyPath: s.keyPath, autoIncrement: s.autoIncrement });
        for (const i of s.indexes) store.createIndex(i.name, i.keyPath, { unique: i.unique, multiEntry: i.multiEntry });
      }
    };
    const db = await req(open);
    const names = entry.stores.map((s) => s.name);
    if (names.length) {
      // Keys first, so values holding CryptoKeys can be decoded with them.
      const decoded = [];
      for (const s of entry.stores) {
        for (const [k, v] of s.records) {
          const dv = decoder();
          decoded.push([s, decoder()(k), v, dv]);
        }
      }
      let values = decoded.map(([, , v, dv]) => dv(v));
      if (hasKeys) {
        await Promise.all(pending);
        // Second pass: replace key holders by the imported keys (same decoder state).
        const fix = (x, seen = new Set()) => {
          if (x && typeof x === "object" && !seen.has(x)) {
            seen.add(x);
            for (const k of Object.keys(x)) {
              const v = x[k];
              if (v && v.pendingKey) x[k] = v.key; else fix(v, seen);
            }
          }
          return x && x.pendingKey ? x.key : x;
        };
        values = values.map((v) => fix(v));
      }
      const tx = db.transaction(names, "readwrite");
      decoded.forEach(([s, key], i) => {
        const store = tx.objectStore(s.name);
        if (s.keyPath === null) store.put(values[i], key); else store.put(values[i]);
        counts.records++;
      });
      // Move each key generator to where it was: an explicit numeric key at or above it
      // raises it (IndexedDB specification), so a record is put at nextKey - 1 and removed.
      for (const s of entry.stores.filter((x) => x.autoIncrement && typeof x.nextKey === "number")) {
        const store = tx.objectStore(s.name);
        const placeholderKey = s.nextKey - 1;
        if (placeholderKey < 1) continue;
        const existing = await req(store.count(placeholderKey));
        if (existing) continue;
        if (s.keyPath === null) store.put(0, placeholderKey); else store.put({ [s.keyPath]: placeholderKey });
        store.delete(placeholderKey);
      }
      await done(tx);
    }
    db.close();
  }

  for (const c of data.caches) {
    const cache = await caches.open(c.name);
    for (const e of c.entries) {
      const nullBody = [101, 103, 204, 205, 304].includes(e.status);
      await cache.put(new Request(e.url, { method: e.method, headers: e.requestHeaders }), new Response(nullBody ? null : bytes(e.body), { status: e.status, statusText: e.statusText, headers: e.headers }));
    }
    counts.caches++;
  }

  if (data.opfs.length) {
    const root = await navigator.storage.getDirectory();
    const dirOf = async (path) => {
      let dir = root;
      for (const part of path.split("/").filter(Boolean)) dir = await dir.getDirectoryHandle(part, { create: true });
      return dir;
    };
    for (const f of data.opfs) {
      if (f.dir) { await dirOf(f.path); continue; }
      const parts = f.path.split("/");
      const dir = await dirOf(parts.slice(0, -1).join("/"));
      const w = await (await dir.getFileHandle(parts.at(-1), { create: true })).createWritable();
      await w.write(bytes(f.body));
      await w.close();
      counts.files++;
    }
  }
  return counts;
}
