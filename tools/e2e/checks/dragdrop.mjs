// Dragging tabs in the sidebar: press, reorder, rows holding still under a dragged
// tab, the selection highlight going with the dragged row, and dragging several tabs:
// a selection, tabs picked up on the way with Ctrl or a right-click.
//
// Order: the first three checks run with the two tabs the tab checks open, and each puts
// back the order and the active tab it found, which the tab checks after them rely on.
// "the selection highlight goes with a dragged tab" needs three tabs (left by the group
// checks) and also restores order and active tab. The checks of several tabs open the
// tabs they drag and close them, and put back the active tab.

import { execFileSync } from "node:child_process";
import { sleep, waitFor, check, ui, uiState, command, atRest, display, findProgram } from "../lib/harness.mjs";
import { mouse, nativeDrag, heldDrag, modifiedClick } from "../lib/input.mjs";
import { tabRows, highlightSettles, settleUiFocus, openTabsToSelect, rowOf, selection, emptySpace } from "../lib/sidebar.mjs";

/** The unpinned tabs of the workspace on screen, in list order, as a comma-separated list. */
const order = async () => { const s = await uiState(); return s.tabs.filter((t) => t.workspace === s.activeWorkspace && !t.pinned).map((t) => t.id).join(","); };

// A press on a tab row activates it at once but must not move the keyboard focus to
// the page until the button is released: moving it releases the press's mouse capture
// and cancels a drag that starts with it. (DevTools input bypasses native capture, so
// the drag check below passes either way; this check catches the focus change.)
export const pressKeepsFocus = check("pressing a tab keeps the focus in the UI until release", async () => {
  const s = await uiState();
  const other = (await tabRows()).find((r) => r.id !== s.active);
  await settleUiFocus();
  await mouse("mousePressed", other.x, other.y);
  await waitFor("activated on press", async () => (await uiState()).active === other.id);
  await sleep(300);
  const focusedWhilePressed = await ui.eval("document.hasFocus()");
  await mouse("mouseReleased", other.x, other.y);
  if (!focusedWhilePressed) throw new Error("the page took the focus while the button was still down");
  await waitFor("page focused after release", async () => !(await ui.eval("document.hasFocus()")));
  // Later checks rely on the previously active tab.
  await command({ cmd: "activate", id: s.active, focus: true });
  await waitFor("previous tab active", async () => (await uiState()).active === s.active);
});

export const dragReorders = check("dragging a tab reorders it", async () => {
  const start = await uiState();
  const before = start.tabs.map((t) => t.id);
  const rows = await tabRows();
  const [first, last] = [rows[0], rows.at(-1)];
  if (rows.length < 2) throw new Error("needs two tabs");
  await nativeDrag(first, { x: last.x, y: last.y + last.h * 0.3 });
  const want = [...before.slice(1), before[0]].join(",");
  await waitFor(`order ${want}`, async () => (await uiState()).tabs.map((t) => t.id).join(",") === want);
  // Later checks rely on the original order and active tab (the press activated the
  // dragged one).
  await command({ cmd: "move_tab", id: before[0], before: before[1], workspace: null, group: null });
  await waitFor("order restored", async () => (await uiState()).tabs.map((t) => t.id).join(",") === before.join(","));
  await command({ cmd: "activate", id: start.active, focus: true });
  await waitFor("previous tab active", async () => (await uiState()).active === start.active);
});

export const rowsHoldStillForTab = check("rows hold still while a dragged tab rests over them", async () => {
  // The landing place comes from the layout, not from the element under the pointer,
  // so the row that makes room does not slide away and back (flicker) on every event.
  const startActive = (await uiState()).active;
  // The previous check activated a tab with the focus; that must land before the press.
  await settleUiFocus();
  // The previous check's rows are still gliding back to their places.
  await atRest(ui);
  const rows = await tabRows();
  const [first, last] = [rows[0], rows.at(-1)];
  if (rows.length < 2) throw new Error("needs two tabs");
  // Where it rests is measured once the dragged row has folded away (see below).
  let point = { x: last.x, y: last.y };
  const seen = [];
  await ui.send("Input.setInterceptDrags", { enabled: true });
  try {
    const intercepted = ui.once("Input.dragIntercepted");
    await mouse("mousePressed", first.x, first.y);
    for (let i = 1; i <= 4; i++) await mouse("mouseMoved", first.x, first.y + i * 3);
    const { data } = await intercepted;
    await ui.send("Input.dispatchDragEvent", { type: "dragEnter", x: first.x, y: first.y, data });
    // The dragged row folds away, so the landing is found from the layout without it
    // (offsetTop, which ignores the rows' slide into the gap): rest on the upper part
    // of the last row's place there, which lands before it and opens the gap above it.
    await atRest(ui);
    point = await ui.eval(`(() => { const list = document.querySelector(".list");
      const row = document.querySelector('.tabs > .row[data-id="${last.id}"]');
      return { x: ${last.x}, y: list.getBoundingClientRect().top - list.scrollTop + row.offsetTop + row.offsetHeight * 0.25 }; })()`);
    for (let i = 0; i < 6; i++) {
      await ui.send("Input.dispatchDragEvent", { type: "dragOver", x: point.x, y: point.y, data });
      await sleep(60);
      seen.push(await ui.eval(`[...document.querySelectorAll(".tabs > .row.shift-down")].map((e) => e.dataset.id ?? e.dataset.group).join()`));
    }
    await ui.send("Input.dispatchDragEvent", { type: "dragCancel", x: point.x, y: point.y, data });
  } finally {
    // Leave no button down and the previously active tab shown for later checks, even
    // when the drag never started (the press activated the dragged tab).
    await mouse("mouseReleased", point.x, point.y);
    await ui.send("Input.setInterceptDrags", { enabled: false });
    await command({ cmd: "activate", id: startActive, focus: true });
    await waitFor("previous tab active", async () => (await uiState()).active === startActive);
  }
  if (new Set(seen).size !== 1 || seen[0] === "") throw new Error(`rows moved between events: ${JSON.stringify(seen)}`);
});

export const dropPins = check("a tab brought to the new tab row is pinned there", async () => {
  const start = await uiState();
  const before = start.tabs.map((t) => t.id);
  await settleUiFocus();
  await atRest(ui);
  const [first] = await tabRows();
  if (!first) throw new Error("needs a tab");
  // The zone arms only once the pointer has been outside it after the rows settled.
  const newTab = () => ui.eval(`(() => { const r = document.querySelector(".new-tab").getBoundingClientRect(); return { x: r.x + r.width / 3, y: r.y + r.height / 2 }; })()`);
  await nativeDrag(first, newTab, { via: [{ x: first.x, y: first.y, rest: 300 }, { x: first.x, y: first.y - 2 }] });
  await waitFor("tab pinned", async () => (await uiState()).tabs.find((t) => t.id === first.id)?.pinned === true);
  // Later checks rely on the original order and active tab.
  await command({ cmd: "set_pinned", id: first.id, pinned: false });
  await command({ cmd: "move_tab", id: before[0], before: before[1] ?? null, workspace: null, group: null });
  await waitFor("order restored", async () => {
    const st = await uiState();
    return st.tabs.map((t) => t.id).join(",") === before.join(",") && !st.tabs.some((t) => t.pinned);
  });
  await command({ cmd: "activate", id: start.active, focus: true });
  await waitFor("previous tab active", async () => (await uiState()).active === start.active);
});

export const highlightFollowsDrag = check("the selection highlight goes with a dragged tab and settles into its new slot", async () => {
  // The active tab's drag image carries the highlight, opaque.
  const [image, fill] = await ui.eval(`(() => { const e = document.createElement("div"); e.className = "row tab active drag-image";
    document.body.append(e); const s = getComputedStyle(e); const r = [s.backgroundImage, s.backgroundColor]; e.remove(); return r; })()`);
  if (!image.includes("gradient") || !fill.startsWith("rgb(")) throw new Error(`the drag image is not opaque: ${image} over ${fill}`);
  const start = await uiState();
  const order = start.tabs.map((t) => t.id);
  const rows = await tabRows();
  if (rows.length < 3) throw new Error("needs three tabs");
  const [first, second, last] = [rows[0], rows[1], rows.at(-1)];
  // Record where each glide starts (the row's final top plus its first offset).
  await ui.eval(`window.glides = []; window.realAnimate = Element.prototype.animate;
    Element.prototype.animate = function (keys, options) {
      const dy = Number(/translate\\([^,]+,\\s*(-?[\\d.]+)px/.exec(keys?.[0]?.transform ?? "")?.[1] ?? NaN);
      glides.push({ id: Number(this.dataset.id), start: this.getBoundingClientRect().top + dy });
      return realAnimate.call(this, keys, options); }; true`);
  try {
    // The press makes the first tab active; dragging it lifts its row, and the
    // highlight goes with it instead of staying at its slot.
    const held = await heldDrag(first);
    await waitFor("first tab active", async () => (await uiState()).active === first.id);
    await held.over(first);
    await sleep(250);
    // The lower half of the last row where the layout puts it once the dragged row has
    // folded: the end of the list.
    const point = await ui.eval(`(() => { const e = document.querySelector('.tab[data-id="${last.id}"]');
      const r = e.getBoundingClientRect(); const dy = new DOMMatrix(getComputedStyle(e).transform).m42;
      return { x: r.x + r.width / 2, y: r.y - dy + r.height * 0.75 }; })()`);
    await held.over(point);
    await sleep(150);
    await held.over(point);
    const during = await ui.eval(`({ shape: getComputedStyle(document.querySelector(".list > .highlight")).opacity,
      lifted: document.querySelector('.tab[data-id="${first.id}"]').classList.contains("drag-source") })`);
    await held.drop(point);
    if (during.shape !== "0" || !during.lifted) throw new Error(`while dragged: ${JSON.stringify(during)}`);
    await waitFor("moved to the end", async () => (await uiState()).tabs.filter((t) => !t.pinned).at(-1)?.id === first.id);
    // It glides into place from where it was dropped, not from its old slot.
    const glide = await waitFor("the dropped row's glide", () => ui.eval(`glides.find((g) => g.id === ${first.id} && Number.isFinite(g.start))`), 2000);
    if (Math.abs(glide.start + first.h / 2 - point.y) > first.h) throw new Error(`glided from ${glide.start}, dropped at ${point.y}`);
    await highlightSettles();
  } finally {
    await ui.eval(`Element.prototype.animate = realAnimate; true`);
  }
  await command({ cmd: "move_tab", id: first.id, before: second.id, workspace: null, group: null });
  await waitFor("order restored", async () => (await uiState()).tabs.map((t) => t.id).join(",") === order.join(","));
  await command({ cmd: "activate", id: start.active, focus: true });
  await waitFor("previous tab active", async () => (await uiState()).active === start.active);
});

export const dragSelection = check("dragging a selected tab takes the whole selection, in the order picked", async () => {
  const { opened, done } = await openTabsToSelect(3);
  try {
    const [a, b, c] = opened;
    // Selected c first, then a: the stack is a, c (the active tab starts it).
    await modifiedClick(ui, await rowOf(c), 2);
    await waitFor(`selection ${a},${c}`, async () => (await selection()) === `${a},${c}`);
    const before = (await order()).split(",").map(Number);
    await nativeDrag(await rowOf(c), await emptySpace());
    const want = [...before.filter((id) => id !== a && id !== c), a, c].join(",");
    await waitFor(`order ${want}`, async () => (await order()) === want);
    // The dropped stack stays selected, to be dragged on.
    await waitFor(`still selected ${a},${c}`, async () => (await selection()) === `${a},${c}`);
    if (!(await uiState()).tabs.some((t) => t.id === b)) throw new Error("the tab between them went missing");
  } finally {
    await done();
  }
});

export const pickUpWithCtrl = check("Ctrl over tabs during a drag picks them up; the stack lands in the order picked", async () => {
  const { opened, done } = await openTabsToSelect(3);
  try {
    const [a, b, c] = opened;
    const before = (await order()).split(",").map(Number);
    const held = await heldDrag(await rowOf(a));
    try {
      // c first, then b, with Ctrl held (DevTools modifiers: Ctrl 2).
      await held.over(await rowOf(c), 2);
      await held.over(await rowOf(b), 2);
      await waitFor("3 tabs carried", () => ui.eval(`document.querySelector(".drag-pile")?.textContent === "3 tabs"`));
      const lifted = await ui.eval(`[${b}, ${c}].every((id) => document.querySelector('.tab[data-id="' + id + '"]').classList.contains("drag-source"))`);
      if (!lifted) throw new Error("the picked-up rows were not lifted");
    } finally {
      await held.drop(await emptySpace());
    }
    const want = [...before.filter((id) => !opened.includes(id)), a, c, b].join(",");
    await waitFor(`order ${want}`, async () => (await order()) === want);
    if (await ui.eval(`!!document.querySelector(".drag-pile")`)) throw new Error("the count stayed after the drop");
  } finally {
    await done();
  }
});

export const pickUpWithCtrlNatively = check("Ctrl held during a real drag picks up the tabs the pointer passes", async () => {
  // DevTools drag events skip the system's drag loop, which reports the modifier keys
  // itself: this check uses the real mouse and keyboard.
  if (!display) throw new Error("needs the isolated display: native input would go to the desktop");
  if (!findProgram("xdotool")) throw new Error("needs xdotool for native input on the isolated display");
  const xdo = (...args) => execFileSync("xdotool", args.map(String), { env: { ...process.env, ...display.env } });
  const { opened, done } = await openTabsToSelect(3);
  let held = false;
  try {
    const [a, , c] = opened;
    const before = (await order()).split(",").map(Number);
    const [wx, wy, frame] = await ui.eval("[screenX, screenY, outerHeight - innerHeight]");
    const to = (p, dx = 0, dy = 0) => [Math.round(wx + p.x + dx), Math.round(wy + frame + p.y + dy)];
    const ra = await rowOf(a);
    xdo("mousemove", ...to(ra));
    await sleep(150);
    xdo("mousedown", 1);
    held = true;
    await sleep(400);
    for (let i = 1; i <= 8; i++) {
      xdo("mousemove", ...to(ra, i, i * 4));
      await sleep(50);
    }
    await waitFor("the drag started", () => ui.eval(`document.body.classList.contains("dragging")`), 3000);
    // Ctrl pressed away from the tabs, then the pointer sweeps onto c: the system reports
    // Ctrl with each movement. (A row the pointer rests over has already slid aside to
    // make room for the drop, so the sweep is what picks tabs up.)
    const end = await emptySpace();
    xdo("mousemove", ...to(end));
    await sleep(200);
    xdo("keydown", "ctrl");
    await sleep(100);
    const rc = await rowOf(c);
    xdo("mousemove", ...to(rc));
    await sleep(200);
    xdo("mousemove", ...to(rc, 2, 1));
    await sleep(200);
    await waitFor("the pile counts 2 tabs", () => ui.eval(`document.querySelector(".drag-pile")?.textContent === "2 tabs"`), 3000);
    xdo("mousemove", ...to(end));
    await sleep(200);
    xdo("keyup", "ctrl");
    xdo("mousemove", ...to(end, 2, 2));
    await sleep(200);
    xdo("mouseup", 1);
    held = false;
    const want = [...before.filter((id) => id !== a && id !== c), a, c].join(",");
    await waitFor(`order ${want}`, async () => (await order()) === want);
  } finally {
    // A failure mid-drag must not leave the button or Ctrl down for the next checks.
    if (held) {
      xdo("keyup", "ctrl");
      xdo("mouseup", 1);
    }
    await done();
  }
});
