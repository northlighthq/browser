// Plugins on the new tab page, with the new tab fixture (tools/e2e/fixtures/newtab-plugin,
// loaded with --load-plugin on every launch): it replaces the new tab page with a page
// its logic draws, offers a declarative widget for the page's grid, and throws on every
// batch of events. Accepting its `new_tab_page` piece in its settings category makes new
// tabs show its page, which the browser writes as HTML from the plugin's tree; a widget
// placed in the grid shows on the browser's page in a tile naming the plugin. Private
// tabs show neither.
//
// Order: anywhere after the window is up; Linux only (plugin hosts). Each check closes
// the tabs it opened and takes back what it accepted, placed or granted. The last one
// makes the fixture fail until the browser disables it for the rest of the run.

import { origin } from "../lib/fixtures.mjs";
import { allTargets, check, command, newTabPluginId, Session, sleep, stderr, targets, uiState, waitFor } from "../lib/harness.mjs";

const NAME = "New tab fixture";

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${JSON.stringify(cmd)}: ${result}`);
  return result;
}

const fixture = async () => (await uiState()).plugins.find((p) => p.id === newTabPluginId);
const piece = async () => (await fixture())?.pieces.find((p) => p.piece === "new_tab_page");

async function accept(accepted) {
  await ok({ cmd: "plugin_piece", plugin: newTabPluginId, piece: "new_tab_page", accepted });
  await waitFor(accepted ? "the piece accepted" : "the piece taken back", async () => (await piece())?.accepted === accepted);
}

/** Opens a new tab (a private one with `privately`) and a DevTools session on its page;
 * returns the tab's id, the session and what the page shows. */
async function openNewTab(privately = false) {
  const earlier = new Set((await targets()).filter((t) => t.title === "New tab").map((t) => t.id));
  await ok({ cmd: privately ? "new_private_tab" : "new_tab" });
  const target = await waitFor("a new tab page", async () => (await targets()).find((t) => t.title === "New tab" && !earlier.has(t.id)));
  const id = (await uiState()).active;
  const page = new Session(target.webSocketDebuggerUrl);
  // The browser's page draws its board once its state arrives (ADR 0069); a plugin's
  // page is written whole by the browser.
  await waitFor("its document", () =>
    page.eval("document.readyState === 'complete' && (!!document.querySelector('.board .widget') || !!document.querySelector('main.plugin-page'))"),
  );
  // Plugins' tiles are sandboxed frames the page cannot look into: what they show is
  // read from the document the page gave them.
  const shown = await page.eval(`(() => ({
    browsers: !!document.querySelector(".board"),
    kinds: [...document.querySelectorAll(".board .widget")].map((w) => w.dataset.kind),
    plugin: !!document.querySelector("main.plugin-page"),
    note: document.querySelector(".notice, .plugin-note")?.innerText ?? null,
    tiles: [...document.querySelectorAll('.widget[data-kind="plugin"]')].map((t) => {
      const frame = t.querySelector("iframe");
      const doc = new DOMParser().parseFromString(frame?.srcdoc ?? "", "text/html");
      const size = t.style.getPropertyValue("--w") + "x" + t.style.getPropertyValue("--h");
      return { label: frame?.title ?? null, size, sandbox: frame?.getAttribute("sandbox") ?? null,
        text: (t.querySelector(".plugin-head")?.innerText ?? t.innerText) + "\\n" + doc.body.textContent,
        bars: doc.querySelectorAll("progress").length, lines: doc.querySelectorAll("svg polyline").length };
    }),
    text: document.body.innerText,
    images: document.images.length - document.querySelectorAll(".backdrop img").length,
    scripts: document.scripts.length,
    title: document.title,
    links: [...document.querySelectorAll("main a")].map((a) => ({ href: a.getAttribute("href"), text: a.innerText })),
    policy: document.querySelector("meta[http-equiv=Content-Security-Policy]")?.content ?? null,
  }))()`);
  // The tiles' frames are live: one `srcdoc` frame each, which the policy let in.
  // Chromium runs sandboxed frames out of process, so they are targets of their own.
  const frames = async () => (await allTargets()).filter((t) => t.type === "iframe" && t.parentId === target.id && t.url === "about:srcdoc").length;
  shown.frames = await waitFor("the tiles' frames", async () => (await frames()) === shown.tiles.length, 5000).then(() => shown.tiles.length, frames);
  return { id, page, shown };
}

async function close(opened) {
  opened.page.close();
  await ok({ cmd: "close_tab", id: opened.id });
}

/** Opens new tabs until the plugin's page is drawn (its logic may still be drawing it
 * just after it was accepted, and the browser never waits for it). */
async function pluginPage() {
  const end = Date.now() + 15000;
  for (;;) {
    const opened = await openNewTab();
    if (opened.shown.plugin) return opened;
    await close(opened);
    if (Date.now() > end) throw new Error(`the plugin's page was never shown: ${JSON.stringify(opened.shown)}`);
    await sleep(500);
  }
}

export const pageOnlyOnceAccepted = check("a plugin's new tab page shows only once its piece is accepted, never in private tabs", async () => {
  const opened = [];
  try {
    const before = await piece();
    if (!before || before.accepted || before.drawn || !before.available) throw new Error(`its piece before: ${JSON.stringify(before)}`);
    let tab = await openNewTab();
    opened.push(tab);
    if (!tab.shown.browsers || tab.shown.plugin || tab.shown.note) throw new Error(`before accepting: ${JSON.stringify(tab.shown)}`);
    await accept(true);
    if (!(await piece()).drawn) throw new Error("accepted but not drawn");
    tab = await pluginPage();
    opened.push(tab);
    const s = tab.shown;
    if (!s.text.includes("Fixture start page") || !s.text.includes(`New tab page from ${NAME}`)) throw new Error(`its page: ${s.text}`);
    // Its text stays text: no image and no script in the page, and the title is the browser's.
    if (!s.text.includes("<img src=x") || s.images !== 0 || s.scripts !== 0 || s.title !== "New tab") throw new Error(`markup ran: ${JSON.stringify(s)}`);
    if (s.policy !== "default-src 'none'; style-src 'unsafe-inline'") throw new Error(`policy: ${s.policy}`);
    const link = s.links.find((l) => l.href === "https://example.org/fixture-link");
    if (!link || !link.text.includes("Fixture link") || !link.text.includes("example.org")) throw new Error(`links: ${JSON.stringify(s.links)}`);
    // A private tab shows the browser's page.
    tab = await openNewTab(true);
    opened.push(tab);
    if (!tab.shown.browsers || tab.shown.plugin || tab.shown.note) throw new Error(`a private tab: ${JSON.stringify(tab.shown)}`);
    // Taken back: the browser's page again.
    await accept(false);
    tab = await openNewTab();
    opened.push(tab);
    if (!tab.shown.browsers || tab.shown.plugin) throw new Error(`taken back: ${JSON.stringify(tab.shown)}`);
  } finally {
    await accept(false).catch(() => {});
    for (const tab of opened) await close(tab).catch(() => {});
  }
});

export const gridWidgetOnBrowsersPage = check("a widget placed in the new tab page's grid shows in a tile naming its plugin, never in private tabs", async () => {
  const opened = [];
  let key = null;
  try {
    const offer = (await uiState()).pluginWidgets.library.find((o) => o.plugin === newTabPluginId && o.widget === "tile");
    if (!offer?.placements.some(([p]) => p === "newtab.grid")) throw new Error(`the library: ${JSON.stringify(offer)}`);
    // Its page is never offered: only the user's consent places it.
    if ((await uiState()).pluginWidgets.library.some((o) => o.plugin === newTabPluginId && o.widget === "page")) {
      throw new Error("the library offers the plugin's page");
    }
    await ok({ cmd: "place_plugin_widget", plugin: newTabPluginId, widget: "tile", placement: "newtab.grid", size: "2x1" });
    key = (await waitFor("the copy placed", async () =>
      (await uiState()).pluginWidgets.widgets.find((w) => w.plugin === newTabPluginId && w.placement === "newtab.grid"))).instanceKey;
    let tab = await openNewTab();
    opened.push(tab);
    let tile = tab.shown.tiles[0];
    // A 2x1 copy takes 6 by 2 cells of the board, in a frame without scripts.
    if (tab.shown.frames !== 1 || tab.shown.tiles.length !== 1 || tile.label !== `Fixture tile, from ${NAME}` || tile.size !== "6x2" || tile.sandbox !== "allow-top-navigation-by-user-activation") {
      throw new Error(`the tile: ${JSON.stringify(tab.shown.tiles)}`);
    }
    if (!tile.text.includes("Tile wide") || !tile.text.toUpperCase().includes(NAME.toUpperCase()) || tile.lines !== 1) throw new Error(`the wide tile: ${JSON.stringify(tile)}`);
    await ok({ cmd: "change_plugin_widget", instance_key: key, placement: "newtab.grid", size: "1x1" });
    await waitFor("resized", async () => (await uiState()).pluginWidgets.widgets.find((w) => w.instanceKey === key)?.size === "1x1");
    tab = await openNewTab();
    opened.push(tab);
    tile = tab.shown.tiles[0];
    if (!tile?.text.includes("Tile <b>one</b>") || tile.bars !== 1) throw new Error(`the small tile: ${JSON.stringify(tab.shown.tiles)}`);
    tab = await openNewTab(true);
    opened.push(tab);
    if (tab.shown.tiles.length !== 0) throw new Error(`a private tab shows plugins' tiles: ${JSON.stringify(tab.shown.tiles)}`);
  } finally {
    if (key) await ok({ cmd: "remove_plugin_widget", instance_key: key }).catch(() => {});
    for (const tab of opened) await close(tab).catch(() => {});
  }
});

export const failingPageFallsBackVisibly = check("when the plugin drawing the new tab page fails, new tabs show the browser's page and say why", async () => {
  const opened = [];
  const tabs = [];
  try {
    await accept(true);
    const drawn = await pluginPage();
    opened.push(drawn);
    // Each new tab it hears of makes it throw; three failures disable it.
    await ok({ cmd: "plugin_grant", plugin: newTabPluginId, capability: "tabs.read", granted: true });
    const mark = stderr.length;
    for (let i = 0; i < 6 && (await fixture())?.state !== "failed"; i++) {
      await ok({ cmd: "open_tab", url: `${origin}/one.html?fail-${i}` });
      tabs.push((await uiState()).active);
      await waitFor("the failure handled", async () => (await fixture())?.state !== "running", 8000).catch(() => {});
      await sleep(500);
    }
    await waitFor("the plugin disabled", async () => (await fixture())?.state === "failed", 20000).catch(() => {
      throw new Error(`not disabled: ${JSON.stringify(stderr.slice(mark).split("\n").filter((l) => l.includes(newTabPluginId)).slice(-8))}`);
    });
    const tab = await openNewTab();
    opened.push(tab);
    const note = tab.shown.note ?? "";
    if (!tab.shown.browsers || tab.shown.plugin || !note.startsWith(`${NAME}'s new tab page is not shown: the plugin stopped`)) {
      throw new Error(`after it failed: ${JSON.stringify(tab.shown)}`);
    }
  } finally {
    await ok({ cmd: "plugin_grant", plugin: newTabPluginId, capability: "tabs.read", granted: false }).catch(() => {});
    await accept(false).catch(() => {});
    for (const tab of opened) await close(tab).catch(() => {});
    for (const id of tabs) await ok({ cmd: "close_tab", id }).catch(() => {});
  }
});
