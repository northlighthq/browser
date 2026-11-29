// Summarizes probe-*.json files: per treatment, per page mine0/mine1/frozen and others delta.
import { readFileSync, readdirSync } from "node:fs";
const dir = process.argv[2] ?? ".";
const files = readdirSync(dir).filter((f) => /^probe-.*\.json$/.test(f)).sort((a, b) => a.slice(-11).localeCompare(b.slice(-11)));
for (const f of files) {
  const r = JSON.parse(readFileSync(`${dir}/${f}`, "utf8"));
  const label = `${r.treatment}${r.extra?.length ? " " + r.extra.join(" ") : ""}`;
  const rows = r.pages.map((p) => `${new URL(p.url).hostname.replace("www.", "").slice(0, 10).padEnd(10)} ${String(p.mine0).padStart(6)} ${String(p.mine1).padStart(6)} ${String(p.mineFrozen).padStart(6)}  oth ${(p.others1 - p.others0).toFixed(1).padStart(7)} ${p.alive ?? ""} ${p.replies.map((x) => x.join(":")).join(",")}`);
  const sum = (k) => r.pages.reduce((s, p) => s + (p[k] ?? 0), 0).toFixed(0);
  console.log(`${f} [${label}] mine0 ${sum("mine0")} mine1 ${sum("mine1")} frozen ${sum("mineFrozen")} othersDelta ${r.pages.reduce((s, p) => s + p.others1 - p.others0, 0).toFixed(0)} final ${r.final?.total} ${r.error ?? ""}`);
  for (const row of rows) console.log("   " + row);
}
