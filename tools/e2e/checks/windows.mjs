// More than one window: Ctrl+N, moving tabs to a new window with their pages kept (from
// the tab menu and by dragging them out of the window), dragging a tab onto another
// window's sidebar, and closing one window while another stays open.
//
// Order: after the tab checks, which leave two tabs in the first window. Each check opens
// the tabs it moves and closes every window it opened, so the checks after these see the
// first window as it was (its tabs, active tab and workspace, its size) and no other
// window. The drag checks use real input (xdotool) on the isolated display: DevTools
// drags never leave the page. Restoring windows is in restore.mjs. "no observer is added
// twice" runs later, before the first check that opens a private tab.

import { execFileSync } from "node:child_process";
import { origin } from "../lib/fixtures.mjs";
import { sleep, waitFor, check, ui, uiState, command, targets, allTargets, Session, child, display, findProgram, stderr } from "../lib/harness.mjs";
import { settleUiFocus } from "../lib/sidebar.mjs";

export const uiTargets = async () => (await targets()).filter((t) => t.title === "Browser UI");

/** A session with the UI page of the window opened since `before` (UI targets then). */
export const newWindowUi = async (before) => {
  const known = new Set(before.map((t) => t.id));
  const target = await waitFor("the new window's UI page", async () => (await uiTargets()).find((t) => !known.has(t.id)), 15000);
  const session = new Session(target.webSocketDebuggerUrl);
  await session.open;
  return { session, id: target.id };
};

export const stateOf = async (session) => JSON.parse(await session.eval("JSON.stringify(state)"));
export const commandIn = (session, cmd) =>
  session.call((request) => new Promise((r) => cefQuery({ request, onSuccess: r, onFailure: (c, m) => r("ERR " + c + " " + m) })),
    JSON.stringify(cmd));

/** Closes the window whose UI page is `win` and waits until it and the pages of `tabs` are gone. */
export const closeWindow = async (win, tabs = []) => {
  await commandIn(win.session, { cmd: "close_window" }).catch((e) => {
    if (!e.message.includes("connection closed")) throw e;
  });
  win.session.close();
  await waitFor("the window's UI page gone", async () => !(await uiTargets()).some((t) => t.id === win.id), 15000);
  for (const id of tabs) await waitFor(`tab page ${id} gone`, async () => !(await allTargets()).some((t) => t.id === id), 15000);
  if (child.exitCode !== null) throw new Error("closing one window ended the browser");
};

/** Opens a fixture page in a new tab of the first window and marks its document. */
const markedTab = async (name) => {
  const token = `win${Math.random().toString(16).slice(2, 10)}`;
  await command({ cmd: "open_tab", url: `${origin}/one.html?${name}-${token}` });
  const tab = await waitFor("the tab listed", async () => (await uiState()).tabs.find((t) => t.url.includes(token)));
  const target = await waitFor("its page", async () => (await targets()).find((t) => t.url.includes(token)));
  const page = new Session(target.webSocketDebuggerUrl);
  await page.open;
  await waitFor("its page loaded", () => page.eval("document.readyState === 'complete'"));
  // Kept by the document only: a reload or a new browser would lose it.
  await page.eval(`window.kept = ${JSON.stringify(token)}`);
  return { id: tab.id, target: target.id, page, token };
};

/** Whether the marked page still runs the same document, and is shown. */
const keptAndShown = async (marked) => {
  const [kept, visible] = await marked.page.eval("[window.kept, document.visibilityState]");
  if (kept !== marked.token) throw new Error(`the page was loaded again (kept ${kept})`);
  if (visible !== "visible") throw new Error(`the moved page is ${visible}`);
};

const sameTabs = async (start) => {
  const now = await uiState();
  const ids = (s) => s.tabs.map((t) => t.id).join(",");
  if (ids(now) !== ids(start)) throw new Error(`the first window's tabs changed: ${ids(start)} -> ${ids(now)}`);
};

export const ctrlNOpensWindow = check("Ctrl+N opens a window with its own sidebar and tab; closing it closes only its tabs", async () => {
  const start = await uiState();
  const before = await uiTargets();
  // DevTools modifiers: Ctrl 2.
  for (const type of ["rawKeyDown", "keyUp"]) {
    await ui.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode: 0x4e, nativeVirtualKeyCode: 0x4e, modifiers: 2 });
  }
  const second = await newWindowUi(before);
  try {
    const state = await waitFor("its own tab", async () => {
      const s = await stateOf(second.session);
      return s.tabs.length === 1 && s.active === s.tabs[0].id ? s : null;
    });
    if (start.tabs.some((t) => t.id === state.active)) throw new Error("the new window lists a tab of the first one");
    if ((await uiState()).tabs.some((t) => t.id === state.active)) throw new Error("the first window lists the new window's tab");
    await sameTabs(start);
  } finally {
    await closeWindow(second);
  }
  await sameTabs(start);
});

export const menuMovesToNewWindow = check("a tab moved to a new window from its menu keeps its page", async () => {
  const start = await uiState();
  const marked = await markedTab("menu");
  const before = await uiTargets();
  await command({ cmd: "move_tabs_to_new_window", ids: [marked.id], screen: null });
  const second = await newWindowUi(before);
  try {
    await waitFor("the tab shown in the new window", async () => (await stateOf(second.session)).active === marked.id);
    await waitFor("the tab gone from the first window", async () => !(await uiState()).tabs.some((t) => t.id === marked.id));
    if (!(await allTargets()).some((t) => t.id === marked.target)) throw new Error("the tab's page was replaced");
    await waitFor("the page shown", async () => (await marked.page.eval("document.visibilityState")) === "visible");
    await keptAndShown(marked);
    const left = await uiState();
    if (!left.tabs.some((t) => t.id === left.active)) throw new Error("the first window shows no tab of its own");
  } finally {
    marked.page.close();
    await closeWindow(second, [marked.target]);
  }
  await sameTabs(start);
  await command({ cmd: "activate", id: start.active, focus: true });
  await waitFor("previous tab active", async () => (await uiState()).active === start.active);
});

/** Native input on the isolated display (DevTools drags never leave the page). */
const nativeInput = () => {
  if (!display) throw new Error("needs the isolated display: native input would go to the desktop");
  if (!findProgram("xdotool")) throw new Error("needs xdotool for native input on the isolated display");
  return (...args) => execFileSync("xdotool", args.map(String), { env: { ...process.env, ...display.env } });
};

/** A point of a UI page (client coordinates) on the screen. */
const onScreen = async (session, p) => {
  const [x, y, frame] = await session.eval("[screenX, screenY, outerHeight - innerHeight]");
  return [Math.round(x + p.x), Math.round(y + frame + p.y)];
};

/** Where tab `id`'s row is in the first window's sidebar: a point near its left end. */
const rowGrip = (id) => ui.eval(`(() => {
  const e = document.querySelector('.list .tab[data-id="${id}"]');
  e.scrollIntoView({ block: "nearest" });
  const r = e.getBoundingClientRect();
  return { x: r.left + 16, y: r.top + r.height / 2 };
})()`);

/**
 * Presses at `from` (screen), drags in small steps to `to` and lets go there; `atEnd`
 * runs while the drag rests at `to`, before the release.
 */
const realDrag = async (xdo, from, to, atEnd = async () => {}) => {
  let held = false;
  try {
    xdo("mousemove", ...from);
    await sleep(150);
    xdo("mousedown", 1);
    held = true;
    await sleep(400);
    for (let i = 1; i <= 8; i++) {
      xdo("mousemove", from[0] + i, from[1] + i * 3);
      await sleep(50);
    }
    await waitFor("the drag started", () => ui.eval(`document.body.classList.contains("dragging")`), 3000);
    const steps = 12;
    for (let i = 1; i <= steps; i++) {
      xdo("mousemove", Math.round(from[0] + ((to[0] - from[0]) * i) / steps), Math.round(from[1] + ((to[1] - from[1]) * i) / steps));
      await sleep(60);
    }
    await sleep(200);
    xdo("mousemove", to[0] + 2, to[1] + 2);
    await sleep(200);
    await atEnd();
    xdo("mouseup", 1);
    held = false;
  } finally {
    // A failure mid-drag must not leave the button down for the next checks.
    if (held) xdo("mouseup", 1);
  }
};

export const tearOffKeepsPage = check("a tab dragged out of the window opens in a new window there, with its page kept", async () => {
  const xdo = nativeInput();
  const start = await uiState();
  const marked = await markedTab("torn");
  const before = await uiTargets();
  let second = null;
  try {
    await settleUiFocus();
    const from = await onScreen(ui, await rowGrip(marked.id));
    const [wy, wh, availW, availH] = await ui.eval("[screenY, outerHeight, screen.availWidth, screen.availHeight]");
    // Straight down out of the sidebar, past the window's bottom edge, on the display:
    // the drag leaves from a sidebar target, which Chromium still reports as a move.
    const to = [from[0], Math.min(wy + wh + 40, availH - 10)];
    if (to[1] <= wy + wh) throw new Error(`no room below the window (${wy}+${wh} on ${availH})`);
    await realDrag(xdo, from, to);
    second = await newWindowUi(before);
    await waitFor("the tab shown in the new window", async () => (await stateOf(second.session)).active === marked.id);
    await waitFor("the tab gone from the first window", async () => !(await uiState()).tabs.some((t) => t.id === marked.id));
    if (!(await allTargets()).some((t) => t.id === marked.target)) throw new Error("the tab's page was replaced");
    await waitFor("the page shown", async () => (await marked.page.eval("document.visibilityState")) === "visible");
    await keptAndShown(marked);
    // The sidebar's first row under the pointer, kept on the display.
    const [x, y, w, h] = await second.session.eval("[screenX, screenY, outerWidth, outerHeight]");
    const want = [Math.max(0, Math.min(to[0] - 60, availW - w)), Math.max(0, Math.min(to[1] - 60, availH - h))];
    if (Math.abs(x - want[0]) > 2 || Math.abs(y - want[1]) > 2) throw new Error(`the new window is at ${x},${y}, not ${want}`);
  } finally {
    marked.page.close();
    if (second) await closeWindow(second, [marked.target]);
    else await command({ cmd: "close_tabs", ids: [marked.id] });
  }
  await sameTabs(start);
  await command({ cmd: "activate", id: start.active, focus: true });
  await waitFor("previous tab active", async () => (await uiState()).active === start.active);
});

/** The X window at `x`, `y` on the screen (the pointer is moved there). */
const xWindowAt = (xdo, x, y) => {
  xdo("mousemove", x, y);
  const id = /WINDOW=(\d+)/.exec(xdo("getmouselocation", "--shell").toString())?.[1];
  if (!id) throw new Error(`no window at ${x},${y}`);
  return id;
};

export const dragBetweenWindows = check("a tab dragged onto another window's sidebar moves there with its page; a move without that drag is refused", async () => {
  const xdo = nativeInput();
  const start = await uiState();
  const host = await markedTab("host");
  // The windows side by side: Chromium finds the window under a drag in its own order of
  // its windows, which without a window manager is not the stacking on screen.
  const [wx, wy, ww, wh, frame] = await ui.eval("[screenX, screenY, outerWidth, outerHeight, outerHeight - innerHeight]");
  const first = xWindowAt(xdo, wx + 40, wy + frame + 200);
  const half = 660;
  xdo("windowsize", first, half, wh);
  await waitFor("the first window narrowed", async () => (await ui.eval("outerWidth")) === half);
  const before = await uiTargets();
  // New windows take the size of the window they come from; the grab offset is 60, 60.
  await command({ cmd: "move_tabs_to_new_window", ids: [host.id], screen: [wx + half + 20 + 60, wy + 60] });
  const second = await newWindowUi(before);
  const marked = await markedTab("cross");
  try {
    await waitFor("the new window shows its tab", async () => (await stateOf(second.session)).active === host.id);
    const [left, width] = await second.session.eval("[screenX, outerWidth]");
    if (left < wx + half || left + width > (await ui.eval("screen.availWidth"))) throw new Error(`the windows overlap or leave the screen: second at ${left}, ${width} wide`);
    // Without a drag of the first window's, the second may not take its tabs.
    // Commands run after the bridge answers, so refusals show only in what stays put.
    const windowsBefore = (await uiTargets()).length;
    await commandIn(second.session, { cmd: "move_tabs", ids: [marked.id], before: null, workspace: null, group: null });
    await commandIn(second.session, { cmd: "move_tabs_to_new_window", ids: [marked.id], screen: null });
    await commandIn(second.session, { cmd: "move_tabs_to_new_window", ids: [host.id], screen: null });
    await sleep(1000);
    if (!(await uiState()).tabs.some((t) => t.id === marked.id)) throw new Error("the second window took a tab of the first without a drag");
    if ((await stateOf(second.session)).tabs.map((t) => t.id).join(",") !== String(host.id)) throw new Error("the second window's tabs changed");
    if ((await uiTargets()).length !== windowsBefore) throw new Error("a refused move opened a window");

    await settleUiFocus();
    const from = await onScreen(ui, await rowGrip(marked.id));
    const space = await second.session.eval(`(() => {
      const list = document.querySelector(".list").getBoundingClientRect();
      const rows = [...document.querySelectorAll(".list .row")].map((r) => r.getBoundingClientRect().bottom);
      const bottom = Math.max(list.top, ...rows);
      return { x: list.left + list.width / 2, y: (bottom + list.bottom) / 2 };
    })()`);
    const to = await onScreen(second.session, space);
    let feedback = false;
    await realDrag(xdo, from, to, async () => {
      feedback = await waitFor("the second window's sidebar takes the drag", () =>
        second.session.eval(`document.body.classList.contains("dragging") && !!document.querySelector(".drag-over")`), 3000).catch(() => false);
    });
    if (!feedback) throw new Error("the second window showed no drop feedback during the drag");
    await waitFor("the tab listed in the second window", async () => (await stateOf(second.session)).tabs.some((t) => t.id === marked.id));
    await waitFor("the tab gone from the first window", async () => !(await uiState()).tabs.some((t) => t.id === marked.id));
    await waitFor("the moved tab shown", async () => (await stateOf(second.session)).active === marked.id);
    if (!(await allTargets()).some((t) => t.id === marked.target)) throw new Error("the tab's page was replaced");
    await waitFor("the page shown", async () => (await marked.page.eval("document.visibilityState")) === "visible");
    await keptAndShown(marked);
    if (await second.session.eval(`document.body.classList.contains("dragging")`)) throw new Error("the second window still shows the drag");
  } finally {
    marked.page.close();
    host.page.close();
    const inFirst = (await uiState()).tabs.filter((t) => t.id === marked.id).map((t) => t.id);
    if (inFirst.length) await command({ cmd: "close_tabs", ids: inFirst });
    await closeWindow(second, [host.target, marked.target]);
    xdo("windowsize", first, ww, wh);
    await waitFor("the first window's size back", async () => (await ui.eval("outerWidth")) === ww);
  }
  await sameTabs(start);
  await command({ cmd: "activate", id: start.active, focus: true });
  await waitFor("previous tab active", async () => (await uiState()).active === start.active);
});

// How Chromium's `base::ObserverList` reports an observer added twice. A stock libcef
// logs it and goes on; a non-official build (the patched libcef) aborts instead.
const DUPLICATE_OBSERVER = "Observers can only be added once!";

/**
 * A stock libcef adds its theme observer twice when a window holds a private tab beside
 * ordinary ones (`patches/cef/theme-observer-once.patch`, ADR 0037), so this runs before
 * the first check that opens a private tab. Until then (startup, the UI views moved into
 * their overlays, new windows, tabs moved between them, windows closed) the line must
 * not appear with either libcef.
 */
export const noDuplicateObserver = check("no observer is added twice while windows open, take tabs and close, before any private tab", async () => {
  const lines = stderr.split("\n").filter((l) => l.includes(DUPLICATE_OBSERVER));
  if (lines.length) throw new Error(`${lines.length} duplicate observer(s) reported, the first: ${lines[0]}`);
});
