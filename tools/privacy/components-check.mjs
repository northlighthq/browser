// Manual check of what Chromium's component updater sends (security::components,
// ADR 0078), over the real network: runs tools/privacy/netaudit.mjs once with no
// component chosen and once with every component chosen, and reads each NetLog for
// requests to Google's update and download hosts.
//
// Expected:
// - nothing chosen: no request to those hosts, on any libcef;
// - every component chosen, stock libcef: none either (the updater stays off);
// - every component chosen, patched libcef: update checks and downloads over HTTPS
//   only, never plain HTTP.
// Needs network access, Xvfb and target/debug/browser; takes about four minutes.
// Not part of any test run: it depends on Google's servers.
//
//   node tools/privacy/components-check.mjs --out target/privacy/<name>
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const i = process.argv.indexOf("--out");
const out = i >= 0 ? resolve(process.argv[i + 1]) : null;
if (!out) {
  console.error("error: --out <directory> is required");
  process.exit(2);
}
mkdirSync(out, { recursive: true });

// Hosts of Chromium's component updater: update checks, and the CRX downloads the
// update server names (edgedl.me.gvt1.com, redirector.gvt1.com, dl.google.com).
const HOSTS = /^(update\.googleapis\.com|[a-z0-9.-]*gvt1\.com|dl\.google\.com|clients2\.google\.com)$/;
const EVERY = { crl_set: true, pki_metadata: true, hyphenation: true, widevine: true };

/** The URLs of `netlog` (Chromium's NetLog JSON) whose host is the updater's. */
function updaterUrls(netlog) {
  const urls = new Set();
  for (const event of netlog.events ?? []) {
    const url = event.params?.url;
    if (typeof url !== "string") continue;
    let parsed;
    try {
      parsed = new URL(url);
    } catch {
      continue;
    }
    if (HOSTS.test(parsed.hostname)) urls.add(`${parsed.protocol}//${parsed.host}${parsed.pathname}`);
  }
  return [...urls];
}

const results = {};
for (const [name, components] of [["none", {}], ["every", EVERY]]) {
  const dir = join(out, name);
  const settings = join(out, `${name}-settings.json`);
  writeFileSync(settings, JSON.stringify({ onboarded: true, privacy: { components } }));
  execFileSync(process.execPath, [join(here, "netaudit.mjs"), "--out", dir, "--settings", settings,
    "--idle-before", "150", "--page", "about:blank", "--idle-after", "5"], { stdio: "inherit" });
  // Chromium writes the NetLog's closing bracket only on a clean exit.
  let text = readFileSync(join(dir, "netlog.json"), "utf8").trimEnd();
  if (!text.endsWith("}")) text = text.replace(/,?\s*$/, "]}");
  const urls = updaterUrls(JSON.parse(text));
  const stderr = readFileSync(join(dir, "stderr.txt"), "utf8");
  const stock = stderr.includes("this libcef cannot limit Chromium's components");
  const plain = urls.filter((u) => u.startsWith("http:"));
  const ok = name === "none" || stock ? urls.length === 0 : plain.length === 0;
  results[name] = { stock, urls, ok };
  console.log(`${ok ? "ok  " : "FAIL"} ${name} chosen, ${stock ? "stock" : "patched"} libcef: ${urls.length} updater URL(s)${plain.length ? `, ${plain.length} over plain HTTP` : ""}`);
  for (const u of urls) console.log(`       ${u}`);
}
writeFileSync(join(out, "result.json"), JSON.stringify(results, null, 1));
process.exit(Object.values(results).every((r) => r.ok) ? 0 : 1);
