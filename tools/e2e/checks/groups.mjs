// Tab groups: grouping, renaming, collapsing and colouring, and dragging a group by its
// header; the folder row's count, keyboard and drags.
//
// Order: "tabs can be grouped" ends by checking that no group is left at all, so no
// earlier check may leave one. The checks open the tabs they need and leave them open;
// the workspace and drag checks after them use those tabs. The folder checks ungroup
// the groups they make.

import { origin } from "../lib/fixtures.mjs";
import { sleep, waitFor, check, ui, uiState, command } from "../lib/harness.mjs";
import { rightClick, mouse, nativeDrag, heldDrag } from "../lib/input.mjs";
import { shownIn, rectOf, groupOfLastTwo, shownOrder, highlightAndActive, highlightSettles } from "../lib/sidebar.mjs";
import { openMenu, chooseItem } from "../lib/surface.mjs";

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
