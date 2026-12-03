#!/usr/bin/env node
// Sandbox evidence of the plugin runtime spike:
// 1. `strace -f` of `rtbench exercise` for every runtime option and guest, keeping the
//    system calls made after the sandbox point (`prctl(PR_SET_NAME, "sandbox-point")`);
// 2. the same exercise under the seccomp filter built from `host/src/sandbox.rs`
//    (`--sandbox kill`), which must finish with every path taken;
// 3. `rtbench probe`: namespaces, Landlock and ordering checks on this machine, with
//    `clone3(CLONE_INTO_CGROUP)` into a leaf of a delegated systemd user scope.
//
//   node spikes/plugin-runtime/syscalls.mjs --name plugin-runtime-sandbox

import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const here = path.dirname(new URL(import.meta.url).pathname);
const repo = path.resolve(here, "../..");
const nameArg = process.argv.indexOf("--name");
const name = nameArg > 0 ? process.argv[nameArg + 1] : "plugin-runtime-sandbox";
const date = new Date().toISOString().slice(0, 10);
const outDir = path.join(repo, "results", `${name}-${date}`);
fs.mkdirSync(outDir, { recursive: true });

const combos = [
  ["wasmi", "wasmi", "widget"], ["wasmi", "wasmi", "js"], ["wasmi", "wasmi", "logic"], ["wasmi", "wasmi", "agent"],
  ["wasmi", "wasmi-lazy", "widget"],
  ["wasmtime", "wasmtime", "widget"], ["wasmtime", "wasmtime", "js"],
  ["wasmtime", "wasmtime-aot", "widget"], ["wasmtime", "wasmtime-aot", "js"],
  ["pulley", "pulley", "widget"], ["pulley", "pulley", "js"],
  ["qjs", "native", "js"],
];

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "nl-strace-"));
const traces = {};
for (const [variant, rt, guest] of combos) {
  const out = path.join(tmp, `${rt}-${guest}.txt`);
  const r = spawnSync("strace", ["-f", "-qq", "-o", out, path.join(here, "target/bin", `rtbench-${variant}`),
    "exercise", "--rt", rt, "--guest", guest, "--root", here], { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`${rt}/${guest} under strace: ${r.stderr}`);
  const lines = fs.readFileSync(out, "utf8").split("\n");
  const start = lines.findIndex((l) => l.includes('PR_SET_NAME, "sandbox-point"'));
  const counts = {};
  const exec = [];
  for (const l of lines.slice(start + 1)) {
    const m = l.match(/^\d+\s+([a-z0-9_]+)\(/);
    if (!m) continue;
    counts[m[1]] = (counts[m[1]] ?? 0) + 1;
    if (/PROT_EXEC/.test(l)) exec.push(l.replace(/^\d+\s+/, "").slice(0, 160));
  }
  const threads = new Set(lines.slice(start + 1).map((l) => l.split(/\s+/)[0]).filter(Boolean));
  traces[`${rt}/${guest}`] = { calls: counts, protExec: exec.slice(0, 5), protExecCount: exec.length,
    threadsAfterSandboxPoint: threads.size, paths: JSON.parse(r.stdout).paths };
}
fs.rmSync(tmp, { recursive: true });

const union = {};
for (const t of Object.values(traces)) for (const c of Object.keys(t.calls)) union[c] = (union[c] ?? []);
for (const [k, t] of Object.entries(traces)) for (const c of Object.keys(t.calls)) union[c].push(k);

const filtered = {};
for (const [variant, rt, guest] of combos) {
  const r = spawnSync(path.join(here, "target/bin", `rtbench-${variant}`),
    ["exercise", "--rt", rt, "--guest", guest, "--root", here, "--sandbox", "kill"], { encoding: "utf8" });
  filtered[`${rt}/${guest}`] = r.status === 0
    ? { exit: 0, ...JSON.parse(r.stdout) }
    : { exit: r.status, signal: r.signal, stderr: r.stderr.slice(0, 400) };
}

// Probe, with a delegated scope for the clone3 check (the leaf is created by us and
// removed by systemd with the scope).
const probeBin = path.join(here, "target/bin/rtbench-wasmi");
const unit = `nl-spike-probe-${process.pid}`;
const script = `set -e
cg=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)
mkdir "$cg/leaf-a" "$cg/leaf-b"
echo 0 > "$cg/leaf-a/cgroup.procs"
PROBE_CGROUP="$cg/leaf-b" "${probeBin}" probe --root "${here}"`;
const pr = spawnSync("systemd-run", ["--user", "--scope", "--quiet", "-p", "Delegate=yes", `--unit=${unit}`, "sh", "-c", script], { encoding: "utf8" });
const probe = pr.status === 0 ? JSON.parse(pr.stdout) : { error: pr.stderr };

const result = {
  name, date,
  environment: {
    kernel: execFileSync("uname", ["-r"], { encoding: "utf8" }).trim(),
    strace: execFileSync("strace", ["-V"], { encoding: "utf8" }).split("\n")[0],
    yamaPtraceScope: fs.readFileSync("/proc/sys/kernel/yama/ptrace_scope", "utf8").trim(),
    commit: execFileSync("git", ["-C", repo, "rev-parse", "HEAD"], { encoding: "utf8" }).trim(),
  },
  traces, union, filtered, probe,
};
fs.writeFileSync(path.join(outDir, "run.json"), JSON.stringify(result, null, 1));
console.error(`wrote ${path.join(outDir, "run.json")}`);
