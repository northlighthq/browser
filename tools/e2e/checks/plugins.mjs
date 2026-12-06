// Plugins: the fixture plugin (tools/e2e/fixtures/plugin, loaded with --load-plugin on
// every launch) receives events only for what it was granted, is unloaded when idle and
// woken again by the events it marked as waking it, and its host runs in a cgroup of
// its own. The plugin logs every delivery it receives (printed by the browser as
// "plugin <id> log info: <delivery>") and acknowledges every batch of events.
//
// Order: anywhere after the window is up, as long as no check before it grants the
// plugin anything (the private-tab checks open and close private tabs of their own, and the second
// grants tabs.private and revokes it). The checks run in the order below and rely on each other: the
// plugin is granted nothing when the first one starts, and the last one revokes what
// the second one granted and closes the tabs they opened. Linux only (plugin hosts).

import { readFileSync, readdirSync } from "node:fs";
import { origin } from "../lib/fixtures.mjs";
import { sleep, child, stderr, waitFor, check, uiState, command, pluginId } from "../lib/harness.mjs";
import { newProtectedContainer } from "./passwords.mjs";

/** Tabs these checks opened, closed by the last one. */
const opened = [];
/** Where in stderr the current check started reading. */
let mark = 0;

const LOG = `plugin ${pluginId} log info: `;
/** The lines of stderr since `from`. */
const linesSince = (from) => stderr.slice(from).split("\n");
/** The deliveries the plugin logged since `from`, parsed. */
const deliveriesSince = (from) => linesSince(from)
  .filter((l) => l.startsWith(LOG) && l.includes('"d":"events"'))
  .map((l) => JSON.parse(l.slice(LOG.length)));
const reportedSince = (from, text) => linesSince(from).some((l) => l.startsWith(`plugin ${pluginId}: `) && l.includes(text));

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${cmd.cmd}: ${result}`);
}

async function openTab(path) {
  const before = new Set((await uiState()).tabs.map((t) => t.id));
  await ok({ cmd: "open_tab", url: `${origin}${path}` });
  const tab = await waitFor(`tab ${path}`, async () => (await uiState()).tabs.find((t) => !before.has(t.id)));
  opened.push(tab.id);
  return tab;
}

async function closeTab(id) {
  await ok({ cmd: "close_tab", id });
  await waitFor(`tab ${id} closed`, async () => !(await uiState()).tabs.some((t) => t.id === id));
  opened.splice(opened.indexOf(id), 1);
}

/** The `tab.created` events of the deliveries since `from`, once there is one. */
const createdSince = (from) => waitFor("a tab.created delivery", () => {
  const events = deliveriesSince(from).flatMap((d) => d.events).filter((e) => e.kind === "tab.created");
  return events.length > 0 && events;
}, 15000);

export const nothingWithoutAGrant = check("a plugin granted nothing receives no events and is not loaded", async () => {
  await waitFor("the plugin loaded unpacked", async () => stderr.includes(`plugin ${pluginId}: loaded unpacked from`), 15000);
  mark = stderr.length;
  const tab = await openTab("/echo?plugin-none");
  await sleep(2500);
  await closeTab(tab.id);
  await sleep(1000);
  if (deliveriesSince(mark).length) throw new Error(`deliveries without a grant: ${JSON.stringify(deliveriesSince(mark))}`);
  if (reportedSince(mark, "loaded in")) throw new Error("the plugin was loaded without a grant");
});

export const eventsFollowTheGrant = check("a granted plugin is woken by tab.created and sees only its grade's fields", async () => {
  mark = stderr.length;
  await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.read", granted: true });
  await openTab("/echo?plugin-read");
  const [read] = await createdSince(mark);
  await waitFor("loaded in the shared host", async () => reportedSince(mark, "loaded in the shared plugin host"));
  const loc = read.location;
  if (loc.origin !== null || loc.url !== null || loc.title !== null) {
    throw new Error(`tabs.read alone gave a location: ${JSON.stringify(loc)}`);
  }

  // The next batch arrives only once the plugin acknowledged the first.
  mark = stderr.length;
  await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.origins", granted: true });
  await openTab("/echo?plugin-origins");
  const [withOrigin] = await createdSince(mark);
  const l = withOrigin.location;
  if (l.origin !== origin || l.url !== null || l.title !== null) {
    throw new Error(`tabs.origins should give the origin ${origin} only: ${JSON.stringify(l)}`);
  }
  // A sensitive capability is never granted to an unpacked plugin. Commands run as tasks
  // of their own, so the refusal is in the log, not in the command's answer.
  mark = stderr.length;
  await command({ cmd: "plugin_grant", plugin: pluginId, capability: "credentials.fill", granted: true });
  await waitFor("credentials.fill refused", async () =>
    linesSince(mark).some((l) => l.startsWith("error: credentials.fill is sensitive")));
  if (reportedSince(mark, "granted credentials.fill")) throw new Error("credentials.fill was granted");
});

export const idleUnloadAndWake = check("an idle plugin is unloaded, ignores tab.closed and is woken by tab.created", async () => {
  await waitFor("unloaded after 30 s idle", async () => reportedSince(mark, "unloaded (idle)"), 45000);
  mark = stderr.length;
  // `tab.closed` does not wake it: dropped while it is unloaded.
  await closeTab(opened[opened.length - 1]);
  await sleep(3000);
  if (reportedSince(mark, "loaded in")) throw new Error("tab.closed woke the plugin");
  await openTab("/echo?plugin-wake");
  await createdSince(mark);
  await waitFor("loaded again", async () => reportedSince(mark, "loaded in"));
  const kinds = deliveriesSince(mark).flatMap((d) => d.events).map((e) => e.kind);
  if (kinds.includes("tab.closed")) throw new Error(`a dropped tab.closed was delivered: ${kinds}`);
}, 90000);

/** Processes whose parent is the browser process and whose command name is `name`. */
function childrenNamed(name) {
  const found = [];
  for (const entry of readdirSync("/proc")) {
    if (!/^\d+$/.test(entry)) continue;
    let stat;
    try { stat = readFileSync(`/proc/${entry}/stat`, "utf8"); } catch { continue; }
    const close = stat.lastIndexOf(")");
    const comm = stat.slice(stat.indexOf("(") + 1, close);
    const ppid = Number(stat.slice(close + 2).split(" ")[1]);
    if (ppid === child.pid && comm === name) found.push(Number(entry));
  }
  return found;
}

const cgroupOf = (pid) => readFileSync(`/proc/${pid}/cgroup`, "utf8").trim().replace(/^0::/, "");

export const hostCgroup = check("the plugin host runs in a cgroup of its own, or the browser says why not", async () => {
  const [host] = await waitFor("a plugin host process", async () => {
    const hosts = childrenNamed("plugin-host");
    return hosts.length === 1 && hosts;
  });
  const placed = cgroupOf(host);
  if (stderr.includes("plugins: hosts run in the browser's own cgroup")) {
    // No scope of the browser's own (or it was lost): the host stays where the browser is.
    if (placed !== cgroupOf(child.pid)) throw new Error(`host in ${placed}, browser in ${cgroupOf(child.pid)}`);
  } else if (!placed.endsWith("/plugins/shared")) {
    throw new Error(`the shared host runs in ${placed}`);
  }
});

/** Opens a private tab at `path`; returns its id. */
async function openPrivateTab(path) {
  const before = new Set((await uiState()).tabs.map((t) => t.id));
  await ok({ cmd: "new_private_tab" });
  const tab = await waitFor("a private tab", async () =>
    (await uiState()).tabs.find((t) => !before.has(t.id) && t.session.kind === "private"));
  await ok({ cmd: "navigate", input: `${origin}${path}` });
  await waitFor(`${path} loaded in the private tab`, async () =>
    (await uiState()).tabs.find((t) => t.id === tab.id && !t.loading && t.url.endsWith(path)));
  return tab.id;
}

/** Every delivered event that names tab `id`, in any field. */
const naming = (from, id) => deliveriesSince(from).flatMap((d) => d.events)
  .filter((e) => Object.entries(e).some(([k, v]) => k !== "kind" && k !== "workspace" && v === id));

export const privateTabsAreNotReported = check("a private tab's opening, loading and closing reach no plugin, not even its id", async () => {
  // Granted tabs.read and tabs.origins by the checks before, and loaded.
  mark = stderr.length;
  const id = await openPrivateTab("/echo?plugin-private");
  await sleep(1500);
  await ok({ cmd: "close_tab", id });
  await waitFor("the private tab closed", async () => !(await uiState()).tabs.some((t) => t.id === id));
  // An ordinary tab opened after it is reported: the private one's absence is not a
  // plugin that stopped listening.
  await openTab("/echo?plugin-after-private");
  const created = await createdSince(mark);
  await sleep(1500);
  const leaked = naming(mark, id);
  if (leaked.length) throw new Error(`the private tab was reported: ${JSON.stringify(leaked)}`);
  if (created.some((e) => e.opener === id)) throw new Error("a private tab named as an opener");
});

export const privateTabsReachAHolder = check("a plugin granted tabs.private is told of private tabs, and no longer once revoked", async () => {
  mark = stderr.length;
  await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.private", granted: true });
  const id = await openPrivateTab("/echo?plugin-private-held");
  // tab.created wakes the plugin; tab.closed, which does not, is sent once it runs.
  await waitFor("the private tab's opening delivered", () =>
    naming(mark, id).some((e) => e.kind === "tab.created"), 15000);
  await ok({ cmd: "close_tab", id });
  await waitFor("the private tab's closing delivered", () =>
    naming(mark, id).some((e) => e.kind === "tab.closed"), 15000);
  // Revoked: from then on nothing of a private tab, not even its id.
  await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.private", granted: false });
  mark = stderr.length;
  const again = await openPrivateTab("/echo?plugin-private-revoked");
  await ok({ cmd: "close_tab", id: again });
  await waitFor("the private tab closed", async () => !(await uiState()).tabs.some((t) => t.id === again));
  await openTab("/echo?plugin-after-revoked");
  await createdSince(mark);
  await sleep(1500);
  const leaked = naming(mark, again);
  if (leaked.length) throw new Error(`a private tab reported once tabs.private was revoked: ${JSON.stringify(leaked)}`);
});

// Needs tabs.read granted by the checks before; makes a protected container (no vault
// needed: it gets a keyring of its own) and deletes it, and revokes tabs.private.
export const protectedTabsAreNotReported = check("a protected container's tabs reach no plugin, not even their ids, also with tabs.private", async () => {
  await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.private", granted: true });
  const startTab = (await uiState()).active;
  const container = await newProtectedContainer(`plugin-events-${Date.now()}`);
  mark = stderr.length;
  let id;
  try {
    const before = new Set((await uiState()).tabs.map((t) => t.id));
    await ok({ cmd: "new_container_tab", container: container.id });
    id = (await waitFor("the protected container's tab", async () =>
      (await uiState()).tabs.find((t) => !before.has(t.id) && t.session.kind === "container" && t.session.id === container.id))).id;
    await ok({ cmd: "navigate", input: `${origin}/echo?plugin-protected` });
    await waitFor("loaded in the protected container", async () =>
      (await uiState()).tabs.find((t) => t.id === id && !t.loading && t.url.endsWith("/echo?plugin-protected")));
    await ok({ cmd: "close_tab", id });
    await waitFor("the protected container's tab closed", async () => !(await uiState()).tabs.some((t) => t.id === id));
    // An ordinary tab opened after it is reported: the plugin is listening.
    await openTab("/echo?plugin-after-protected");
    await createdSince(mark);
    await sleep(1500);
    const leaked = naming(mark, id);
    if (leaked.length) throw new Error(`the protected container's tab was reported: ${JSON.stringify(leaked)}`);
  } finally {
    await ok({ cmd: "delete_container", id: container.id });
    await ok({ cmd: "activate", id: startTab, focus: true });
    await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.private", granted: false });
  }
});

export const revokedStopsEvents = check("revoking the grant stops the events", async () => {
  await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.origins", granted: false });
  await ok({ cmd: "plugin_grant", plugin: pluginId, capability: "tabs.read", granted: false });
  mark = stderr.length;
  await openTab("/echo?plugin-revoked");
  await sleep(2500);
  const kinds = deliveriesSince(mark).flatMap((d) => d.events).map((e) => e.kind);
  if (kinds.includes("tab.created")) throw new Error(`events after revoking: ${kinds}`);
  for (const id of [...opened]) await closeTab(id);
});
