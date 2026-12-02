// Prints the tables of a probe.mjs output: per renderer role and thread kind, CPU time and
// faults in window A (resident) and B (compressed); per mapping kind, referenced bytes in
// A and swap read back in B; trace events in frozen renderers.
//
// Usage: node report.mjs <probe.json> [--all-threads]

import { readFileSync } from "node:fs";

const r = JSON.parse(readFileSync(process.argv[2], "utf8"));
const all = process.argv.includes("--all-threads");
const mib = (b) => (b / 1048576).toFixed(1);
if (r.error) console.log("ERROR", r.error);
console.log("tabs:", r.tabs?.map((t) => `${t.page}${t.active ? " (active)" : t.sleeping ? " (frozen)" : ""}`).join(", "));
console.log("\nprocesses:");
for (const p of r.processes ?? []) if (p.type === "renderer") console.log(` ${p.pid} ${p.role} ${p.cgroup} ${(p.pages ?? []).join(" | ")}`);

function threadTable(win, name) {
  if (!win) return;
  console.log(`\n${name}: per process role and thread kind (CPU ms, minor faults, major faults)`);
  for (const p of win) {
    const kinds = Object.entries(p.threads.kinds).filter(([, k]) => all || k.cpuMs > 0 || k.majflt > 0 || k.minflt > 50)
      .sort((a, b) => b[1].majflt - a[1].majflt || b[1].cpuMs - a[1].cpuMs);
    const tot = Object.values(p.threads.kinds).reduce((s, k) => ({ cpuMs: s.cpuMs + k.cpuMs, minflt: s.minflt + k.minflt, majflt: s.majflt + k.majflt }), { cpuMs: 0, minflt: 0, majflt: 0 });
    const cg = p.cgroup ? ` cgroup refault_anon ${p.cgroup.workingset_refault_anon} pswpin ${p.cgroup.pswpin} pgmajfault ${p.cgroup.pgmajfault}` : "";
    console.log(` ${p.pid} ${p.role}: total ${tot.cpuMs} ms, ${tot.minflt} min, ${tot.majflt} maj${cg}${p.threads.exited ? `, ${p.threads.exited} threads exited` : ""}`);
    for (const [k, v] of kinds) console.log(`    ${k.padEnd(18)} x${v.threads}  ${String(v.cpuMs).padStart(6)} ms ${String(v.minflt).padStart(7)} min ${String(v.majflt).padStart(7)} maj`);
  }
}
threadTable(r.windowA, "window A (resident)");
console.log("\nwindow A: referenced after the window / resident, per mapping kind (MiB), renderers");
for (const p of r.windowA ?? []) {
  if (!p.smaps || p.smaps.error) { if (p.smaps?.error) console.log(` ${p.pid} smaps ${p.smaps.error}`); continue; }
  const rows = Object.entries(p.smaps).filter(([k, v]) => v.rss > 512 * 1024 && !k.startsWith("file:"))
    .sort((a, b) => b[1].rss - a[1].rss);
  const ref = rows.reduce((s, [, v]) => s + v.referenced, 0), rss = rows.reduce((s, [, v]) => s + v.rss, 0);
  console.log(` ${p.pid} ${p.role} clear_refs:${p.clearRefs ?? "ok"} non-file referenced ${mib(ref)} of ${mib(rss)}`);
  for (const [k, v] of rows) console.log(`    ${k.padEnd(48)} ${mib(v.referenced).padStart(7)} / ${mib(v.rss).padStart(7)}`);
}
if (r.reclaim) {
  console.log("\nreclaim:", Object.entries(r.reclaim).map(([pid, v]) => `${pid}: ${mib(v.anon)} MiB in ${v.ms} ms${v.error ? " " + v.error : ""}`).join("; "));
}
threadTable(r.windowB, "window B (compressed)");
if (r.windowB) {
  console.log("\nwindow B: swap at start -> end per mapping kind (MiB), compressed renderers");
  for (const p of r.windowB) {
    if (!p.smaps || !r.reclaim?.[p.pid]) continue;
    const rows = Object.entries(p.smaps).filter(([, v]) => v.swapBefore > 256 * 1024).sort((a, b) => b[1].swapBefore - a[1].swapBefore);
    const b = rows.reduce((s, [, v]) => s + v.swapBefore, 0), a = rows.reduce((s, [, v]) => s + v.swapAfter, 0);
    console.log(` ${p.pid} ${p.role}: ${mib(b)} -> ${mib(a)}`);
    for (const [k, v] of rows) console.log(`    ${k.padEnd(48)} ${mib(v.swapBefore).padStart(7)} -> ${mib(v.swapAfter).padStart(7)}`);
  }
}
if (r.swapSeries) {
  console.log("\nwindow B: swap of each compressed renderer every 30 s (MiB)");
  for (const [pid, s] of Object.entries(r.swapSeries)) {
    const p = r.processes.find((x) => String(x.pid) === pid);
    console.log(` ${pid} ${p?.role}: ${s.map(([t, b]) => `${t}s ${b === null ? "-" : mib(b)}`).join("  ")}`);
  }
}
if (r.show) console.log("\nshow:", JSON.stringify(r.show));
if (r.trace?.frozenMainTasks) {
  console.log("\ntrace: main-thread tasks of frozen renderers (first per renderer)");
  for (const [key, tasks] of Object.entries(r.trace.frozenMainTasks)) {
    console.log(` ${key}`);
    for (const t of tasks.slice(0, 15)) console.log(`    ${t.durMs} ms ${t.name} ${t.args}`);
  }
}
const traceCounts = r.trace?.counts ?? (r.trace && !r.trace.frozenMainTasks ? r.trace : null);
if (traceCounts) {
  console.log("\ntrace: events per renderer thread (top names), renderers that are not active or UI");
  for (const [key, names] of Object.entries(traceCounts)) {
    if (/active|ui/.test(key)) continue;
    console.log(` ${key}`);
    for (const [n, v] of Object.entries(names).slice(0, 12)) console.log(`    ${String(v.count).padStart(6)} x ${String(v.durMs).padStart(6)} ms  ${n}`);
  }
}
if (r.series) {
  // CPU ms of the thread pool (V8's concurrent GC runs there) and the main thread per 5 s
  // sample, from the moment the tabs were hidden; samples with under 20 ms are left out.
  const tick = 10; // ms per clock tick (CLK_TCK 100)
  console.log("\nseries: seconds after hiding -> pool/main CPU ms (+maj faults), samples with >= 20 ms");
  for (const p of r.processes ?? []) {
    const s = r.series[p.pid];
    if (!s || !/frozen|subframes/.test(p.role)) continue;
    const out = [];
    for (let i = 1; i < s.length; i++) {
      const d = (g, j) => ((s[i][1][g]?.[j] ?? 0) - (s[i - 1][1][g]?.[j] ?? 0));
      const pool = d("pool", 0) * tick, main = d("main", 0) * tick;
      const maj = ["pool", "main", "trim", "other"].reduce((a, g) => a + d(g, 2), 0);
      if (pool + main >= 20 || maj > 50) out.push(`${s[i][0]}:${pool}/${main}${maj ? "+" + maj : ""}`);
    }
    console.log(` ${p.pid} ${p.role}: ${out.join(" ")}`);
  }
}
console.log("\nload before/after", r.loadBefore, r.loadAfter, r.stderrErrors?.length ? r.stderrErrors : "");
