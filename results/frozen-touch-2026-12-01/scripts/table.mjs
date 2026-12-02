// One row per probe.mjs output: over the renderers that host only frames of frozen tabs,
// the memory referenced during window A, the swap at the start and end of window B, the
// pages read back from zram during B per thread group, and the time to show a frozen tab.
//
// With --threads, instead one row per thread name: CPU time and faults in window A and
// major faults in window B, summed over those renderers, one column pair per probe.
//
// Usage: node table.mjs [--threads] <name>=<probe.json> ...

import { readFileSync } from "node:fs";

if (process.argv[2] === "--threads") {
  const probes = process.argv.slice(3).map((arg) => {
    const [name, file] = arg.split("=");
    const r = JSON.parse(readFileSync(file, "utf8"));
    const frozen = new Set((r.processes ?? []).filter((p) => /^renderer:frozen /.test(p.role)).map((p) => p.pid));
    const sum = (win, f) => {
      const out = {};
      for (const p of win ?? []) {
        if (!frozen.has(p.pid)) continue;
        for (const [k, v] of Object.entries(p.threads.kinds)) out[k] = (out[k] ?? 0) + f(v);
      }
      return out;
    };
    return { name, cpuA: sum(r.windowA, (v) => v.cpuMs), minA: sum(r.windowA, (v) => v.minflt), majB: sum(r.windowB, (v) => v.majflt) };
  });
  const kinds = [...new Set(probes.flatMap((p) => Object.keys(p.cpuA).concat(Object.keys(p.majB))))]
    .filter((k) => probes.some((p) => (p.cpuA[k] ?? 0) + (p.minA[k] ?? 0) + (p.majB[k] ?? 0) > 0));
  console.log(`| Thread | ${probes.map((p) => `${p.name}: A CPU ms / A minor faults / B major faults`).join(" | ")} |`);
  console.log(`|---|${probes.map(() => "---").join("|")}|`);
  for (const k of kinds) console.log(`| ${k} | ${probes.map((p) => `${p.cpuA[k] ?? 0} / ${p.minA[k] ?? 0} / ${p.majB[k] ?? 0}`).join(" | ")} |`);
  process.exit(0);
}

const mib = (b) => (b / 1048576).toFixed(0);
const group = (kind) => kind === "heap-trim" ? "trim" : /^ThreadPool/.test(kind) ? "pool"
  : /^(nlprobe|browser|nlmeasure)$/.test(kind) ? "main" : /^PerfettoTrace$/.test(kind) ? "trace" : "other";
console.log("| Probe | Frozen renderers | Referenced in A / resident (MiB) | Swap at start / 150 s / end of B (MiB) | Read back by 150 s / by the end | Major faults in B: pool / main / trim / tracing / other | Show (ms) |");
console.log("|---|---|---|---|---|---|---|");
for (const arg of process.argv.slice(2)) {
  const [name, file] = arg.split("=");
  const r = JSON.parse(readFileSync(file, "utf8"));
  const frozen = new Set((r.processes ?? []).filter((p) => /^renderer:frozen /.test(p.role)).map((p) => p.pid));
  let ref = 0, rss = 0;
  for (const p of r.windowA ?? []) {
    if (!frozen.has(p.pid) || !p.smaps || p.smaps.error) continue;
    for (const [k, v] of Object.entries(p.smaps)) if (!k.startsWith("file:")) { ref += v.referenced; rss += v.rss; }
  }
  let start = 0, mid = 0, end = 0;
  for (const [pid, s] of Object.entries(r.swapSeries ?? {})) {
    if (!frozen.has(Number(pid))) continue;
    start += s[0][1] ?? 0; end += s.at(-1)[1] ?? 0;
    // The probe's own trace runs in the last 20 s of window B; 150 s is before it.
    mid += s.find(([t]) => t >= 150)?.[1] ?? 0;
  }
  const maj = { pool: 0, main: 0, trim: 0, trace: 0, other: 0 };
  for (const p of r.windowB ?? []) {
    if (!frozen.has(p.pid)) continue;
    for (const [k, v] of Object.entries(p.threads.kinds)) maj[group(k)] += v.majflt;
  }
  const pct = (x) => start ? `${((start - x) / start * 100).toFixed(0)} %` : "-";
  const back = `${pct(mid)} / ${pct(end)}`;
  console.log(`| ${name} | ${frozen.size} | ${mib(ref)} / ${mib(rss)} | ${mib(start)} / ${mib(mid)} / ${mib(end)} | ${back} | ${maj.pool} / ${maj.main} / ${maj.trim} / ${maj.trace} / ${maj.other} | ${r.show?.ms ?? "-"} |`);
}
