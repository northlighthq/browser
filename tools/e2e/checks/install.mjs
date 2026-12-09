// Installed plugins: a package signed with `devkit` (a copy of the event fixture under
// another id) is installed through its card in Settings, Plugins; its grants show in
// its own settings category, where `plugin_grant` cannot change them, an optional one
// is granted and counted in the audit, and one is revoked; a sensitive grant asks with
// a hold-to-confirm sheet, confirmed by typing its name; later grants of `page.scripts`
// (its scripts name every host) and `page.scripts.main` ask with one each, confirmed
// by holding the control, and only then does its script run in the page's own world;
// its kept package is changed while the browser is stopped
// and the plugin is disabled at the next start; uninstalling deletes its files. The
// demo plugin (fixtures/demo-plugin, uqlock/devkit's demo as its SDK builds it) is
// packed and signed with `devkit`, installed the same way, and its widget placed, drawn
// by its logic and uninstalled. A third package requires `page.scripts` on one host:
// installed, its script runs at once; after a restart it waits, with its script not
// run, until the Passwords keyring is unlocked from the notice that names it, and then
// runs without another restart (ADR 0084).
//
// Order: after the Passwords keyring exists (installing may ask to unlock it) and
// after the unpacked plugin's checks (the capabilities fixture's main-world script,
// which also names /plugin-main.html, is revoked by then). `buildAndInstall`,
// `grantsAndRevoke`, `sensitiveGrantHolds`, `mainWorldGrantHolds`, `offKeepsCategory`
// and `demoPackage` run in one session;
// `installScriptsPlugin` runs in that session too; `tamperWhileStopped` runs between a
// clean exit and a restart; `scriptsWaitForUnlock` runs first after that restart,
// while the Passwords keyring is still locked, and leaves it locked again with that
// plugin uninstalled; `disabledAfterTamper` and `uninstallDeletes` run after it. Each
// leaves the settings closed.
// They need `devkit` (uqlock/devkit; see `authorTool` in lib/harness.mjs).
// Linux only (plugin hosts).

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { origin, redirectFrom, vaultPassword } from "../lib/fixtures.mjs";
import { authorTool, check, command, pluginFixture, profile, sleep, step, stderr, surf, ui, uiState, waitFor } from "../lib/harness.mjs";
import { centerOf, mouse } from "../lib/input.mjs";
import { clickInPasswordCard, passwordCardGone, typeInPasswordCard } from "./passwords.mjs";
import { closePage, openPage } from "./plugin-capabilities.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

const ID = "org.example.e2e.install";
const NAME = "Install fixture";
const demoFixture = resolve(dirname(new URL(import.meta.url).pathname), "../fixtures/demo-plugin");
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
  manifest.capabilities = { required: ["tabs.read"], optional: ["tabs.origins", "credentials.fill", "page.scripts", "page.scripts.main"] };
  // A script for the page's own world: it marks the page, and whether it saw `nl`.
  // Any host (patterns name no IP address), so `page.scripts` asks with a sheet too.
  manifest.contributes = {
    content_scripts: [{ matches: ["*://*/plugin-main.html*"], js: ["scripts/main.js"], world: "MAIN" }],
    // More commands than the card lists inline: it counts them and lists them on request.
    commands: [
      { id: "one", title: "First, with a comma" },
      { id: "two", title: "Second" },
      { id: "three", title: "Third" },
      { id: "four", title: "Fourth" },
    ],
  };
  mkdirSync(join(dir, "scripts"));
  writeFileSync(join(dir, "scripts", "main.js"),
    `document.documentElement.dataset.installedMain = typeof nl === "undefined" ? "no-nl" : "nl";\n`);
  writeFileSync(join(dir, "plugin.json"), JSON.stringify(manifest));
  writeFileSync(join(work, "passphrase"), "a throwaway passphrase for the end-to-end test\n");
  const devkit = authorTool("devkit");
  const run = (...args) => execFileSync(devkit, args, { cwd: work, stdio: ["ignore", "pipe", "pipe"] });
  run("key", "new", "publisher.key", "--passphrase-file", "passphrase");
  run("pack", dir);
  // `pack` names the package after the plugin's id and version.
  const name = readdirSync(work).find((f) => f.startsWith(`${ID}-`));
  if (!name) throw new Error(`devkit pack wrote no package in ${work}`);
  packageFile = join(work, name);
  run("sign", "--key", "publisher.key", packageFile, "--passphrase-file", "passphrase");
}

/** Opens Settings on a page of its Plugins section: the installed plugins ("plugins"), or
 * installing one ("add-plugins"). */
export async function openPlugins(page = "plugins") {
  await ok({ cmd: "set_settings_open", open: true });
  await openSettingsPage(page);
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
  // A scrim dims what is behind the card.
  const scrim = await ui.call(() => {
    const b = getComputedStyle(document.querySelector(".plugin-install-backdrop")).backgroundColor;
    // The alpha is the computed colour's last number: after "/" (color()) or a fourth comma (rgba()).
    const a = b.match(/\/\s*([\d.]+)(%?)\s*\)$/) ?? b.match(/^rgba\((?:[^,]+,){3}\s*([\d.]+)()\)$/);
    return { b, alpha: a ? Number(a[1]) / (a[2] ? 100 : 1) : /^(rgb|color)\(/.test(b) ? 1 : 0 };
  });
  if (!(scrim.alpha >= 0.3)) throw new Error(`no scrim behind the card: ${JSON.stringify(scrim)}`);
  // Four commands are counted; their names show when the count is opened, each one.
  const adds = () => ui.eval(`(() => { const d = document.querySelector(".plugin-card .plugin-adds details");
    return d && { summary: d.querySelector("summary").innerText.trim(), open: d.open, names: [...d.querySelectorAll("li")].map((li) => li.innerText.trim()).filter(Boolean) }; })()`);
  const closed = await adds();
  if (closed?.summary !== "4 commands" || closed.open || closed.names.length) throw new Error(`the card's commands: ${JSON.stringify(closed)}`);
  await ui.eval(`document.querySelector(".plugin-card .plugin-adds details summary").click(), 1`);
  const opened = await waitFor("the commands listed", async () => { const a = await adds(); return a?.open && a; });
  if (JSON.stringify(opened.names) !== JSON.stringify(["First, with a comma", "Second", "Third", "Fourth"])) throw new Error(`the commands listed: ${JSON.stringify(opened.names)}`);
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

/** The hold-to-confirm sheet's text, or null while none is shown. */
const holdSheet = () => ui.eval(`document.querySelector(".plugin-hold")?.innerText ?? null`);

/** Presses the sheet's control with the mouse for `ms` and releases it. */
async function holdControl(ms) {
  const at = await centerOf(ui, "#plugin-hold");
  if (!at) throw new Error("the sheet has no control");
  await mouse("mouseMoved", at.x, at.y);
  await mouse("mousePressed", at.x, at.y);
  await sleep(ms);
  await mouse("mouseReleased", at.x, at.y);
}

/** What the installed plugin's main-world script left on /plugin-main.html. */
const mainMark = (page) => page.eval(`JSON.stringify({
  marked: document.documentElement.dataset.installedMain ?? null,
  loaded: document.readyState === "complete" && !!document.getElementById("m"),
})`).then(JSON.parse);

async function reloadMain(page) {
  await page.send("Page.reload", { ignoreCache: true });
  await waitFor("reloaded", async () => (await mainMark(page)).loaded);
}

/** Waits for the sheet, then holds its control: the browser arms it three seconds
 * after the sheet is shown, by its own clock, and once its text was scrolled to its
 * end. A press shorter than the hold first: the sheet stays and nothing is refused. */
async function confirmByHolding(capability) {
  await waitFor("the sheet", holdSheet);
  const shown = Date.now();
  await ui.eval(`(() => { const t = document.querySelector(".plugin-hold-text"); t.scrollTop = t.scrollHeight;
    t.dispatchEvent(new Event("scroll")); return 1; })()`);
  await waitFor("the control armed", () => ui.eval(`document.querySelector("#plugin-hold")?.disabled === false`));
  await sleep(Math.max(0, shown + 3500 - Date.now()));
  await holdControl(600);
  await sleep(800);
  if (!(await holdSheet())) throw new Error("a short press ended the sheet");
  const refused = await ui.eval(`document.querySelector(".plugin-hold .plugin-refusal")?.innerText ?? null`);
  if (refused) throw new Error(`the short press was refused instead of being too short: ${refused}`);
  if ((await consent()).grants[capability] !== false) throw new Error(`a short press granted ${capability}`);
  await holdControl(2400);
  await unlockIfAsked(async () => (await consent())?.grants[capability] === true);
  await waitFor(`${capability} granted`, async () => (await consent())?.grants[capability] === true, 15000);
}

export const mainWorldGrantHolds = check("later grants of page.scripts on every site and of page.scripts.main ask with a sheet held for two seconds, and only then does the script run in the page", tidy(async () => {
  let opened = null;
  try {
    opened = await openPage(`${origin}/plugin-main.html`);
    await openCategory();
    // Its category says which grants ask with a sheet.
    const notes = await ui.eval(`JSON.stringify(Object.fromEntries([...document.querySelectorAll('.plugin-area[data-plugin="${ID}"] .plugin-grant')]
      .map((g) => [g.dataset.capability, g.querySelector(".setting-note").innerText])))`).then(JSON.parse);
    for (const [capability, holds] of [["page.scripts", true], ["page.scripts.main", true], ["tabs.origins", false]]) {
      if (notes[capability]?.includes("asks with a hold to confirm") !== holds) throw new Error(`the notes: ${JSON.stringify(notes)}`);
    }
    // Its scripts name every host, so page.scripts asks with a sheet; cancelled,
    // nothing is granted.
    await toggle("page.scripts");
    const sheet = await waitFor("the sheet for page.scripts", holdSheet);
    if (!sheet.includes(`Let ${NAME} run its scripts on every site?`) || !sheet.includes("responsible")) throw new Error(`the sheet: ${sheet}`);
    await ui.eval(`[...document.querySelectorAll(".plugin-hold .plugin-card-actions button")].find((b) => b.textContent.trim() === "Cancel").click(), 1`);
    await waitFor("the sheet gone", async () => (await holdSheet()) === null);
    await sleep(500);
    if ((await consent()).grants["page.scripts"] !== false) throw new Error("granted though the sheet was cancelled");
    // Asked again and held. page.scripts alone does not run scripts for the page's own world.
    await toggle("page.scripts");
    await confirmByHolding("page.scripts");
    await closeSettings();
    await sleep(500);
    await reloadMain(opened.page);
    await sleep(1500);
    if ((await mainMark(opened.page)).marked !== null) throw new Error("its main-world script ran with page.scripts alone");
    // page.scripts.main has a sheet of its own.
    await openCategory();
    await toggle("page.scripts.main");
    const main = await waitFor("the sheet for page.scripts.main", holdSheet);
    if (!main.includes(`Let ${NAME} run scripts inside the pages' own code?`)) throw new Error(`the sheet: ${main}`);
    await confirmByHolding("page.scripts.main");
    const record = JSON.parse(readFileSync(join(profile, "plugins", "installed.json"), "utf8")).plugins.find((p) => p.id === ID);
    for (const capability of ["page.scripts", "page.scripts.main"]) {
      if (!record.grants.includes(capability)) throw new Error(`${capability} not recorded: ${JSON.stringify(record.grants)}`);
    }
    await closeSettings();
    // Its script runs in the page's own world from the next document, and saw no `nl`.
    const seen = await waitFor("the script ran in the page", async () => {
      await reloadMain(opened.page);
      return waitFor("its mark", async () => (await mainMark(opened.page)).marked, 3000).catch(() => null);
    }, 20000);
    if (seen !== "no-nl") throw new Error(`in the page's own world: ${seen}`);
    // Revoked without a sheet: the next document runs nothing.
    await openCategory();
    await toggle("page.scripts.main");
    await waitFor("page.scripts.main revoked", async () => (await consent())?.grants["page.scripts.main"] === false);
    if (await holdSheet()) throw new Error("revoking asked with a sheet");
    await closeSettings();
    await sleep(500);
    await reloadMain(opened.page);
    await sleep(1500);
    const after = (await mainMark(opened.page)).marked;
    if (after !== null) throw new Error(`still runs once revoked: ${after}`);
  } finally {
    await openCategory().catch(() => {});
    for (const capability of ["page.scripts.main", "page.scripts"]) {
      if ((await consent().catch(() => null))?.grants[capability]) {
        await toggle(capability);
        await waitFor(`${capability} revoked`, async () => (await consent())?.grants[capability] === false).catch(() => {});
      }
    }
    if (opened) await closePage(opened).catch(() => {});
  }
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
  const devkit = authorTool("devkit");
  const dir = mkdtempSync(join(tmpdir(), "e2e-install-demo-"));
  try {
    writeFileSync(join(dir, "passphrase"), "a throwaway passphrase for the demo package\n");
    const run = (...args) => execFileSync(devkit, args, { cwd: dir, stdio: ["ignore", "pipe", "pipe"] });
    run("key", "new", "publisher.key", "--passphrase-file", "passphrase");
    run("pack", demoFixture, "--out", "demo.nlplugin");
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

const SCRIPTS = "org.example.e2e.scripts";
const SCRIPTS_NAME = "Scripts fixture";
/** The page its script marks: the fixture server under a host name of its own, since
 * match patterns name no IP address and a pattern for every host asks with a sheet. */
const scriptsPage = () => `http://${redirectFrom}:${new URL(origin).port}/plugin-main.html`;
/** Its entry in the Plugins category as drawn. */
const scriptsEntry = () =>
  ui.eval(`(() => { const p = document.querySelector('.plugin-page[data-plugin="${SCRIPTS}"]'); if (!p) return null;
    return { state: p.dataset.state, text: p.innerText }; })()`);
/** What its script left on the page, once the page has loaded. */
const scriptsMark = (page) => page.eval(`JSON.stringify({
  marked: document.documentElement.dataset.scriptsFixture ?? null,
  loaded: document.readyState === "complete" && !!document.getElementById("m"),
})`).then(JSON.parse);

export const installScriptsPlugin = check("a plugin requiring page.scripts on one host installs through its card and its script runs at once", tidy(async () => {
  const devkit = authorTool("devkit");
  const dir = mkdtempSync(join(tmpdir(), "e2e-install-scripts-"));
  let opened = null;
  try {
    const plugin = join(dir, "plugin");
    cpSync(pluginFixture, plugin, { recursive: true });
    rmSync(join(plugin, "logic.wat"), { force: true });
    const manifest = JSON.parse(readFileSync(join(plugin, "plugin.json"), "utf8"));
    manifest.id = SCRIPTS;
    manifest.name = SCRIPTS_NAME;
    manifest.capabilities = { required: ["page.scripts"], optional: ["tabs.read"] };
    // In its own isolated world; the mark is on the page's element, which the page sees.
    manifest.contributes = { content_scripts: [{ matches: [`*://${redirectFrom}/plugin-main.html*`], js: ["scripts/mark.js"] }] };
    mkdirSync(join(plugin, "scripts"));
    writeFileSync(join(plugin, "scripts", "mark.js"), `document.documentElement.dataset.scriptsFixture = "ran";\n`);
    writeFileSync(join(plugin, "plugin.json"), JSON.stringify(manifest));
    writeFileSync(join(dir, "passphrase"), "a throwaway passphrase for the scripts package\n");
    const run = (...args) => execFileSync(devkit, args, { cwd: dir, stdio: ["ignore", "pipe", "pipe"] });
    run("key", "new", "publisher.key", "--passphrase-file", "passphrase");
    run("pack", plugin, "--out", "scripts.nlplugin");
    run("sign", "--key", "publisher.key", "scripts.nlplugin", "--passphrase-file", "passphrase");
    await openPlugins();
    await ok({ cmd: "plugins", action: { do: "open", path: join(dir, "scripts.nlplugin") } });
    const card = await waitFor("the install card", () => ui.eval(`document.querySelector(".plugin-card")?.innerText ?? null`), 15000);
    if (!card.includes(`Install ${SCRIPTS_NAME}?`)) throw new Error(`the card: ${card}`);
    await waitFor("Install armed", () => ui.eval(`document.querySelector("#plugin-install")?.disabled === false`));
    await ui.eval(`document.querySelector("#plugin-install").click(), 1`);
    if (await holdSheet()) throw new Error("a pattern for one host asked with a sheet");
    await unlockIfAsked(async () => (await scriptsEntry())?.state === "on");
    await waitFor("the plugin on", async () => (await scriptsEntry())?.state === "on", 15000);
    await closeSettings();
    // It held its grant from the start: the seal was checked this session.
    opened = await openPage(scriptsPage());
    await waitFor("its mark", async () => (await scriptsMark(opened.page)).marked === "ran", 15000);
  } finally {
    rmSync(dir, { recursive: true, force: true });
    if (opened) await closePage(opened).catch(() => {});
  }
}));

export const scriptsWaitForUnlock = check("after a restart a plugin holding page.scripts runs no script until the Passwords keyring is unlocked, then runs it without a restart", tidy(async () => {
  let opened = null;
  try {
    if (!existsSync(join(profile, "plugins", SCRIPTS))) throw new Error("the scripts fixture is not installed, so this proves nothing");
    // The keyring is locked after the restart: the plugin waits, and says why.
    await openPlugins();
    const entry = await waitFor("its entry", async () => {
      const e = await scriptsEntry();
      return e?.state === "waiting" ? e : null;
    }, 15000);
    if (!entry.text.includes("saved passwords to be unlocked")) throw new Error(`its entry: ${entry.text}`);
    await closeSettings();
    const state = await uiState();
    if (!state.pluginsWaiting.includes(SCRIPTS_NAME)) throw new Error(`the notice's names: ${JSON.stringify(state.pluginsWaiting)}`);
    if (!state.noticeOrder.some((s) => s.kind === "plugins_waiting" && s.placement === "tray")) {
      throw new Error(`no notice in the tray: ${JSON.stringify(state.noticeOrder)}`);
    }
    // Its script does not run.
    opened = await openPage(scriptsPage());
    await sleep(3000);
    await reloadPage(opened.page);
    await sleep(2000);
    const before = (await scriptsMark(opened.page)).marked;
    if (before !== null) throw new Error(`its script ran before the unlock: ${before}`);
    // Unlock from the notice: its button when the tray shows it in front, otherwise the
    // command that button sends.
    const clicked = await ui.eval(`(() => { const b = [...document.querySelectorAll(".plugins-waiting button")].find((x) => x.textContent.trim() === "Unlock");
      if (!b) return false; b.click(); return true; })()`);
    if (!clicked) await ok({ cmd: "plugins", action: { do: "unlock_waiting" } });
    // The vault card: on the surface, or in its sheet in the sidebar with the settings
    // closed.
    await waitFor("the unlock card", async () =>
      (await surf.eval(`document.querySelectorAll(".password-card:not(.closing) input").length === 1`)) ||
      ui.eval(`document.querySelectorAll(".password-sheet:not(.closing) input").length === 1`), 15000);
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await passwordCardGone();
    await waitFor("no plugin waiting", async () => (await uiState()).pluginsWaiting.length === 0, 15000);
    // It starts once the seal was checked, without a restart.
    const seen = await waitFor("its script ran", async () => {
      await reloadPage(opened.page);
      return waitFor("its mark", async () => (await scriptsMark(opened.page)).marked, 3000).catch(() => null);
    }, 20000);
    if (seen !== "ran") throw new Error(`its mark: ${seen}`);
    await openPlugins();
    await waitFor("its entry on", async () => (await scriptsEntry())?.state === "on");
  } finally {
    if (opened) await closePage(opened).catch(() => {});
    // The checks after this one find the keyring locked, as the restart left it, and
    // no plugin of this check.
    await openPlugins().catch(() => {});
    await ui.eval(`document.querySelector('.plugin-page[data-plugin="${SCRIPTS}"] .plugin-uninstall')?.click(), 1`).catch(() => {});
    await waitFor("the confirmation", () => ui.eval(`!!document.querySelector('.plugin-page[data-plugin="${SCRIPTS}"] .plugin-uninstall-confirm')`)).catch(() => {});
    await ui.eval(`document.querySelector('.plugin-page[data-plugin="${SCRIPTS}"] .plugin-uninstall-confirm')?.click(), 1`).catch(() => {});
    await waitFor("the scripts fixture uninstalled", () => !existsSync(join(profile, "plugins", SCRIPTS))).catch(() => {});
    await ok({ cmd: "passwords", action: { do: "lock" } }).catch(() => {});
  }
}));

async function reloadPage(page) {
  await page.send("Page.reload", { ignoreCache: true });
  await waitFor("reloaded", async () => (await scriptsMark(page)).loaded);
}
