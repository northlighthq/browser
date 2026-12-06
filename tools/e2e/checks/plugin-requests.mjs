// Plugin requests: the request fixture (tools/e2e/fixtures/plugin-requests, loaded with
// --load-plugin on every launch) sets a 60 s timer when it is loaded and, after every
// delivery other than a reply, sends `storage_get` of "seen", `config_get`, `notify` and
// `storage_set` of "seen", with call ids from 1000000 up (the timer's is 1000000). It
// logs every delivery, replies included, which the browser prints as
// "plugin <id> log info: <delivery>". Its store is local (`store.json` under the
// profile) and its settings are a 20-character "greeting" and a "loud" switch.
//
// Order: after checks/plugins.mjs, whose last check revokes what it granted, and
// before the browser restarts. The checks run in the order below and rely on each
// other: the fixture is granted nothing when the first one starts, the first grants
// tabs.read (a new tab wakes it), the second notify, the fourth revokes notify and the
// last revokes tabs.read and closes the tabs they opened. The settings check puts the
// greeting back and closes the settings. The notice check also asks for a tab in the
// seeded protected container 7, which must still be locked. A check waits until the
// browser's state shows the grants it starts from and the one it changed, and a failure
// lists every grant change the fixture had. Linux only (plugin hosts).

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { profile, stderr, waitFor, check, ui, uiState, command, noticeMatching, requestsPluginId as ID } from "../lib/harness.mjs";

/** The fixture's first call id; each delivery then takes four. */
const FIRST = 1000000;
const LOG = `plugin ${ID} log info: `;
const LOADED = `plugin ${ID}: loaded in the shared plugin host (`;
/** Tabs these checks opened, closed by the last one. */
const opened = [];

/** Which fixed request a call id is. */
const kindOf = (call) => (call === FIRST ? "timer_set" : ["storage_set", "storage_get", "config_get", "notify"][(call - FIRST) % 4]);

/** The fixture's replies to its fixed requests logged after stderr offset `from`. */
const repliesSince = (from) => stderr.slice(from).split("\n")
  .filter((l) => l.startsWith(LOG) && l.includes('"d":"reply"'))
  .map((l) => JSON.parse(l.slice(LOG.length)))
  .filter((r) => r.call >= FIRST)
  .map((r) => ({ ...r, kind: kindOf(r.call) }));

/** The first reply to a `kind` request since `from` that `test` accepts. */
const replyTo = (kind, from, test = () => true) => waitFor(`a reply to ${kind}`, () =>
  repliesSince(from).find((r) => r.kind === kind && test(r)), 20000);

/** The host named by each load report since `from`, with where its line ends. */
const loadsSince = (from) => {
  const loads = [];
  let at = stderr.indexOf(LOADED, from);
  while (at >= 0) {
    const end = stderr.indexOf("\n", at);
    if (end < 0) break;
    loads.push({ host: stderr.slice(at + LOADED.length, stderr.lastIndexOf(")", end)), end });
    at = stderr.indexOf(LOADED, end);
  }
  return loads;
};

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${cmd.cmd}: ${result}`);
}

/** Opens a tab, which wakes the fixture while it holds tabs.read. */
async function openTab(path) {
  const before = new Set((await uiState()).tabs.map((t) => t.id));
  await ok({ cmd: "open_tab", url: `${origin}${path}` });
  const tab = await waitFor(`tab ${path}`, async () => (await uiState()).tabs.find((t) => !before.has(t.id)));
  opened.push(tab.id);
  return tab;
}

const pluginEntry = async () => (await uiState()).plugins.find((p) => p.id === ID);
/** The capabilities the fixture holds, as the browser's state shows them. */
const granted = async () => (await pluginEntry()).grants.filter((g) => g.granted).map((g) => g.capability).sort();
/**
 * Waits until the fixture holds exactly `list`: a request is judged by the grants of the
 * moment it arrives, so each check starts from the grants it expects.
 */
const holding = (list) => waitFor(`the fixture holding ${list.join(", ") || "nothing"}`, async () => {
  const now = await granted();
  if (JSON.stringify(now) !== JSON.stringify([...list].sort())) throw new Error(`it holds [${now}]`);
  return true;
});
/** Every grant change the browser reported for the fixture, in order. */
const grantLog = () => stderr.split("\n")
  .filter((l) => l.startsWith(`plugin ${ID}: granted `) || l.startsWith(`plugin ${ID}: revoked `))
  .map((l) => l.slice(`plugin ${ID}: `.length));
/** `fn`, whose failure also says every grant change the fixture had until then. */
const withGrantLog = (fn) => async () => {
  try {
    await fn();
  } catch (e) {
    e.message += `\n      grant changes so far: ${grantLog().join(", ") || "none"}`;
    throw e;
  }
};
const settingValue = async (key) => JSON.parse((await pluginEntry()).settings.find((s) => s.key === key).value);
const keptFile = (name) => join(profile, "plugins", ID, name);
const kept = (name) => (existsSync(keptFile(name)) ? JSON.parse(readFileSync(keptFile(name), "utf8")) : null);

export const answeredByGrant = check("a plugin's requests are answered by its grants: notify is refused without one", withGrantLog(async () => {
  await waitFor("the request fixture loaded unpacked", async () => stderr.includes(`plugin ${ID}: loaded unpacked from`), 15000);
  if ((await pluginEntry())?.storage !== "local") throw new Error(`storage: ${JSON.stringify(await pluginEntry())}`);
  await holding([]);
  const mark = stderr.length;
  await ok({ cmd: "plugin_grant", plugin: ID, capability: "tabs.read", granted: true });
  await holding(["tabs.read"]);
  await openTab("/echo?plugin-requests");
  const timer = await replyTo("timer_set", mark);
  if (!timer.result.ok) throw new Error(`timer_set: ${JSON.stringify(timer)}`);
  // A new profile: nothing kept, the settings' defaults.
  const get = await replyTo("storage_get", mark);
  if (get.result.err?.code !== 404) throw new Error(`storage_get on an empty store: ${JSON.stringify(get)}`);
  const config = await replyTo("config_get", mark);
  if (JSON.stringify(config.result.ok?.config) !== JSON.stringify({ greeting: "Hello", loud: false })) {
    throw new Error(`config_get: ${JSON.stringify(config)}`);
  }
  const notify = await replyTo("notify", mark);
  if (notify.result.err?.code !== 403) throw new Error(`notify without the grant: ${JSON.stringify(notify)}`);
  if ((await uiState()).pluginNotices.length) throw new Error("a notice without the grant");
  const set = await replyTo("storage_set", mark);
  if (!set.result.ok) throw new Error(`storage_set: ${JSON.stringify(set)}`);
  // A local store is kept in the profile, 2 s after the change.
  await waitFor("store.json written", () => kept("store.json")?.entries?.some(([key, value]) => key === "seen" && value === true), 10000);
}));

export const notifyAttributed = check("a granted plugin's notice is shown with the plugin's name, behind the browser's own messages in the tray", withGrantLog(async () => {
  // Any delivery after the grant (an event of the tab the check before opened) makes the
  // fixture send a notice, which takes the one-per-10-s window; the new tab's own notice
  // is then refused 429. The first notice the grant let through is the one to check.
  const mark = stderr.length;
  await holding(["tabs.read"]);
  await ok({ cmd: "plugin_grant", plugin: ID, capability: "notify", granted: true });
  await holding(["notify", "tabs.read"]);
  await openTab("/echo?plugin-notify");
  const notify = await replyTo("notify", mark, (r) => r.result.ok || r.result.err?.code !== 403);
  if (!notify.result.ok) throw new Error(`notify with the grant: ${JSON.stringify(notify)}`);
  const notice = await waitFor("the notice in the state", async () => (await uiState()).pluginNotices.find((n) => n.plugin === ID));
  if (notice.name !== "Request fixture" || notice.text !== "Hello from the request fixture") {
    throw new Error(`notice: ${JSON.stringify(notice)}`);
  }
  const shown = await waitFor("the notice shown", () => ui.eval(`(() => {
    const n = document.querySelector('.notice.plugin-notice[data-plugin="${ID}"]');
    return n && { site: n.querySelector(".notice-title")?.textContent, message: n.querySelector(".notice-text")?.textContent };
  })()`));
  if (shown.site !== "Request fixture" || shown.message !== "Hello from the request fixture") {
    throw new Error(`shown: ${JSON.stringify(shown)}`);
  }
  // A message of the browser's own comes in front of it in the tray, which says one more
  // waits; dismissing the message brings the plugin's notice forward.
  await command({ cmd: "new_container_tab", container: 7 });
  const message = await waitFor("the browser's message", () => noticeMatching("Bank"));
  const tray = (await uiState()).noticeOrder.filter((s) => s.placement === "tray").map((s) => `${s.kind}:${s.id}`);
  if (tray.join() !== `notice:${message.id},plugin_notice:${notice.id}`) throw new Error(`the tray holds ${tray.join()}`);
  const front = await waitFor("the message in front", () => ui.eval(`(() => {
    const stack = document.querySelector(".notice-tray .notice-stack:not(.leaving)");
    return stack?.querySelector(".notice.browser-notice") && stack.classList.contains("behind-1") ? stack.innerText : null;
  })()`));
  if (!front.includes("1 more")) throw new Error(`the front card reads ${front}`);
  await command({ cmd: "dismiss_notice", id: message.id });
  await waitFor("the plugin's notice forward", () => ui.eval(`!!document.querySelector('.notice-tray .notice-stack:not(.leaving) .notice.plugin-notice[data-plugin="${ID}"]')`));
  await ok({ cmd: "plugin_notice", id: notice.id, command: null });
  await waitFor("the notice dismissed", async () => !(await uiState()).pluginNotices.length
    && !(await ui.eval(`!!document.querySelector(".notice.plugin-notice:not(.leaving *)")`)));
}));

export const settingsCategory = check("a plugin's settings category renders, refuses an invalid value and changes its config", async () => {
  await ok({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", async () => (await uiState()).settingsOpen && (await ui.eval("!!document.querySelector('.settings')")));
  await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Request fixture")).click(); true`);
  const page = await waitFor("the plugin's category", () => ui.eval(`(() => {
    const area = document.querySelector('.plugin-area[data-plugin="${ID}"]');
    const greeting = document.querySelector('input[aria-label="Greeting"]');
    const labels = [...(area?.querySelectorAll(".setting-label") ?? [])].map((l) => l.textContent);
    return area && greeting && { greeting: greeting.value, labels };
  })()`));
  if (page.greeting !== "Hello") throw new Error(`greeting shown: ${page.greeting}`);
  for (const label of ["State", "Storage", "tabs.read", "notify", "tab.created"]) {
    if (!page.labels.includes(label)) throw new Error(`the browser's area lacks ${label}: ${page.labels}`);
  }

  // Validated in the browser, whatever the page sent: 21 characters are refused.
  await ok({ cmd: "plugin_setting", plugin: ID, key: "greeting", value: JSON.stringify("x".repeat(21)) });
  const refused = await waitFor("the refusal shown", () => ui.eval(`document.querySelector(".settings .setting-error")?.textContent ?? false`));
  if (!(await pluginEntry()).message) throw new Error("no refusal in the state");
  if ((await settingValue("greeting")) !== "Hello") throw new Error(`refused value applied (${refused})`);

  // Typed into the field: kept, and the plugin's next config_get sees it.
  await ui.eval(`(() => {
    const input = document.querySelector('input[aria-label="Greeting"]');
    input.value = "Hi there";
    input.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  })()`);
  await waitFor("the greeting changed", async () => (await settingValue("greeting")) === "Hi there");
  await waitFor("config.json written", () => kept("config.json")?.values?.greeting === "Hi there");
  const mark = stderr.length;
  await openTab("/echo?plugin-config");
  await replyTo("config_get", mark, (r) => r.result.ok?.config?.greeting === "Hi there");

  await ok({ cmd: "plugin_setting", plugin: ID, key: "greeting", value: JSON.stringify("Hello") });
  await waitFor("the greeting put back", async () => (await settingValue("greeting")) === "Hello");
  await ok({ cmd: "set_settings_open", open: false });
  await waitFor("settings closed", async () => !(await uiState()).settingsOpen);
});

export const revokedForbidden = check("revoking a grant turns the plugin's next request into 403", withGrantLog(async () => {
  await ok({ cmd: "plugin_grant", plugin: ID, capability: "notify", granted: false });
  // tabs.read stays, so the new tab below wakes the fixture.
  await holding(["tabs.read"]);
  // Notices the settings check's deliveries caused.
  for (const n of (await uiState()).pluginNotices) await ok({ cmd: "plugin_notice", id: n.id, command: null });
  const mark = stderr.length;
  await openTab("/echo?plugin-revoked-notify");
  const notify = await replyTo("notify", mark);
  if (notify.result.err?.code !== 403) throw new Error(`notify after revoking: ${JSON.stringify(notify)}`);
  if ((await uiState()).pluginNotices.length) throw new Error("a notice after revoking");
}));

export const timerOutlivesHost = check("a plugin's timer wakes it in a new host, and its store outlives the old one", async () => {
  await ok({ cmd: "plugin_grant", plugin: ID, capability: "tabs.read", granted: false });
  for (const id of opened.splice(0)) {
    await ok({ cmd: "close_tab", id });
    await waitFor(`tab ${id} closed`, async () => !(await uiState()).tabs.some((t) => t.id === id));
  }
  const loads = loadsSince(0);
  if (!loads.length) throw new Error("the fixture was never loaded");
  const before = loads[loads.length - 1].host;
  const mark = stderr.length;
  // Unloaded 30 s after its last delivery, the empty host exits 10 s later, and the
  // 60 s timer then loads the fixture in a new host. Nothing else wakes it now.
  const reload = await waitFor("a load in a new host", () => loadsSince(mark).find((l) => l.host !== before), 170000);
  // The delivery that woke it: the timer's (logged once the new instance runs).
  await waitFor("the timer's delivery", () => stderr.slice(reload.end).split("\n")
    .some((l) => l.startsWith(LOG) && l.includes('"d":"timer"')));
  const get = await replyTo("storage_get", reload.end);
  if (JSON.stringify(get.result.ok) !== JSON.stringify({ res: "value", value: true })) {
    throw new Error(`storage_get in the new host: ${JSON.stringify(get)}`);
  }
}, 200000);
