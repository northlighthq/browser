// Averages groups of profile.mjs runs and prints comparison tables.
// node compare.mjs name=file1,file2 name2=file3 ... [--renderers] [--alloc]
import { readFileSync } from "node:fs";
const args = process.argv.slice(2);
const flags = new Set(args.filter((a) => a.startsWith("--")));
const groups = args.filter((a) => !a.startsWith("--")).map((a) => { const [n, f] = a.split("="); return { name: n, files: f.split(",") }; });
const MB = (b) => (b / 1048576).toFixed(1);
const pad = (s, n) => String(s).padEnd(n);
const lp = (s, n) => String(s).padStart(n);
const mean = (xs) => xs.reduce((a, b) => a + b, 0) / Math.max(xs.length, 1);

// Matches a renderer to a page target by its V8 main-heap committed size.
export function pageLabel(p, r) {
  const v = r.dumps?.[p.pid]?.allocators?.["v8/main/heap"]?.size;
  if (!v || !r.pageHeaps) return null;
  let best = null, bestErr = 0.05;
  for (const h of r.pageHeaps) { if (!h.total) continue; const err = Math.abs(h.total - v) / v; if (err <= bestErr) { best = h; bestErr = err; } }
  return best ? best.url : null;
}

function kindOf(p, r) {
  const dn = r.dumps?.[p.pid]?.name;
  if (dn?.startsWith("Service: ")) return "utility:" + dn.slice(9).replace(/\.mojom\..*/, "");
  if (dn === "GPU Process" || p.kind === "gpu-process") return "gpu";
  if (p.kind !== "renderer") return p.kind;
  const l = pageLabel(p, r) ?? r.labels?.[p.pid] ?? "";
  if (r.pageHeaps && !l) return (r.dumps?.[p.pid]?.allocators?.["v8/main/heap"]?.size ?? 0) > 0 ? "renderer:subframe/worker" : "renderer:no-v8";
  if (/Browser UI|^data:text\/html/.test(l)) return "renderer:ui";
  if (/chrome-extension|Gemini|Service Worker/i.test(l)) return "renderer:extension";
  if (!l) return "renderer:unlabelled";
  return "renderer:tab";
}

function summarise(r) {
  const out = { kinds: {}, total: { n: 0, pss: 0, gov: 0, swapPss: 0, pf: 0, file: 0 } };
  for (const p of r.processes) {
    const k = kindOf(p, r);
    const o = (out.kinds[k] ??= { n: 0, pss: 0, gov: 0, swapPss: 0, pf: 0, file: 0, heapGlibc: 0, pa: 0, v8anon: 0, relroAnon: 0, shmem: 0, unnamed: 0, stack: 0, alloc: {} });
    const gov = p.pssAnon + p.pssShmem;
    const pf = r.dumps?.[p.pid]?.totals?.private_footprint_bytes ?? 0;
    o.n++; o.pss += p.pss; o.gov += gov; o.swapPss += p.swapPss; o.pf += pf; o.file += p.pssFile;
    const c = p.cats;
    const g = (n) => c[n]?.pss ?? 0;
    o.heapGlibc += g("anon:[heap] (brk malloc)");
    o.unnamed += g("anon:unnamed");
    o.pa += g("anon:partition_alloc");
    o.v8anon += Object.entries(c).filter(([n]) => /^anon:v8|cppgc|oilpan/.test(n)).reduce((s, [, v]) => s + v.pss, 0);
    o.stack += g("anon:stack");
    o.shmem += p.pssShmem;
    o.relroAnon += c["file:engine binary (data)"]?.anon ?? 0;
    for (const [n, a] of Object.entries(r.dumps?.[p.pid]?.allocators ?? {})) {
      if (n === "global" || n.startsWith("global/")) continue;
      const depth = n.split("/").length;
      if (depth <= 2 || /^v8\/main\/heap\/[^/]+$/.test(n) || /^malloc\/partitions\/[^/]+$/.test(n) || /^partition_alloc\/partitions\/[^/]+$/.test(n) || /^net\/[^/]+$/.test(n)) {
        const key = n.replace(/[0-9A-F]{16,}/g, "G").replace(/0x[0-9a-f]+/g, "X").replace(/_X[0-9A-F]+/g, "_X");
        if (key.startsWith("shared_memory/")) continue;
        o.alloc[key] = (o.alloc[key] ?? 0) + (a.size ?? 0);
      }
    }
    for (const key of Object.keys(out.total)) out.total[key] += key === "n" ? 1 : key === "gov" ? gov : key === "pf" ? pf : p[key === "pss" ? "pss" : key === "swapPss" ? "swapPss" : "pssFile"];
  }
  return out;
}

const summaries = groups.map((g) => ({ name: g.name, runs: g.files.map((f) => JSON.parse(readFileSync(f, "utf8"))).filter((r) => !r.error).map(summarise) }));
for (const s of summaries) if (!s.runs.length) console.log(`group ${s.name}: no valid runs`);

// Totals
console.log(`\nTotals (mean of runs; MB). gov = Pss_Anon + Pss_Shmem; privFP = memory-infra private footprint`);
console.log(`${pad("group", 26)}${lp("runs", 5)}${lp("procs", 6)}${lp("PSS", 8)}${lp("gov", 8)}${lp("SwapPss", 8)}${lp("file", 8)}${lp("privFP", 8)}`);
for (const s of summaries) {
  const m = (f) => mean(s.runs.map((r) => r.total[f]));
  const spread = s.runs.length > 1 ? ` (${s.runs.map((r) => MB(r.total.gov)).join("/")})` : "";
  console.log(`${pad(s.name, 26)}${lp(s.runs.length, 5)}${lp(m("n").toFixed(1), 6)}${lp(MB(m("pss")), 8)}${lp(MB(m("gov")), 8)}${lp(MB(m("swapPss")), 8)}${lp(MB(m("file")), 8)}${lp(MB(m("pf")), 8)}${spread}`);
}

// Per kind
const kinds = [...new Set(summaries.flatMap((s) => s.runs.flatMap((r) => Object.keys(r.kinds))))].sort();
console.log(`\nPer process kind: gov MB (count) per group`);
console.log(pad("kind", 30) + summaries.map((s) => lp(s.name.slice(0, 15), 16)).join(""));
for (const k of kinds) {
  console.log(pad(k, 30) + summaries.map((s) => {
    const xs = s.runs.map((r) => r.kinds[k]); const g = mean(xs.map((x) => x?.gov ?? 0)); const n = mean(xs.map((x) => x?.n ?? 0));
    return lp(n ? `${MB(g)} (${n.toFixed(1)})` : "-", 16);
  }).join(""));
}

// Allocator view per kind
console.log(`\nPer kind, smaps view (PSS MB): glibc [heap] | unnamed anon | partition_alloc | v8/cppgc regions | stacks | shmem | relro-anon(unscaled)`);
for (const k of kinds) {
  for (const s of summaries) {
    const xs = s.runs.map((r) => r.kinds[k]).filter(Boolean); if (!xs.length) continue;
    const m = (f) => MB(mean(xs.map((x) => x[f])));
    console.log(`${pad(k, 30)}${pad(s.name, 26)} heap ${lp(m("heapGlibc"), 6)}  unnamed ${lp(m("unnamed"), 6)}  PA ${lp(m("pa"), 6)}  v8 ${lp(m("v8anon"), 6)}  stack ${lp(m("stack"), 5)}  shmem ${lp(m("shmem"), 5)}  relro ${lp(m("relroAnon"), 6)}`);
  }
}

if (flags.has("--alloc")) {
  console.log(`\nmemory-infra allocator sizes per kind (MB, mean; >0.3 MB). Overlaps exist between roots (see notes).`);
  for (const k of kinds) {
    for (const s of summaries) {
      const xs = s.runs.map((r) => r.kinds[k]).filter(Boolean); if (!xs.length) continue;
      const keys = [...new Set(xs.flatMap((x) => Object.keys(x.alloc)))];
      const rows = keys.map((key) => [key, mean(xs.map((x) => x.alloc[key] ?? 0))]).filter(([, v]) => v > 0.3 * 1048576).sort((a, b) => a[0].localeCompare(b[0]));
      console.log(`  [${k} | ${s.name}] ` + rows.map(([n, v]) => `${n}=${MB(v)}`).join("  "));
    }
  }
}

if (flags.has("--renderers")) {
  for (const g of groups) for (const f of g.files) {
    const r = JSON.parse(readFileSync(f, "utf8")); if (r.error) continue;
    console.log(`\n[${g.name}] ${f.split("/").pop()} renderers:`);
    for (const p of r.processes.filter((p) => p.kind === "renderer")) {
      const d = r.dumps?.[p.pid]?.allocators ?? {};
      const sz = (n) => MB(d[n]?.size ?? 0);
      console.log(`  ${lp(MB(p.pssAnon + p.pssShmem), 7)} gov  v8 ${lp(sz("v8"), 6)} blink_gc ${lp(sz("blink_gc"), 6)} PA ${lp(sz("partition_alloc"), 6)} malloc ${lp(sz("malloc"), 6)} cc ${lp(sz("cc"), 5)} skia ${lp(sz("skia"), 5)} disc ${lp(sz("discardable"), 5)} pkstr ${lp(sz("parkable_strings"), 5)} | ${(pageLabel(p, r) ?? r.labels?.[p.pid] ?? "").slice(0, 50)}`);
    }
  }
}
