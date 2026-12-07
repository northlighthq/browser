// What plugins add to the browser beyond widgets: context menu entries, filter lists,
// request rules, page scripts and themes, with the capabilities fixture plugin
// (tools/e2e/fixtures/capabilities-plugin, loaded with --load-plugin on every launch).
// The plugin logs every delivery as "plugin <id> log info: delivery <json>".
//
// Order: anywhere after the window is up. Each check closes the tabs it opened and
// revokes what it granted; the menu checks need /menu.html of the fixture server. The
// pause check resumes the plugin on 127.0.0.1 and settings.json keeps no pause. Linux
// only (plugin hosts).

import { origin, loginUrl, loginUser, loginPassword, redirectFrom, redirectLanding, secure } from "../lib/fixtures.mjs";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { targets, waitFor, Session, check, ui, surf, uiState, command, stderr, sleep, capabilitiesPluginId, profile, atRest, allTargets } from "../lib/harness.mjs";
import { centerOf, rightClick, leftClick } from "../lib/input.mjs";
import { drawnPassword, clickInPasswordCard, passwordCardGone, newProtectedContainer } from "./passwords.mjs";
import { findItem, labelsOf, openMenu, menuClosed, surfaceAway, chooseItem, drawnCard, cardClosed } from "../lib/surface.mjs";

const LOG = `plugin ${capabilitiesPluginId} log info: delivery `;

/** The deliveries the plugin logged since `from`, parsed. */
const deliveriesSince = (from) => stderr.slice(from).split("\n")
  .filter((l) => l.startsWith(LOG))
  .map((l) => JSON.parse(l.slice(LOG.length)));

/**
 * The downloads of the first download list the plugin received since `from`, once all
 * its pages were logged (the fixture logs a long list in pages, `"page": [n, pages]`,
 * since a log line is cut at 2,000 characters); `null` until then.
 */
const downloadListSince = (from) => {
  const replies = deliveriesSince(from).filter((d) => d.d === "reply" && d.result?.ok?.res === "downloads");
  if (!replies.length) return null;
  const pages = replies.filter((d) => d.call === replies[0].call);
  if (pages.length < pages[0].page[1]) return null;
  return pages.sort((a, b) => a.page[0] - b.page[0]).flatMap((d) => d.result.ok.downloads);
};

/** The command deliveries since `from`, once there is one for `command`. */
const commandSince = (from, name) => waitFor(`a ${name} command delivery`, () =>
  deliveriesSince(from).find((d) => d.d === "command" && d.command === name), 15000);

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${cmd.cmd}: ${result}`);
  return result;
}

/** Opens `url` in a new tab (a private one with `privately`) and its DevTools session. */
export async function openPage(url, privately = false) {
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

export async function closePage({ tab, page }) {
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

/** What /plugin-lists.html sees: whether each ping loads, the header the server got,
 * and whether the element the list hides is shown. */
const listState = (page) => page.eval(`(async () => {
  const ping = (path) => fetch(path + "?" + Math.random(), { cache: "no-store" })
    .then(() => "loaded", () => "blocked");
  const header = await fetch("/e2e-echo-header?" + Math.random(), { cache: "no-store" })
    .then((r) => r.text(), () => "failed");
  return JSON.stringify({ list: await ping("/e2e-plugin-ping"), rule: await ping("/e2e-rule-ping"), header,
    hidden: getComputedStyle(document.getElementById("plugin-hidden")).display === "none",
    shown: getComputedStyle(document.getElementById("plugin-shown")).display !== "none" });
})()`).then(JSON.parse);

const listStateIs = (page, what, test) => waitFor(what, async () => {
  const state = await listState(page);
  return test(state) && state;
}, 15000);

async function reload(page) {
  await page.send("Page.reload", { ignoreCache: true });
  await waitFor("reloaded", () => page.eval("document.readyState === 'complete' && !!document.getElementById('plugin-hidden')"));
}

const grant = (capability, granted) =>
  ok({ cmd: "plugin_grant", plugin: capabilitiesPluginId, capability, granted });
const switchList = (key, on) => ok({ cmd: "plugin_list", plugin: capabilitiesPluginId, key, on });

export const pluginListBlocksOnlyWhenOn = check("a plugin's filter list blocks and hides only when granted and turned on", async () => {
  const opened = await openPage(`${origin}/plugin-lists.html`);
  const { page } = opened;
  try {
    let state = await listState(page);
    if (state.list !== "loaded" || state.hidden) throw new Error(`before any grant: ${JSON.stringify(state)}`);
    // Granted but off: lists start off.
    await grant("shield.lists", true);
    await new Promise((r) => setTimeout(r, 500));
    state = await listState(page);
    if (state.list !== "loaded") throw new Error(`a list that is off blocked: ${JSON.stringify(state)}`);
    const listed = (await uiState()).plugins.find((p) => p.id === capabilitiesPluginId)?.lists ?? [];
    const entry = listed.find((l) => l.key === "lists/e2e");
    if (!entry || entry.on || !entry.granted) throw new Error(`the category shows ${JSON.stringify(listed)}`);
    // On: its request is blocked, and after a reload its element hidden.
    await switchList("lists/e2e", true);
    await listStateIs(page, "the list's ping blocked", (s) => s.list === "blocked");
    await reload(page);
    state = await listStateIs(page, "the list's element hidden", (s) => s.hidden);
    if (!state.shown) throw new Error(`the list hid more than its element: ${JSON.stringify(state)}`);
    // Revoked: nothing of it applies, though it is still on.
    await grant("shield.lists", false);
    await listStateIs(page, "the ping loads once revoked", (s) => s.list === "loaded");
    await reload(page);
    await listStateIs(page, "the element shown once revoked", (s) => !s.hidden);
  } finally {
    await switchList("lists/e2e", false).catch(() => {});
    await grant("shield.lists", false).catch(() => {});
    await closePage(opened);
  }
});

export const pluginRulesApplyWhileGranted = check("a plugin's request rules block and set headers while granted and on", async () => {
  const opened = await openPage(`${origin}/plugin-lists.html`);
  const { page } = opened;
  try {
    let state = await listState(page);
    if (state.rule !== "loaded" || state.header !== "none") throw new Error(`before any grant: ${JSON.stringify(state)}`);
    // Granted: the rule file is on as its manifest says.
    await grant("page.rules", true);
    state = await listStateIs(page, "the rule's ping blocked", (s) => s.rule === "blocked");
    if (state.header !== "yes") throw new Error(`the header rule did not apply: ${JSON.stringify(state)}`);
    if (state.list !== "loaded") throw new Error(`the rules blocked the list's ping: ${JSON.stringify(state)}`);
    // Off: nothing of it applies.
    await switchList("rules/e2e-rules", false);
    state = await listStateIs(page, "the rule's ping loads when off", (s) => s.rule === "loaded");
    if (state.header !== "none") throw new Error(`the header stayed: ${JSON.stringify(state)}`);
    // On again, then revoked: nothing applies.
    await switchList("rules/e2e-rules", true);
    await listStateIs(page, "the rule's ping blocked again", (s) => s.rule === "blocked");
    await grant("page.rules", false);
    state = await listStateIs(page, "the rule's ping loads once revoked", (s) => s.rule === "loaded");
    if (state.header !== "none") throw new Error(`the header stayed once revoked: ${JSON.stringify(state)}`);
  } finally {
    await switchList("rules/e2e-rules", true).catch(() => {});
    await grant("page.rules", false).catch(() => {});
    await closePage(opened);
  }
});

export const noListsOrRulesInPrivateTabs = check("a plugin's filter list and request rules never apply in private tabs", async () => {
  await grant("shield.lists", true);
  await grant("page.rules", true);
  await switchList("lists/e2e", true);
  const normal = await openPage(`${origin}/plugin-lists.html`);
  let opened;
  try {
    // Both apply in an ordinary tab, so their absence below is the private tab's.
    await listStateIs(normal.page, "the list and rules applying", (s) => s.list === "blocked" && s.rule === "blocked");
    opened = await openPage(`${origin}/plugin-lists.html`, true);
    const state = await listState(opened.page);
    if (state.list !== "loaded" || state.rule !== "loaded" || state.header !== "none" || state.hidden) {
      throw new Error(`applied in a private tab: ${JSON.stringify(state)}`);
    }
  } finally {
    if (opened) await closePage(opened);
    await closePage(normal);
    await switchList("lists/e2e", false).catch(() => {});
    await grant("shield.lists", false).catch(() => {});
    await grant("page.rules", false).catch(() => {});
  }
});

/** Navigates the active tab to `url` and waits until it shows a page of the fixture
 * servers; returns the address the tab ends at. */
async function landing(url) {
  await ok({ cmd: "navigate", input: url });
  const shown = await waitFor(`${url} loaded`, async () => {
    const s = await uiState();
    const tab = s.tabs.find((t) => t.id === s.active);
    return tab && !tab.loading && /^Fixture (Not Redirected|Redirect Landing)$/.test(tab.title) && tab;
  }, 15000);
  return shown.url;
}

export const pluginRedirectsOnlyFromItsSitesWhileGranted = check("a plugin's redirect to a fixed https address applies only from its listed site, only with page.redirect, and never in private tabs", async () => {
  if (!secure) throw new Error("the HTTPS fixture did not start (openssl missing?), so the redirect's target cannot be served");
  const from = `http://${redirectFrom}:${new URL(origin).port}/e2e-redirect-me`;
  const opened = await openPage(`${origin}/plugin-lists.html`);
  let privately;
  try {
    // Rules granted, but not page.redirect: a redirect to another site does not apply.
    await grant("page.rules", true);
    let at = await landing(from);
    if (at !== from) throw new Error(`redirected without page.redirect: ${at}`);
    // Granted: from its listed site the tab lands on the fixed address.
    await grant("page.redirect", true);
    at = await landing(from);
    if (at !== redirectLanding) throw new Error(`not redirected once granted: ${at}`);
    // Not from a site it does not list.
    at = await landing(`${origin}/e2e-redirect-me`);
    if (at !== `${origin}/e2e-redirect-me`) throw new Error(`redirected from an unlisted site: ${at}`);
    // Never in a private tab.
    privately = await openPage(`${origin}/plugin-lists.html`, true);
    at = await landing(from);
    if (at !== from) throw new Error(`redirected in a private tab: ${at}`);
    await closePage(privately);
    privately = undefined;
    await ok({ cmd: "activate", id: opened.tab.id, focus: true });
    await waitFor("its tab active again", async () => (await uiState()).active === opened.tab.id);
    // Revoked: gone at once.
    await grant("page.redirect", false);
    at = await landing(from);
    if (at !== from) throw new Error(`redirected once revoked: ${at}`);
  } finally {
    if (privately) await closePage(privately).catch(() => {});
    await grant("page.redirect", false).catch(() => {});
    await grant("page.rules", false).catch(() => {});
    await closePage(opened).catch(() => {});
  }
});

/** Selects `theme` as the text of /menu.html's paragraph and chooses "Fixture: apply
 * theme", whose command makes the plugin ask for the theme of that id; the answer the
 * plugin got (`{ok: ...}` or `{err: {code, detail}}`). */
async function applyThroughMenu(page, theme) {
  const mark = stderr.length;
  await page.eval(`(() => { const p = document.getElementById("p"); p.textContent = ${JSON.stringify(theme)};
    getSelection().selectAllChildren(p); return true; })()`);
  await rightClick(page, await centerOf(page, "#p"));
  const menu = await openMenu("selection");
  await chooseItem(menu, "Fixture: apply theme");
  await surfaceAway();
  await commandSince(mark, "apply-theme");
  const call = await waitFor("theme_apply sent", () => {
    const sent = stderr.slice(mark).match(/sent theme_apply as call (\d+)/);
    return sent && Number(sent[1]);
  }, 15000);
  const reply = await waitFor("its answer", () =>
    deliveriesSince(mark).find((d) => d.d === "reply" && d.call === call), 15000);
  await page.eval("getSelection().removeAllRanges(); true");
  return reply.result;
}

const FIXTURE_THEME = "org.example.e2e.capabilities.night";

export const pluginAppliesOnlyItsOwnTheme = check("a plugin applies its own theme only while granted, and never another's", async () => {
  const before = (await uiState()).theme.id;
  const opened = await openPage(`${origin}/menu.html`);
  const { page } = opened;
  const refusedWith = (result, code, what) => {
    if (result.err?.code !== code) throw new Error(`${what}: ${JSON.stringify(result)}`);
  };
  try {
    // Not granted: refused, the theme stays.
    refusedWith(await applyThroughMenu(page, FIXTURE_THEME), 403, "applied without the grant");
    if ((await uiState()).theme.id !== before) throw new Error("the theme changed without the grant");
    await grant("theme.apply", true);
    // Another plugin's theme and a built-in one: refused as not its own, whether or not
    // they exist; an own id that is not in the gallery: not found.
    for (const other of ["builtin.ember", "org.example.e2e.night", "org.example.e2e.capabilitiesx.night"]) {
      refusedWith(await applyThroughMenu(page, other), 403, `applied ${other}`);
    }
    refusedWith(await applyThroughMenu(page, `${FIXTURE_THEME}-missing`), 404, "applied a theme it does not have");
    if ((await uiState()).theme.id !== before) throw new Error("a refused theme was applied");
    // Its own: applied and in the gallery.
    const result = await applyThroughMenu(page, FIXTURE_THEME);
    if (result.ok?.res !== "done") throw new Error(`its own theme: ${JSON.stringify(result)}`);
    await waitFor("its theme in use", async () => (await uiState()).theme.id === FIXTURE_THEME);
    // Revoked: refused again; the user's choice stays the user's.
    await command({ cmd: "choose_theme", id: before });
    await waitFor("the theme back", async () => (await uiState()).theme.id === before);
    await grant("theme.apply", false);
    refusedWith(await applyThroughMenu(page, FIXTURE_THEME), 403, "applied once revoked");
    if ((await uiState()).theme.id !== before) throw new Error("the theme changed once revoked");
  } finally {
    await grant("theme.apply", false).catch(() => {});
    await command({ cmd: "choose_theme", id: before }).catch(() => {});
    await closePage(opened);
  }
});

/** The colour of /plugin-lists.html's styled element: the fixture's style sheet sets it
 * to rgb(1, 2, 3). */
const styledColour = (page) =>
  page.eval(`getComputedStyle(document.getElementById("plugin-styled")).color`);
const STYLED = "rgb(1, 2, 3)";

export const pluginStylesApplyWhileGranted = check("a plugin's style sheet changes matching pages only while granted, and never private tabs", async () => {
  const opened = await openPage(`${origin}/plugin-lists.html`);
  const { page } = opened;
  let privately;
  try {
    if ((await styledColour(page)) === STYLED) throw new Error("styled before any grant");
    // Granted: pages that start from now on get it.
    await grant("page.styles", true);
    await waitFor("the style applied after a reload", async () => {
      await reload(page);
      return (await styledColour(page)) === STYLED;
    }, 15000);
    // Not in a private tab.
    privately = await openPage(`${origin}/plugin-lists.html`, true);
    if ((await styledColour(privately.page)) === STYLED) throw new Error("styled in a private tab");
    await closePage(privately);
    privately = undefined;
    // Revoked: gone from the next document.
    await grant("page.styles", false);
    await reload(page);
    if ((await styledColour(page)) === STYLED) throw new Error("still styled once revoked");
  } finally {
    if (privately) await closePage(privately);
    await grant("page.styles", false).catch(() => {});
    await closePage(opened);
  }
});

/** What the main world of `page` sees of the content script. */
const scriptView = (page) => page.eval(`JSON.stringify({
  ran: document.documentElement.dataset.pluginScript ?? null,
  reply: document.documentElement.dataset.pluginReply ?? null,
  worldGlobal: typeof window.fixtureWorldMark,
  nl: typeof window.nl,
  dispatch: typeof window.__nlDispatch,
  bindings: Object.getOwnPropertyNames(window).filter((k) => k.startsWith("__nl")),
  frameLoaded: window.frameLoaded,
})`).then(JSON.parse);

async function reloadScriptPage(page) {
  await page.send("Page.reload", { ignoreCache: true });
  await waitFor("reloaded", () => page.eval("document.readyState === 'complete' && !!document.getElementById('s')"));
}

export const pluginScriptsRunIsolatedWhileGranted = check("a plugin's content script runs in its own world only while granted, talks to its logic, and never in private tabs", async () => {
  const url = `${origin}/plugin-script.html`;
  const opened = await openPage(url);
  const { page } = opened;
  let privately;
  try {
    let view = await scriptView(page);
    if (view.ran !== null) throw new Error(`ran before any grant: ${JSON.stringify(view)}`);
    // Granted: the tab's session registers the world; documents from now on run it.
    const mark = stderr.length;
    await grant("page.scripts", true);
    view = await waitFor("the script ran and the logic answered", async () => {
      await reloadScriptPage(page);
      const v = await waitFor("an answer or a timeout", async () => {
        const seen = await scriptView(page);
        return seen.reply !== null && seen;
      }, 3000).catch(() => null);
      return v;
    }, 20000);
    // The page sees the document change and nothing of the world: no global, no `nl`,
    // no binding, no dispatch function.
    if (view.ran !== "ran") throw new Error(`not marked: ${JSON.stringify(view)}`);
    if (view.worldGlobal !== "undefined" || view.nl !== "undefined" || view.dispatch !== "undefined" || view.bindings.length) {
      throw new Error(`the page sees the world: ${JSON.stringify(view)}`);
    }
    if (view.reply !== "pong:/plugin-script.html") throw new Error(`reply: ${JSON.stringify(view)}`);
    // The frame from another site was let run, and its own world reported in too.
    if (view.frameLoaded !== 1) throw new Error(`the cross-site frame did not load: ${JSON.stringify(view)}`);
    const messages = await waitFor("messages from both frames", () => {
      // Other open tabs on pages its patterns name (a login page) report in too.
      const found = deliveriesSince(mark).filter((d) => d.d === "page_message" && d.tab === opened.tab.id);
      return found.some((d) => d.origin === origin) && found.some((d) => d.origin.startsWith("http://localhost:")) && found;
    }, 15000);
    for (const d of messages) {
      const data = JSON.parse(d.data);
      // The world does not see the page's own global.
      if (data.pageSecret !== "undefined") throw new Error(`the world sees the page: ${d.data}`);
      if (d.tab !== opened.tab.id || typeof d.frame !== "string" || !d.frame) throw new Error(`message: ${JSON.stringify(d)}`);
    }
    // Not in a private tab.
    privately = await openPage(url, true);
    await new Promise((r) => setTimeout(r, 1500));
    if ((await scriptView(privately.page)).ran !== null) throw new Error("ran in a private tab");
    await closePage(privately);
    privately = undefined;
    // Revoked: the next document runs nothing.
    await grant("page.scripts", false);
    await new Promise((r) => setTimeout(r, 500));
    await reloadScriptPage(page);
    await new Promise((r) => setTimeout(r, 1500));
    view = await scriptView(page);
    if (view.ran !== null) throw new Error(`still runs once revoked: ${JSON.stringify(view)}`);
    if (view.frameLoaded !== 1) throw new Error("the frame did not load once revoked");
  } finally {
    if (privately) await closePage(privately);
    await grant("page.scripts", false).catch(() => {});
    await closePage(opened);
  }
});

const mainView = (page) => page.eval(`JSON.stringify({
  mark: window.fixtureMainMark ?? null,
  marked: document.documentElement.dataset.pluginMain ?? null,
  loaded: document.readyState === "complete" && !!document.getElementById("m"),
})`).then(JSON.parse);

async function reloadMainPage(page) {
  await page.send("Page.reload", { ignoreCache: true });
  await waitFor("reloaded", async () => (await mainView(page)).loaded);
}

export const pluginMainWorldScriptsNeedTheirOwnGrant = check("a plugin's script for the page's own world runs there only with page.scripts.main, under a policy that refuses eval, and never in private tabs", async () => {
  const url = `${origin}/plugin-main.html`;
  const opened = await openPage(url);
  const { page } = opened;
  let privately;
  try {
    await waitFor("loaded", async () => (await mainView(page)).loaded);
    // page.scripts alone runs only the isolated scripts, which do not name this page.
    await grant("page.scripts", true);
    await new Promise((r) => setTimeout(r, 500));
    await reloadMainPage(page);
    await new Promise((r) => setTimeout(r, 1500));
    let view = await mainView(page);
    if (view.mark !== null || view.marked !== null) throw new Error(`ran without page.scripts.main: ${JSON.stringify(view)}`);
    // With its own grant it runs in the page's world: the page sees its global, and it
    // saw no `nl`. It ran after load, where the page's policy refuses eval.
    await grant("page.scripts.main", true);
    view = await waitFor("the page's world ran the script", async () => {
      await reloadMainPage(page);
      const seen = await waitFor("its mark", async () => {
        const v = await mainView(page);
        return v.mark !== null && v;
      }, 3000).catch(() => null);
      return seen;
    }, 20000);
    if (view.mark !== "main" || view.marked !== "no-nl") throw new Error(`in the page's world: ${JSON.stringify(view)}`);
    // Not in a private tab.
    privately = await openPage(url, true);
    await new Promise((r) => setTimeout(r, 1500));
    const seenPrivately = await mainView(privately.page);
    if (seenPrivately.mark !== null) throw new Error("ran in a private tab");
    await closePage(privately);
    privately = undefined;
    // Revoked: the next document runs nothing, though page.scripts stays granted.
    await grant("page.scripts.main", false);
    await new Promise((r) => setTimeout(r, 500));
    await reloadMainPage(page);
    await new Promise((r) => setTimeout(r, 1500));
    view = await mainView(page);
    if (view.mark !== null || view.marked !== null) throw new Error(`still runs once revoked: ${JSON.stringify(view)}`);
  } finally {
    if (privately) await closePage(privately);
    await grant("page.scripts.main", false).catch(() => {});
    await grant("page.scripts", false).catch(() => {});
    await closePage(opened);
  }
});

export const privateTabsOnlyWithTabsPrivate = check("a plugin granted tabs.private runs its scripts and styles in private tabs, is listed there without a pause, and stops once revoked", async () => {
  let scripts;
  let styles;
  try {
    for (const capability of ["page.scripts", "page.styles", "tabs.private"]) await grant(capability, true);
    scripts = await openPage(`${origin}/plugin-script.html`, true);
    const view = await waitFor("the script ran in the private tab and the logic answered", async () => {
      await reloadScriptPage(scripts.page);
      return waitFor("an answer or a timeout", async () => {
        const seen = await scriptView(scripts.page);
        return seen.reply !== null && seen;
      }, 3000).catch(() => null);
    }, 20000);
    if (view.ran !== "ran" || view.reply !== "pong:/plugin-script.html") throw new Error(`in the private tab: ${JSON.stringify(view)}`);
    // The lock card lists it without a pause button: a pause would keep the site in the
    // settings.
    await waitFor("the address bar's mark", async () => (await uiState()).pagePlugins >= 1);
    await openPluginsCard();
    const row = await waitFor("the fixture listed", lockRow);
    const lock = JSON.parse(await ui.eval("JSON.stringify(globalThis.siteCard?.lock ?? null)"));
    if (!row.scripts || lock?.pausable !== false) throw new Error(`the card: ${JSON.stringify(lock)}`);
    await atRest(surf);
    const buttons = await surf.call((plugin) =>
      document.querySelectorAll(`.site-card .card-plugin[data-plugin="${plugin}"] button`).length, capabilitiesPluginId);
    if (buttons) throw new Error("a pause button in a private tab's lock card");
    await leftClick(surf, { x: 2, y: 2 });
    await cardClosed();
    styles = await openPage(`${origin}/plugin-lists.html`, true);
    await waitFor("the style applied in the private tab", async () => {
      await reload(styles.page);
      return (await styledColour(styles.page)) === STYLED;
    }, 15000);
    // Revoked: the next documents get neither.
    await grant("tabs.private", false);
    await sleep(500);
    await reload(styles.page);
    if ((await styledColour(styles.page)) === STYLED) throw new Error("still styled in a private tab once revoked");
    await reloadScriptPage(scripts.page);
    await sleep(1500);
    if ((await scriptView(scripts.page)).ran !== null) throw new Error("still runs in a private tab once revoked");
  } finally {
    for (const capability of ["tabs.private", "page.styles", "page.scripts"]) await grant(capability, false).catch(() => {});
    if (styles) await closePage(styles);
    if (scripts) await closePage(scripts);
  }
});

// Makes two protected containers and deletes them; grants page.scripts, page.styles and
// containers.protected and revokes them.
export const protectedContainerPagesOnlyWhereAllowed = check("a plugin granted containers.protected runs its scripts and styles in the protected container allowed for it, never in another, and stops once the container is turned off", async () => {
  const stamp = Date.now();
  const startTab = (await uiState()).active;
  const a = await newProtectedContainer(`plugin-pages-a-${stamp}`);
  const b = await newProtectedContainer(`plugin-pages-b-${stamp}`);
  const allow = (container, allowed) => ok({ cmd: "plugin_container", plugin: capabilitiesPluginId, container, allowed });
  const active = async () => { const s = await uiState(); return s.tabs.find((t) => t.id === s.active); };
  /** Opens `url` in a new tab of `container` and its DevTools session. */
  const inContainer = async (container, url) => {
    const known = new Set((await targets()).map((x) => x.id));
    await ok({ cmd: "new_container_tab", container });
    await waitFor("the container's tab active", async () => {
      const t = await active();
      return t?.session.kind === "container" && t.session.id === container && t.url !== url;
    });
    await ok({ cmd: "navigate", input: url });
    const tab = await waitFor(`${url} shown`, async () => { const t = await active(); return t?.url === url && t; });
    const target = await waitFor(`${url} target`, async () =>
      (await targets()).find((x) => x.url === url && !known.has(x.id)));
    const page = new Session(target.webSocketDebuggerUrl);
    await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
    return { tab, page };
  };
  const opened = [];
  try {
    for (const capability of ["page.scripts", "page.styles", "containers.protected"]) await grant(capability, true);
    await allow(a.id, true);
    await waitFor("container a allowed", async () =>
      (await uiState()).plugins.find((p) => p.id === capabilitiesPluginId)?.containers.includes(a.id));
    // Container a: the style applies and the script runs and is answered.
    const stylesA = await inContainer(a.id, `${origin}/plugin-lists.html`);
    opened.push(stylesA);
    await waitFor("styled in the allowed container", async () => {
      await reload(stylesA.page);
      return (await styledColour(stylesA.page)) === STYLED;
    }, 15000);
    const scriptsA = await inContainer(a.id, `${origin}/plugin-script.html`);
    opened.push(scriptsA);
    const view = await waitFor("the script ran in the allowed container and the logic answered", async () => {
      await reloadScriptPage(scriptsA.page);
      return waitFor("an answer or a timeout", async () => {
        const seen = await scriptView(scriptsA.page);
        return seen.reply !== null && seen;
      }, 3000).catch(() => null);
    }, 20000);
    if (view.ran !== "ran" || view.reply !== "pong:/plugin-script.html") throw new Error(`in the allowed container: ${JSON.stringify(view)}`);
    // Container b, protected and not allowed: neither.
    const stylesB = await inContainer(b.id, `${origin}/plugin-lists.html`);
    opened.push(stylesB);
    const scriptsB = await inContainer(b.id, `${origin}/plugin-script.html`);
    opened.push(scriptsB);
    await sleep(1500);
    if ((await styledColour(stylesB.page)) === STYLED) throw new Error("styled in a protected container not allowed");
    if ((await scriptView(scriptsB.page)).ran !== null) throw new Error("ran in a protected container not allowed");
    // Container a turned off: its next documents get neither.
    await allow(a.id, false);
    await waitFor("container a turned off", async () =>
      !(await uiState()).plugins.find((p) => p.id === capabilitiesPluginId)?.containers.includes(a.id));
    await sleep(500);
    await reload(stylesA.page);
    if ((await styledColour(stylesA.page)) === STYLED) throw new Error("still styled once the container was turned off");
    await reloadScriptPage(scriptsA.page);
    await sleep(1500);
    if ((await scriptView(scriptsA.page)).ran !== null) throw new Error("still runs once the container was turned off");
  } finally {
    for (const { page } of opened) page.close();
    for (const container of [a, b]) {
      for (const tab of (await uiState()).tabs.filter((t) => t.session.kind === "container" && t.session.id === container.id)) {
        await ok({ cmd: "close_tab", id: tab.id });
      }
      await ok({ cmd: "delete_container", id: container.id });
    }
    await ok({ cmd: "activate", id: startTab, focus: true });
    for (const capability of ["containers.protected", "page.styles", "page.scripts"]) await grant(capability, false).catch(() => {});
  }
});

export const pluginScriptsMakeFillsAsk = check("a login filled where a plugin's content script runs says so and fills only when chosen twice", async () => {
  // Relies on the saved login of passwords.mjs ("a submitted login offers to save") and
  // its unlocked keyring.
  const opened = await openPage(loginUrl);
  const { page } = opened;
  try {
    await grant("page.scripts", true);
    await waitFor("the script ran on the login page", async () => {
      await page.send("Page.reload", { ignoreCache: true });
      await waitFor("reloaded", () => page.eval("document.readyState === 'complete' && !!document.getElementById('user')"));
      await new Promise((r) => setTimeout(r, 800));
      return (await page.eval("document.documentElement.dataset.pluginScript ?? null")) === "ran";
    }, 20000);
    await leftClick(page, await centerOf(page, "#user"));
    const dropdown = await waitFor("dropdown with the warning", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes(loginUser) && c.text.includes("Capabilities fixture runs on this site") ? c : null;
    });
    if (dropdown.text.includes("Choose the login again")) throw new Error(`asks before a choice: ${dropdown.text}`);
    await new Promise((r) => setTimeout(r, 600));
    await clickInPasswordCard(".login-row", loginUser);
    await waitFor("asked to choose again", async () => (await drawnPassword())?.text.includes("Choose the login again"));
    const once = await page.eval(`[user.value, pass.value]`);
    if (once.join("") !== "") throw new Error(`filled by the first choice: ${once}`);
    await waitFor("rows lit", () => surf.eval(`!!document.querySelector(".password-card .login-rows:not(.arming)")`), 3000);
    await new Promise((r) => setTimeout(r, 200));
    await clickInPasswordCard(".login-row", loginUser);
    await waitFor("both fields filled", async () => {
      const [user, pass] = await page.eval(`[user.value, pass.value]`);
      return user === loginUser && pass === loginPassword;
    });
    await passwordCardGone();
  } finally {
    await grant("page.scripts", false).catch(() => {});
    await closePage(opened);
  }
});

/** The `omnibox_input` deliveries since `from`. */
const inputsSince = (from) => deliveriesSince(from).filter((d) => d.d === "omnibox_input");

/** Types `text` into the address bar as the browser gets it, and waits until it is handled. */
async function suggest(text) {
  await ok({ cmd: "suggest", input: text });
  await new Promise((r) => setTimeout(r, 400));
}

export const keywordInputReachesOnlyItsPlugin = check("a plugin's address-bar keyword sends only the text after it, while granted and never from private tabs", async () => {
  const name = "Capabilities fixture";
  // Not granted: the keyword is ordinary text.
  let mark = stderr.length;
  await suggest("fx before the grant");
  if ((await uiState()).keyword !== null) throw new Error("keyword mode without the grant");
  if (inputsSince(mark).length) throw new Error(`input without the grant: ${JSON.stringify(inputsSince(mark))}`);
  await grant("omnibox.keyword", true);
  try {
    // The keyword elsewhere, or without the space, is not keyword mode.
    mark = stderr.length;
    for (const text of ["hello fx there", "fx", "fxthere", " fx there"]) await suggest(text);
    if (inputsSince(mark).length) throw new Error(`input outside keyword mode: ${JSON.stringify(inputsSince(mark))}`);
    if ((await uiState()).keyword !== null) throw new Error("keyword mode outside it");

    // Keyword, space and text: the text alone goes to the plugin, numbered, and its
    // rows replace the list, attributed to it.
    mark = stderr.length;
    await ok({ cmd: "suggest", input: "Fx hello world" });
    const input = await waitFor("the input delivered", () => inputsSince(mark)[0], 15000);
    if (input.text !== "hello world" || typeof input.input !== "number") throw new Error(`delivered ${JSON.stringify(input)}`);
    const state = await waitFor("the plugin's rows", async () => {
      const s = await uiState();
      return s.suggestions.length === 2 && s;
    }, 15000);
    if (state.keyword !== name) throw new Error(`keyword shown as ${JSON.stringify(state.keyword)}`);
    if (!state.suggestions.every((s) => s.kind === "plugin" && s.from === name)) throw new Error(`rows ${JSON.stringify(state.suggestions)}`);
    const [find, open] = state.suggestions;
    if (find.title !== "Find hello world" || find.detail !== "Fixture detail" || find.url !== "") throw new Error(`first row ${JSON.stringify(find)}`);
    if (open.url !== "https://example.org/?q=hello%20world") throw new Error(`second row ${JSON.stringify(open)}`);

    // Choosing the key row runs the plugin's command with no page data; keyword mode ends.
    mark = stderr.length;
    await ok({ cmd: "choose_suggestion", index: 0 });
    const delivery = await commandSince(mark, "suggestion");
    if (Object.keys(delivery.context ?? {}).length) throw new Error(`page data with the command: ${JSON.stringify(delivery)}`);
    await waitFor("keyword mode over", async () => { const s = await uiState(); return s.keyword === null && s.suggestions.length === 0; });

    // In the field: the chip names the plugin, the rows carry its name, and Enter
    // chooses the first row instead of opening or searching the typed text.
    const url = (await uiState()).url;
    await command({ cmd: "focus_address_bar" });
    await waitFor("address bar focused", async () => (await ui.eval("document.activeElement?.getAttribute('aria-label')")) === "Address and search bar");
    mark = stderr.length;
    await ui.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = "fx typed words";
      i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    const drawn = await waitFor("the chip and the rows drawn", () => ui.eval(`(() => {
      const chip = document.querySelector(".omnibox .keyword-chip")?.textContent;
      const rows = [...document.querySelectorAll(".suggestion")];
      return chip && rows.length === 2 && { chip, badges: rows.map((r) => r.querySelector(".suggestion-badge")?.textContent),
        typed: rows.some((r) => r.classList.contains("typed")) }; })()`), 15000);
    if (drawn.chip !== name || drawn.badges.some((b) => b !== name) || drawn.typed) throw new Error(`drawn ${JSON.stringify(drawn)}`);
    await ui.eval(`document.querySelector(".omnibox input").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
    await commandSince(mark, "suggestion");
    await ui.eval(`document.querySelector(".omnibox input").blur()`);
    await new Promise((r) => setTimeout(r, 500));
    if ((await uiState()).url !== url) throw new Error("the typed text was opened or searched");

    // A private tab: nothing typed there reaches the plugin.
    const opened = await openPage(`${origin}/menu.html`, true);
    try {
      mark = stderr.length;
      await suggest("fx private words");
      if ((await uiState()).keyword !== null) throw new Error("keyword mode in a private tab");
      if (inputsSince(mark).length) throw new Error("input from a private tab");
    } finally {
      await closePage(opened);
    }
  } finally {
    await grant("omnibox.keyword", false);
    await ok({ cmd: "suggest", input: "" });
  }
  // Revoked: ordinary text again.
  mark = stderr.length;
  await suggest("fx after revoking");
  if ((await uiState()).keyword !== null || inputsSince(mark).length) throw new Error("keyword mode after revoking");
  await ok({ cmd: "suggest", input: "" });
});

export const prefixInputReachesOnlyItsPlugin = check("a plugin's address-bar prefix sends only the text after it, while granted and never from private tabs", async () => {
  const name = "Capabilities fixture";
  // Not granted: the prefix is ordinary text.
  let mark = stderr.length;
  await suggest("=2+2");
  if ((await uiState()).keyword !== null || inputsSince(mark).length) throw new Error("prefix mode without the grant");
  await grant("omnibox.keyword", true);
  try {
    // The prefix anywhere but first is not prefix mode.
    mark = stderr.length;
    for (const text of [" =2+2", "2=2", "a = b"]) await suggest(text);
    if (inputsSince(mark).length) throw new Error(`input outside prefix mode: ${JSON.stringify(inputsSince(mark))}`);

    // The prefix and text, no space needed: the text after it alone, in mode "prefix",
    // and the plugin's rows replace the list.
    mark = stderr.length;
    await ok({ cmd: "suggest", input: "=15% of 240" });
    const input = await waitFor("the input delivered", () => inputsSince(mark)[0], 15000);
    if (input.text !== "15% of 240" || input.mode !== "prefix") throw new Error(`delivered ${JSON.stringify(input)}`);
    const state = await waitFor("the plugin's rows", async () => {
      const s = await uiState();
      return s.suggestions.length === 2 && s;
    }, 15000);
    if (state.keyword !== name) throw new Error(`prefix mode shown as ${JSON.stringify(state.keyword)}`);
    if (!state.suggestions.every((s) => s.kind === "plugin" && s.from === name)) throw new Error(`rows ${JSON.stringify(state.suggestions)}`);
    if (state.suggestions[0].title !== "Find 15% of 240") throw new Error(`first row ${JSON.stringify(state.suggestions[0])}`);

    // In the field, Enter chooses the first row; the typed text is not opened or searched.
    await ok({ cmd: "suggest", input: "" });
    await waitFor("prefix mode over", async () => { const s = await uiState(); return s.keyword === null && s.suggestions.length === 0; });
    const url = (await uiState()).url;
    await command({ cmd: "focus_address_bar" });
    await waitFor("address bar focused", async () => (await ui.eval("document.activeElement?.getAttribute('aria-label')")) === "Address and search bar");
    mark = stderr.length;
    await ui.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = "=typed words";
      i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    await waitFor("the chip and the rows drawn", () => ui.eval(`(() => {
      const chip = document.querySelector(".omnibox .keyword-chip")?.textContent;
      const rows = [...document.querySelectorAll(".suggestion .suggestion-title")].map((t) => t.textContent);
      return chip === ${JSON.stringify(name)} && rows.length === 2 && rows[0] === "Find typed words"; })()`), 15000);
    await ui.eval(`document.querySelector(".omnibox input").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
    await commandSince(mark, "suggestion");
    await ui.eval(`document.querySelector(".omnibox input").blur()`);
    await new Promise((r) => setTimeout(r, 500));
    if ((await uiState()).url !== url) throw new Error("the typed text was opened or searched");

    // A private tab: nothing typed there reaches the plugin.
    const opened = await openPage(`${origin}/menu.html`, true);
    try {
      mark = stderr.length;
      await suggest("=private words");
      if ((await uiState()).keyword !== null) throw new Error("prefix mode in a private tab");
      if (inputsSince(mark).length) throw new Error("input from a private tab");
    } finally {
      await closePage(opened);
    }
  } finally {
    await grant("omnibox.keyword", false);
    await ok({ cmd: "suggest", input: "" });
  }
  mark = stderr.length;
  await suggest("=after revoking");
  if ((await uiState()).keyword !== null || inputsSince(mark).length) throw new Error("prefix mode after revoking");
  await ok({ cmd: "suggest", input: "" });
});

/** The live inputs the plugin received since `from`. */
const liveSince = (from) => inputsSince(from).filter((d) => d.mode === "live");

/** The plugin rows of `state`, by title. */
const pluginRows = (state) => state.suggestions.filter((s) => s.kind === "plugin").map((s) => s.title);

export const liveInputReachesGrantedPlugins = check("live address-bar input reaches only a plugin granted omnibox.suggest, never from private tabs, with credentials or the shown address, and Enter keeps the typed text", async () => {
  // Not granted: plain input reaches no plugin.
  let mark = stderr.length;
  await suggest("live before the grant");
  if (inputsSince(mark).length) throw new Error(`input without the grant: ${JSON.stringify(inputsSince(mark))}`);
  await grant("omnibox.suggest", true);
  const opened = await openPage(`${origin}/menu.html`);
  try {
    // The whole input, numbered, mode "live". The plugin answers three rows; its best
    // two by score go right below the browser's first row (the start of the list),
    // once it is awake: its first answer may come late.
    let state;
    for (let attempt = 0; attempt < 5 && !state; attempt++) {
      mark = stderr.length;
      await ok({ cmd: "suggest", input: `hello live ${attempt}` });
      const input = await waitFor("the live input delivered", () => liveSince(mark)[0], 15000);
      if (input.text !== `hello live ${attempt}` || typeof input.input !== "number") throw new Error(`delivered ${JSON.stringify(input)}`);
      const shown = await waitFor("the plugin's rows", async () => {
        const s = await uiState();
        return pluginRows(s).length > 0 && s;
      }, 15000);
      if (shown.suggestions[0].kind === "plugin") state = shown;
    }
    if (!state) throw new Error("no answer within the region's time in five attempts");
    if (state.keyword !== null) throw new Error(`live input shown as a mode: ${state.keyword}`);
    const titles = state.suggestions.slice(0, 2).map((s) => s.title);
    if (titles[0] !== "Live open" || !titles[1]?.startsWith("Live hello live") || pluginRows(state).length !== 2) {
      throw new Error(`rows ${JSON.stringify(state.suggestions)}`);
    }
    // A row naming a PNG of its package shows it re-encoded by the browser; one naming
    // a file the package lacks shows the plugin's mark: its manifest's icon, re-encoded
    // too, another image.
    const [named, marked] = state.suggestions.slice(0, 2).map((s) => s.icon);
    if (!named?.startsWith("data:image/png;base64,") || !marked?.startsWith("data:image/png;base64,") || named === marked) {
      throw new Error(`row icons ${JSON.stringify([named, marked])}`);
    }

    // Choosing a live row runs the plugin's command with no page data.
    mark = stderr.length;
    await ok({ cmd: "choose_suggestion", index: 1 });
    const delivery = await commandSince(mark, "suggestion");
    if (Object.keys(delivery.context ?? {}).length) throw new Error(`page data with the command: ${JSON.stringify(delivery)}`);
    await waitFor("the rows cleared", async () => pluginRows(await uiState()).length === 0);

    // In the field, Enter opens what was typed, even though the plugin answered and its
    // best row ("Live open", an https address) is drawn right below the first row.
    // Not the shown address with more after it, which is never sent.
    const target = `${origin}/plugin-lists.html?typed=live`;
    await command({ cmd: "focus_address_bar" });
    await waitFor("address bar focused", async () => (await ui.eval("document.activeElement?.getAttribute('aria-label')")) === "Address and search bar");
    mark = stderr.length;
    await ui.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = ${JSON.stringify(target)};
      i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    const drawn = await waitFor("the plugin's rows drawn", () => ui.eval(`(() => {
      const rows = [...document.querySelectorAll(".suggestion")];
      return rows.some((r) => r.querySelector(".suggestion-badge")?.textContent === "Capabilities fixture")
        && rows.map((r) => r.classList.contains("typed")); })()`), 15000);
    if (!drawn[0]) throw new Error(`the typed row is not first: ${JSON.stringify(drawn)}`);
    const iconDrawn = await ui.eval(`(() => {
      const img = document.querySelector(".suggestion .suggestion-icon img.favicon");
      return img?.src.startsWith("data:image/png;base64,") ?? false; })()`);
    if (!iconDrawn) throw new Error("the row icon is not drawn");
    await ui.eval(`document.querySelector(".omnibox input").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
    await waitFor("the typed address opened", async () => (await uiState()).url === target, 15000);
    if (deliveriesSince(mark).some((d) => d.d === "command")) throw new Error("Enter ran a plugin's row");

    // A late answer goes at the end of the list: the rows above it do not move.
    mark = stderr.length;
    await ok({ cmd: "suggest", input: "late words" });
    await waitFor("the late input delivered", () => liveSince(mark)[0], 15000);
    await new Promise((r) => setTimeout(r, 500));
    const before = (await uiState()).suggestions;
    if (before.some((s) => s.kind === "plugin")) throw new Error(`a held answer shown: ${JSON.stringify(before)}`);
    await grant("theme.apply", true);
    await grant("theme.apply", false);
    const after = await waitFor("the late rows", async () => {
      const s = await uiState();
      return pluginRows(s).length > 0 && s.suggestions;
    }, 15000);
    if (JSON.stringify(after.slice(0, before.length)) !== JSON.stringify(before)) {
      throw new Error(`rows moved: ${JSON.stringify(before)} then ${JSON.stringify(after)}`);
    }
    if (after.slice(before.length).some((s) => s.kind !== "plugin")) throw new Error(`late rows not at the end: ${JSON.stringify(after)}`);

    // Nothing with credentials, and never the shown address, as it is or added to.
    mark = stderr.length;
    for (const text of ["user:pass@example.org", "https://alice:secret@example.org/", (await uiState()).url, `${(await uiState()).url}&more`, "   "]) {
      await suggest(text);
    }
    if (liveSince(mark).length) throw new Error(`live input that may not go: ${JSON.stringify(liveSince(mark))}`);

    // Keyword and prefix mode send only their own text, never live input.
    await grant("omnibox.keyword", true);
    try {
      mark = stderr.length;
      await suggest("fx keyword words");
      await suggest("=1+1");
      const modes = inputsSince(mark).map((d) => d.mode);
      if (JSON.stringify(modes) !== JSON.stringify(["keyword", "prefix"])) throw new Error(`modes ${JSON.stringify(inputsSince(mark))}`);
    } finally {
      await grant("omnibox.keyword", false);
    }
  } finally {
    await closePage(opened);
  }

  // A private tab: nothing, even with private tabs and protected containers granted.
  await grant("tabs.private", true);
  await grant("containers.protected", true);
  const privately = await openPage(`${origin}/menu.html`, true);
  try {
    mark = stderr.length;
    await suggest("private live words");
    if (inputsSince(mark).length) throw new Error(`input from a private tab: ${JSON.stringify(inputsSince(mark))}`);
    if (pluginRows(await uiState()).length) throw new Error("plugin rows in a private tab");
  } finally {
    await closePage(privately);
    await grant("containers.protected", false);
    await grant("tabs.private", false);
    await grant("omnibox.suggest", false);
    await ok({ cmd: "suggest", input: "" });
  }
  // Revoked: nothing again.
  mark = stderr.length;
  await suggest("live after revoking");
  if (inputsSince(mark).length) throw new Error("live input after revoking");
  await ok({ cmd: "suggest", input: "" });
});

export const pluginListsDownloadsButNoPrivateOnes = check("a plugin lists this session's downloads by name and origin, never a private tab's", async () => {
  const stamp = Date.now();
  const visible = `plugin-visible-${stamp}.txt`;
  const hidden = `plugin-private-${stamp}.txt`;
  const downloaded = (name) => waitFor(`${name} downloaded`, async () =>
    (await uiState()).downloads.find((d) => d.name.endsWith(name) && d.state === "done"), 30000);
  await grant("downloads.read", true);
  await grant("omnibox.keyword", true);
  try {
    for (const [name, privately] of [[visible, false], [hidden, true]]) {
      const opened = await openPage(`${origin}/menu.html`, privately);
      try {
        await ok({ cmd: "navigate", input: `${origin}/attachment?name=${name}` });
        await downloaded(name);
      } finally {
        await closePage(opened);
      }
    }
    // The fixture asks for the list when "list-downloads" follows its keyword.
    const mark = stderr.length;
    await ok({ cmd: "suggest", input: "fx list-downloads" });
    const listed = await waitFor("the download list", () => downloadListSince(mark), 15000);
    const mine = listed.find((d) => d.name.endsWith(visible));
    if (!mine) throw new Error(`${visible} not listed: ${JSON.stringify(listed)}`);
    if (mine.state !== "completed" || mine.origin !== origin.toLowerCase()) throw new Error(`listed as ${JSON.stringify(mine)}`);
    if (Object.keys(mine).sort().join() !== "download,name,origin,received,state,total") throw new Error(`fields ${JSON.stringify(mine)}`);
    if (listed.some((d) => d.name.includes("plugin-private-"))) throw new Error(`a private tab's download listed: ${JSON.stringify(listed)}`);
    if (JSON.stringify(listed).includes("/attachment")) throw new Error("an address was listed");
  } finally {
    await ok({ cmd: "suggest", input: "" });
    await grant("omnibox.keyword", false);
    await grant("downloads.read", false);
  }
});

// A protected container's downloads do not exist for plugins, not even with
// `tabs.private`: no event and no list entry names them. Needs the Passwords keyring
// set up (the password checks); makes a protected container and deletes it, and
// revokes what it granted and switched on.
export const protectedContainerDownloadsReachNoPlugin = check("a protected container's downloads reach no plugin, not even their ids, while an ordinary tab's do", async () => {
  const stamp = Date.now();
  const visible = `plugin-open-${stamp}.txt`;
  const hidden = `plugin-protected-${stamp}.txt`;
  const downloaded = (name) => waitFor(`${name} downloaded`, async () =>
    (await uiState()).downloads.find((d) => d.name.endsWith(name) && d.state === "done"), 30000);
  /** Every download id the plugin was told of since `from`, by events or the list. */
  const namedSince = (from) => deliveriesSince(from).flatMap((d) => [
    ...(d.d === "events" ? d.events.map((e) => e.download) : []),
    ...(d.d === "reply" && d.result?.ok?.res === "downloads" ? d.result.ok.downloads.map((x) => x.download) : []),
  ]).filter((id) => id !== undefined);
  const startTab = (await uiState()).active;
  const container = await newProtectedContainer(`plugin-downloads-${stamp}`);
  const switchEvent = (kind, on) => ok({ cmd: "plugin_event", plugin: capabilitiesPluginId, kind, on });
  await grant("downloads.read", true);
  await grant("omnibox.keyword", true);
  await grant("tabs.private", true);
  await switchEvent("download.started", true);
  await switchEvent("download.completed", true);
  const mark = stderr.length;
  try {
    await ok({ cmd: "new_container_tab", container: container.id });
    await waitFor("the protected container's tab", async () => {
      const s = await uiState();
      return s.tabs.find((t) => t.id === s.active && t.session.kind === "container" && t.session.id === container.id);
    });
    // A container counts its downloads from one in CEF, as every session does; the
    // browser's ids must still tell them apart, or the plugin could not be checked
    // by id and an earlier download would lose its row.
    const earlier = (await uiState()).downloads.map((d) => d.id);
    await ok({ cmd: "navigate", input: `${origin}/attachment?name=${hidden}` });
    const protectedId = (await downloaded(hidden)).id;
    const rows = (await uiState()).downloads.map((d) => d.id);
    if (earlier.includes(protectedId) || !earlier.every((id) => rows.includes(id))) {
      throw new Error(`the protected container's download took id ${protectedId} among ${JSON.stringify(earlier)}`);
    }
    // The keyword sends nothing typed while a protected container's tab is shown, so
    // the list is asked for while the ordinary tab is.
    const opened = await openPage(`${origin}/menu.html`);
    try {
      await ok({ cmd: "navigate", input: `${origin}/attachment?name=${visible}` });
      const openId = (await downloaded(visible)).id;
      // The ordinary download's events arrive: the plugin is listening.
      await waitFor("the ordinary download's completion delivered", () => deliveriesSince(mark)
        .some((d) => d.d === "events" && d.events.some((e) => e.kind === "download.completed" && e.download === openId)), 15000);
      await ok({ cmd: "suggest", input: "fx list-downloads" });
      const listed = await waitFor("the download list", () => downloadListSince(mark), 15000);
      if (!listed.some((d) => d.download === openId)) throw new Error(`the ordinary download is not listed: ${JSON.stringify(listed)}`);
    } finally {
      await ok({ cmd: "suggest", input: "" });
      await closePage(opened);
    }
    const named = namedSince(mark);
    if (named.includes(protectedId)) throw new Error(`the protected container's download ${protectedId} reached the plugin: ${JSON.stringify(named)}`);
    if (stderr.slice(mark).includes(hidden)) throw new Error("the protected container's file name reached the plugin");
  } finally {
    await ok({ cmd: "suggest", input: "" });
    for (const tab of (await uiState()).tabs.filter((t) => t.session.kind === "container" && t.session.id === container.id)) {
      await ok({ cmd: "close_tab", id: tab.id });
    }
    await ok({ cmd: "delete_container", id: container.id });
    await ok({ cmd: "activate", id: startTab, focus: true });
    await switchEvent("download.started", false);
    await switchEvent("download.completed", false);
    await grant("tabs.private", false);
    await grant("omnibox.keyword", false);
    await grant("downloads.read", false);
  }
});

/** Presses Ctrl+Alt+Shift+J in `page` (DevTools modifiers: Alt 1, Ctrl 2, Shift 8). */
async function pressFixtureShortcut(page) {
  for (const type of ["rawKeyDown", "keyUp"]) {
    await page.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode: 0x4a, nativeVirtualKeyCode: 0x4a, modifiers: 11 });
  }
}

export const pluginShortcutRunsOnlyOnceTurnedOn = check("a plugin's suggested shortcut binds nothing until turned on, then runs its command, never from private tabs", async () => {
  const hotkey = async () => (await uiState()).plugins.find((p) => p.id === capabilitiesPluginId)?.hotkeys?.[0];
  const shown = await hotkey();
  if (!shown || shown.command !== "suggestion" || shown.title !== "Fixture suggestion" || shown.chord !== "Ctrl+Alt+Shift+J" || shown.on || shown.problem !== null) {
    throw new Error(`the settings show ${JSON.stringify(shown)}`);
  }
  const quiet = async (page, why) => {
    const mark = stderr.length;
    await pressFixtureShortcut(page);
    await sleep(800);
    if (deliveriesSince(mark).some((d) => d.d === "command" && d.command === "suggestion")) throw new Error(why);
  };
  const opened = await openPage(`${origin}/menu.html`);
  try {
    await quiet(opened.page, "the shortcut ran before it was turned on");
    await ok({ cmd: "plugin_hotkey", plugin: capabilitiesPluginId, command: "suggestion", on: true });
    await waitFor("turned on", async () => (await hotkey())?.on === true);
    try {
      const mark = stderr.length;
      await pressFixtureShortcut(opened.page);
      const delivery = await commandSince(mark, "suggestion");
      if (Object.keys(delivery.context ?? {}).length) throw new Error(`page data with the command: ${JSON.stringify(delivery)}`);
      const priv = await openPage(`${origin}/menu.html`, true);
      try {
        await quiet(priv.page, "the shortcut ran in a private tab");
      } finally {
        await closePage(priv);
      }
      // A binding the user makes later wins, and the plugin's settings say so.
      await ok({ cmd: "bind_shortcut", action: "reload", chord: "Ctrl+Alt+Shift+J", replace: false });
      try {
        await waitFor("shown as doing nothing", async () => (await hotkey())?.problem?.startsWith("does nothing:"));
      } finally {
        await ok({ cmd: "reset_shortcuts", action: "reload" });
      }
      await waitFor("running again", async () => (await hotkey())?.problem === null);
    } finally {
      await ok({ cmd: "plugin_hotkey", plugin: capabilitiesPluginId, command: "suggestion", on: false });
    }
    await waitFor("turned off", async () => (await hotkey())?.on === false);
    await quiet(opened.page, "the shortcut ran after it was turned off");
  } finally {
    await closePage(opened);
  }
});

/** The capabilities fixture's row of the open lock card, as the card's data has it. */
const lockRow = async () => {
  const card = JSON.parse(await ui.eval("JSON.stringify(globalThis.siteCard ?? null)"));
  return card?.lock?.plugins?.find((p) => p.plugin === capabilitiesPluginId) ?? null;
};

/** Opens the lock card from the address bar's mark of plugins changing the page. */
async function openPluginsCard() {
  await leftClick(ui, await centerOf(ui, ".omnibox .page-plugins"));
  await waitFor("the lock card", async () => (await uiState()).card?.card === "lock");
  await waitFor("the card drawn", () => drawnCard());
}

/** Presses the fixture's button in the open lock card's plugin list. */
async function pressRowButton(label) {
  await atRest(surf);
  await sleep(250);
  const at = await surf.call((plugin, label) => {
    const b = document.querySelector(`.site-card .card-plugin[data-plugin="${plugin}"] button`);
    if (!b || b.textContent.trim() !== label) return null;
    b.scrollIntoView({ block: "nearest" });
    const r = b.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  }, capabilitiesPluginId, label);
  if (!at) throw new Error(`no "${label}" for the fixture in the lock card`);
  await leftClick(surf, at);
}

const pausedInSettings = () => {
  try {
    return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).plugin_paused?.[capabilitiesPluginId] ?? [];
  } catch {
    return [];
  }
};

/** Whether the fixture's content script ran in the page, or reported in from any frame
 * of its tab since `mark`. */
async function scriptsRan(opened, mark) {
  await reloadScriptPage(opened.page);
  await sleep(1500);
  const view = await scriptView(opened.page);
  const messages = deliveriesSince(mark).filter((d) => d.d === "page_message" && d.tab === opened.tab.id);
  return { ran: view.ran !== null, frames: messages.map((d) => d.origin) };
}

export const pausedPluginChangesNothingOnItsSite = check("a plugin paused on a site from the lock card changes nothing there from the next load, elsewhere still does, and resumes", async () => {
  const host = new URL(origin).hostname;
  const elsewhere = `http://localhost:${new URL(origin).port}`;
  const opened = [];
  try {
    for (const capability of ["shield.lists", "page.rules", "page.styles", "page.scripts"]) await grant(capability, true);
    await switchList("lists/e2e", true);
    const lists = await openPage(`${origin}/plugin-lists.html`);
    opened.push(lists);
    // Everything of the fixture applies on the page first.
    await waitFor("the fixture's list, rules and style applying", async () => {
      await reload(lists.page);
      const s = await listState(lists.page);
      return s.list === "blocked" && s.rule === "blocked" && s.header === "yes" && s.hidden && (await styledColour(lists.page)) === STYLED;
    }, 20000);
    await waitFor("the address bar's mark", async () => (await uiState()).pagePlugins >= 1);
    await openPluginsCard();
    const row = await waitFor("the fixture listed", lockRow);
    if (row.paused || !row.styles || row.requests < 1 || row.name !== "Capabilities fixture") throw new Error(`its row: ${JSON.stringify(row)}`);
    await pressRowButton("Pause on this site");
    await waitFor("the row paused", async () => (await lockRow())?.paused === true);
    await waitFor("the pause saved", () => pausedInSettings().includes(host));
    await leftClick(surf, { x: 2, y: 2 });
    await cardClosed();
    // From the next load, none of it applies on the paused site, and no mark is shown.
    await reload(lists.page);
    let state = await listState(lists.page);
    if (state.list !== "loaded" || state.rule !== "loaded" || state.header !== "none" || state.hidden || (await styledColour(lists.page)) === STYLED) {
      throw new Error(`applies while paused: ${JSON.stringify(state)}`);
    }
    await waitFor("no mark while paused", async () => (await uiState()).pagePlugins === 0);
    // Its scripts run neither in the paused page nor in the other site's frame inside it.
    const script = await openPage(`${origin}/plugin-script.html`);
    opened.push(script);
    let mark = stderr.length;
    const paused = await scriptsRan(script, mark);
    if (paused.ran || paused.frames.length) throw new Error(`scripts ran while paused: ${JSON.stringify(paused)}`);
    // The other site's frame can tell its page's origin, which the scripts' check reads:
    // it is left out because its page is paused, not because it cannot tell.
    const frame = await waitFor("the frame's target", async () =>
      (await allTargets()).find((t) => t.type === "iframe" && t.url.endsWith("/plugin-script.html?frame")));
    const frameSession = new Session(frame.webSocketDebuggerUrl);
    try {
      const ancestors = await frameSession.eval("JSON.stringify([...location.ancestorOrigins])");
      if (ancestors !== JSON.stringify([origin])) throw new Error(`the frame's ancestor origins: ${ancestors}`);
    } finally {
      frameSession.close();
    }
    // Another site is not paused.
    const other = await openPage(`${elsewhere}/plugin-lists.html`);
    opened.push(other);
    await waitFor("the fixture applying on another site", async () => {
      await reload(other.page);
      const s = await listState(other.page);
      return s.list === "blocked" && s.rule === "blocked" && s.hidden && (await styledColour(other.page)) === STYLED;
    }, 15000);
    // Resumed from the lock card of the paused page: everything is back from the next load.
    await ok({ cmd: "activate", id: lists.tab.id, focus: true });
    await waitFor("the paused page active", async () => (await uiState()).active === lists.tab.id);
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("the lock card", async () => (await uiState()).card?.card === "lock");
    await waitFor("the fixture listed as paused", async () => (await lockRow())?.paused === true);
    await pressRowButton("Resume");
    await waitFor("the pause removed", () => !pausedInSettings().includes(host));
    await leftClick(surf, { x: 2, y: 2 });
    await cardClosed();
    await waitFor("the fixture applying again", async () => {
      await reload(lists.page);
      const s = await listState(lists.page);
      return s.list === "blocked" && s.rule === "blocked" && s.hidden && (await styledColour(lists.page)) === STYLED;
    }, 15000);
    mark = stderr.length;
    const resumed = await waitFor("the scripts running again", async () => {
      const r = await scriptsRan(script, mark);
      return r.ran && r.frames.some((o) => o.startsWith("http://localhost:")) && r;
    }, 20000);
    if (!resumed.ran) throw new Error("scripts did not run again");
  } finally {
    await ok({ cmd: "plugin_pause", plugin: capabilitiesPluginId, site: host, paused: false }).catch(() => {});
    await switchList("lists/e2e", false).catch(() => {});
    for (const capability of ["shield.lists", "page.rules", "page.styles", "page.scripts"]) await grant(capability, false).catch(() => {});
    for (const page of opened) await closePage(page).catch(() => {});
  }
}, 180000);
