// Tab groups: grouping, renaming, collapsing and colouring, and dragging a group by its
// header; the folder row's count, keyboard and drags; where links opened from a tab go
// (the "Links opened from a tab" setting).
//
// Order: "tabs can be grouped" ends by checking that no group is left at all, so no
// earlier check may leave one. The checks open the tabs they need and leave them open;
// the workspace and drag checks after them use those tabs. The folder and link checks
// close the tabs and groups they make and put the links setting back to its default;
// "a group moved to a new window" closes that window with the group's two tabs.

import { origin } from "../lib/fixtures.mjs";
import { sleep, waitFor, check, ui, uiState, command, targets, Session, stderr } from "../lib/harness.mjs";
import { rightClick, mouse, nativeDrag, heldDrag, centerOf, modifiedClick, click } from "../lib/input.mjs";
import { shownIn, rectOf, groupOfLastTwo, shownOrder, highlightAndActive, highlightSettles } from "../lib/sidebar.mjs";
import { openMenu, chooseItem } from "../lib/surface.mjs";
import { uiTargets, newWindowUi, stateOf, closeWindow } from "./windows.mjs";

export const groupLifecycle = check("tabs can be grouped, renamed, collapsed and ungrouped", async () => {
  let st = await uiState();
  if (shownIn(st, st.activeWorkspace).length < 2) await command({ cmd: "open_tab", url: `${origin}/two.html` });
  st = await waitFor("two tabs", async () => { const x = await uiState(); return shownIn(x, x.activeWorkspace).length >= 2 ? x : null; });
  const [a, b] = shownIn(st, st.activeWorkspace);
  await command({ cmd: "new_group", tab: a.id });
  const g = await waitFor("group", async () => { const x = await uiState(); const t = x.tabs.find((t) => t.id === a.id); return t.group !== null && x.groups.find((gr) => gr.id === t.group); });
  await command({ cmd: "rename_group", id: g.id, name: "  Research\n\t notes " });
  await waitFor("cleaned name", async () => (await uiState()).groups.find((x) => x.id === g.id)?.name === "Research notes");
  await waitFor("header drawn", () => ui.eval(`!!document.querySelector('.group-header[data-group="${g.id}"]')`));
  // Drag the other tab onto the lower half of the header: it joins the group.
  const header = await rectOf(`.group-header[data-group="${g.id}"]`);
  const row = await rectOf(`.tab[data-id="${b.id}"]`);
  await nativeDrag(row, { x: header.x, y: header.y + header.h * 0.3 });
  await waitFor("joined by drag", async () => (await uiState()).tabs.find((t) => t.id === b.id)?.group === g.id);
  // Rows below a group glide when it collapses instead of jumping (captureRows).
  await command({ cmd: "open_tab", url: `${origin}/one.html` });
  await waitFor("a tab below the group", async () => shownIn(await uiState(), st.activeWorkspace).length >= 3);
  await sleep(500);
  await command({ cmd: "set_group_collapsed", id: g.id, collapsed: true });
  await waitFor("collapsed", async () => (await uiState()).groups.find((x) => x.id === g.id)?.collapsed === true);
  await waitFor("rows glide", () => ui.eval(`document.getAnimations().some((a) => a.effect?.target?.matches?.(".tabs > .row"))`), 2000);
  // The header's menu changes the colour (an item of its Color submenu).
  await rightClick(ui, await rectOf(`.group-header[data-group="${g.id}"]`));
  const groupMenu = await openMenu("group");
  const color = g.color === "purple" ? "blue" : "purple";
  await chooseItem(groupMenu, color === "purple" ? "Purple" : "Blue");
  await waitFor("coloured from the menu", async () => (await uiState()).groups.find((x) => x.id === g.id)?.color === color);
  await command({ cmd: "ungroup", id: g.id });
  await waitFor("ungrouped", async () => { const x = await uiState(); return x.groups.length === 0 && x.tabs.every((t) => t.group === null); });
});

export const groupDrag = check("a group is dragged by its header and lands whole between ungrouped tabs", async () => {
  const { g, ids } = await groupOfLastTwo(4);
  const [t0, t1, x, y] = ids.slice(-4);
  const rest = ids.slice(0, -4);
  const header = () => rectOf(`.group-header[data-group="${g}"]`);
  // The upper half of a tab's row where the layout puts it once the drag has folded
  // the group's rows, without the transform of a row making room.
  const upperHalf = (id) => () => ui.eval(`(() => { const e = document.querySelector('.tab[data-id="${id}"]');
    const r = e.getBoundingClientRect(); const dy = new DOMMatrix(getComputedStyle(e).transform).m42;
    return { x: r.x + r.width / 2, y: r.y - dy + r.height * 0.25 }; })()`);
  const drag = async (to) => { const from = await header(); await nativeDrag(from, upperHalf(to), { via: [{ ...from, rest: 300 }] }); };
  // To the start of these four: above the first tab.
  await drag(t0);
  let want = [...rest, x, y, t0, t1].join(",");
  await waitFor(`order ${want}`, async () => (await shownOrder()) === want);
  // The moved rows glide to their new places (captureRows).
  await waitFor("rows glide", () => ui.eval(`document.getAnimations().some((a) => a.id === "glide")`), 2000);
  // Between two ungrouped tabs.
  await sleep(400);
  await drag(t1);
  want = [...rest, t0, x, y, t1].join(",");
  await waitFor(`order ${want}`, async () => (await shownOrder()) === want);
  const st = await uiState();
  if (st.tabs.find((t) => t.id === x)?.group !== g || st.tabs.find((t) => t.id === y)?.group !== g) throw new Error("the group lost a tab");
  if (st.groups.find((gr) => gr.id === g)?.collapsed) throw new Error("dragging the header toggled the group");
  await command({ cmd: "ungroup", id: g });
  await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
});

export const rowsHoldStillForGroup = check("rows hold still while a dragged group rests over them", async () => {
  const { g, ids } = await groupOfLastTwo(4);
  const first = await rectOf(`.tab[data-id="${ids.at(-4)}"]`);
  const from = await rectOf(`.group-header[data-group="${g}"]`);
  await ui.send("Input.setInterceptDrags", { enabled: true });
  const intercepted = ui.once("Input.dragIntercepted");
  await mouse("mousePressed", from.x, from.y);
  for (let i = 1; i <= 4; i++) await mouse("mouseMoved", from.x, from.y + i * 3);
  const { data } = await Promise.race([intercepted, sleep(3000).then(() => { throw new Error("no drag started"); })]);
  const point = { x: first.x, y: first.y + first.h * 0.25 };
  const seen = [];
  await ui.send("Input.dispatchDragEvent", { type: "dragEnter", x: from.x, y: from.y, data });
  for (let i = 0; i < 6; i++) {
    await ui.send("Input.dispatchDragEvent", { type: "dragOver", x: point.x, y: point.y, data });
    await sleep(60);
    seen.push(await ui.eval(`[...document.querySelectorAll(".tabs > .row.shift-down")].map((e) => e.dataset.id ?? e.dataset.group).join()`));
  }
  const lifted = await ui.eval(`[...document.querySelectorAll(".tabs > .row.drag-source")].length`);
  await ui.send("Input.dispatchDragEvent", { type: "dragCancel", x: point.x, y: point.y, data });
  await mouse("mouseReleased", point.x, point.y);
  await ui.send("Input.setInterceptDrags", { enabled: false });
  await command({ cmd: "ungroup", id: g });
  await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
  if (lifted !== 3) throw new Error(`expected the header and both tabs lifted, got ${lifted} rows`);
  if (new Set(seen).size !== 1 || seen[0] === "") throw new Error(`rows moved between events: ${JSON.stringify(seen)}`);
});

export const highlightStaysForGroup = check("the active row keeps the highlight while it makes room for a dragged group", async () => {
  const { g, ids } = await groupOfLastTwo(4);
  const t0 = ids.at(-4);
  await command({ cmd: "activate", id: t0, focus: true });
  await waitFor("tab active", async () => (await uiState()).active === t0);
  await highlightSettles();
  const from = await rectOf(`.group-header[data-group="${g}"]`);
  const row = await rectOf(`.tab[data-id="${t0}"]`);
  const held = await heldDrag(from);
  // The group's rows fold below the active tab, which keeps its place.
  const point = { x: row.x, y: row.y - row.h * 0.25 };
  for (let i = 0; i < 3; i++) { await held.over(point); await sleep(80); }
  const during = await highlightAndActive();
  await held.drop(point);
  if (!during?.rowShifted) throw new Error(`the active row did not make room: ${JSON.stringify(during)}`);
  if (during.opacity !== "0" || /rgba\(0, 0, 0, 0\)|transparent/.test(during.rowFill)) throw new Error(`the highlight stayed at the slot: ${JSON.stringify(during)}`);
  await waitFor("group before the active tab", async () => {
    const x = await uiState();
    const shown = shownIn(x, x.activeWorkspace).map((t) => t.group === g ? "g" : t.id);
    return shown.indexOf("g") === shown.indexOf(t0) - 2;
  });
  await highlightSettles();
  await command({ cmd: "ungroup", id: g });
  await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
});

// ---------------------------------------------------------------- folders

/** Moves the pointer off the sidebar, so no row shows its hover state. */
const pointerAway = () => ui.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1300, y: 880 });

const KEYS = { Enter: 13, " ": 32, ArrowLeft: 37, ArrowRight: 39, F2: 113 };
/** Presses `key` in the UI page, where the focus is. */
const key = async (k) => {
  for (const type of ["keyDown", "keyUp"]) {
    await ui.send("Input.dispatchKeyEvent", { type, key: k, code: k === " " ? "Space" : k, windowsVirtualKeyCode: KEYS[k] });
  }
};

const groupOf = async (g) => (await uiState()).groups.find((x) => x.id === g);
/** The folder row's count as drawn: its text and whether it shows. */
const drawnCount = (g) => ui.call((g) => {
  const c = document.querySelector(`.group-header[data-group="${g}"] .group-count`);
  return c && { text: c.textContent.trim(), opacity: getComputedStyle(c).opacity };
}, g);

export const folderCollapse = check("a collapsed folder counts its tabs and keeps its active tab in sight; it unfolds with a glide", async () => {
  const { g } = await groupOfLastTwo(4);
  const members = (await uiState()).tabs.filter((t) => t.group === g).map((t) => t.id);
  await command({ cmd: "activate", id: members[1], focus: true });
  await waitFor("member active", async () => (await uiState()).active === members[1]);
  await pointerAway();
  await command({ cmd: "set_group_collapsed", id: g, collapsed: true });
  await waitFor("collapsed", async () => (await groupOf(g))?.collapsed === true);
  // The count shows once the fold has settled; the active tab stays under the folder.
  await waitFor("the count of 2 shown", async () => { const c = await drawnCount(g); return c?.text === "2" && c.opacity === "1"; }, 3000);
  const rows = await ui.call((ids) => ids.map((id) => !!document.querySelector(`.tabs > .tab[data-id="${id}"]`)), members);
  if (rows[0] || !rows[1]) throw new Error(`collapsed, the rows shown are ${JSON.stringify(rows)} (want only the active tab)`);
  // Expanded, the count goes and the other tab unfolds from under the folder row.
  await command({ cmd: "set_group_collapsed", id: g, collapsed: false });
  await waitFor("the hidden tab unfolds", () => ui.call((id) => {
    const row = document.querySelector(`.tabs > .tab[data-id="${id}"]`);
    return !!row && row.getAnimations().some((a) => a.id === "glide");
  }, members[0]), 2000);
  await waitFor("the count hidden", async () => (await drawnCount(g))?.opacity === "0", 3000);
  // With reduced motion the folder opens and closes at once.
  await ui.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  try {
    await command({ cmd: "set_group_collapsed", id: g, collapsed: true });
    await waitFor("collapsed again", async () => (await groupOf(g))?.collapsed === true);
    await sleep(50);
    const moving = await ui.eval(`document.getAnimations().filter((a) => a.id === "glide" && a.playState === "running").length`);
    if (moving !== 0) throw new Error(`${moving} rows glide with reduced motion`);
  } finally {
    await ui.send("Emulation.setEmulatedMedia", { features: [] });
  }
  await command({ cmd: "ungroup", id: g });
  await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
});

export const folderKeyboard = check("a folder row opens, closes and is renamed from the keyboard", async () => {
  const { g } = await groupOfLastTwo(4);
  const collapsed = async () => (await groupOf(g))?.collapsed;
  await ui.call((g) => document.querySelector(`.group-header[data-group="${g}"]`).focus(), g);
  await key("Enter");
  await waitFor("Enter closes it", async () => (await collapsed()) === true);
  await key(" ");
  await waitFor("Space opens it", async () => (await collapsed()) === false);
  await key("ArrowLeft");
  await waitFor("ArrowLeft closes it", async () => (await collapsed()) === true);
  await key("ArrowRight");
  await waitFor("ArrowRight opens it", async () => (await collapsed()) === false);
  const focused = await ui.call((g) => document.activeElement?.matches(`.group-header[data-group="${g}"]`), g);
  if (!focused) throw new Error("the folder row lost the focus");
  await key("F2");
  await waitFor("the name field", () => ui.eval(`document.activeElement?.tagName === "INPUT"`));
  await ui.send("Input.insertText", { text: "Reading" });
  await key("Enter");
  await waitFor("renamed", async () => (await groupOf(g))?.name === "Reading");
  await command({ cmd: "ungroup", id: g });
  await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
});

export const folderDrags = check("dragged tabs rest on a collapsed folder to open it, join it there, and leave it when dragged out", async () => {
  const { g, ids } = await groupOfLastTwo(4);
  const outsider = ids.at(-3);
  await command({ cmd: "set_group_collapsed", id: g, collapsed: true });
  await waitFor("collapsed", async () => (await groupOf(g))?.collapsed === true);
  const from = await rectOf(`.tab[data-id="${outsider}"]`);
  const held = await heldDrag(from);
  // Rows make room while the drag moves, so the folder row may move from under the
  // pointer: follow it, as a hand would, to the lower part of where it is drawn.
  const headerNow = () => ui.call((g) => {
    const r = document.querySelector(`.group-header[data-group="${g}"]`).getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height * 0.8 };
  }, g);
  await held.over(from);
  let over = from;
  for (let i = 0; i < 16; i++) {
    over = await headerNow();
    await held.over(over);
    await sleep(80);
  }
  const opened = (await groupOf(g))?.collapsed === false;
  await held.drop(over);
  if (!opened) throw new Error("resting on the collapsed folder did not open it");
  await waitFor("joined as the folder's first tab", async () => {
    const x = await uiState();
    const members = shownIn(x, x.activeWorkspace).filter((t) => t.group === g).map((t) => t.id);
    return members.length === 3 && members[0] === outsider;
  });
  // Dragged onto the upper half of the tab before the folder, it leaves the group.
  await sleep(400);
  const before = ids.at(-4);
  const target = await rectOf(`.tab[data-id="${before}"]`);
  await nativeDrag(await rectOf(`.tab[data-id="${outsider}"]`), { x: target.x, y: target.y - target.h * 0.25 }, { via: [{ ...target, rest: 200 }] });
  await waitFor("out of the group, before the other tab", async () => {
    const x = await uiState();
    const order = shownIn(x, x.activeWorkspace).map((t) => t.id);
    return x.tabs.find((t) => t.id === outsider)?.group === null && order.indexOf(outsider) === order.indexOf(before) - 1;
  });
  await command({ cmd: "ungroup", id: g });
  await waitFor("ungrouped", async () => !(await uiState()).groups.some((gr) => gr.id === g));
});

// ---------------------------------------------------------------- links opened from a tab

/** Opens the fixture page with a link (`#l` to two.html) in a new tab: the tab and its page. */
const linkPage = async (fragment) => {
  const url = `${origin}/menu.html#${fragment}`;
  await command({ cmd: "open_tab", url });
  const target = await waitFor("the link page", async () => (await targets()).find((t) => t.url === url));
  const tab = await waitFor("its tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.url === url && t.id === x.active); });
  const page = new Session(target.webSocketDebuggerUrl);
  await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
  return { tab, page };
};
const linkTabs = async () => (await uiState()).tabs.filter((t) => t.url === `${origin}/two.html`).map((t) => t.id);
/** The tab a link opened: a tab showing two.html that `known` does not list. */
const newLinkTab = (known) => waitFor("the link's tab", async () => {
  const x = await uiState();
  return x.tabs.find((t) => t.url === `${origin}/two.html` && !known.includes(t.id));
});
const closeAll = async (ids) => {
  await command({ cmd: "close_tabs", ids });
  await waitFor("tabs closed", async () => !(await uiState()).tabs.some((t) => ids.includes(t.id)));
};
const setLinks = async (links) => {
  await command({ cmd: "set_link_tabs", links });
  await waitFor(`links ${links}`, async () => (await uiState()).settings.linkTabs === links);
};

export const linksFormGroups = check("links from a tab in no group form a group with it named after its site; later links join it in order", async () => {
  if ((await uiState()).settings.linkTabs !== "in_group") throw new Error("links do not open in a group by default");
  const { tab: opener, page } = await linkPage("group");
  const opened = [];
  const known = await linkTabs();
  let group = null;
  try {
    // Ctrl+click: in the background, and the two tabs form a group named after the site.
    await modifiedClick(page, await centerOf(page, "#l"), 2);
    opened.push((await newLinkTab([...known, ...opened])).id);
    let x = await uiState();
    group = x.tabs.find((t) => t.id === opener.id).group;
    const formed = x.groups.find((gr) => gr.id === group);
    if (!formed) throw new Error("the opener is in no group");
    if (formed.name !== new URL(origin).hostname) throw new Error(`the group is named ${JSON.stringify(formed.name)}`);
    if (x.active !== opener.id) throw new Error("a Ctrl+click took the focus from the opener");
    // A middle click from the grouped tab joins its group after the first link.
    await click(page, await centerOf(page, "#l"), "middle");
    opened.push((await newLinkTab([...known, ...opened])).id);
    // A page's window.open after a click opens a tab shown at once, in the group too.
    await page.eval(`window.open("/two.html"); true`, true);
    opened.push((await newLinkTab([...known, ...opened])).id);
    x = await waitFor("the third link shown", async () => { const y = await uiState(); return y.active === opened[2] && y; });
    const order = shownIn(x, x.activeWorkspace).filter((t) => t.group === group).map((t) => t.id);
    const want = [opener.id, ...opened];
    if (order.join() !== want.join()) throw new Error(`the group holds ${order} (want ${want})`);
    await waitFor("the folder row drawn", () => ui.eval(`!!document.querySelector('.group-header[data-group="${group}"]')`));
  } finally {
    page.close();
    await closeAll([opener.id, ...opened]);
  }
  if ((await uiState()).groups.some((g) => g.id === group)) throw new Error("the group outlived its tabs");
});

export const linkSetting = check("with the links setting, links open next to their tab or at the end, in no group", async () => {
  const { tab: opener, page } = await linkPage("setting");
  const opened = [];
  const known = await linkTabs();
  try {
    await setLinks("next_to_opener");
    await modifiedClick(page, await centerOf(page, "#l"), 2);
    opened.push((await newLinkTab([...known, ...opened])).id);
    let x = await uiState();
    let order = shownIn(x, x.activeWorkspace).map((t) => t.id);
    if ([opener.id, opened[0]].some((id) => x.tabs.find((t) => t.id === id).group !== null)) throw new Error("next to its tab, a link formed a group");
    if (order.indexOf(opened[0]) !== order.indexOf(opener.id) + 1) throw new Error(`next to its tab, the link is at ${order.indexOf(opened[0])} of ${order}`);
    // Back on the opener's tab, a link goes to the end of the workspace's list.
    await setLinks("at_end");
    await command({ cmd: "activate", id: opener.id, focus: true });
    await waitFor("opener shown", async () => (await uiState()).active === opener.id);
    await modifiedClick(page, await centerOf(page, "#l"), 2);
    opened.push((await newLinkTab([...known, ...opened])).id);
    x = await uiState();
    order = shownIn(x, x.activeWorkspace).map((t) => t.id);
    if (x.tabs.find((t) => t.id === opened[1]).group !== null || order.at(-1) !== opened[1]) throw new Error(`at the end, the link is at ${order.indexOf(opened[1])} of ${order}`);
  } finally {
    await setLinks("in_group");
    page.close();
    await closeAll([opener.id, ...opened]);
  }
});

export const linkFromPinned = check("a link from a pinned tab opens first after the pinned tabs, and no group is made", async () => {
  const { tab: opener, page } = await linkPage("pinned");
  const opened = [];
  const known = await linkTabs();
  try {
    await command({ cmd: "set_pinned", id: opener.id, pinned: true });
    await waitFor("pinned", async () => (await uiState()).tabs.find((t) => t.id === opener.id)?.pinned);
    await modifiedClick(page, await centerOf(page, "#l"), 2);
    opened.push((await newLinkTab([...known, ...opened])).id);
    const x = await uiState();
    const first = shownIn(x, x.activeWorkspace)[0];
    if (x.tabs.find((t) => t.id === opened[0]).group !== null) throw new Error("a pinned tab's link is in a group");
    if (first?.id !== opened[0]) throw new Error(`the first unpinned tab is ${first?.id}, not the link ${opened[0]}`);
  } finally {
    page.close();
    await command({ cmd: "set_pinned", id: opener.id, pinned: false });
    await closeAll([opener.id, ...opened]);
  }
});

export const linkFromPrivate = check("a link from a private tab stays in its session, in a private group of that session", async () => {
  await command({ cmd: "new_private_tab" });
  const opener = await waitFor("private tab", async () => { const x = await uiState(); const t = x.tabs.find((t) => t.id === x.active); return t?.session.kind === "private" && t; });
  const url = `${origin}/menu.html#private-link`;
  await command({ cmd: "navigate", input: url });
  const target = await waitFor("its page", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  const opened = [];
  const known = await linkTabs();
  try {
    await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
    await modifiedClick(page, await centerOf(page, "#l"), 2);
    opened.push((await newLinkTab([...known, ...opened])).id);
    const x = await uiState();
    const link = x.tabs.find((t) => t.id === opened[0]);
    const group = x.groups.find((g) => g.id === link.group);
    if (link.session.kind !== "private" || link.session.id !== opener.session.id) throw new Error(`the link opened in ${JSON.stringify(link.session)}`);
    if (!group || group.private !== opener.session.id || x.tabs.find((t) => t.id === opener.id).group !== group.id) {
      throw new Error(`the link and its tab are in ${JSON.stringify(group ?? null)}`);
    }
  } finally {
    page.close();
    await closeAll([opener.id, ...opened]);
  }
});

export const linksNeedClick = check("a page cannot open tabs by clicking its own links with a modifier", async () => {
  const { tab: opener, page } = await linkPage("unasked");
  try {
    const count = (await uiState()).tabs.length;
    await page.eval(`for (const button of [0, 1]) document.querySelector("#l").dispatchEvent(new MouseEvent(button ? "auxclick" : "click", { bubbles: true, cancelable: true, ctrlKey: !button, button })); true`);
    await sleep(1000);
    if ((await uiState()).tabs.length !== count) throw new Error("a script's click opened a tab");
    // Refused by the browser, not lost on the way: Blink hands the modified click over.
    if (!stderr.includes("blocked a page's link to a new tab opened without a click")) throw new Error("the browser did not refuse the link");
  } finally {
    page.close();
    await closeAll([opener.id]);
  }
});

export const groupToNewWindow = check("a group moved to a new window from its menu arrives there as the same group with its tabs", async () => {
  const { g } = await groupOfLastTwo(4);
  await command({ cmd: "rename_group", id: g, name: "Travel" });
  await waitFor("renamed", async () => (await groupOf(g))?.name === "Travel");
  const { color } = await groupOf(g);
  const members = (await uiState()).tabs.filter((t) => t.group === g).map((t) => t.id);
  const before = await uiTargets();
  await rightClick(ui, await rectOf(`.group-header[data-group="${g}"]`));
  await chooseItem(await openMenu("group"), "Move to new window");
  const win = await newWindowUi(before);
  try {
    const st = await waitFor("both tabs in the new window", async () => {
      const x = await stateOf(win.session);
      return members.every((id) => x.tabs.some((t) => t.id === id)) && x;
    });
    const groups = new Set(st.tabs.filter((t) => members.includes(t.id)).map((t) => t.group));
    const arrived = st.groups.find((gr) => groups.has(gr.id));
    if (groups.size !== 1 || !arrived || arrived.name !== "Travel" || arrived.color !== color) {
      throw new Error(`the tabs arrived in ${JSON.stringify([...groups])}, ${JSON.stringify(arrived ?? null)}`);
    }
    if ((await uiState()).tabs.some((t) => members.includes(t.id))) throw new Error("the first window still lists the group's tabs");
  } finally {
    await closeWindow(win);
  }
  await waitFor("the group gone with its window", async () => !(await uiState()).groups.some((gr) => gr.id === g));
});
