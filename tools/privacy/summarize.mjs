// Turns the raw files of tools/privacy/netaudit.mjs into run.json, without anything
// that identifies the machine: no query strings (Google's download redirects carry the
// client's IP address in them), no IP addresses, no paths.
//
//   node tools/privacy/summarize.mjs <run directory> > run.json
//
// Every URL request in the NetLog carries the hash of its network traffic annotation,
// the unique id Chromium gives each kind of request it makes. The ids are read from
// Chromium's annotation list (tools/traffic_annotation/summary/annotations.xml) at the
// tag CEF was built from, downloaded once into target/privacy/, and hashed the way
// net/traffic_annotation/network_traffic_annotation.h does.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const dir = process.argv[2];
if (!dir) {
  console.error("usage: node tools/privacy/summarize.mjs <run directory>");
  process.exit(2);
}

/// COMPUTE_NETWORK_TRAFFIC_ANNOTATION_ID_HASH.
function annotationHash(id) {
  let h = id.charCodeAt(0);
  for (let i = 1; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) % 138003713;
  return h;
}

async function annotations(chromiumVersion) {
  const cache = join(repo, "target/privacy", `annotations-${chromiumVersion}.xml`);
  if (!existsSync(cache)) {
    const url = `https://raw.githubusercontent.com/chromium/chromium/${chromiumVersion}/tools/traffic_annotation/summary/annotations.xml`;
    const res = await fetch(url);
    if (!res.ok) throw new Error(`cannot download ${url}: HTTP ${res.status}`);
    mkdirSync(dirname(cache), { recursive: true });
    writeFileSync(cache, await res.text());
  }
  const map = new Map();
  for (const m of readFileSync(cache, "utf8").matchAll(/<item id="([^"]+)"[^>]*?file_path="([^"]+)"/g)) {
    map.set(annotationHash(m[1]), { id: m[1], file: m[2] });
  }
  return map;
}

let text = readFileSync(join(dir, "netlog.json"), "utf8").trimEnd();
// A NetLog cut short (the browser killed) lacks its closing brackets.
if (!text.endsWith("}")) text = text.replace(/,?\s*$/, "") + "]}";
const log = JSON.parse(text);
const c = log.constants;
const chromiumVersion = c.clientInfo.version;
const ids = await annotations(chromiumVersion);
const eventName = Object.fromEntries(Object.entries(c.logEventTypes).map(([k, v]) => [v, k]));
const driver = JSON.parse(readFileSync(join(dir, "driver.json"), "utf8"));
const launched = driver.events.find((e) => e.event === "launched");
const navigatedAt = driver.events.find((e) => e.event === "navigate")?.t ?? Infinity;
const offset = Number(c.timeTickOffset);
const seconds = (time) => Number(((Number(time) + offset - launched.epochMs) / 1000).toFixed(1));
const phase = (t) => (t < navigatedAt ? "idle-start" : t < navigatedAt + 30 ? "page" : "idle-after");
// Google's download caches are named after the network they serve
// (`rr8---sn-<node>.gvt1.com`), which locates the client's provider: the node is dropped.
const anonymous = (host) => host.replace(/^rr\d+---sn-[a-z0-9-]+\.(gvt1|googlevideo)\.com$/, "rr*---sn-*.$1.com");
const strip = (u) => {
  try {
    const x = new URL(u);
    return { scheme: x.protocol.slice(0, -1), host: anonymous(x.hostname), path: x.pathname };
  } catch {
    return { scheme: "?", host: "?", path: "?" };
  }
};

const requests = new Map();
const preconnects = [];
const resolved = new Map();
const statuses = new Map();
for (const e of log.events) {
  const name = eventName[e.type];
  const p = e.params ?? {};
  const t = seconds(e.time);
  if (name === "REQUEST_ALIVE" && p.traffic_annotation !== undefined) {
    const a = ids.get(p.traffic_annotation);
    requests.set(e.source.id, { t, annotation: a?.id ?? `unknown:${p.traffic_annotation}`, source: a?.file, hops: [] });
  }
  const r = requests.get(e.source.id);
  if (r && name === "URL_REQUEST_START_JOB" && p.url) {
    r.hops.push(strip(p.url));
    r.method = p.method;
  }
  if (r && Array.isArray(p.headers) && /^HTTP\/\S+ \d+/.test(p.headers[0] ?? "")) {
    statuses.set(e.source.id, Number(p.headers[0].split(" ")[1]));
  }
  if (name === "HTTP_STREAM_JOB_CONTROLLER" && p.is_preconnect && p.url) {
    preconnects.push({ t, phase: phase(t), annotation: "preconnect", hops: [strip(p.url)] });
  }
  if (name === "HOST_RESOLVER_MANAGER_REQUEST" && p.host) {
    const host = strip(String(p.host).includes("://") ? p.host : `https://${p.host}`).host;
    const h = resolved.get(host) ?? { host, first: t, count: 0 };
    h.count++;
    resolved.set(host, h);
  }
}
const rows = [...requests].filter(([, r]) => r.hops.length).map(([id, r]) => ({
  t: r.t,
  phase: phase(r.t),
  annotation: r.annotation,
  source: r.source,
  method: r.method,
  status: statuses.get(id) ?? null,
  hops: r.hops,
}));
rows.push(...preconnects);
rows.sort((a, b) => a.t - b.t);

// Socket samples: only whether each remote endpoint was seen, by process kind and
// protocol; the addresses themselves are left out.
const sockets = { samples: 0, remote: {} };
if (existsSync(join(dir, "ss.txt"))) {
  for (const line of readFileSync(join(dir, "ss.txt"), "utf8").split("\n")) {
    const f = line.trim().split(/\s+/);
    if (f.length < 8) continue;
    sockets.samples++;
    const peer = f[7].replace(/:(\d+|\*)$/, "").replace(/^\[|\]$/g, "").replace(/%.*$/, "");
    if (["*", "0.0.0.0", "::", "::1"].includes(peer) || peer.startsWith("127.")) continue;
    const key = `${f[1]} ${f[2]}`;
    sockets.remote[key] = (sockets.remote[key] ?? 0) + 1;
  }
}

// strace: host names resolved through systemd-resolved (varlink) and the remote ports
// connected to, outside and inside Chromium's network stack alike.
let os = null;
if (existsSync(join(dir, "strace.txt"))) {
  const names = new Map();
  const ports = {};
  const decode = (s) => s.replace(/"((?:\\x[0-9a-f]{2})+)"/g, (_, hex) => `"${Buffer.from(hex.replace(/\\x/g, ""), "hex").toString("latin1")}"`);
  for (const raw of readFileSync(join(dir, "strace.txt"), "utf8").split("\n")) {
    if (!raw.includes("connect(") && !raw.includes("send")) continue;
    const l = decode(raw);
    const nameMatch = /"name"\s*:\s*"([^"]+)"/.exec(l);
    if (nameMatch) names.set(anonymous(nameMatch[1]), (names.get(anonymous(nameMatch[1])) ?? 0) + 1);
    const port = /connect\(.*sa_family=AF_INET6?,.*htons\((\d+)\)/.exec(l)?.[1];
    if (port) ports[port] = (ports[port] ?? 0) + 1;
  }
  const netlogHosts = new Set(resolved.keys());
  os = {
    resolvedNames: [...names].map(([name, count]) => ({ name, count, inNetLog: netlogHosts.has(name) })),
    // Port 0: getaddrinfo's address sorting and Chromium's IPv6 reachability check
    // connect UDP sockets without sending anything.
    inetConnectsByPort: ports,
  };
}

console.log(JSON.stringify({
  tool: "tools/privacy/netaudit.mjs",
  chromiumVersion,
  captureMode: c.logCaptureMode,
  settings: { idleBefore: driver.idleBefore, page: driver.page, idleAfter: driver.idleAfter, strace: launched.strace, switches: launched.switches, prefs: launched.prefs },
  exit: driver.events.find((e) => e.event === "exited")?.result ?? null,
  requests: rows,
  resolvedHosts: [...resolved.values()].sort((a, b) => a.first - b.first),
  sockets,
  os,
}, null, 1));
