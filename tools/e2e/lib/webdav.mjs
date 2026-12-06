// A WebDAV server for the sync checks (checks/sync.mjs), in memory, on a loopback
// address: the methods the browser's client uses (MKCOL, PROPFIND with depth 1, GET,
// PUT, DELETE) behind Basic authentication, as Nextcloud and ownCloud answer them.
// Every request is logged, and every answer sets a cookie, so a check can tell that
// the browser never sends one back.

import { createServer } from "node:http";

/** Paths are kept decoded, without a trailing slash; "" is the root collection. */
const clean = (url) => decodeURIComponent(new URL(url, "http://dav").pathname).replace(/\/+$/, "");
const parent = (path) => path.slice(0, path.lastIndexOf("/"));
const escape = (text) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const href = (path, collection) => `${path.split("/").map(encodeURIComponent).join("/")}${collection ? "/" : ""}`;

/**
 * Starts a WebDAV server on 127.0.0.1 that accepts `user` with `password` and holds the
 * collection `/dav` (Nextcloud's `remote.php/dav/files/<user>` in short). Returns its
 * address, the requests it took (`{ method, path, cookie, authorized }`), its files
 * (path to bytes), `seed(path, text)`, which puts a file of the user's there with the
 * collections above it, and `stop`.
 */
export async function startWebDav(user, password) {
  const expected = `Basic ${Buffer.from(`${user}:${password}`).toString("base64")}`;
  const collections = new Set(["", "/dav"]);
  const files = new Map();
  const log = [];

  const server = createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const path = clean(req.url);
      const authorized = req.headers.authorization === expected;
      log.push({ method: req.method, path, cookie: req.headers.cookie ?? null, authorized });
      res.setHeader("set-cookie", "oc_sessionPassphrase=e2e; Path=/; HttpOnly");
      if (!authorized) {
        res.writeHead(401, { "www-authenticate": 'Basic realm="e2e"' }).end();
        return;
      }
      const body = Buffer.concat(chunks);
      switch (req.method) {
        case "MKCOL":
          if (collections.has(path) || files.has(path)) res.writeHead(405).end();
          else if (!collections.has(parent(path))) res.writeHead(409).end();
          else { collections.add(path); res.writeHead(201).end(); }
          return;
        case "PUT":
          if (!collections.has(parent(path)) || collections.has(path)) { res.writeHead(409).end(); return; }
          res.writeHead(files.has(path) ? 204 : 201).end();
          files.set(path, body);
          return;
        case "GET":
          if (!files.has(path)) { res.writeHead(404).end(); return; }
          res.writeHead(200, { "content-type": "application/octet-stream" }).end(files.get(path));
          return;
        case "DELETE":
          if (files.delete(path)) { res.writeHead(204).end(); return; }
          if (collections.has(path)) {
            for (const f of [...files.keys()]) if (f.startsWith(`${path}/`)) files.delete(f);
            for (const c of [...collections]) if (c === path || c.startsWith(`${path}/`)) collections.delete(c);
            res.writeHead(204).end();
            return;
          }
          res.writeHead(404).end();
          return;
        case "PROPFIND": {
          if (req.headers.depth !== "1") { res.writeHead(403).end(); return; }
          if (!collections.has(path)) { res.writeHead(404).end(); return; }
          const entry = (p, collection, size) => `<d:response><d:href>${escape(href(p, collection))}</d:href><d:propstat><d:prop>`
            + (collection ? "<d:resourcetype><d:collection/></d:resourcetype>" : `<d:resourcetype/><d:getcontentlength>${size}</d:getcontentlength>`)
            + "</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>";
          const children = [
            ...[...collections].filter((c) => c && parent(c) === path).map((c) => entry(c, true)),
            ...[...files].filter(([f]) => parent(f) === path).map(([f, b]) => entry(f, false, b.length)),
          ];
          res.writeHead(207, { "content-type": "application/xml; charset=utf-8" })
            .end(`<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:">${entry(path, true)}${children.join("")}</d:multistatus>`);
          return;
        }
        default:
          res.writeHead(405).end();
      }
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  server.unref();
  return {
    url: `http://127.0.0.1:${server.address().port}/dav/`,
    log,
    files,
    seed: (path, text) => {
      for (let at = parent(path); at && !collections.has(at); at = parent(at)) collections.add(at);
      files.set(path, Buffer.from(text));
    },
    stop: () => new Promise((r) => server.close(r)),
  };
}
