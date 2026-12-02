// Plugin widgets: the widget fixture (tools/e2e/fixtures/widget-plugin, loaded with
// --load-plugin on every launch) has one logic widget, written against the host API
// directly. It logs every reply, control use and modal closing ("plugin <id> log info:
// ..."). These checks place a copy of it in the sidebar, click and type into its
// controls as a user does, and read what the UI page and the surface draw.
//
// Order: anywhere after the window is up; Linux only (plugin hosts). The first check
// places the copy, the following ones use it and rely on each other's counts, and the
// last one removes it and revokes what was granted, so the sidebar is as it was.
// The fixture's logic may be unloaded when idle for 30 s, which resets its count: the
// checks compare counts within a few seconds of each other.

import { origin } from "../lib/fixtures.mjs";
import { sleep, stderr, waitFor, check, ui, surf, uiState, command, widgetPluginId } from "../lib/harness.mjs";
import { centerOf, leftClick, press } from "../lib/input.mjs";
import { chooseItem, labelsOf, surfaceAway } from "../lib/surface.mjs";

const LOG = `plugin ${widgetPluginId} log info: `;
/** Where in stderr the current check started reading. */
let mark = 0;
/** The placed copy's instance key. */
let copy = null;
/** The tab the grant check opened. */
let tab = null;

/** The plugin's log lines since `from`, for failure messages. */
const pluginLog = (from) => stderr.slice(from).split("\n").filter((l) => l.includes(widgetPluginId)).join(" | ");
const logged = (from, text) => stderr.slice(from).split("\n").some((l) => l.startsWith(LOG) && l.slice(LOG.length) === text);
const waitLogged = (text, from = mark) => waitFor(`"${text}" in the plugin's log`, async () => logged(from, text), 10000);

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${cmd.cmd}: ${result}`);
}

const frame = () => `.plugin-frame[data-instance="${copy}"]`;

/** What the copy's frame shows: its header and the text of its body, line by line. */
const drawn = () => ui.call((selector) => {
  const f = document.querySelector(selector);
  if (!f) return null;
  return {
    name: f.querySelector(".plugin-frame-name")?.textContent ?? null,
    development: !!f.querySelector(".plugin-frame-dev"),
    texts: [...f.querySelectorAll(".plugin-body .cm-text")].map((t) => t.textContent),
    keys: [...f.querySelectorAll(".plugin-body [data-key]")].map((b) => b.dataset.key),
    body: f.querySelector(".plugin-body")?.textContent ?? "",
  };
}, frame());

const countShown = async () => {
  const d = await drawn();
  const m = /^Count: (\d+)$/.exec(d?.texts[0] ?? "");
  if (!m) throw new Error(`no count in the frame: ${JSON.stringify(d)}`);
  return Number(m[1]);
};

const clickControl = async (key) => leftClick(ui, await centerOf(ui, `${frame()} [data-key="${key}"]`));

export const widgetRendersFramed = check("a plugin's widget renders in a frame that names the plugin", async () => {
  await waitFor("the widget fixture loaded", async () => stderr.includes(`plugin ${widgetPluginId}: loaded unpacked from`), 15000);
  const offer = (await uiState()).pluginWidgets.library.find((o) => o.plugin === widgetPluginId && o.widget === "probe");
  if (!offer?.available) throw new Error(`the library offers no probe: ${JSON.stringify((await uiState()).pluginWidgets.library)}`);
  mark = stderr.length;
  await ok({ cmd: "place_plugin_widget", plugin: widgetPluginId, widget: "probe", placement: "sidebar.top", size: "s" });
  const placed = await waitFor("the copy in the state", async () =>
    (await uiState()).pluginWidgets.widgets.find((w) => w.plugin === widgetPluginId && w.widget === "probe"));
  copy = placed.instanceKey;
  // Placing a copy loads the plugin, which renders it.
  const d = await waitFor("the copy's tree drawn", async () => {
    const d = await drawn();
    return d?.texts[0]?.startsWith("Count") && d;
  }, 15000);
  if (d.name !== "Widget fixture" || !d.development) throw new Error(`frame header: ${JSON.stringify(d)}`);
  if (d.texts[0] !== "Count: 0" || d.texts[1] !== "No tabs.read") throw new Error(`texts: ${JSON.stringify(d.texts)}`);
  if (d.keys.join() !== "add,bad,ask,more,name") throw new Error(`controls: ${d.keys}`);
  await waitLogged(`reply render ${copy}: ok`);
  // The frame sits in the sidebar's top slot, inside the window.
  const inSlot = await ui.call((selector) => !!document.querySelector(selector)?.closest('[data-placement="sidebar.top"]'), frame());
  if (!inSlot) throw new Error("the copy is not in the sidebar's top slot");
});

export const textIsTextAndFollowsTheTheme = check("a plugin's markup is drawn as text and its frame follows the theme", async () => {
  const look = () => ui.call((selector) => {
    const f = document.querySelector(selector);
    const t = [...f.querySelectorAll(".plugin-body .cm-text")].at(-1);
    return {
      text: t.textContent,
      markup: !!f.querySelector("#pwned, .plugin-body b, .plugin-body img"),
      frame: getComputedStyle(f).backgroundColor,
      tone: getComputedStyle(t).color,
      light: document.body.classList.contains("light"),
    };
  }, frame());
  const before = await look();
  if (before.text !== '<b id="pwned">bold</b><img src=x>' || before.markup) throw new Error(`markup: ${JSON.stringify(before)}`);
  await ok({ cmd: "set_theme", light: !before.light });
  try {
    const after = await waitFor("the other theme", async () => { const l = await look(); return l.light !== before.light && l; });
    await sleep(600); // the colour tokens fade
    const settled = await look();
    if (settled.frame === before.frame || settled.tone === before.tone) {
      throw new Error(`the frame did not follow the theme: ${JSON.stringify(before)} -> ${JSON.stringify(settled)} (${after.light})`);
    }
  } finally {
    await ok({ cmd: "set_theme", light: before.light });
  }
});

export const clickPatchesTheTree = check("a click on a widget's control reaches the plugin, whose patch is drawn", async () => {
  const before = await countShown();
  mark = stderr.length;
  await clickControl("add");
  await waitLogged(`action widget ${copy} key add`);
  await waitFor(`Count: ${before + 1}`, async () => (await countShown()) === before + 1);
  await waitLogged(`reply count ${copy}: ok`);
});

export const textFieldNamesThePlugin = check("a plugin's text field names the plugin while focused and sends its text on Enter", async () => {
  const note = () => ui.call((selector) => {
    const n = document.querySelector(`${selector} [data-key="name"]`)?.closest("label")?.querySelector(".pw-input-note");
    return n && getComputedStyle(n).display !== "none" ? n.textContent : null;
  }, frame());
  if (await note()) throw new Error("the note shows before the field has the focus");
  mark = stderr.length;
  await clickControl("name");
  const shown = await waitFor("the note shown", note);
  if (shown !== "Typed text goes to Widget fixture") throw new Error(`note: ${shown}`);
  await ui.send("Input.insertText", { text: "Ada" });
  for (const type of ["keyDown", "keyUp"]) {
    await ui.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
  }
  await waitLogged(`action widget ${copy} key name`);
  await waitLogged('value {"text":"Ada"}');
  await ui.eval("document.activeElement?.blur()");
});

export const refusedPatchKeepsTheTree = check("a refused patch keeps the last tree and the plugin is told", async () => {
  const before = await drawn();
  mark = stderr.length;
  await clickControl("bad");
  await waitLogged(`reply bidi ${copy}: error 400`);
  await sleep(300);
  const after = await drawn();
  if (JSON.stringify(after.texts) !== JSON.stringify(before.texts)) {
    throw new Error(`the tree changed: ${JSON.stringify(before.texts)} -> ${JSON.stringify(after.texts)}`);
  }
  if (after.body.includes("‮") || after.body.includes("evil")) throw new Error("the refused text was drawn");
  // The refusal names no plugin text either.
  if (stderr.slice(mark).includes("‮")) throw new Error("the refused text reached the log");
});

export const grantsFollowTheLine = check("granting and revoking tabs.read updates the widget's line", async () => {
  mark = stderr.length;
  await ok({ cmd: "plugin_grant", plugin: widgetPluginId, capability: "tabs.read", granted: true });
  await waitFor("Tabs: in the frame", async () => /^Tabs: \d+$/.test((await drawn()).texts[1]));
  const tabsShown = async () => Number(/^Tabs: (\d+)$/.exec((await drawn()).texts[1])?.[1]);
  const before = await tabsShown();
  const ids = new Set((await uiState()).tabs.map((t) => t.id));
  await ok({ cmd: "open_tab", url: `${origin}/echo?widget-tabs` });
  tab = (await waitFor("the new tab", async () => (await uiState()).tabs.find((t) => !ids.has(t.id)))).id;
  await waitFor(`Tabs: ${before + 1}`, async () => (await tabsShown()) === before + 1, 15000);
  await ok({ cmd: "plugin_grant", plugin: widgetPluginId, capability: "tabs.read", granted: false });
  await waitFor("No tabs.read in the frame", async () => (await drawn()).texts[1] === "No tabs.read");
  await ok({ cmd: "close_tab", id: tab });
  await waitFor("the tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab));
  tab = null;
});

/** The plugin modal as drawn on the surface, in window coordinates, once placed. */
const drawnModal = () => surf.call(() => {
  const m = document.querySelector(".plugin-modal.placed:not(.closing)"), place = document.body.dataset.place;
  if (!m || !place || !document.body.classList.contains("shown")) return null;
  const [x, y, , , ww, wh] = JSON.parse(place), r = m.getBoundingClientRect();
  if (r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight) return null;
  return {
    left: x + r.left, top: y + r.top, right: x + r.right, bottom: y + r.bottom, ww, wh,
    plugin: m.dataset.plugin,
    name: m.querySelector(".plugin-frame-name")?.textContent ?? null,
    close: !!m.querySelector(".plugin-modal-close"),
    texts: [...m.querySelectorAll(".plugin-modal-body .cm-text")].map((t) => t.textContent),
    ok: (() => { const b = m.querySelector('.plugin-modal-body [data-key="ok"]')?.getBoundingClientRect(); return b && { x: b.x + b.width / 2, y: b.y + b.height / 2 }; })(),
  };
});

export const modalOpensFramed = check("a plugin's modal opens framed on the surface, takes its controls and closes on Escape and on a tab switch", async () => {
  mark = stderr.length;
  await clickControl("ask");
  const m = await waitFor("the modal drawn on the surface", drawnModal, 10000).catch((e) => {
    throw new Error(`${e.message}; the plugin's log: ${pluginLog(mark)}`);
  });
  if (m.plugin !== widgetPluginId || m.name !== "Widget fixture" || !m.close) throw new Error(`modal frame: ${JSON.stringify(m)}`);
  if (m.texts.join() !== "Really?") throw new Error(`modal texts: ${m.texts}`);
  if (m.left < 0 || m.top < 0 || m.right > m.ww || m.bottom > m.wh) throw new Error(`modal outside the window: ${JSON.stringify(m)}`);
  if ((await uiState()).pluginWidgets.modal === null) throw new Error("the state names no plugin modal");
  await leftClick(surf, m.ok);
  await waitLogged("action modal confirm key ok");
  await press(surf, "Escape");
  await waitLogged("modal confirm closed: dismissed");
  await waitFor("no modal in the state", async () => (await uiState()).pluginWidgets.modal === null);
  await surfaceAway();

  // A tab switch closes it as it closes a site card.
  mark = stderr.length;
  await clickControl("ask");
  await waitFor("the modal drawn again", drawnModal, 10000);
  const ids = new Set((await uiState()).tabs.map((t) => t.id));
  await ok({ cmd: "open_tab", url: `${origin}/echo?widget-modal` });
  const opened = (await waitFor("the new tab", async () => (await uiState()).tabs.find((t) => !ids.has(t.id)))).id;
  await waitLogged("modal confirm closed: dismissed");
  await waitFor("no modal in the state", async () => (await uiState()).pluginWidgets.modal === null);
  await surfaceAway();
  await ok({ cmd: "close_tab", id: opened });
  await waitFor("the tab closed", async () => !(await uiState()).tabs.some((t) => t.id === opened));
});

export const menuChoiceReachesThePlugin = check("a plugin's menu is headed by its name and its choice reaches the plugin", async () => {
  // A count above 0 for the reset to show.
  await clickControl("add");
  await waitFor("a count above 0", async () => (await countShown()) > 0);
  mark = stderr.length;
  await clickControl("more");
  const menu = await waitFor("the plugin's menu", async () => (await uiState()).menu);
  const labels = labelsOf(menu.items);
  if (labels.join() !== "From Widget fixture,Reset") throw new Error(`menu: ${labels}`);
  if (menu.items[0].enabled) throw new Error("the plugin's name can be chosen");
  await chooseItem(menu, "Reset");
  await waitLogged(`action widget ${copy} key reset`);
  await waitFor("Count: 0", async () => (await countShown()) === 0);
});

export const removedCopyIsGone = check("removing a copy takes its frame away and tells the plugin", async () => {
  mark = stderr.length;
  await ok({ cmd: "remove_plugin_widget", instance_key: copy });
  await waitFor("the frame gone", async () => !(await ui.call((s) => !!document.querySelector(s), frame())));
  if ((await uiState()).pluginWidgets.widgets.some((w) => w.instanceKey === copy)) throw new Error("the copy is still in the state");
  await waitLogged(`widget ${copy} removed`);
  copy = null;
});
