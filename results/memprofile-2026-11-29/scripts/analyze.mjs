// Summarises one or more profile.mjs outputs.
// node analyze.mjs file.json [--cats] [--alloc] [--procs]
import { readFileSync } from "node:fs";
const files = process.argv.slice(2).filter((a) => !a.startsWith("--"));
const flags = new Set(process.argv.slice(2).filter((a) => a.startsWith("--")));
const MB = (b) => (b / 1048576).toFixed(1);
const pad = (s, n) => String(s).padEnd(n);
const lpad = (s, n) => String(s).padStart(n);

const ROOTS = ["malloc", "partition_alloc", "v8", "blink_gc", "blink_objects", "skia", "gpu", "cc", "discardable", "shared_memory",
  "font_caches", "web_cache", "parkable_images", "parkable_strings", "sqlite", "leveldatabase", "site_storage", "mojo", "net", "media", "canvas", "tracing", "extensions", "frame_evictor", "accessibility", "omnibox", "java_heap", "gpumemorybuffer", "dom_storage", "history", "sync", "ui", "viz", "global"];

for (const f of files) {
  const r = JSON.parse(readFileSync(f, "utf8"));
  console.log(`\n=== ${f}: ${r.kind} ${r.version} urls=${r.urls.length} extra=${r.extra.join(" ")} ${r.error ? "ERROR " + r.error.split("\n")[0] : ""}`);
  console.log(`targets: ${JSON.stringify(r.targets.reduce((a, t) => ((a[t.type] = (a[t.type] ?? 0) + 1), a), {}))}`);
  const byKind = {};
  const procKind = new Map(r.processes.map((p) => [p.pid, p.kind]));
  for (const p of r.processes) {
    const k = (byKind[p.kind] ??= { n: 0, pss: 0, anon: 0, shmem: 0, file: 0, swapPss: 0, pte: 0, threads: 0, pf: 0, cats: {}, alloc: {}, sub: {} });
    k.n++; k.pss += p.pss; k.anon += p.pssAnon; k.shmem += p.pssShmem; k.file += p.pssFile; k.swapPss += p.swapPss; k.pte += p.vmPTE; k.threads += p.threads;
    for (const [c, v] of Object.entries(p.cats)) { if (c === "__vmas") continue; const t = (k.cats[c] ??= { pss: 0, anon: 0, swapPss: 0 }); t.pss += v.pss; t.anon += v.anon; t.swapPss += v.swapPss; }
    const d = r.dumps?.[p.pid];
    if (d) {
      k.pf += d.totals?.private_footprint_bytes ?? 0;
      for (const [n, a] of Object.entries(d.allocators)) {
        if (!n.includes("/")) { k.alloc[n] = (k.alloc[n] ?? 0) + (a.size ?? 0); }
        else {
          const depth = n.split("/").length;
          if (depth <= 3 || /^v8\/main\/heap\/[^/]+$/.test(n) || /^v8\/[^/]+\/heap\/[^/]+$/.test(n)) {
            const key = n.replace(/0x[0-9a-f]+/g, "X").replace(/\/\d+(?=\/|$)/g, "/N").replace(/[0-9a-f]{16,}/g, "G");
            const s = (k.sub[key] ??= { size: 0, alloc: 0 }); s.size += a.size ?? 0; s.alloc += a.allocated_objects_size ?? 0;
          }
        }
      }
    }
  }
  const tot = { n: 0, pss: 0, anon: 0, shmem: 0, file: 0, swapPss: 0, pf: 0 };
  console.log(`${pad("kind", 34)}${lpad("n", 3)}${lpad("PSS", 9)}${lpad("PssAnon", 9)}${lpad("Shmem", 8)}${lpad("File", 8)}${lpad("SwapPss", 9)}${lpad("gov", 8)}${lpad("privFP", 8)}${lpad("PTE", 6)}${lpad("thr", 5)}`);
  for (const [kind, k] of Object.entries(byKind).sort((a, b) => b[1].pss - a[1].pss)) {
    console.log(`${pad(kind, 34)}${lpad(k.n, 3)}${lpad(MB(k.pss), 9)}${lpad(MB(k.anon), 9)}${lpad(MB(k.shmem), 8)}${lpad(MB(k.file), 8)}${lpad(MB(k.swapPss), 9)}${lpad(MB(k.anon + k.shmem), 8)}${lpad(MB(k.pf), 8)}${lpad(MB(k.pte), 6)}${lpad(k.threads, 5)}`);
    for (const key of Object.keys(tot)) tot[key] += k[key];
  }
  console.log(`${pad("TOTAL", 34)}${lpad(tot.n, 3)}${lpad(MB(tot.pss), 9)}${lpad(MB(tot.anon), 9)}${lpad(MB(tot.shmem), 8)}${lpad(MB(tot.file), 8)}${lpad(MB(tot.swapPss), 9)}${lpad(MB(tot.anon + tot.shmem), 8)}${lpad(MB(tot.pf), 8)}`);
  const extraDumps = Object.entries(r.dumps ?? {}).filter(([pid]) => !procKind.has(Number(pid)));
  if (extraDumps.length) console.log(`dumps without a measured process (spawned for the dump): ${extraDumps.map(([p, d]) => d.name).join(", ")}`);

  if (flags.has("--cats")) {
    for (const [kind, k] of Object.entries(byKind).sort((a, b) => b[1].pss - a[1].pss)) {
      console.log(`\n  [${kind} x${k.n}] smaps categories (PSS / Anonymous / SwapPss MB), >=0.3 MB`);
      for (const [c, v] of Object.entries(k.cats).sort((a, b) => b[1].pss - a[1].pss)) if (v.pss + v.swapPss >= 0.3 * 1048576)
        console.log(`    ${pad(c, 52)}${lpad(MB(v.pss), 8)}${lpad(MB(v.anon), 8)}${lpad(MB(v.swapPss), 8)}`);
    }
  }
  if (flags.has("--alloc")) {
    for (const [kind, k] of Object.entries(byKind).sort((a, b) => b[1].pss - a[1].pss)) {
      if (!Object.keys(k.alloc).length) continue;
      console.log(`\n  [${kind} x${k.n}] memory-infra allocator roots (size MB): ` +
        Object.entries(k.alloc).filter(([, v]) => v > 0.05 * 1048576).sort((a, b) => b[1] - a[1]).map(([n, v]) => `${n}=${MB(v)}`).join("  "));
      if (flags.has("--sub")) for (const [n, v] of Object.entries(k.sub).filter(([, v]) => v.size > 0.5 * 1048576).sort((a, b) => b[1].size - a[1].size))
        console.log(`      ${pad(n, 60)}${lpad(MB(v.size), 8)}${v.alloc ? "  objects " + MB(v.alloc) : ""}`);
    }
  }
}
