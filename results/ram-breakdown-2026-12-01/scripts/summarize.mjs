// Summarizes the runs in ../runs/ into the Markdown tables of ../README.md.
// Usage: node results/ram-breakdown-2026-12-01/scripts/summarize.mjs
// Medians over the three runs of each configuration, with min-max in brackets. A sum
// of per-role medians is not the median of the totals.
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "runs");
const CONFIGS = [["a", "a-gov-mixed20"], ["b", "b-nogov-mixed20"], ["c", "c-blank"], ["d", "d-mixed5"]];
// Kept for the record but not summarized: made on battery with the powersave governor,
// and overlapped by another compile (see their READMEs).
const EXCLUDED = new Set(["a-gov-mixed20-1", "b-nogov-mixed20-1"]);
const runs = Object.fromEntries(CONFIGS.map(([k, prefix]) => [k, readdirSync(root).filter((d) => d.startsWith(prefix) && !EXCLUDED.has(d)).sort()
  .map((d) => ({ name: d, ...JSON.parse(readFileSync(join(root, d, "run.json"), "utf8")) }))]));
const MiB = (b) => b / 1048576;
const median = (xs) => { const s = [...xs].sort((a, b) => a - b); const n = s.length; return n ? (n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2) : NaN; };
const f0 = (x) => (Number.isFinite(x) ? x.toFixed(0) : "-");
const f1 = (x) => (Number.isFinite(x) ? x.toFixed(1) : "-");
// "median [min-max]" in MiB.
const mmm = (bytes) => bytes.length ? `${f0(MiB(median(bytes)))} [${f0(MiB(Math.min(...bytes)))}-${f0(MiB(Math.max(...bytes)))}]` : "-";
const table = (head, rows) => [`| ${head.join(" | ")} |`, `|${head.map(() => "---").join("|")}|`, ...rows.map((r) => `| ${r.join(" | ")} |`)].join("\n");
const out = [];

// ---------------------------------------------------------------- runs
out.push("### Runs\n");
out.push(table(["Run", "Load before (1/5/15 min)", "Busy before", "Governed", "SwapPss", "zram ratio", "Honest", "Live (frozen) / discarded", "Processes", "Idle CPU", "Errors"],
  Object.values(runs).flat().map((r) => [`\`${r.name}\``, r.conditionsBefore.loadAverage.join(" / "),
    r.conditionsBefore.busyProcesses.map((p) => `${p.comm} ${p.cpuPercent}%`).join(", ") || "-",
    f0(MiB(r.governedTotal)), f0(MiB(r.swapPssTotal)), f1(r.zramRatio), f0(MiB(r.honestTotal)),
    `${r.tabStates.live} (${r.tabStates.frozen}) / ${r.tabStates.discarded}`, r.processCount, `${f1(r.idleCpuPercent)} %`,
    [r.error, r.detailError, r.warning].filter(Boolean).join("; ") || "-"])));

// ---------------------------------------------------------------- per role
const roles = [...new Set(Object.values(runs).flat().flatMap((r) => Object.keys(r.byRole ?? {})))];
const roleValue = (k, role, field) => runs[k].map((r) => r.byRole?.[role]?.[field] ?? 0);
const order = (role) => -Math.max(...CONFIGS.map(([k]) => median(roleValue(k, role, "governed"))));
out.push("\n### Governed memory per role (MiB, median [min-max] of 3 runs)\n");
out.push(table(["Role", "Count a/b/c/d", ...CONFIGS.map(([k]) => `(${k}) governed`), "(a) SwapPss", "(b) SwapPss", "(a) file PSS", "(c) file PSS"],
  roles.sort((x, y) => order(x) - order(y)).map((role) => [role,
    CONFIGS.map(([k]) => f0(median(roleValue(k, role, "count")))).join("/"),
    ...CONFIGS.map(([k]) => mmm(roleValue(k, role, "governed"))),
    mmm(roleValue("a", role, "swapPss")), mmm(roleValue("b", role, "swapPss")),
    mmm(roleValue("a", role, "pssFile")), mmm(roleValue("c", role, "pssFile"))])
  .concat([["**total**", "", ...CONFIGS.map(([k]) => mmm(runs[k].map((r) => r.governedTotal))),
    mmm(runs.a.map((r) => r.swapPssTotal)), mmm(runs.b.map((r) => r.swapPssTotal)), "", ""]])));

// ---------------------------------------------------------------- web renderers
out.push("\n### Web renderers by what they host (MiB governed + SwapPss/zram)\n");
const webRows = [];
for (const [k] of CONFIGS) {
  const groups = { "active tab": [], "frozen tab": [], "subframes only": [] };
  for (const r of runs[k]) {
    for (const p of r.processes.filter((p) => p.role === "renderer:web")) {
      const honest = p.pssAnon + p.pssShmem + p.swapPss / (r.zramRatio || 1);
      const tabs = (p.frames ?? []).filter((f) => f.tab);
      const g = tabs.some((f) => f.tab.active) ? "active tab" : tabs.length ? "frozen tab" : "subframes only";
      groups[g].push({ honest, run: r.name, pages: [...new Set((p.frames ?? []).filter((f) => f.frame === "main").map((f) => f.page))] });
    }
  }
  for (const [g, xs] of Object.entries(groups)) {
    if (!xs.length) continue;
    webRows.push([`(${k})`, g, (xs.length / runs[k].length).toFixed(1), mmm(xs.map((x) => x.honest)),
      f0(MiB(xs.reduce((s, x) => s + x.honest, 0)) / runs[k].length)]);
  }
}
out.push(table(["Config", "Renderer hosts", "Per run", "Per renderer", "Sum per run (mean)"], webRows));

// Per-site cost in (b): every tab stays live there.
out.push("\n### Per-site renderer cost in (b), MiB governed + SwapPss/zram (median of runs)\n");
const site = {};
for (const r of runs.b) {
  for (const p of r.processes.filter((p) => p.role === "renderer:web")) {
    const main = (p.frames ?? []).filter((f) => f.frame === "main").map((f) => new URL(f.page).host);
    const key = main.length ? main.join(" + ") : `subframes of ${[...new Set((p.frames ?? []).map((f) => new URL(f.page).host))].join(", ")}`;
    ((site[key] ??= {})[r.name] ??= []).push(p.pssAnon + p.pssShmem + p.swapPss / (r.zramRatio || 1));
  }
}
out.push(table(["Hosted", "Runs seen", "Median per run"],
  Object.entries(site).map(([key, byRun]) => [key, Object.keys(byRun).length,
    median(Object.values(byRun).map((xs) => xs.reduce((a, b) => a + b, 0)))])
    .sort((x, y) => y[2] - x[2]).map(([k, n, v]) => [k, n, f0(MiB(v))])));

// ---------------------------------------------------------------- deep: smaps
for (const role of ["browser", "renderer:ui", "gpu-process", "utility:network"]) {
  const cats = [...new Set(Object.values(runs).flat().flatMap((r) => Object.keys(r.processes.find((p) => p.role === role)?.smaps ?? {})))];
  const value = (k, cat) => runs[k].map((r) => r.processes.find((p) => p.role === role)?.smaps?.[cat]?.governed ?? 0);
  const rows = cats.map((cat) => [cat, ...CONFIGS.map(([k]) => median(value(k, cat)))])
    .filter((row) => Math.max(...row.slice(1)) >= 0.5 * 1048576).sort((x, y) => y[1] - x[1]);
  out.push(`\n### ${role}: mappings by kind (MiB governed estimate, median)\n`);
  out.push(table(["Mapping kind", ...CONFIGS.map(([k]) => `(${k})`)], rows.map(([cat, ...v]) => [cat, ...v.map((x) => f1(MiB(x)))])
    .concat([["residual against smaps_rollup", ...CONFIGS.map(([k]) => f1(MiB(median(runs[k].map((r) => r.processes.find((p) => p.role === role)?.smapsGovernedResidual ?? 0)))))]])));
}

// ---------------------------------------------------------------- deep: memory-infra
for (const role of ["browser", "renderer:ui", "gpu-process", "utility:network"]) {
  const allocs = [...new Set(Object.values(runs).flat().flatMap((r) => Object.keys(r.processes.find((p) => p.role === role)?.memoryInfra?.allocators ?? {})))];
  const value = (k, a) => runs[k].map((r) => r.processes.find((p) => p.role === role)?.memoryInfra?.allocators?.[a]?.size ?? 0);
  const rows = allocs.filter((a) => a !== "global").map((a) => [a, ...CONFIGS.map(([k]) => median(value(k, a)))])
    .filter((row) => Math.max(...row.slice(1)) >= 0.5 * 1048576).sort((x, y) => y[1] - x[1]);
  out.push(`\n### ${role}: memory-infra allocators (MiB, median)\n`);
  out.push(table(["Allocator", ...CONFIGS.map(([k]) => `(${k})`)], rows.map(([a, ...v]) => [a, ...v.map((x) => f1(MiB(x)))])));
}

// glibc malloc: bytes in use against what the heaps keep resident.
out.push("\n### glibc malloc: in use against resident heap (MiB, median)\n");
const mallocRows = [];
for (const role of ["browser", "renderer:ui", "gpu-process", "utility:network"]) {
  for (const [k] of CONFIGS) {
    const xs = runs[k].map((r) => r.processes.find((p) => p.role === role)).filter((p) => p?.memoryInfra?.allocators?.malloc && p.smaps);
    if (!xs.length) continue;
    const heap = (p) => ["anon:[heap] (glibc main arena)", "anon:malloc arena (64 MiB-aligned)"].reduce((s, c) => s + (p.smaps[c]?.pss ?? 0), 0);
    const heapVirtual = (p) => ["anon:[heap] (glibc main arena)", "anon:malloc arena (64 MiB-aligned)"].reduce((s, c) => s + (p.smaps[c]?.size ?? 0), 0);
    const inUse = (p) => p.memoryInfra.allocators.malloc.allocated_objects_size;
    mallocRows.push([role, `(${k})`, f1(MiB(median(xs.map(inUse)))), f1(MiB(median(xs.map(heap)))),
      f1(MiB(median(xs.map((p) => heap(p) - inUse(p))))),
      f1(MiB(median(xs.map((p) => p.memoryInfra.allocators.malloc.virtual_size - heapVirtual(p))))),
      f1(MiB(median(xs.map((p) => p.smaps["anon:other"]?.pss ?? 0))))]);
  }
}
out.push(table(["Role", "Config", "In use (uordblks)", "Heap + arenas resident", "Difference", "virtual_size - heap/arena size (~mmapped chunks)", "Unnamed anonymous (other)"], mallocRows));

// GPU buffers outside the governed figure.
out.push("\n### GPU process DRM memory (MiB, median; outside the governed figure)\n");
const drm = (r, key) => Object.values(r.gpuDrm ?? {}).reduce((s, c) => s + (c[key] ?? 0), 0);
out.push(table(["Config", "drm-memory-gtt", "drm-memory-vram (resident)"],
  CONFIGS.map(([k]) => [`(${k})`, f0(MiB(median(runs[k].map((r) => drm(r, "drm-memory-gtt"))))), f0(MiB(median(runs[k].map((r) => drm(r, "drm-memory-vram")))))])));

console.log(out.join("\n"));
