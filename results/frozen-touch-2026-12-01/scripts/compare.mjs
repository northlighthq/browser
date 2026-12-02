// Compares groups of memory.mjs runs: honest total, governed per role, live tabs, idle
// CPU, refaults, glibc heap figures and, where recorded, the switch probe.
// Usage: node compare.mjs <name>=<runs-dir>[:<label-prefix>] ...
// Copied from ../../arena2-mixed20-2026-12-01/scripts/compare.mjs with one more exclusion.
// Example: node results/frozen-touch-2026-12-01/scripts/compare.mjs \
//   baseline=results/ram-breakdown-2026-12-01/runs:a-gov-mixed20 \
//   arena2=results/arena2-mixed20-2026-12-01/runs
// Medians with [min-max]; a sum of per-role medians is not the median of the totals.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

// Runs left out of every summary (see their READMEs): two baseline runs, and
// off-mixed20-1 here, whose end overlapped a short compile in another worktree.
const EXCLUDED = new Set(["a-gov-mixed20-1", "b-nogov-mixed20-1", "off-mixed20-1"]);
const groups = process.argv.slice(2).map((arg) => {
  const [name, spec] = arg.split("=");
  const [dir, prefix = ""] = spec.split(":");
  const runs = readdirSync(dir).filter((d) => d.startsWith(prefix) && !EXCLUDED.has(d)).sort()
    .map((d) => ({ name: d, ...JSON.parse(readFileSync(join(dir, d, "run.json"), "utf8")) }));
  if (!runs.length) throw new Error(`no runs in ${dir} with prefix ${prefix}`);
  return { name, runs };
});
const MiB = (b) => b / 1048576;
const median = (xs) => { const s = [...xs].sort((a, b) => a - b); const n = s.length; return n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2; };
const range = (xs, f = (x) => x.toFixed(0)) => `${f(median(xs))} [${f(Math.min(...xs))}-${f(Math.max(...xs))}]`;
const mib = (xs) => range(xs.map(MiB));
const table = (head, rows) => [`| ${head.join(" | ")} |`, `|${head.map(() => "---").join("|")}|`, ...rows.map((r) => `| ${r.join(" | ")} |`)].join("\n");
const out = [];

out.push("### Headline (MiB, median [min-max])\n");
out.push(table(["Group", "Runs", "Honest total", "Governed", "SwapPss", "Live (frozen) / discarded", "Idle CPU %", "Anonymous refaults (pages)"],
  groups.map(({ name, runs }) => [name, runs.length, mib(runs.map((r) => r.honestTotal)), mib(runs.map((r) => r.governedTotal)),
    mib(runs.map((r) => r.swapPssTotal)),
    `${range(runs.map((r) => r.tabStates.live))} (${range(runs.map((r) => r.tabStates.frozen))}) / ${range(runs.map((r) => r.tabStates.discarded))}`,
    range(runs.map((r) => r.idleCpuPercent), (x) => x.toFixed(1)), range(runs.map((r) => r.cgroup.refaultAnon))])));

const roles = [...new Set(groups.flatMap((g) => g.runs.flatMap((r) => Object.keys(r.byRole ?? {}))))];
const roleOf = (r, role, field) => r.byRole?.[role]?.[field] ?? 0;
out.push("\n### Governed per role (MiB, median [min-max]); SwapPss in brackets after the slash\n");
out.push(table(["Role", ...groups.map((g) => g.name)], roles
  .sort((a, b) => median(groups[0].runs.map((r) => roleOf(r, b, "governed"))) - median(groups[0].runs.map((r) => roleOf(r, a, "governed"))))
  .map((role) => [role, ...groups.map(({ runs }) => `${mib(runs.map((r) => roleOf(r, role, "governed")))} / ${f0(median(runs.map((r) => MiB(roleOf(r, role, "swapPss")))))}`)])));
function f0(x) { return x.toFixed(0); }

out.push("\n### glibc heaps (MiB, median): in use, `[heap]` + arenas resident, arena mappings\n");
const heapRow = (p) => {
  const heap = ["anon:[heap] (glibc main arena)", "anon:malloc arena (64 MiB-aligned)"].reduce((s, c) => s + (p.smaps?.[c]?.pss ?? 0), 0);
  return { inUse: p.memoryInfra?.allocators?.malloc?.allocated_objects_size ?? NaN, heap, arenas: p.smaps?.["anon:malloc arena (64 MiB-aligned)"]?.vmas ?? 0 };
};
const heapRoles = ["browser", "gpu-process", "utility:network", "renderer:ui", "renderer:web"];
out.push(table(["Role", ...groups.map((g) => g.name)], heapRoles.map((role) => [role, ...groups.map(({ runs }) => {
  // Sum over the processes of a role in a run, then the median over runs.
  const per = runs.map((r) => r.processes.filter((p) => p.role === role).map(heapRow)
    .reduce((a, x) => ({ inUse: a.inUse + x.inUse, heap: a.heap + x.heap, arenas: a.arenas + x.arenas }), { inUse: 0, heap: 0, arenas: 0 }));
  return `${MiB(median(per.map((x) => x.inUse))).toFixed(1)} / ${MiB(median(per.map((x) => x.heap))).toFixed(1)} / ${median(per.map((x) => x.arenas))}`;
})])));

out.push("\n### Web renderers by what they host (MiB honest, sum per run, median)\n");
const hostGroup = (p) => { const tabs = (p.frames ?? []).filter((f) => f.tab); return tabs.some((f) => f.tab.active) ? "active tab" : tabs.length ? "frozen tab" : "subframes only"; };
out.push(table(["Renderer hosts", ...groups.map((g) => g.name)], ["active tab", "frozen tab", "subframes only"].map((h) => [h, ...groups.map(({ runs }) => {
  const sums = runs.map((r) => r.processes.filter((p) => p.role === "renderer:web" && hostGroup(p) === h)
    .reduce((s, p) => s + p.pssAnon + p.pssShmem + p.swapPss / (r.zramRatio || 1), 0));
  const counts = runs.map((r) => r.processes.filter((p) => p.role === "renderer:web" && hostGroup(p) === h).length);
  return `${mib(sums)} (${median(counts)} renderers)`;
})])));

const probed = groups.filter((g) => g.runs.some((r) => r.switchProbe));
if (probed.length) {
  out.push("\n### Switch probe: activating a frozen tab (median [min-max] over all probes)\n");
  out.push(table(["Group", "Probes", "Time to draw (ms)", "Pages read back from swap", "Errors"], probed.map(({ name, runs }) => {
    const all = runs.flatMap((r) => r.switchProbe ?? []).filter((x) => x.ms !== undefined);
    return [name, all.length, range(all.map((x) => x.ms)), range(all.map((x) => x.refaultPages)),
      runs.map((r) => r.switchProbeError).filter(Boolean).join("; ") || "-"];
  })));
  out.push("\n| Group | Run | Page | ms | Pages read back |\n|---|---|---|---|---|");
  for (const { name, runs } of probed) for (const r of runs) for (const x of r.switchProbe ?? []) out.push(`| ${name} | \`${r.name}\` | ${x.page} | ${x.ms ?? x.skipped ?? x.error} | ${x.refaultPages ?? "-"} |`);
}

out.push("\n### Runs\n");
out.push(table(["Group", "Run", "Load before / after (1 min)", "Honest", "Live / discarded", "Errors"], groups.flatMap(({ name, runs }) => runs.map((r) => [name, `\`${r.name}\``,
  `${r.conditionsBefore.loadAverage[0]} / ${r.environment.loadAverageAfter[0]}`, f0(MiB(r.honestTotal)), `${r.tabStates.live} / ${r.tabStates.discarded}`,
  [r.error, r.detailError, r.warning, r.switchProbeError].filter(Boolean).join("; ") || "-"]))));
console.log(out.join("\n"));
