// Export and restore of one origin's site data for a protected container at level
// "everything" (see container_site_data/mod.rs). The browser runs this function in an
// isolated world of an empty document it serves itself on the origin
// (Page.createIsolatedWorld): the world shares the origin's storage with the site's
// pages but none of their JavaScript objects, so a page can neither read what passes
// through here nor replace the built-ins called here. The document runs no script of
// its own, and no page of the origin is open in the container while this runs.
//
// mode "export": `arg` is the most bytes the result may take. Returns a JSON string:
// the origin's local storage, IndexedDB, Cache Storage and private files, or
// {"tooLarge": true}. The browser checks it strictly (`parse_export`); what this script
// cannot encode is listed in `lost` by kind, never by name or value.
// mode "restore": `arg` is what an export returned (checked by the browser again).
// Writes it into the origin's empty storage and returns counts.
//
// Values are encoded as JSON with tagged arrays for what JSON cannot hold, keeping the
// object identity and cycles structured clone keeps within one stored value.

async function siteData(mode, origin, arg) {
  "use strict";
  if (location.origin !== origin) throw new Error("not the origin's document");
  // How deep a stored value may nest; deeper parts are lost. Keeps the JSON below the
  // browser's MAX_DEPTH (each level of a value takes up to three levels of JSON).
  const MAX_VALUE_DEPTH = 30;
  const VIEWS = {
    Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array,
    Float32Array, Float64Array, BigInt64Array, BigUint64Array, DataView,
  };
  if (typeof Float16Array === "function") VIEWS.Float16Array = Float16Array;
  const ERRORS = { Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError };
  const req = (r) => new Promise((ok, fail) => { r.onsuccess = () => ok(r.result); r.onerror = () => fail(r.error); });

  if (mode === "export") {
    const budget = arg;
    let used = 0;
    const TOO_LARGE = {};
    const spend = (n) => { used += n; if (used > budget) throw TOO_LARGE; };
    const b64 = (u8) => {
      spend(Math.ceil(u8.length / 3) * 4);
      if (u8.toBase64) return u8.toBase64();
      let s = "";
      for (let i = 0; i < u8.length; i += 0x8000) s += String.fromCharCode.apply(null, u8.subarray(i, i + 0x8000));
      return btoa(s);
    };
    // A string JSON cannot hold (a lone surrogate) travels as its UTF-16 code units.
    const str = (s) => {
      if (s.isWellFormed()) { spend(s.length); return s; }
      const units = new Uint16Array(s.length);
      for (let i = 0; i < s.length; i++) units[i] = s.charCodeAt(i);
      return ["u16", b64(new Uint8Array(units.buffer))];
    };
    const lost = [];
    const pending = [];
    const encoder = () => {
      const ids = new Map();
      const enc = (v, depth) => {
        switch (typeof v) {
          case "string": return str(v);
          case "boolean": return v;
          case "number": return Number.isFinite(v) && !Object.is(v, -0) ? v : ["num", Object.is(v, -0) ? "-0" : String(v)];
          case "undefined": return ["undef"];
          case "bigint": return ["bigint", v.toString()];
          case "object": break;
          default: lost.push(typeof v); return ["lost", typeof v];
        }
        if (v === null) return null;
        if (ids.has(v)) return ["ref", ids.get(v)];
        const tag = Object.prototype.toString.call(v).slice(8, -1);
        if (depth >= MAX_VALUE_DEPTH) { lost.push("deep value"); return ["lost", "deep value"]; }
        // Ids are given in the order values are first met; a value that is lost gives
        // its id back, so the browser can check that every id is the next one.
        const id = ids.size;
        ids.set(v, id);
        const give_up = (kind) => { ids.delete(v); lost.push(kind); return ["lost", kind]; };
        const d = depth + 1;
        if (Array.isArray(v)) return ["array", id, v.length, Object.keys(v).map((k) => [str(k), enc(v[k], d)])];
        if (ArrayBuffer.isView(v)) {
          if (!(tag in VIEWS)) return give_up(tag);
          return ["view", id, tag, enc(v.buffer, d), v.byteOffset, tag === "DataView" ? v.byteLength : v.length];
        }
        switch (tag) {
          case "Object": return ["object", id, Object.keys(v).map((k) => [str(k), enc(v[k], d)])];
          case "Date": return ["date", id, String(v.getTime())];
          case "RegExp": return ["regexp", id, str(v.source), v.flags];
          case "Map": return ["map", id, [...v].map(([k, x]) => [enc(k, d), enc(x, d)])];
          case "Set": return ["set", id, [...v].map((x) => enc(x, d))];
          case "ArrayBuffer": return ["ab", id, b64(new Uint8Array(v))];
          case "Boolean": return ["boxed", id, tag, v.valueOf()];
          case "Number": case "String": case "BigInt": return ["boxed", id, tag, enc(v.valueOf(), d)];
          case "Error": {
            const name = v.name in ERRORS ? v.name : "Error";
            return ["error", id, name, str(String(v.message)), str(String(v.stack ?? ""))];
          }
          case "Blob": case "File": {
            spend(Math.ceil(v.size / 3) * 4);
            const out = tag === "File" ? ["file", id, v.type, "", v.name, v.lastModified] : ["blob", id, v.type, ""];
            pending.push(v.arrayBuffer().then((buf) => { used -= Math.ceil(v.size / 3) * 4; out[3] = b64(new Uint8Array(buf)); }));
            return out;
          }
          case "CryptoKey": {
            if (!v.extractable) return give_up("CryptoKey (not extractable)");
            const out = ["cryptokey", id, v.algorithm, v.usages, null];
            pending.push(crypto.subtle.exportKey("jwk", v).then((jwk) => { out[4] = jwk; }));
            return out;
          }
          default:
            return give_up(tag);
        }
      };
      return (v) => enc(v, 0);
    };

    try {
      const out = { localStorage: [], indexedDB: [], caches: [], opfs: [], lost };
      for (let i = 0; i < localStorage.length; i++) {
        const k = localStorage.key(i);
        out.localStorage.push([str(k), str(localStorage.getItem(k))]);
      }

      for (const info of await indexedDB.databases()) {
        const open = indexedDB.open(info.name);
        // A database listed but gone meanwhile would be created by open: undo that.
        let created = false;
        open.onupgradeneeded = () => { created = true; open.transaction.abort(); };
        let db;
        try { db = await req(open); } catch (e) { if (created) continue; throw e; }
        const names = [...db.objectStoreNames];
        const entry = { name: str(db.name), version: db.version, stores: [] };
        if (names.length) {
          // One transaction over every store: the database is read as one state.
          const tx = db.transaction(names, "readonly");
          const reads = names.map(async (name) => {
            const store = tx.objectStore(name);
            const keyPath = (p) => (p === null ? null : Array.isArray(p) ? p.map(str) : str(p));
            const meta = {
              name: str(name), keyPath: keyPath(store.keyPath), autoIncrement: store.autoIncrement,
              indexes: [...store.indexNames].map((n) => {
                const i = store.index(n);
                return { name: str(n), keyPath: keyPath(i.keyPath), unique: i.unique, multiEntry: i.multiEntry };
              }),
              records: [], nextKey: null,
            };
            const [keys, values] = await Promise.all([req(store.getAllKeys()), req(store.getAll())]);
            meta.records = keys.map((k, i) => [encoder()(k), encoder()(values[i])]);
            return meta;
          });
          entry.stores = await Promise.all(reads);
          // Key generators: the key the next add would get, read in a transaction that
          // is aborted, which (per the IndexedDB specification) reverts the generator.
          const auto = entry.stores.filter((s) => s.autoIncrement);
          if (auto.length) {
            const probe = db.transaction(names.filter((n, i) => entry.stores[i].autoIncrement), "readwrite");
            for (let i = 0; i < names.length; i++) {
              const s = entry.stores[i];
              if (!s.autoIncrement) continue;
              try { s.nextKey = await req(probe.objectStore(names[i]).add(s.keyPath === null ? 0 : {})); } catch { s.nextKey = null; }
            }
            probe.abort();
          }
        }
        db.close();
        out.indexedDB.push(entry);
      }

      for (const name of await caches.keys()) {
        const cache = await caches.open(name);
        const entry = { name: str(name), entries: [] };
        for (const request of await cache.keys()) {
          const response = await cache.match(request, { ignoreVary: true, ignoreSearch: false });
          if (!response) continue;
          if (response.type === "opaque" || response.type === "opaqueredirect") {
            // Unreadable to the site, and a readable copy would hand the origin another
            // site's response: dropped.
            lost.push("opaque response");
            continue;
          }
          entry.entries.push({
            url: request.url, method: request.method, requestHeaders: [...request.headers],
            status: response.status, statusText: response.statusText, headers: [...response.headers],
            body: b64(new Uint8Array(await response.arrayBuffer())),
          });
        }
        out.caches.push(entry);
      }

      try {
        const walk = async (dir, path) => {
          for await (const [name, handle] of dir.entries()) {
            const p = `${path}/${name}`;
            if (handle.kind === "directory") {
              out.opfs.push({ path: p, dir: true });
              await walk(handle, p);
            } else {
              const file = await handle.getFile();
              spend(Math.ceil(file.size / 3) * 4);
              used -= Math.ceil(file.size / 3) * 4;
              out.opfs.push({ path: p, body: b64(new Uint8Array(await file.arrayBuffer())) });
            }
          }
        };
        await walk(await navigator.storage.getDirectory(), "");
      } catch (e) {
        if (e === TOO_LARGE) throw e;
        lost.push("private files");
      }

      await Promise.all(pending);
      const json = JSON.stringify(out);
      if (json.length > budget) return JSON.stringify({ tooLarge: true });
      return json;
    } catch (e) {
      if (e === TOO_LARGE) return JSON.stringify({ tooLarge: true });
      throw e;
    }
  }

  if (mode !== "restore") throw new Error("unknown mode");
  const data = arg;
  const bytes = (s) => (Uint8Array.fromBase64 ? Uint8Array.fromBase64(s) : Uint8Array.from(atob(s), (c) => c.charCodeAt(0)));
  const unstr = (s) => {
    if (typeof s === "string") return s;
    const b = bytes(s[1]);
    const units = new Uint16Array(b.buffer, b.byteOffset, b.length / 2);
    let out = "";
    for (let i = 0; i < units.length; i += 0x8000) out += String.fromCharCode.apply(null, units.subarray(i, i + 0x8000));
    return out;
  };
  const done = (tx) => new Promise((ok, fail) => {
    tx.oncomplete = ok;
    tx.onerror = () => fail(tx.error);
    tx.onabort = () => fail(tx.error ?? new Error("aborted"));
  });

  // CryptoKeys import asynchronously: every one is imported first, by the node that
  // holds it, so values decode in one pass. Only value positions are walked: a property
  // named "cryptokey" is not a key.
  const keys = new Map();
  const imports = [];
  const findKeys = (x) => {
    if (!Array.isArray(x)) return;
    switch (x[0]) {
      case "cryptokey":
        imports.push(crypto.subtle.importKey("jwk", x[4], x[2], true, x[3]).then((k) => keys.set(x, k)));
        return;
      case "array": for (const [, v] of x[3]) findKeys(v); return;
      case "object": for (const [, v] of x[2]) findKeys(v); return;
      case "map": for (const [k, v] of x[2]) { findKeys(k); findKeys(v); } return;
      case "set": for (const v of x[2]) findKeys(v); return;
      default: return;
    }
  };
  for (const db of data.indexedDB) for (const s of db.stores) for (const [k, v] of s.records) { findKeys(k); findKeys(v); }
  await Promise.all(imports);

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
        case "u16": return unstr(x);
        case "lost": return undefined;
        case "ref": return refs[id];
        case "array": { const a = keep(new Array(x[2])); for (const [k, v] of x[3]) a[unstr(k)] = dec(v); return a; }
        case "object": { const o = keep({}); for (const [k, v] of x[2]) o[unstr(k)] = dec(v); return o; }
        case "view": {
          const Ctor = VIEWS[x[2]];
          if (!Ctor) throw new Error("unknown view type");
          keep(null);
          const view = new Ctor(dec(x[3]), x[4], x[5]);
          refs[id] = view;
          return view;
        }
        case "date": return keep(new Date(Number(x[2])));
        case "regexp": return keep(new RegExp(unstr(x[2]), x[3]));
        case "map": { const m = keep(new Map()); for (const [k, v] of x[2]) m.set(dec(k), dec(v)); return m; }
        case "set": { const s = keep(new Set()); for (const v of x[2]) s.add(dec(v)); return s; }
        case "ab": return keep(bytes(x[2]).buffer);
        case "boxed": return keep(Object(x[2] === "Boolean" ? x[3] : dec(x[3])));
        case "error": {
          const E = ERRORS[x[2]] ?? Error;
          const e = keep(new E(unstr(x[3])));
          e.stack = unstr(x[4]);
          return e;
        }
        case "blob": return keep(new Blob([bytes(x[3])], { type: x[2] }));
        case "file": return keep(new File([bytes(x[3])], x[4], { type: x[2], lastModified: x[5] }));
        case "cryptokey": return keep(keys.get(x));
        default: throw new Error("unknown tag");
      }
    };
    return dec;
  };

  const counts = { localStorage: 0, records: 0, caches: 0, files: 0 };
  for (const [k, v] of data.localStorage) { localStorage.setItem(unstr(k), unstr(v)); counts.localStorage++; }

  const keyPath = (p) => (p === null ? null : Array.isArray(p) ? p.map(unstr) : unstr(p));
  for (const entry of data.indexedDB) {
    const open = indexedDB.open(unstr(entry.name), entry.version);
    open.onupgradeneeded = () => {
      const db = open.result;
      for (const s of entry.stores) {
        const store = db.createObjectStore(unstr(s.name), { keyPath: keyPath(s.keyPath), autoIncrement: s.autoIncrement });
        for (const i of s.indexes) store.createIndex(unstr(i.name), keyPath(i.keyPath), { unique: i.unique, multiEntry: i.multiEntry });
      }
    };
    const db = await req(open);
    const names = entry.stores.map((s) => unstr(s.name));
    if (names.length) {
      const tx = db.transaction(names, "readwrite");
      const finished = done(tx);
      entry.stores.forEach((s, i) => {
        const store = tx.objectStore(names[i]);
        for (const [k, v] of s.records) {
          const value = decoder()(v);
          if (s.keyPath === null) store.put(value, decoder()(k)); else store.put(value);
          counts.records++;
        }
        // Moves the key generator to where it was: an explicit numeric key at or above
        // it raises it (IndexedDB specification), so a record is put at nextKey - 1 and
        // removed, unless a record already has that key.
        if (s.autoIncrement && typeof s.nextKey === "number" && s.nextKey > 1) {
          const at = s.nextKey - 1;
          store.count(at).onsuccess = (e) => {
            if (e.target.result) return;
            if (s.keyPath === null) store.put(0, at); else store.put({ [unstr(s.keyPath)]: at });
            store.delete(at);
          };
        }
      });
      await finished;
    }
    db.close();
  }

  for (const c of data.caches) {
    const cache = await caches.open(unstr(c.name));
    for (const e of c.entries) {
      const nullBody = [101, 103, 204, 205, 304].includes(e.status);
      await cache.put(
        new Request(e.url, { method: e.method, headers: e.requestHeaders }),
        new Response(nullBody ? null : bytes(e.body), { status: e.status, statusText: e.statusText, headers: e.headers }),
      );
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
