// Metasearch spike: sends a small, fixed set of ordinary queries to candidate search
// engines through the browser's own cookieless request context (`navigation::fetch`),
// as the product would, and saves every outcome and body for `analyze.py`.
//
// The browser must be built with `fetch-runner.patch` applied (it is never merged): the
// patch reads the job list from `NL_SPIKE_FETCH_JOBS` and runs each job at its time,
// on a throwaway profile only.
//
//   node tools/spike-metasearch/run.mjs --dry --pass 1 <out-dir>   # local fixture engines only
//   node tools/spike-metasearch/run.mjs --pass 1 <out-dir>         # the real engines, once
//   node tools/spike-metasearch/run.mjs --pass 2 --choose ddg-html=A,brave=A \
//       --prior <pass 1 out-dir>/ledger.json <out-dir>
//
// Politeness: at most 20 requests per engine (DuckDuckGo's two hosts counted
// together) over the whole spike, at least 9 s apart per engine, ordinary queries. The
// cap is checked here before anything starts. Google and Bing are never queried.

import { createServer } from "node:http";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { launch, newProfile, sleep, startDisplay } from "../spike-sitedata/lib.mjs";

export const QUERIES = [
  "rust programming language",
  "eiffel tower height",
  "python list comprehension",
  "cgroup v2 memory.reclaim",
  "firefox download",
  "photosynthesis",
  "openstreetmap",
  "debian release notes",
  "tortilla de patatas",
  "marie curie",
  "sqlite foreign keys",
  "tcp congestion control",
  "gnu emacs manual",
];

const HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const JSON_ACCEPT = "application/json";
const e = encodeURIComponent;

// Each engine: the group its cap is counted in, its search URL, and optionally its
// second page and news URLs. `pass1` limits how many queries the first pass sends.
export const ENGINES = {
  mojeek: { group: "mojeek", accept: HTML, web: (q) => `https://www.mojeek.com/search?q=${e(q)}`,
    page2: (q) => `https://www.mojeek.com/search?q=${e(q)}&s=11`, news: (q) => `https://www.mojeek.com/search?q=${e(q)}&fmt=news` },
  brave: { group: "brave", accept: HTML, web: (q) => `https://search.brave.com/search?q=${e(q)}&source=web`,
    page2: (q) => `https://search.brave.com/search?q=${e(q)}&offset=1`, news: (q) => `https://search.brave.com/news?q=${e(q)}` },
  "ddg-html": { group: "duckduckgo", accept: HTML, web: (q) => `https://html.duckduckgo.com/html/?q=${e(q)}`,
    page2: (q) => `https://html.duckduckgo.com/html/?q=${e(q)}&s=10&dc=11` },
  "ddg-lite": { group: "duckduckgo", accept: HTML, pass1: 2, pass2: 0, web: (q) => `https://lite.duckduckgo.com/lite/?q=${e(q)}` },
  wikipedia: { group: "wikipedia", accept: JSON_ACCEPT, web: (q) => `https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch=${e(q)}&srlimit=10&srprop=snippet&format=json&formatversion=2&utf8=1`,
    page2: (q) => `https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch=${e(q)}&srlimit=10&sroffset=10&srprop=snippet&format=json&formatversion=2&utf8=1` },
  marginalia: { group: "marginalia", accept: JSON_ACCEPT, web: (q) => `https://api.marginalia.nu/public/search/${e(q)}?count=10` },
  mwmbl: { group: "mwmbl", accept: JSON_ACCEPT, web: (q) => `https://api.mwmbl.org/api/v1/search/?s=${e(q)}` },
  startpage: { group: "startpage", accept: HTML, web: (q) => `https://www.startpage.com/sp/search?query=${e(q)}`,
    page2: (q) => `https://www.startpage.com/sp/search?query=${e(q)}&page=2` },
  "qwant-api": { group: "qwant", accept: JSON_ACCEPT, pass1: 2, web: (q) => `https://api.qwant.com/v3/search/web?q=${e(q)}&count=10&locale=en_US&offset=0&device=desktop&safesearch=1` },
  "qwant-lite": { group: "qwant", accept: HTML, pass1: 2, web: (q) => `https://lite.qwant.com/?q=${e(q)}` },
  yandex: { group: "yandex", accept: HTML, pass1: 2, web: (q) => `https://yandex.com/search/?text=${e(q)}` },
  ecosia: { group: "ecosia", accept: HTML, pass1: 2, web: (q) => `https://www.ecosia.org/search?q=${e(q)}` },
  // Added after pass 1 showed how few general engines answer: probed in pass 2 like
  // the others were in pass 1.
  wiby: { group: "wiby", accept: JSON_ACCEPT, late: true, pass1: 4, web: (q) => `https://wiby.me/json/?q=${e(q)}` },
  alexandria: { group: "alexandria", accept: JSON_ACCEPT, late: true, pass1: 4, web: (q) => `https://api.alexandria.org/?q=${e(q)}` },
};

// Header set A is what `fetch` sends by itself. Set B adds the headers a typed
// navigation in a tab sends that Chromium lets a browser-made request set (recorded
// from the echo server: it replaces `Sec-Fetch-Site`, `Sec-Fetch-Dest` and drops
// `Sec-Fetch-User`, so those are left alone), so engines that block A can be told apart
// from engines that block the browser.
export const HEADER_SETS = {
  A: {},
  B: {
    "sec-ch-ua": '"Not.A/Brand";v="24", "Chromium";v="158"',
    "sec-ch-ua-mobile": "?0",
    "sec-ch-ua-platform": '"Linux"',
    "Sec-GPC": "1",
    "Upgrade-Insecure-Requests": "1",
  },
};

const CAP = 20;
const FORBIDDEN_HOSTS = /(^|\.)(google|bing)\.[a-z.]+$/;
const PASS1_QUERIES = 6;

// Pass 1: queries 0-5 (or `pass1` of them), alternating header sets A and B. Pass 2:
// queries 6-12, two second pages and one news query, with the set chosen per engine
// (`choice`; an engine without a choice is not queried in pass 2).
function plan(pass, choice, prior, dry, fixture) {
  const jobs = [];
  const perGroup = { ...prior };
  const names = Object.keys(ENGINES);
  names.forEach((name, n) => {
    const engine = ENGINES[name];
    const list = [];
    if (pass === 1 ? !engine.late : engine.late) {
      for (let qi = 0; qi < (engine.pass1 ?? PASS1_QUERIES); qi++) {
        list.push({ kind: "web", qi, set: qi % 2 === 0 ? "A" : "B", url: engine.web(QUERIES[qi]) });
      }
    } else if (choice[name]) {
      const set = choice[name];
      for (let qi = PASS1_QUERIES; qi < PASS1_QUERIES + (engine.pass2 ?? QUERIES.length - PASS1_QUERIES); qi++) {
        list.push({ kind: "web", qi, set, url: engine.web(QUERIES[qi]) });
      }
      if (engine.page2) for (const qi of [0, 1]) list.push({ kind: "page2", qi, set, url: engine.page2(QUERIES[qi]) });
      if (engine.news) list.push({ kind: "news", qi: 4, set, url: engine.news(QUERIES[4]) });
    }
    const groupIndex = names.filter((m) => ENGINES[m].group === engine.group).indexOf(name);
    list.forEach((job, i) => {
      const host = new URL(job.url).hostname;
      if (FORBIDDEN_HOSTS.test(host)) throw new Error(`refusing to query ${host}`);
      perGroup[engine.group] = (perGroup[engine.group] ?? 0) + 1;
      const spacing = dry ? 300 : 9000;
      const at = 6000 + n * 700 + (2 * i + groupIndex) * spacing + Math.floor(Math.random() * (dry ? 50 : 2500));
      const url = dry ? `${fixture}/fake/${name}?${new URL(job.url).search.slice(1)}` : job.url;
      jobs.push({ id: `p${pass}-${name}-${job.kind}-q${String(job.qi).padStart(2, "0")}-${job.set}`, engine: name, kind: job.kind, qi: job.qi, set: job.set, url, accept: engine.accept, headers: HEADER_SETS[job.set], at_ms: at });
    });
  });
  for (const [group, count] of Object.entries(perGroup)) {
    if (count > CAP) throw new Error(`${group} would get ${count} requests in all, over the cap of ${CAP}`);
  }
  return { jobs, perGroup };
}

async function main() {
  // run.mjs [--dry] --pass 1|2 [--choose engine=A,engine=B] [--prior <ledger.json>...] <out>
  const args = process.argv.slice(2);
  const flag = (name) => { const i = args.indexOf(name); return i < 0 ? null : args.splice(i, 2)[1]; };
  const dry = args.includes("--dry") && !!args.splice(args.indexOf("--dry"), 1);
  const pass = Number(flag("--pass") ?? 1);
  const choice = Object.fromEntries((flag("--choose") ?? "").split(",").filter(Boolean).map((p) => p.split("=")));
  const prior = {};
  for (let p; (p = flag("--prior")); ) {
    for (const [g, c] of Object.entries(JSON.parse(readFileSync(p, "utf8")).perGroupThisPass)) prior[g] = (prior[g] ?? 0) + c;
  }
  const out = resolve(args[0] ?? "");
  if (!out || existsSync(out)) throw new Error(`give a new output directory (exists: ${out})`);
  mkdirSync(join(out, "bodies"), { recursive: true });

  // Records the headers of the requests it gets: one from the fetch path, one navigation.
  const seen = {};
  const server = createServer((req, res) => {
    const path = req.url.split("?")[0];
    if (path.startsWith("/fake/")) {
      res.writeHead(200, { "content-type": "text/html" });
      res.end(`<!doctype html><title>fixture</title><p>${path}</p>`);
      return;
    }
    seen[path] = { method: req.method, headers: req.rawHeaders };
    res.writeHead(200, { "content-type": "text/html" });
    res.end("<!doctype html><title>echo</title><p>echo</p>");
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const fixture = `http://127.0.0.1:${server.address().port}`;

  const { jobs, perGroup } = plan(pass, choice, prior, dry, fixture);
  const perGroupThisPass = Object.fromEntries(Object.entries(perGroup).map(([g, c]) => [g, c - (prior[g] ?? 0)]));
  jobs.unshift({ id: "echo-fetch-A", engine: "echo", kind: "echo", url: `${fixture}/echo-fetch-A`, accept: HTML, headers: HEADER_SETS.A, at_ms: 3000 });
  jobs.unshift({ id: "echo-fetch-B", engine: "echo", kind: "echo", url: `${fixture}/echo-fetch-B`, accept: HTML, headers: HEADER_SETS.B, at_ms: 3500 });
  writeFileSync(join(out, "ledger.json"), JSON.stringify({ dry, pass, choice, perGroupCumulative: perGroup, perGroupThisPass, jobs }, null, 1));
  const jobFile = join(out, "jobs.jsonl");
  writeFileSync(jobFile, jobs.map((j) => JSON.stringify({ id: j.id, url: j.url, accept: j.accept, headers: j.headers, at_ms: j.at_ms })).join("\n") + "\n");
  console.log(`${jobs.length} requests planned; this pass ${JSON.stringify(perGroupThisPass)}; in all ${JSON.stringify(perGroup)}`);

  process.env.NL_SPIKE_FETCH_JOBS = jobFile;
  process.env.NL_SPIKE_FETCH_OUT = join(out, "bodies");
  const { display } = await startDisplay();
  const profile = newProfile();
  const b = await launch({ binary: "target/debug/browser", profile, display, url: `${fixture}/echo-navigation` });
  const last = Math.max(...jobs.map((j) => j.at_ms));
  const deadline = Date.now() + last + 40000;
  while (Date.now() < deadline) {
    const done = readdirSync(join(out, "bodies")).filter((f) => f.endsWith(".json")).length;
    if (done === jobs.length) break;
    await sleep(1000);
  }
  writeFileSync(join(out, "headers.json"), JSON.stringify(seen, null, 1));
  const done = readdirSync(join(out, "bodies")).filter((f) => f.endsWith(".json")).length;
  console.log(`${done} of ${jobs.length} outcomes written to ${out}`);
  b.child.kill("SIGTERM");
  await Promise.race([b.exited, sleep(5000)]);
  server.close();
  process.exit(0);
}

if (process.argv[1] && resolve(process.argv[1]) === new URL(import.meta.url).pathname) {
  main().catch((err) => {
    console.error(`error: ${err.message}`);
    process.exit(1);
  });
}
