// Idle network check: the browser with its default settings makes no request the user
// did not cause. Run it after every CEF bump: Chromium renames features without notice
// and ignores unknown names, so a background service can come back silently.
//
//   node tools/privacy/idle-check.mjs [--idle-before 90] [--idle-after 60] [--keep]
//
// Runs tools/privacy/netaudit.mjs under strace on a fresh throwaway profile, with a local
// page in between, and fails on:
//  - any NetLog request that is not the page's own (by traffic annotation and host);
//  - any host name resolved other than the page's and the filter lists' hosts, which
//    the browser downloads itself, outside Chromium's network stack (on a fresh profile,
//    the default ad, tracker and phishing lists; every host in the catalog is allowed).
// The raw capture holds the machine's addresses and is deleted unless --keep is given.
// It sees only the browser's own process tree: the root-owned updater of a copy
// installed from the AppImage runs from a systemd timer (ADR 0058), and its requests
// are listed in docs/privacy.md instead.
import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, "../..");
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : fallback;
};

/** Requests a page causes, by traffic annotation (Chromium's network annotations). */
const PAGE_ANNOTATIONS = new Set(["navigation_url_loader", "blink_resource_loader", "favicon_loader", "preconnect"]);
/** Hosts of the filter lists in the catalog (`crates/app/src/security/shield/lists.rs`). */
const FILTER_LIST_HOSTS = new Set(
  [...readFileSync(join(repo, "crates/app/src/security/shield/lists.rs"), "utf8").matchAll(/"https:\/\/([^/"]+)\//g)].map((m) => m[1]),
);

const server = createServer((req, res) => {
  res.writeHead(200, { "content-type": "text/html" });
  res.end("<!doctype html><title>idle check</title><p>local page</p>");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const page = `http://127.0.0.1:${server.address().port}/`;

const out = join(mkdtempSync(join(tmpdir(), "browser-idle-check-")), "run");
// Asynchronously: this process serves the page while the audit runs.
const status = await new Promise((r) => spawn(process.execPath, [
  join(here, "netaudit.mjs"), "--out", out, "--strace",
  "--idle-before", opt("idle-before", "90"), "--page", page, "--idle-after", opt("idle-after", "60"),
], { stdio: ["ignore", "ignore", "inherit"] }).on("exit", r));
server.close();
if (status !== 0) {
  if (!args.includes("--keep")) rmSync(dirname(out), { recursive: true, force: true });
  console.error(`error: the audit failed (exit ${status})`);
  process.exit(1);
}
const run = JSON.parse(execFileSync(process.execPath, [join(here, "summarize.mjs"), out], { encoding: "utf8", maxBuffer: 64 << 20 }));
if (!args.includes("--keep")) rmSync(dirname(out), { recursive: true, force: true });

const problems = [];
for (const r of run.requests) {
  const host = r.hops[0].host;
  if (!PAGE_ANNOTATIONS.has(r.annotation) || host !== "127.0.0.1") {
    problems.push(`request at ${r.t} s: ${r.annotation} ${r.method ?? ""} ${r.hops.map((h) => `${h.scheme}://${h.host}${h.path}`).join(" -> ")}`);
  }
}
for (const h of run.resolvedHosts) {
  if (h.host !== "127.0.0.1") problems.push(`NetLog resolved ${h.host}`);
}
for (const n of run.os?.resolvedNames ?? []) {
  if (!FILTER_LIST_HOSTS.has(n.name) && n.name !== "127.0.0.1") problems.push(`resolved ${n.name} (outside or inside the NetLog)`);
}
if (!run.os) problems.push("no strace data: the check proves nothing about connections outside the NetLog");
if (!run.requests.some((r) => r.annotation === "navigation_url_loader")) problems.push("the page was never loaded: the capture proves nothing");

console.log(`${run.requests.length} requests, ${run.resolvedHosts.length} hosts in the NetLog, ${run.os?.resolvedNames.length ?? 0} names resolved (strace)`);
if (problems.length) {
  for (const p of problems) console.log(`FAIL  ${p}`);
  process.exit(1);
}
console.log("PASS  no request the user did not cause");
