// A test harness for a plugin's logic: bundles the module the way `devkit build` does,
// runs it in Node with a recording host in place of the plugin host's global `nl`, and
// lets a test start it, deliver what the browser would deliver and read every request
// it sent and every line it logged.
//
//   import { loadPlugin } from "@northlight/widgets/testing";
//   const plugin = await loadPlugin("src/logic.tsx");
//   plugin.start({ widgets: [{ widget: "counter", instance_key: "K1", placement: "sidebar.top", size: "s" }] });
//   const [render] = plugin.take();
//
// Node is not the plugin host: no limit on memory, time or outstanding calls applies,
// and the browser's validators do not run. A request is answered only by what the test
// delivers (`reply`); `send` itself accepts every request unless `refuse` is set.
//
// Plain JavaScript, so that Node runs it from an installed package without a build.

import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { bundleLogic } from "./build.mjs";

/** What the browser sends in `start` unless a test says otherwise (host-api, section 1). */
export const START = { api: 1, granted: [], config: {}, widgets: [], theme: "light", reduced_motion: false, locale: "en", reason: "event" };

/**
 * Bundles `file` (relative to `cwd`) and loads it with a recording host. Returns the
 * plugin: `start(fields)`, `deliver(delivery, data)`, `take()` (the requests sent since
 * the last take, each `{ call, request, body }`), `logs` (`"<level> <text>"`) and
 * `refuse` (the code `send` returns, 0 to accept).
 */
export async function loadPlugin(file, { cwd = process.cwd() } = {}) {
  const bundle = await bundleLogic(file, cwd);
  const sent = [];
  const plugin = {
    logs: [],
    refuse: 0,
    take: () => sent.splice(0),
    start(fields = {}) {
      exports.start(JSON.stringify({ ...START, ...fields }));
    },
    deliver(delivery, data) {
      exports.handle(JSON.stringify(delivery), data);
    },
  };
  const host = {
    send(json, body) {
      sent.push({ ...JSON.parse(json), body });
      return plugin.refuse;
    },
    log(level, text) {
      plugin.logs.push(`${level} ${text}`);
    },
  };
  const dir = await mkdtemp(path.join(tmpdir(), "plugin-test-"));
  let exports;
  const previous = globalThis.nl;
  try {
    const out = path.join(dir, "logic.mjs");
    await writeFile(out, bundle);
    // The runtime takes the host when the module is evaluated.
    globalThis.nl = host;
    exports = await import(pathToFileURL(out).href);
  } finally {
    globalThis.nl = previous;
    await rm(dir, { recursive: true, force: true });
  }
  if (typeof exports.start !== "function" || typeof exports.handle !== "function") {
    throw new Error(`${file} does not export start and handle: export what logic() returns`);
  }
  return plugin;
}
