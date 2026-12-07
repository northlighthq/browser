// Marketplaces (ADR 0039): a marketplace built with `marketmaker` (a copy of the event
// fixture under another id, packed and signed with `devkit` by a throwaway publisher
// key, listed in an index signed by a throwaway marketplace key) is served by the HTTPS fixture. It is
// refused with a wrong fingerprint, added with the right one through the form, browsed
// without fetching again, and its plugin installed through the install card, which
// says it comes from a third-party marketplace; an old copy of its index served on
// Refresh is refused, and so is a redirect, which is not followed. After a restart it
// is still listed and nothing was fetched at start-up; it is then removed.
//
// Order: after the install checks (the Passwords keyring exists; installing may ask to
// unlock it). `addBrowseInstall` uninstalls the plugin it installed; `notFetchedAtStart`
// runs after a restart and removes the marketplace. Each leaves the settings closed.
// They need `devkit` and `marketmaker` (see `authorTool` in lib/harness.mjs).
// Linux only (plugin hosts).

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { certProblem, marketplace, secure } from "../lib/fixtures.mjs";
import { authorTool, check, pluginFixture, profile, ui, waitFor } from "../lib/harness.mjs";
import { closeSettings, openPlugins, unlockIfAsked } from "./install.mjs";

const ID = "org.example.e2e.market";
const NAME = "Market fixture";
const MARKET = "E2E plugins";
/** The throwaway directory with the keys, the plugin's copy and the marketplace. */
let work = null;
/** The marketplace key's fingerprint, and another key's. */
let fingerprint = null;
let wrongFingerprint = null;
/** The index and signature as `marketplace init` wrote them (serial 1). */
let firstIndex = null;
/** Requests logged when the checks before the restart ended. */
let loggedAtRestart = null;

const base = () => `${secure}/marketplace/`;

function buildMarketplace() {
  work = mkdtempSync(join(tmpdir(), "e2e-market-"));
  const tool = (name) => {
    const path = authorTool(name);
    return (...args) => execFileSync(path, args, { cwd: work, stdio: ["ignore", "pipe", "pipe"] }).toString();
  };
  const run = tool("devkit");
  const maker = tool("marketmaker");
  writeFileSync(join(work, "passphrase"), "a throwaway passphrase for the end-to-end test\n");
  const pass = ["--passphrase-file", "passphrase"];
  maker("key", "new", "market.key", ...pass);
  run("key", "new", "publisher.key", ...pass);
  const show = (key) => /fingerprint: (\S+)/.exec(maker("key", "show", key))[1];
  fingerprint = show("market.key");
  wrongFingerprint = show("publisher.key");
  const dir = join(work, "plugin");
  cpSync(pluginFixture, dir, { recursive: true });
  rmSync(join(dir, "logic.wat"), { force: true });
  const manifest = JSON.parse(readFileSync(join(dir, "plugin.json"), "utf8"));
  manifest.id = ID;
  manifest.name = NAME;
  manifest.capabilities = { required: ["tabs.read"], optional: [] };
  writeFileSync(join(dir, "plugin.json"), JSON.stringify(manifest));
  run("pack", dir);
  const name = readdirSync(work).find((f) => f.startsWith(`${ID}-`));
  if (!name) throw new Error(`devkit pack wrote no package in ${work}`);
  run("sign", "--key", "publisher.key", name, ...pass);
  const market = join(work, "market");
  maker("init", market, "--name", MARKET, "--key", "market.key", ...pass);
  firstIndex = {
    index: readFileSync(join(market, "index.json")),
    signature: readFileSync(join(market, "index.json.sig")),
  };
  maker("add", market, name, "--key", "market.key", ...pass);
  maker("check", market, "--fingerprint", fingerprint);
  marketplace.dir = market;
  marketplace.overrides.clear();
}

/** The marketplaces as drawn: each row's URL, name and text, and the open view. */
const drawn = () =>
  ui.eval(`(() => ({
    rows: [...document.querySelectorAll(".marketplaces .marketplace")].map((r) => ({ url: r.dataset.url, official: r.dataset.official, text: r.innerText })),
    view: (() => { const v = document.querySelector(".marketplace-view"); if (!v) return null;
      return { url: v.dataset.url, text: v.innerText,
        plugins: [...v.querySelectorAll(".listed-plugin")].map((p) => ({ id: p.dataset.plugin, button: p.querySelector(".listed-install").innerText.trim(),
          disabled: p.querySelector(".listed-install").disabled })) }; })(),
    error: document.querySelector(".marketplace-error")?.innerText ?? null,
    busy: document.querySelector(".marketplace-busy")?.innerText ?? null }))()`);

/** Fills the add form with `url` and `key` and submits it. */
async function addThroughForm(url, key) {
  await ui.eval(`document.querySelector("#marketplace-add").click(), 1`);
  await waitFor("the add form", () => ui.eval(`!!document.querySelector(".marketplace-form")`));
  await ui.eval(`(() => { const f = document.querySelector(".marketplace-form");
    for (const [name, value] of [["marketplace_url", ${JSON.stringify(url)}], ["marketplace_fingerprint", ${JSON.stringify(key)}]]) {
      const i = f.querySelector(\`input[name="\${name}"]\`); i.value = value; i.dispatchEvent(new Event("input", { bubbles: true })); }
    f.requestSubmit(); return 1; })()`);
}

/** Clicks `selector` inside the row or view of the marketplace at `url`. */
const clickIn = (scope, url, selector) =>
  ui.eval(`(() => { const s = [...document.querySelectorAll(${JSON.stringify(scope)})].find((e) => e.dataset.url === ${JSON.stringify(url)});
    const b = s?.querySelector(${JSON.stringify(selector)}); if (!b || b.disabled) return false; b.click(); return true; })()`);

/** Requests logged since `from` that carried a cookie or a referrer. */
const leaky = (from) => marketplace.log.slice(from).filter((r) => r.headers.cookie || r.headers.referer);

/** Closes a card a failed check left open, and the settings. */
async function putBack() {
  await ui.eval(`[...document.querySelectorAll(".plugin-install-backdrop .plugin-card-actions button")].find((b) => b.textContent.trim() === "Cancel")?.click(), 1`);
  await closeSettings();
}

const tidy = (body) => async () => {
  try {
    await body();
  } finally {
    await putBack();
  }
};

export const addBrowseInstall = check("a third-party marketplace is added with its fingerprint, browsed and installed from through the card", tidy(async () => {
  if (!secure) throw new Error(certProblem);
  buildMarketplace();
  await openPlugins("add-plugins");
  const start = await waitFor("the official marketplace listed", async () => {
    const d = await drawn();
    return d.rows.some((r) => r.official === "yes") ? d : null;
  });
  const official = start.rows.find((r) => r.official === "yes");
  if (!official.text.includes("not available")) throw new Error(`the official marketplace has no key yet but reads: ${official.text}`);
  if (marketplace.log.length > 0) throw new Error(`the marketplace was fetched before the user acted: ${JSON.stringify(marketplace.log.map((r) => r.path))}`);

  // A fingerprint that is not the marketplace key's: refused, and nothing is added.
  await addThroughForm(base(), wrongFingerprint);
  const refused = await waitFor("the refusal", async () => (await drawn()).error);
  if (!refused.includes("not the fingerprint given")) throw new Error(`refusal: ${refused}`);
  if ((await drawn()).rows.some((r) => r.url === base())) throw new Error("a marketplace with a wrong fingerprint was added");

  // The right one, through the same form: listed, and its plugins shown.
  await ui.eval(`document.querySelector(".marketplace-form input[name=marketplace_fingerprint]").value = ${JSON.stringify(fingerprint)}, 1`);
  await ui.eval(`document.querySelector(".marketplace-form").requestSubmit(), 1`);
  const added = await waitFor("the marketplace added and open", async () => {
    const d = await drawn();
    return d.rows.some((r) => r.url === base()) && d.view?.url === base() ? d : null;
  }, 15000);
  const row = added.rows.find((r) => r.url === base());
  if (!row.text.includes(MARKET) || !row.text.includes(fingerprint)) throw new Error(`row: ${row.text}`);
  if (!added.view.text.includes("third-party")) throw new Error(`view: ${added.view.text}`);
  const listed = added.view.plugins.find((p) => p.id === ID);
  if (!listed || listed.button !== "Install") throw new Error(`listed: ${JSON.stringify(added.view.plugins)}`);
  const paths = marketplace.log.map((r) => r.path);
  if (JSON.stringify(paths) !== JSON.stringify(["index.json", "index.json.sig", "index.json", "index.json.sig"])) {
    throw new Error(`requests while adding: ${JSON.stringify(paths)}`);
  }
  if (leaky(0).length > 0) throw new Error("a marketplace request carried a cookie or referrer");
  const records = JSON.parse(readFileSync(join(profile, "plugins", "marketplaces.json"), "utf8"));
  if (!records.marketplaces.some((m) => m.url === base() && m.serial === 2)) throw new Error(`marketplaces.json: ${JSON.stringify(records)}`);

  // Opened again this session: drawn from the index already checked, no request.
  const before = marketplace.log.length;
  await ui.eval(`document.querySelector(".marketplace-close").click(), 1`);
  await waitFor("the view closed", async () => (await drawn()).view === null);
  if (!(await clickIn(".marketplace", base(), ".marketplace-browse"))) throw new Error("no Browse button");
  await waitFor("the view again", async () => (await drawn()).view?.url === base());
  if (marketplace.log.length !== before) throw new Error("opening the marketplace again fetched it again");

  // Installing: one package request, then the card naming the marketplace.
  await ui.eval(`document.querySelector('.listed-plugin[data-plugin="${ID}"] .listed-install').click(), 1`);
  const card = await waitFor("the install card", () => ui.eval(`document.querySelector(".plugin-card")?.innerText ?? null`), 15000);
  for (const expected of [`Install ${NAME}?`, "third-party marketplace", new URL(secure).host, MARKET, "have not reviewed"]) {
    if (!card.includes(expected)) throw new Error(`the card lacks ${JSON.stringify(expected)}: ${card}`);
  }
  const downloads = marketplace.log.slice(before).map((r) => r.path);
  if (downloads.length !== 1 || !downloads[0].startsWith(`packages/${ID}/${ID}-`)) throw new Error(`requests while installing: ${JSON.stringify(downloads)}`);
  await waitFor("Install armed", () => ui.eval(`document.querySelector("#plugin-install")?.disabled === false`));
  await ui.eval(`document.querySelector("#plugin-install").click(), 1`);
  // The installed plugins are on the page next to the marketplaces.
  await openPlugins();
  const state = () => ui.eval(`document.querySelector('.plugin-page[data-plugin="${ID}"]')?.dataset.state ?? null`);
  await unlockIfAsked(async () => (await state()) === "on");
  await waitFor("the plugin installed and on", async () => (await state()) === "on", 15000);
  await openPlugins("add-plugins");
  await waitFor("the listed plugin marked installed", async () => {
    const p = (await drawn()).view?.plugins.find((x) => x.id === ID);
    return p?.button === "Installed" && p.disabled;
  });

  // A host serving the older index (serial 1, validly signed) is refused on Refresh,
  // and the marketplace's plugins are no longer shown.
  marketplace.overrides.set("index.json", firstIndex.index);
  marketplace.overrides.set("index.json.sig", firstIndex.signature);
  if (!(await clickIn(".marketplace-view", base(), ".marketplace-refresh"))) throw new Error("no Refresh button");
  const rollback = await waitFor("the rollback refused", async () => (await drawn()).error);
  if (!rollback.includes("older than serial 2")) throw new Error(`refusal: ${rollback}`);
  if ((await drawn()).view !== null) throw new Error("a refused index is still shown");
  // A signature that does not match the index.
  marketplace.overrides.set("index.json", readFileSync(join(marketplace.dir, "index.json")));
  marketplace.overrides.set("index.json.sig", Buffer.alloc(64, 7));
  if (!(await clickIn(".marketplace", base(), ".marketplace-browse"))) throw new Error("no Browse button");
  // The rollback's refusal stays drawn until the new answer replaces it.
  const forged = await waitFor("the forged signature refused", async () => {
    const error = (await drawn()).error;
    return error && error !== rollback ? error : null;
  });
  if (!forged.includes("does not verify")) throw new Error(`refusal: ${forged}`);
  marketplace.overrides.clear();
  // Shown again from the real index; then Refresh meets a redirect, even to a valid
  // copy on the same host, which ends the request: its target is never fetched.
  if (!(await clickIn(".marketplace", base(), ".marketplace-browse"))) throw new Error("no Browse button");
  await waitFor("the view again", async () => (await drawn()).view?.url === base());
  const beforeRedirect = marketplace.log.length;
  marketplace.redirects.set("index.json", "moved/index.json");
  marketplace.overrides.set("moved/index.json", readFileSync(join(marketplace.dir, "index.json")));
  if (!(await clickIn(".marketplace-view", base(), ".marketplace-refresh"))) throw new Error("no Refresh button");
  const redirected = await waitFor("the redirect refused", async () => {
    const error = (await drawn()).error;
    return error && error !== forged ? error : null;
  });
  const followed = marketplace.log.slice(beforeRedirect).map((r) => r.path);
  marketplace.redirects.clear();
  marketplace.overrides.clear();
  if (followed.some((p) => p.startsWith("moved/"))) throw new Error(`the redirect was followed: ${JSON.stringify(followed)}`);
  if (!followed.includes("index.json")) throw new Error(`the index was not asked for: ${JSON.stringify(followed)}`);
  if (!redirected.includes("redirect")) throw new Error(`refusal: ${redirected}`);
  if ((await drawn()).view !== null) throw new Error("the marketplace is still shown after its index was redirected");
  if (leaky(0).length > 0) throw new Error("a marketplace request carried a cookie or referrer");

  // Uninstalled again; the marketplace stays for the check after the restart.
  await openPlugins();
  await ui.eval(`document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-uninstall').click(), 1`);
  await waitFor("the confirmation", () => ui.eval(`!!document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-uninstall-confirm')`));
  await ui.eval(`document.querySelector('.plugin-page[data-plugin="${ID}"] .plugin-uninstall-confirm').click(), 1`);
  await waitFor("the plugin uninstalled", () => !existsSync(join(profile, "plugins", ID)));
  // Nothing fetches the marketplace from here until the check after the restart.
  loggedAtRestart = marketplace.log.length;
}));

export const notFetchedAtStart = check("an added marketplace stays listed after a restart and is not fetched at start-up", tidy(async () => {
  if (loggedAtRestart === null) throw new Error("the marketplace checks before the restart did not run");
  await openPlugins("add-plugins");
  await waitFor("the marketplace still listed", async () => (await drawn()).rows.some((r) => r.url === base()));
  if (marketplace.log.length !== loggedAtRestart) {
    throw new Error(`requests at start-up: ${JSON.stringify(marketplace.log.slice(loggedAtRestart).map((r) => r.path))}`);
  }
  if (!(await clickIn(".marketplace", base(), ".marketplace-remove"))) throw new Error("no Remove button");
  await waitFor("the marketplace removed", async () => !(await drawn()).rows.some((r) => r.url === base()));
  await waitFor("marketplaces.json without it", () => !readFileSync(join(profile, "plugins", "marketplaces.json"), "utf8").includes(base()));
  if (marketplace.log.length !== loggedAtRestart) throw new Error("removing the marketplace fetched it");
  marketplace.dir = null;
  rmSync(work, { recursive: true, force: true });
  work = null;
}));
