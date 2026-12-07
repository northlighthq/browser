// Fetch-path header experiment: which request headers Chromium lets a request the
// browser makes itself (`navigation::fetch`) carry, against a local echo server only.
// Needs `fetch-runner.patch` applied plus the `__first_party` hook described in
// docs/spikes/metasearch.md.
//
//   node tools/spike-metasearch/headers.mjs <out-dir>

import { createServer } from "node:http";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { launch, newProfile, sleep, startDisplay } from "../spike-sitedata/lib.mjs";

const VARIANTS = {
  plain: {},
  site_none: { "Sec-Fetch-Site": "none" },
  first_party_other: { __first_party: "https://example.org/" },
  first_party_same: { __first_party: "http://127.0.0.1/" },
  gpc: { "Sec-GPC": "1" },
};

const out = resolve(process.argv[2]);
mkdirSync(join(out, "bodies"), { recursive: true });
const seen = {};
const server = createServer((req, res) => {
  seen[req.url] = Object.fromEntries(Object.entries(req.headers).filter(([k]) => k.startsWith("sec-") || k === "referer" || k === "cookie"));
  res.writeHead(200, { "content-type": "text/plain" });
  res.end("ok");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;
const jobs = Object.entries(VARIANTS).map(([name, headers], i) => ({ id: name, url: `${base}/${name}`, accept: "*/*", headers, at_ms: 3000 + i * 300 }));
writeFileSync(join(out, "jobs.jsonl"), jobs.map((j) => JSON.stringify(j)).join("\n") + "\n");
process.env.NL_SPIKE_FETCH_JOBS = join(out, "jobs.jsonl");
process.env.NL_SPIKE_FETCH_OUT = join(out, "bodies");
const { display } = await startDisplay();
const b = await launch({ binary: "target/debug/browser", profile: newProfile(), display });
for (let i = 0; i < 30 && readdirSync(join(out, "bodies")).filter((f) => f.endsWith(".json")).length < jobs.length; i++) await sleep(1000);
console.log(JSON.stringify(seen, null, 1));
b.child.kill("SIGTERM");
await sleep(2000);
server.close();
process.exit(0);
