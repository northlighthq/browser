// What plugins add to the browser beyond widgets: context menu entries, filter lists,
// request rules, page scripts and themes, with the capabilities fixture plugin
// (tools/e2e/fixtures/capabilities-plugin, loaded with --load-plugin on every launch).
// The plugin logs every delivery as "plugin <id> log info: delivery <json>".
//
// Order: anywhere after the window is up. Each check closes the tabs it opened and
// revokes what it granted; the menu checks need /menu.html of the fixture server. Linux
// only (plugin hosts).

import { origin } from "../lib/fixtures.mjs";
import { targets, waitFor, Session, check, ui, uiState, command, stderr, capabilitiesPluginId } from "../lib/harness.mjs";
import { centerOf, rightClick } from "../lib/input.mjs";
import { findItem, labelsOf, openMenu, menuClosed, surfaceAway, chooseItem } from "../lib/surface.mjs";

const LOG = `plugin ${capabilitiesPluginId} log info: delivery `;

/** The deliveries the plugin logged since `from`, parsed. */
const deliveriesSince = (from) => stderr.slice(from).split("\n")
  .filter((l) => l.startsWith(LOG))
  .map((l) => JSON.parse(l.slice(LOG.length)));

/** The command deliveries since `from`, once there is one for `command`. */
const commandSince = (from, name) => waitFor(`a ${name} command delivery`, () =>
  deliveriesSince(from).find((d) => d.d === "command" && d.command === name), 15000);

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${cmd.cmd}: ${result}`);
  return result;
}

/** Opens `url` in a new tab (a private one with `privately`) and its DevTools session. */
async function openPage(url, privately = false) {
  const active = async () => { const s = await uiState(); return s.tabs.find((t) => t.id === s.active); };
  if (privately) {
    await ok({ cmd: "new_private_tab" });
    await waitFor("private tab active", async () => (await active())?.session.kind === "private");
    await ok({ cmd: "navigate", input: url });
  } else {
    await ok({ cmd: "open_tab", url });
  }
  const tab = await waitFor(`${url} shown`, async () => { const t = await active(); return t?.url === url && t; });
  const target = await waitFor(`${url} target`, async () => (await targets()).find((x) => x.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
  return { tab, page };
}

async function closePage({ tab, page }) {
  page.close();
  await ok({ cmd: "close_tab", id: tab.id });
  await waitFor(`tab ${tab.id} closed`, async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
}

const fixtureEntries = (items) => labelsOf(items).filter((l) => l.startsWith("Fixture:") || l === "Capabilities fixture");

export const menuEntryDelivers = check("a plugin's menu entry appears after the browser's and delivers only what it receives", async () => {
  const opened = await openPage(`${origin}/menu.html`);
  try {
    const { page } = opened;
    // A link: the entry is in its own section, last, and the command gets the link's
    // address and nothing it did not declare (no page address, no tab).
    let mark = stderr.length;
    await rightClick(page, await centerOf(page, "#l"));
    let menu = await openMenu("link");
    const labels = labelsOf(menu.items);
    if (labels[labels.length - 1] !== "Fixture: save link") throw new Error(`not last: ${JSON.stringify(labels)}`);
    if (menu.items[menu.items.length - 2]?.kind !== "separator") throw new Error("no section of its own");
    await chooseItem(menu, "Fixture: save link");
    await surfaceAway();
    let delivery = await commandSince(mark, "save-link");
    const context = delivery.context;
    if (context["link.url"] !== `${origin}/two.html`) throw new Error(`link: ${JSON.stringify(delivery)}`);
    if (Object.keys(context).some((k) => k !== "link.url")) throw new Error(`more than declared: ${JSON.stringify(context)}`);
    if (typeof delivery.gesture !== "string" || !delivery.gesture) throw new Error("no gesture token");

    // A selection: the full selected text.
    mark = stderr.length;
    await page.eval("getSelection().selectAllChildren(document.getElementById('p')); true");
    await rightClick(page, await centerOf(page, "#p"));
    menu = await openMenu("selection");
    if (findItem(menu.items, "Fixture: save link")) throw new Error("the link entry in a selection menu");
    await chooseItem(menu, "Fixture: quote");
    await surfaceAway();
    delivery = await commandSince(mark, "quote");
    if (JSON.stringify(delivery.context) !== JSON.stringify({ "selection.text": "plain words" })) {
      throw new Error(`selection: ${JSON.stringify(delivery.context)}`);
    }
    await page.eval("getSelection().removeAllRanges(); true");

    // The tab's own menu in the sidebar: the tab and its address.
    mark = stderr.length;
    const id = opened.tab.id;
    await ui.eval(`document.querySelector('.tab[data-id="${id}"]').dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, clientX: 40, clientY: 200 })); true`);
    menu = await openMenu("tab");
    await chooseItem(menu, "Fixture: note tab");
    await surfaceAway();
    delivery = await commandSince(mark, "tab-note");
    if (delivery.context["tab.id"] !== id || delivery.context["page.url"] !== `${origin}/menu.html`) {
      throw new Error(`tab: ${JSON.stringify(delivery.context)}`);
    }
  } finally {
    await closePage(opened);
  }
});

export const noMenuEntryInPrivateTabs = check("a private tab's menus show no plugin entry", async () => {
  const opened = await openPage(`${origin}/menu.html`, true);
  try {
    const { page } = opened;
    await rightClick(page, await centerOf(page, "#l"));
    let menu = await openMenu("link");
    if (fixtureEntries(menu.items).length) throw new Error(`plugin entries: ${JSON.stringify(labelsOf(menu.items))}`);
    await command({ cmd: "close_menu", menu: menu.token });
    await menuClosed();
    await surfaceAway();
    const id = opened.tab.id;
    await ui.eval(`document.querySelector('.tab[data-id="${id}"]').dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, clientX: 40, clientY: 200 })); true`);
    menu = await openMenu("tab");
    if (fixtureEntries(menu.items).length) throw new Error(`plugin entries: ${JSON.stringify(labelsOf(menu.items))}`);
    await command({ cmd: "close_menu", menu: menu.token });
    await menuClosed();
    await surfaceAway();
  } finally {
    await closePage(opened);
  }
});
