// Tabs: the start tab, opening, switching, selecting several, pinning, reordering,
// closing and reopening.
//
// Order: these checks count tabs. "first tab loads the start URL" runs first, on the one
// tab the browser starts with. "new tab opens next to the active tab" expects exactly
// one tab before it, and "switching tabs", "a tab can be pinned" and "tabs can be
// reordered" expect exactly the two tabs it leaves, in their original order and none
// pinned (the drag checks between them restore both). "closing the active tab selects a
// neighbour" expects the first tab to show Fixture Two (left by the navigation checks)
// and leaves one tab. "a closed tab can be reopened" expects no other tab at
// /one.html. The selection checks and "a closed tab's row collapses once" open the
// tabs they use and close them, and put back the active tab, so the two tabs are as
// they found them.

import { origin } from "../lib/fixtures.mjs";
import { sleep, targets, waitFor, Session, check, ui, uiState, command, activeTitle, atRest } from "../lib/harness.mjs";
import { click, modifiedClick, rightClick } from "../lib/input.mjs";
import { openTabsToSelect, rowOf, selection, settleUiFocus } from "../lib/sidebar.mjs";
import { openMenu, chooseItem, labelsOf } from "../lib/surface.mjs";

// DevTools modifiers.
const CTRL = 2;
const SHIFT = 8;
const selectedRows = () => ui.eval(`[...document.querySelectorAll(".tab.selected")].map((e) => e.dataset.id).join()`);

export const firstTabLoads = check("first tab loads the start URL", async () => {
  await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
});

export const newTabOpensNextToActive = check("new tab opens next to the active tab and becomes active", async () => {
  const before = await uiState();
  await command({ cmd: "new_tab" });
  // The tab is added and then activated; states pushed in between show it inactive.
  await waitFor("the new tab, active", async () => {
    const s = await uiState();
    return s.tabs.length === 2 && s.active !== before.active;
  });
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  await waitFor("title One in new tab", async () => (await activeTitle()) === "Fixture One");
});

export const switchingTabs = check("switching tabs", async () => {
  const s = await uiState();
  const other = s.tabs.find((t) => t.id !== s.active);
  await command({ cmd: "activate", id: other.id, focus: true });
  await waitFor("activation", async () => (await uiState()).active === other.id);
  await command({ cmd: "next_tab" });
  await waitFor("cycled", async () => (await uiState()).active === s.active);
});

export const pinAndUnpin = check("a tab can be pinned and unpinned", async () => {
  const id = (await uiState()).active;
  const pinned = (want) => async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === want;
  await command({ cmd: "set_pinned", id, pinned: true });
  await waitFor("pinned", pinned(true));
  await command({ cmd: "set_pinned", id, pinned: false });
  await waitFor("not pinned", pinned(false));
});

export const reorderPinnedFirst = check("tabs can be reordered and pinned tabs stay first", async () => {
  const ids = async () => (await uiState()).tabs.map((t) => t.id);
  const [a, b] = await ids();
  await command({ cmd: "move_tab", id: b, before: a, workspace: null, group: null });
  await waitFor("b before a", async () => (await ids()).join() === [b, a].join());
  await command({ cmd: "move_tab", id: b, before: null, workspace: null, group: null });
  await waitFor("b last", async () => (await ids()).join() === [a, b].join());
  // Pinning the last tab moves it to the front; it cannot be moved behind unpinned tabs.
  await command({ cmd: "set_pinned", id: b, pinned: true });
  await waitFor("pinned b first", async () => (await ids()).join() === [b, a].join());
  await command({ cmd: "move_tab", id: b, before: null, workspace: null, group: null });
  await sleep(300);
  if ((await ids()).join() !== [b, a].join()) throw new Error("a pinned tab moved behind an unpinned one");
  await command({ cmd: "set_pinned", id: b, pinned: false });
  await waitFor("b unpinned", async () => (await uiState()).tabs.every((t) => !t.pinned));
});

export const closeSelectsNeighbour = check("closing the active tab selects a neighbour", async () => {
  await command({ cmd: "close_tab", id: null });
  await waitFor("1 tab", async () => (await uiState()).tabs.length === 1);
  await waitFor("title Two", async () => (await activeTitle()) === "Fixture Two");
});

export const newTabPage = check("new tabs show the new tab page with an empty address", async () => {
  const before = (await uiState()).tabs.length;
  await command({ cmd: "new_tab" });
  await waitFor("new tab page", async () => (await targets()).some((t) => t.title === "New tab"));
  const s = await uiState();
  if (s.tabs.length !== before + 1) throw new Error("no tab was added");
  if (s.url !== "about:blank") throw new Error(`address is ${s.url}`);
  // The page and its default photo come from the browser itself (ADR 0071).
  const page = new Session((await targets()).find((t) => t.title === "New tab").webSocketDebuggerUrl);
  await waitFor("photo shown", () => page.eval("document.querySelector('.bg-photo')?.complete && document.querySelector('.bg-photo').naturalWidth > 0"));
  page.close();
  await command({ cmd: "close_tab", id: null });
  await waitFor("tab closed", async () => (await uiState()).tabs.length === before);
});

export const reopenClosedTab = check("a closed tab can be reopened", async () => {
  const url = `${origin}/one.html`;
  await command({ cmd: "open_tab", url });
  await waitFor("tab opened", async () => (await uiState()).tabs.some((t) => t.url === url));
  const id = (await uiState()).tabs.find((t) => t.url === url).id;
  await command({ cmd: "close_tab", id });
  await waitFor("tab closed", async () => !(await uiState()).tabs.some((t) => t.url === url));
  await command({ cmd: "reopen_closed_tab" });
  await waitFor("tab reopened", async () => (await uiState()).tabs.some((t) => t.url === url));
  await command({ cmd: "close_tab", id: (await uiState()).tabs.find((t) => t.url === url).id });
  await waitFor("reopened tab closed", async () => !(await uiState()).tabs.some((t) => t.url === url));
});

export const selectWithCtrlAndShift = check("Ctrl+click and Shift+click select tabs, and Escape or a plain click ends the selection", async () => {
  const { opened, done } = await openTabsToSelect(4);
  try {
    const [a, b, c, d] = opened;
    // The first Ctrl+click selects the active tab too; the order is the order picked.
    await modifiedClick(ui, await rowOf(c), CTRL);
    await waitFor(`selection ${a},${c}`, async () => (await selection()) === `${a},${c}`);
    await modifiedClick(ui, await rowOf(b), CTRL);
    await waitFor(`selection ${a},${c},${b}`, async () => (await selection()) === `${a},${c},${b}`);
    await waitFor("rows marked", async () => (await selectedRows()) === `${a},${b},${c}`);
    // Ctrl+click on a selected tab takes it out.
    await modifiedClick(ui, await rowOf(a), CTRL);
    await waitFor(`selection ${c},${b}`, async () => (await selection()) === `${c},${b}`);
    // Shift+click selects from the tab clicked last (a) to the clicked one, in list order.
    await modifiedClick(ui, await rowOf(d), SHIFT);
    await waitFor(`range ${a}..${d}`, async () => (await selection()) === `${a},${b},${c},${d}`);
    if ((await uiState()).active !== a) throw new Error("selecting changed the active tab");
    // Escape ends it.
    await ui.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
    await ui.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
    await waitFor("no selection after Escape", async () => (await selection()) === "" && (await selectedRows()) === "");
    // So does a plain click, which shows the tab.
    await modifiedClick(ui, await rowOf(b), CTRL);
    await waitFor(`selection ${a},${b}`, async () => (await selection()) === `${a},${b}`);
    await modifiedClick(ui, await rowOf(d), 0);
    await waitFor("no selection after a click", async () => (await selection()) === "" && (await uiState()).active === d);
  } finally {
    await done();
  }
});

export const closeSelection = check("Ctrl+W and the tab menu close every selected tab", async () => {
  const { opened, done } = await openTabsToSelect(4);
  try {
    const [a, b, c, d] = opened;
    await modifiedClick(ui, await rowOf(b), CTRL);
    await waitFor(`selection ${a},${b}`, async () => (await selection()) === `${a},${b}`);
    // Ctrl+W, sent to the UI page as a user's key press is; the nearest tab that stays
    // is shown, not the other selected one.
    for (const type of ["rawKeyDown", "keyUp"]) {
      await ui.send("Input.dispatchKeyEvent", { type, key: "w", code: "KeyW", windowsVirtualKeyCode: 0x57, nativeVirtualKeyCode: 0x57, modifiers: CTRL });
    }
    await waitFor(`${a} and ${b} closed`, async () => !(await uiState()).tabs.some((t) => t.id === a || t.id === b));
    const s = await uiState();
    if (s.active !== c) throw new Error(`tab ${s.active} shown after closing the selection, not ${c}`);
    if (!s.tabs.some((t) => t.id === c) || !s.tabs.some((t) => t.id === d)) throw new Error("a tab that was not selected closed");
    // The menu of a selected tab acts on them all.
    await settleUiFocus();
    await modifiedClick(ui, await rowOf(d), CTRL);
    await waitFor(`selection ${c},${d}`, async () => (await selection()) === `${c},${d}`);
    await rightClick(ui, await rowOf(d));
    const menu = await openMenu("tab");
    const labels = labelsOf(menu.items);
    for (const want of ["Pin 2 tabs", "Show side by side", "New group with these tabs", "Close 2 tabs"]) {
      if (!labels.includes(want)) throw new Error(`no "${want}" in ${JSON.stringify(labels)}`);
    }
    await chooseItem(menu, "Close 2 tabs");
    await waitFor(`${c} and ${d} closed`, async () => !(await uiState()).tabs.some((t) => t.id === c || t.id === d));
  } finally {
    await done();
  }
});

/**
 * Watches tabs `ids` (next to each other, in list order) close, frame by frame, from
 * the moment `act` starts closing them until the state no longer lists them and their
 * last copies are gone: every element drawn for each (its row, or the copy that
 * collapses where it was), and the top of the row that was below the last of them (the
 * new tab row after the last tab). Returns the frames.
 */
async function watchClose(ids, act) {
  await ui.call((ids) => {
    const row = document.querySelector(`.tabs > .tab[data-id="${ids.at(-1)}"]`);
    const next = row?.nextElementSibling ?? document.querySelector(".tabs + .new-tab-row");
    const rec = { frames: [], on: true };
    globalThis.closeWatch = rec;
    const step = () => {
      if (!rec.on) return;
      const drawn = ids.map((id) => [...document.querySelectorAll(`.list [data-id="${id}"]`)].map((e) => {
        const r = e.getBoundingClientRect();
        return { copy: e.classList.contains("row-ghost"), bottom: r.bottom, h: r.height, opacity: Number(getComputedStyle(e).opacity) };
      }).filter((e) => e.h > 0.5 && e.opacity > 0.02));
      rec.frames.push({ drawn, nextTop: next?.isConnected ? next.getBoundingClientRect().top : null });
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }, ids);
  await act();
  await waitFor(`tabs ${ids} closed`, async () => !(await uiState()).tabs.some((t) => ids.includes(t.id)));
  await atRest(ui);
  return ui.eval("globalThis.closeWatch.on = false, globalThis.closeWatch.frames");
}

/**
 * What is wrong in `frames` (see `watchClose`): a tab drawn twice in one frame, seen
 * again after it had shrunk (its row coming back, or a copy appearing at full size), a
 * copy of it drawn where the row below already is, or the row below moving down while
 * the gap closes.
 */
function closeFlaws(frames) {
  const flaws = [];
  const least = [];
  /** The highest the row below has come up. */
  let nextTop = null;
  frames.forEach((f, at) => {
    f.drawn.forEach((drawn, tab) => {
      if (drawn.length > 1) flaws.push(`frame ${at}: tab ${tab + 1} drawn ${drawn.length} times`);
      // How much of the tab is seen: its height times its opacity.
      const seen = drawn.reduce((n, e) => n + e.h * e.opacity, 0);
      if (seen > (least[tab] ?? Infinity) + 4) flaws.push(`frame ${at}: tab ${tab + 1} ${seen.toFixed(1)} px seen again after ${least[tab].toFixed(1)}`);
      least[tab] = Math.min(least[tab] ?? Infinity, seen);
      for (const e of drawn) {
        if (f.nextTop !== null && e.opacity > 0.1 && e.bottom > f.nextTop + 1) {
          flaws.push(`frame ${at}: ${e.copy ? "a copy" : "the row"} of tab ${tab + 1} at opacity ${e.opacity.toFixed(2)} reaches ${(e.bottom - f.nextTop).toFixed(1)} px into the row below`);
        }
      }
    });
    // The glide's curve overshoots by about a pixel and comes back; a row snapping back
    // or settling lower moves more.
    if (f.nextTop !== null && nextTop !== null && f.nextTop > nextTop + 2) {
      flaws.push(`frame ${at}: the row below moved down ${(f.nextTop - nextTop).toFixed(1)} px from where it had come up to`);
    }
    if (f.nextTop !== null) nextTop = Math.min(nextTop ?? Infinity, f.nextTop);
  });
  if (frames.length < 10) flaws.push(`only ${frames.length} frames recorded`);
  return flaws;
}

/** Clicks the close button of tab `id`'s row, shown while the pointer is over the row. */
async function clickCloseButton(id) {
  const row = await rowOf(id);
  await ui.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: row.x, y: row.y });
  const button = await waitFor("the close button shown", () => ui.call((id) => {
    const e = document.querySelector(`.tab[data-id="${id}"] .close`);
    const r = e?.getBoundingClientRect();
    return r && getComputedStyle(e).opacity === "1" && { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  }, id));
  await click(ui, button, "left");
}

export const closedRowCollapsesOnce = check("a closed tab's row collapses once, never drawn again or twice, by its button, a middle click and Ctrl+W, alone or with the tab below", async () => {
  const { opened, done } = await openTabsToSelect(7);
  // The new tab row after the last tab is the row below that must not be overlapped
  // or pushed down; it is above the tabs by default, so it is moved and put back.
  await command({ cmd: "set_new_tab_position", position: "bottom" });
  await waitFor("new tab row last", async () => (await uiState()).settings.newTabPosition === "bottom");
  try {
    const [a, b, c, d, e, f, g] = opened;
    const report = [];
    const watch = async (how, ids, act) => report.push(...closeFlaws(await watchClose(ids, act)).slice(0, 2).map((x) => `${how}: ${x}`));
    // A tab in the background, by its close button.
    await watch("close button", [c], () => clickCloseButton(c));
    // The last tab of a group: the tab above it ends the group then.
    await command({ cmd: "new_group", tab: d });
    const group = await waitFor("group", async () => (await uiState()).tabs.find((t) => t.id === d)?.group);
    await command({ cmd: "move_tab", id: e, before: f, workspace: null, group });
    await waitFor("two tabs in the group", async () => (await uiState()).tabs.filter((t) => t.group === group).length === 2);
    await atRest(ui);
    await watch("close button, last tab of a group", [e], () => clickCloseButton(e));
    await command({ cmd: "ungroup", id: group });
    await waitFor("ungrouped", async () => (await uiState()).tabs.find((t) => t.id === d)?.group === null);
    // The active tab, by a middle click.
    await watch("middle click", [a], async () => click(ui, await rowOf(a), "middle"));
    // The active tab again, by Ctrl+W, which the browser carries out itself.
    await command({ cmd: "activate", id: b, focus: false });
    await waitFor(`tab ${b} shown`, async () => (await uiState()).active === b);
    await settleUiFocus();
    const ctrlW = async () => {
      for (const type of ["rawKeyDown", "keyUp"]) {
        await ui.send("Input.dispatchKeyEvent", { type, key: "w", code: "KeyW", windowsVirtualKeyCode: 0x57, nativeVirtualKeyCode: 0x57, modifiers: CTRL });
      }
    };
    await watch("Ctrl+W", [b], ctrlW);
    // Two tabs next to each other, selected, by Ctrl+W: they collapse as one block.
    await command({ cmd: "activate", id: f, focus: false });
    await waitFor(`tab ${f} shown`, async () => (await uiState()).active === f);
    await settleUiFocus();
    await modifiedClick(ui, await rowOf(g), CTRL);
    await waitFor(`selection ${f},${g}`, async () => (await selection()) === `${f},${g}`);
    await watch("Ctrl+W on two tabs", [f, g], ctrlW);
    if (report.length) throw new Error(report.join("; "));
  } finally {
    await command({ cmd: "set_new_tab_position", position: "top" });
    await done();
  }
});
