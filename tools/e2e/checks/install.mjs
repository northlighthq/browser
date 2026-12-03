// Installed plugins: a package signed with `devkit` (a copy of the event fixture under
// another id) is installed through its card in Settings, Plugins; its grants show in
// its own settings category, where `plugin_grant` cannot change them, an optional one
// is granted and counted in the audit, and one is revoked; a sensitive grant asks with
// a hold-to-confirm sheet; its kept package is changed while the browser is stopped
// and the plugin is disabled at the next start; uninstalling deletes its files. The
// demo plugin (`examples/plugins/demo-counter`) is built with `devkit build`, signed,
// installed the same way, and its widget placed, drawn by its logic and uninstalled.
//
// Order: after the Passwords keyring exists (installing may ask to unlock it) and
// after the unpacked plugin's checks. `buildAndInstall`, `grantsAndRevoke`,
// `sensitiveGrantHolds`, `offKeepsCategory` and `demoPackage` run in one session;
// `tamperWhileStopped` runs between a clean exit and a restart; `disabledAfterTamper`
// and `uninstallDeletes` run after that restart. Each leaves the settings closed.
// `demoPackage` needs the JavaScript SDK's dependencies (`npm --prefix sdk/js ci`).
// Linux only (plugin hosts).

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { origin, vaultPassword } from "../lib/fixtures.mjs";
import { binary, check, command, pluginFixture, profile, sleep, step, stderr, surf, ui, uiState, waitFor } from "../lib/harness.mjs";
import { clickInPasswordCard, passwordCardGone, typeInPasswordCard } from "./passwords.mjs";

const ID = "org.example.e2e.install";
const NAME = "Install fixture";
const devkit = join(dirname(binary), "devkit");
const repository = resolve(dirname(new URL(import.meta.url).pathname), "../../..");
/** The throwaway directory with the key, the plugin's copy and its package. */
let work = null;
let packageFile = null;
/** Whether the kept package was changed while the browser was stopped. */
let tampered = false;
/** Tabs these checks opened. */
const opened = [];

const LOG = `plugin ${ID} log info: `;
const createdSince = (from) =>
  stderr
    .slice(from)
    .split("\n")
    .filter((l) => l.startsWith(LOG) && l.includes('"d":"events"'))
    .flatMap((l) => JSON.parse(l.slice(LOG.length)).events)
    .filter((e) => e.kind === "tab.created");

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${JSON.stringify(cmd)}: ${result}`);
}

async function openTab(path) {
  const before = new Set((await uiState()).tabs.map((t) => t.id));
  await ok({ cmd: "open_tab", url: `${origin}${path}` });
  const tab = await waitFor(`tab ${path}`, async () => (await uiState()).tabs.find((t) => !before.has(t.id)));
  opened.push(tab.id);
}

async function closeOpened() {
  for (const id of opened.splice(0)) await ok({ cmd: "close_tab", id });
}

/** Signs a copy of the event fixture with a throwaway key, as a publisher would. */
function buildPackage() {
  work = mkdtempSync(join(tmpdir(), "e2e-install-"));
  const dir = join(work, "plugin");
  cpSync(pluginFixture, dir, { recursive: true });
  // The text form of the module is the fixture's source, not a package file.
  rmSync(join(dir, "logic.wat"), { force: true });
  const manifest = JSON.parse(readFileSync(join(dir, "plugin.json"), "utf8"));
  manifest.id = ID;
  manifest.name = NAME;
  manifest.capabilities = { required: ["tabs.read"], optional: ["tabs.origins", "credentials.fill"] };
  writeFileSync(join(dir, "plugin.json"), JSON.stringify(manifest));
  writeFileSync(join(work, "passphrase"), "a throwaway passphrase for the end-to-end test\n");
  const run = (...args) => execFileSync(devkit, args, { cwd: work, stdio: ["ignore", "pipe", "pipe"] });
  run("key", "new", "publisher.key", "--passphrase-file", "passphrase");
  run("pack", dir);
  // `pack` names the package after the plugin's id and version.
  const name = readdirSync(work).find((f) => f.startsWith(`${ID}-`));
  if (!name) throw new Error(`devkit pack wrote no package in ${work}`);
  packageFile = join(work, name);
  run("sign", "--key", "publisher.key", packageFile, "--passphrase-file", "passphrase");
}

/** Opens Settings on its Plugins category. */
export async function openPlugins() {
  await ok({ cmd: "set_settings_open", open: true });
  await waitFor("the Plugins category", () =>
    ui.eval(`(() => { const b = [...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Plugins"));
      if (!b) return false; b.click(); return !!document.querySelector(".plugins-category"); })()`),
  );
}

export const closeSettings = () => ok({ cmd: "set_settings_open", open: false });

/** The plugin's entry in the Plugins category as drawn: its state and reason. */
const page = () =>
  ui.eval(`(() => { const p = document.querySelector('.plugin-page[data-plugin="${ID}"]'); if (!p) return null;
    return { state: p.dataset.state, text: p.innerText }; })()`);

/** Opens the plugin's own category from its entry in the Plugins category. */
async function openCategory() {
  await openPlugins();
  await waitFor("the link to its category", () =>
    ui.eval(`(() => { const b = document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-open-category');
      if (!b) return false; b.click(); return true; })()`),
  );
  await waitFor("its consent in the browser's area", () =>
    ui.eval(`!!document.querySelector('.plugin-area[data-plugin="${ID}"] .plugin-consent')`),
  );
}

/** Its grants, its audit counts and the shown refusal, in its category. */
const consent = () =>
  ui.eval(`(() => { const a = document.querySelector('.plugin-area[data-plugin="${ID}"] .plugin-consent'); if (!a) return null;
    return { grants: Object.fromEntries([...a.querySelectorAll(".plugin-grant")].map((g) => [g.dataset.capability, g.querySelector("input").checked])),
      audit: Object.fromEntries([...a.querySelectorAll(".plugin-audit")].map((r) => [r.dataset.capability, r.innerText])),
      refusal: a.querySelector(".plugin-refusal")?.innerText ?? null }; })()`);

/** Clicks the switch of `capability` in its category. */
const toggle = (capability) =>
  ui.eval(`document.querySelector('.plugin-area[data-plugin="${ID}"] .plugin-grant[data-capability="${capability}"] input').click(), 1`);

/** Closes a card or sheet a failed check left open, and the settings. */
async function putBack() {
  await ui.eval(`[...document.querySelectorAll(".plugin-install-backdrop .plugin-card-actions button")].find((b) => b.textContent.trim() === "Cancel")?.click(), 1`);
  await closeSettings();
}

/** Runs `body` and leaves the settings closed whether it passed or not. */
const tidy = (body) => async () => {
  try {
    await body();
  } finally {
    await putBack();
  }
};

/** Unlocks the Passwords keyring through the card an action opened, if it opened one. */
export async function unlockIfAsked(done) {
  const asked = await waitFor("installed, or the unlock card", async () => {
    if (await done()) return "done";
    const card = await surf.eval(`document.querySelectorAll(".password-card:not(.closing) input").length === 1`);
    return card ? "asked" : null;
  }, 15000);
  if (asked === "asked") {
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await passwordCardGone();
  }
}

export const buildAndInstall = check("a signed package installs through its card and runs with its required grant", tidy(async () => {
  buildPackage();
  await openPlugins();
  await ok({ cmd: "plugins", action: { do: "open", path: packageFile } });
  const card = await waitFor("the install card", () => ui.eval(`document.querySelector(".plugin-card")?.innerText ?? null`), 15000);
  for (const expected of [`Install ${NAME}?`, "required", "optional, asked later", "is new to this browser"]) {
    if (!card.includes(expected)) throw new Error(`the card lacks ${JSON.stringify(expected)}: ${card}`);
  }
  // Install is armed only after the card was on screen a moment.
  await waitFor("Install armed", () => ui.eval(`document.querySelector("#plugin-install")?.disabled === false`));
  await ui.eval(`document.querySelector("#plugin-install").click(), 1`);
  await unlockIfAsked(async () => (await page())?.state === "on");
  await waitFor("the plugin on its page", async () => (await page())?.state === "on", 15000);
  const records = readFileSync(join(profile, "plugins", "installed.json"), "utf8");
  if (!records.includes(ID)) throw new Error(`installed.json does not list ${ID}`);
  if (!existsSync(join(profile, "plugins", ID, "0.1.0.package"))) throw new Error("the package was not kept");
  // The browser keeps its own copy: the key and passphrase are needed no longer.
  rmSync(work, { recursive: true, force: true });
  work = null;
  await closeSettings();
  const mark = stderr.length;
  await openTab("/echo?installed-plugin");
  await waitFor("a tab.created delivery to the installed plugin", () => createdSince(mark).length > 0, 15000);
  await closeOpened();
}));

export const grantsAndRevoke = check("its grants show in its category, are audited, and revoking one stops its events", tidy(async () => {
  await openCategory();
  const before = await waitFor("its grants", async () => (await consent())?.grants);
  if (before["tabs.read"] !== true || before["tabs.origins"] !== false) throw new Error(`grants: ${JSON.stringify(before)}`);
  // The developer's switch is for unpacked plugins only: an installed plugin's grants
  // change by consent.
  const refusedFrom = stderr.length;
  await ok({ cmd: "plugin_grant", plugin: ID, capability: "tabs.origins", granted: true });
  await waitFor("plugin_grant refused", () => stderr.slice(refusedFrom).includes(`plugin ${ID} is installed; its grants change only`));
  if ((await consent()).grants["tabs.origins"] !== false) throw new Error("plugin_grant granted an installed plugin a capability");
  // An optional High grant, given in its category: the origins it then reads are counted.
  await toggle("tabs.origins");
  await waitFor("tabs.origins granted", async () => (await consent())?.grants["tabs.origins"] === true);
  await closeSettings();
  const audited = stderr.length;
  await openTab("/echo?audited-installed");
  await waitFor("a tab.created delivery with its origin", () => createdSince(audited).some((e) => JSON.stringify(e).includes(origin)), 15000);
  await closeOpened();
  await openCategory();
  const audit = await waitFor("the audit count", async () => (await consent())?.audit["tabs.origins"]);
  if (!/[1-9]\d* this session/.test(audit)) throw new Error(`audit: ${audit}`);
  await toggle("tabs.origins");
  await waitFor("tabs.origins revoked", async () => (await consent())?.grants["tabs.origins"] === false);
  await toggle("tabs.read");
  await waitFor("tabs.read revoked", async () => (await consent())?.grants["tabs.read"] === false);
  const records = JSON.parse(readFileSync(join(profile, "plugins", "installed.json"), "utf8"));
  if (records.plugins.find((p) => p.id === ID).grants.includes("tabs.read")) throw new Error("the revoked grant is still recorded");
  await closeSettings();
  const mark = stderr.length;
  await openTab("/echo?revoked-installed");
  await sleep(2500);
  if (createdSince(mark).length > 0) throw new Error("a revoked plugin still received tab.created");
  await closeOpened();
}));

export const sensitiveGrantHolds = check("a sensitive grant asks with a hold-to-confirm sheet and is sealed", tidy(async () => {
  await openCategory();
  await toggle("credentials.fill");
  // A sensitive grant is kept only in the Passwords keyring that the passwords checks
  // set up; without one the browser refuses, and the refusal says so.
  const sheet = await waitFor("the hold-to-confirm sheet", async () => {
    const refused = (await consent())?.refusal;
    if (refused) throw new Error(`refused: ${refused}`);
    return ui.eval(`document.querySelector(".plugin-hold")?.innerText ?? null`);
  });
  if (!sheet.includes("responsible")) throw new Error(`the sheet: ${sheet}`);
  // Typing a look-alike of the name is refused; the name itself confirms.
  const typeName = (text) =>
    ui.eval(`(() => { const f = document.querySelector("#plugin-hold-name"); if (!f || f.disabled) return false;
      f.value = ${JSON.stringify(text)}; f.dispatchEvent(new Event("input", { bubbles: true }));
      f.form.requestSubmit(); return true; })()`);
  // A sheet taller than its box arms only once it was scrolled to its end.
  await ui.eval(`(() => { const t = document.querySelector(".plugin-hold-text"); t.scrollTop = t.scrollHeight;
    t.dispatchEvent(new Event("scroll")); return 1; })()`);
  // The last letter is Cyrillic. Until the browser arms the sheet it refuses for that
  // reason instead, so this types again until the refusal is about the name.
  const refusal = () => ui.eval(`document.querySelector(".plugin-hold .plugin-refusal")?.innerText ?? null`);
  let why = null;
  for (let attempt = 0; attempt < 10 && !why?.includes("does not match"); attempt++) {
    if (attempt > 0) await sleep(500);
    if (!(await typeName("Install fixturе"))) continue;
    why = await waitFor("the browser's answer", refusal, 3000).catch(() => null);
  }
  if (!why?.includes("does not match")) {
    const seen = await ui.eval(`(() => { const f = document.querySelector("#plugin-hold-name");
      return JSON.stringify({ field: f ? { disabled: f.disabled, value: f.value } : null,
        sheet: document.querySelector(".plugin-hold")?.innerText ?? null }); })()`);
    throw new Error(`the look-alike was not refused for its name: ${why}; ${seen}; grants ${JSON.stringify((await consent())?.grants)}`);
  }
  if (!(await typeName(NAME))) throw new Error("the name field is not available");
  await unlockIfAsked(async () => (await consent())?.grants["credentials.fill"] === true);
  await waitFor("credentials.fill granted", async () => (await consent())?.grants["credentials.fill"] === true, 15000);
  if (!existsSync(join(profile, "plugins", ID, "grants.sealed"))) throw new Error("the sensitive grant was not sealed");
  if (readFileSync(join(profile, "plugins", "installed.json"), "utf8").includes("credentials.fill")) {
    throw new Error("a sensitive grant was written in plain text");
  }
  await closeSettings();
}));

/** Turns the plugin on or off from its entry in Settings, Plugins, and waits for it. */
async function setOn(on) {
  await openPlugins();
  await waitFor("its on switch", () =>
    ui.eval(`(() => { const s = document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-enabled');
      if (!s) return false; if (s.checked !== ${on}) s.click(); return true; })()`),
  );
  await waitFor(on ? "the plugin on" : "the plugin off", async () => (await page())?.state === (on ? "on" : "off"), 15000);
}

export const offKeepsCategory = check("a turned-off plugin keeps its category, where its grants still change", tidy(async () => {
  await setOn(false);
  await openCategory();
  const state = await ui.eval(`document.querySelector('.plugin-area[data-plugin="${ID}"] .plugin-state')?.dataset.state ?? null`);
  if (state !== "off") throw new Error(`its category says ${state}`);
  await toggle("tabs.origins");
  await waitFor("tabs.origins granted while off", async () => (await consent())?.grants["tabs.origins"] === true);
  const recorded = () => JSON.parse(readFileSync(join(profile, "plugins", "installed.json"), "utf8")).plugins.find((p) => p.id === ID);
  await waitFor("the grant recorded", () => recorded().grants.includes("tabs.origins"));
  await toggle("tabs.origins");
  await waitFor("tabs.origins revoked while off", async () => (await consent())?.grants["tabs.origins"] === false);
  await waitFor("the revocation recorded", () => !recorded().grants.includes("tabs.origins"));
  await setOn(true);
  await closeSettings();
}));

const DEMO = "org.example.demo.counter";

export const demoPackage = check("the demo plugin built with devkit installs from its signed package and draws its widget", tidy(async () => {
  const sdk = join(repository, "sdk", "js");
  if (!existsSync(join(sdk, "node_modules", "esbuild"))) {
    throw new Error("the JavaScript SDK's dependencies are not installed: run npm --prefix sdk/js ci");
  }
  const dir = mkdtempSync(join(tmpdir(), "e2e-install-demo-"));
  try {
    // The demo's committed build is left behind: devkit build makes it again.
    cpSync(join(repository, "examples", "plugins", "demo-counter"), join(dir, "demo"), {
      recursive: true,
      filter: (from) => !from.endsWith("/build"),
    });
    writeFileSync(join(dir, "passphrase"), "a throwaway passphrase for the demo package\n");
    const run = (...args) => execFileSync(devkit, args, { cwd: dir, stdio: ["ignore", "pipe", "pipe"] });
    run("build", "demo", "--sdk", sdk);
    run("key", "new", "publisher.key", "--passphrase-file", "passphrase");
    run("pack", "demo/dist", "--out", "demo.nlplugin");
    run("sign", "--key", "publisher.key", "demo.nlplugin", "--passphrase-file", "passphrase");
    await openPlugins();
    await ok({ cmd: "plugins", action: { do: "open", path: join(dir, "demo.nlplugin") } });
    const card = await waitFor("the install card", () => ui.eval(`document.querySelector(".plugin-card")?.innerText ?? null`), 15000);
    if (!card.includes("Install Demo counter?")) throw new Error(`the card: ${card}`);
    await waitFor("Install armed", () => ui.eval(`document.querySelector("#plugin-install")?.disabled === false`));
    await ui.eval(`document.querySelector("#plugin-install").click(), 1`);
    const demoState = () => ui.eval(`document.querySelector('.plugin-page[data-plugin="${DEMO}"]')?.dataset.state ?? null`);
    await unlockIfAsked(async () => (await demoState()) === "on");
    await waitFor("the demo on its page", async () => (await demoState()) === "on", 15000);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  await closeSettings();
  await waitFor("the library offers its counter", async () =>
    (await uiState()).pluginWidgets.library.find((o) => o.plugin === DEMO && o.widget === "counter")?.available);
  await ok({ cmd: "place_plugin_widget", plugin: DEMO, widget: "counter", placement: "sidebar.top", size: "s" });
  const copy = (await waitFor("the copy in the state", async () =>
    (await uiState()).pluginWidgets.widgets.find((w) => w.plugin === DEMO && w.widget === "counter"))).instanceKey;
  // Its logic, from the signed package, draws the copy; an installed plugin has no
  // development badge.
  const drawn = await waitFor("the counter drawn", () =>
    ui.eval(`(() => { const f = document.querySelector('.plugin-frame[data-instance="${copy}"]'); if (!f) return null;
      const t = f.querySelector(".plugin-body .cm-text")?.textContent ?? "";
      return t.startsWith("Count") ? { text: t, development: !!f.querySelector(".plugin-frame-dev") } : null; })()`), 15000);
  if (drawn.text !== "Count: 0" || drawn.development) throw new Error(`the copy: ${JSON.stringify(drawn)}`);
  await ok({ cmd: "remove_plugin_widget", instance_key: copy });
  await openPlugins();
  await ui.eval(`document.querySelector('.plugin-page[data-plugin="${DEMO}"] .plugin-uninstall').click(), 1`);
  await waitFor("the confirmation", () => ui.eval(`!!document.querySelector('.plugin-page[data-plugin="${DEMO}"] .plugin-uninstall-confirm')`));
  await ui.eval(`document.querySelector('.plugin-page[data-plugin="${DEMO}"] .plugin-uninstall-confirm').click(), 1`);
  await waitFor("the demo uninstalled", () => !existsSync(join(profile, "plugins", DEMO)));
  await closeSettings();
}));

// Not a check: changes one byte of the kept package while the browser is stopped. A
// step's failure ends the run, so without an installed package it changes nothing and
// the check after the restart fails instead.
export const tamperWhileStopped = step(() => {
  const file = join(profile, "plugins", ID, "0.1.0.package");
  if (!existsSync(file)) return;
  const bytes = readFileSync(file);
  bytes[bytes.length - 1] ^= 1;
  writeFileSync(file, bytes);
  tampered = true;
});

export const disabledAfterTamper = check("a package changed outside the browser is disabled at the next start with the reason", tidy(async () => {
  if (!tampered) throw new Error("no package was installed and changed, so this proves nothing");
  await waitFor("the reason in the log", () => stderr.includes(`${ID} was changed outside the browser and has been disabled`), 15000);
  await openPlugins();
  const shown = await waitFor("the plugin disabled", async () => {
    const p = await page();
    return p?.state === "disabled" ? p : null;
  });
  if (!shown.text.includes("changed outside the browser")) throw new Error(`its page: ${shown.text}`);
  await closeSettings();
}));

export const uninstallDeletes = check("uninstalling deletes the plugin's files and record", tidy(async () => {
  await openPlugins();
  await waitFor("its page", async () => (await page()) !== null);
  await ui.eval(`document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-uninstall').click(), 1`);
  await waitFor("the confirmation", () => ui.eval(`!!document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-uninstall-confirm')`));
  await ui.eval(`document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-uninstall-confirm').click(), 1`);
  await waitFor("its page gone", async () => (await page()) === null);
  await waitFor("its directory deleted", () => !existsSync(join(profile, "plugins", ID)));
  await waitFor("its record removed", () => !readFileSync(join(profile, "plugins", "installed.json"), "utf8").includes(ID));
  await closeSettings();
}));
