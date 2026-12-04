// The sidebar's tab list: rows and their places, groups made for drag checks, the
// selection highlight, and the empty space below the rows.

import { origin } from "./fixtures.mjs";
import { sleep, waitFor, ui, uiState, command, atRest } from "./harness.mjs";

/** The tab rows of the sidebar, with their centres and heights. */
export const tabRows = () => ui.eval(`[...document.querySelectorAll(".tab")].map((e) => {
  const r = e.getBoundingClientRect(); return { id: +e.dataset.id, x: r.x + r.width / 2, y: r.y + r.height / 2, h: r.height }; })`);

// Groups and workspaces, driven through commands and real pointer drags.
export const shownIn = (st, w) => st.tabs.filter((t) => t.workspace === w && !t.pinned);

// The element is scrolled into view first: DevTools only delivers input inside the
// viewport, and a tiling compositor may give the window little room. Rows glide after
// every change, so the point is only taken once the element itself is under it (a row
// gliding past would otherwise take the press).
export const rectOf = async (selector) => {
  await atRest(ui);
  const found = await waitFor(`${selector} under its own centre`, () => ui.call((selector) => {
    const e = document.querySelector(selector);
    if (!e) return { missing: true };
    e.scrollIntoView({ block: "nearest" });
    const r = e.getBoundingClientRect(); const x = r.x + r.width / 2, y = r.y + r.height / 2;
    return e.contains(document.elementFromPoint(x, y)) && { x, y, h: r.height };
  }, selector), 3000);
  return found.missing ? null : found;
};

// Makes a group of the last two unpinned tabs of the workspace on screen (opening tabs
// until it has `count`) and returns the group with the workspace's tab ids before it.
export const groupOfLastTwo = async (count) => {
  let st = await uiState();
  for (let n = shownIn(st, st.activeWorkspace).length; n < count; n++) await command({ cmd: "open_tab", url: `${origin}/two.html` });
  st = await waitFor(`${count} tabs`, async () => { const x = await uiState(); return shownIn(x, x.activeWorkspace).length >= count ? x : null; });
  const ids = shownIn(st, st.activeWorkspace).map((t) => t.id);
  const [x, y] = ids.slice(-2);
  await command({ cmd: "new_group", tab: x });
  const g = await waitFor("group", async () => (await uiState()).tabs.find((t) => t.id === x)?.group);
  await command({ cmd: "move_tab", id: y, before: null, workspace: null, group: g });
  await waitFor("two tabs in the group", async () => (await uiState()).tabs.filter((t) => t.group === g).length === 2);
  await waitFor("header drawn", () => ui.eval(`!!document.querySelector('.group-header[data-group="${g}"]')`));
  return { g, ids };
};

export const shownOrder = async () => { const x = await uiState(); return shownIn(x, x.activeWorkspace).map((t) => t.id).join(","); };

// The highlight shape and the active row: where each is seen, and whether the shape shows.
export const highlightAndActive = () => ui.eval(`(() => {
  const h = document.querySelector(".list > .highlight"), row = document.querySelector('.tab[data-id="' + state.active + '"]');
  if (!h || !row) return null;
  const a = h.getBoundingClientRect(), b = row.getBoundingClientRect();
  return { opacity: getComputedStyle(h).opacity, dy: a.top - b.top, dh: a.height - b.height,
    rowFill: getComputedStyle(row).backgroundColor, rowShifted: row.classList.contains("shift-down") }; })()`);

export const highlightSettles = () => waitFor("the highlight on the active row", async () => {
  const h = await highlightAndActive();
  return h && h.opacity === "1" && Math.abs(h.dy) < 1 && Math.abs(h.dh) < 1;
}, 3000);

// The list's empty space below the last row, in UI page coordinates.
export const emptySpace = () => ui.eval(`(() => {
  const list = document.querySelector(".list").getBoundingClientRect();
  const rows = [...document.querySelectorAll(".list .row")].map((r) => r.getBoundingClientRect().bottom);
  const bottom = Math.max(list.top, ...rows);
  return { x: list.left + list.width / 2, y: (bottom + list.bottom) / 2, room: list.bottom - bottom };
})()`);

/**
 * Gives the UI the keyboard focus and waits until it has kept it for 500 ms. Focus
 * changes that earlier checks requested (`activate` with `focus`) are applied
 * asynchronously; one landing after a press on a row would move the focus to the page,
 * which releases the press's mouse capture and cancels the drag it starts (and the
 * focus leaving the UI ends a selection of tabs).
 */
export const settleUiFocus = async () => {
  let settled = false;
  for (let attempt = 0; attempt < 5 && !settled; attempt++) {
    await command({ cmd: "focus_address_bar" });
    await waitFor("UI focused", () => ui.eval("document.hasFocus()"));
    await sleep(500);
    settled = await ui.eval("document.hasFocus()");
  }
  if (!settled) throw new Error("the UI never kept the focus for 500 ms");
};

/**
 * Opens `count` tabs next to the active one for a check of selecting or dragging several
 * tabs, shows the first of them without moving the focus and gives the UI the focus.
 * Returns the new tabs in list order and `done`, which closes them and shows the tab
 * that was active before, as later checks expect.
 */
export const openTabsToSelect = async (count) => {
  const start = await uiState();
  const known = new Set(start.tabs.map((t) => t.id));
  for (let i = 0; i < count; i++) await command({ cmd: "open_tab", url: `${origin}/two.html` });
  const opened = await waitFor(`${count} tabs opened`, async () => {
    const ids = (await uiState()).tabs.map((t) => t.id).filter((id) => !known.has(id));
    return ids.length === count ? ids : null;
  });
  await command({ cmd: "activate", id: opened[0], focus: false });
  await waitFor("first new tab shown", async () => (await uiState()).active === opened[0]);
  await settleUiFocus();
  await atRest(ui);
  const done = async () => {
    await command({ cmd: "clear_selection" });
    const left = (await uiState()).tabs.map((t) => t.id).filter((id) => opened.includes(id));
    if (left.length) await command({ cmd: "close_tabs", ids: left });
    await waitFor("opened tabs closed", async () => !(await uiState()).tabs.some((t) => opened.includes(t.id)));
    await command({ cmd: "activate", id: start.active, focus: true });
    await waitFor("previous tab active", async () => (await uiState()).active === start.active);
  };
  return { opened, done };
};

/** The centre of tab `id`'s row, once the rows are at rest. */
export const rowOf = (id) => rectOf(`.tab[data-id="${id}"]`);

/** The selection the browser keeps, as a comma-separated list of ids. */
export const selection = async () => (await uiState()).selection.join(",");
