// The browser's own new tab page (ADR 0071): a board of widgets the browser keeps,
// edited on the page with the keyboard and the pointer, a board per workspace, notes
// kept in the profile, a quiet page in private tabs, no request that leaves the
// browser before the user acts, and a favourites widget that fits a few bookmarks and
// pinned tabs (the check makes them, and removes them after).
//
// Order: after the window is up, in the first workspace, with no plugin page accepted
// (newtab.mjs takes its piece back). Each check puts the shared board back as it found
// it (the Classic preset over the photo), closes the tabs it opened and deletes the
// workspace it made.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { check, command, profile, Session, sleep, targets, ui, uiState, waitFor } from "../lib/harness.mjs";

async function ok(cmd) {
  const result = await command(cmd);
  if (typeof result === "string" && result.startsWith("ERR")) throw new Error(`${JSON.stringify(cmd)}: ${result}`);
  return result;
}

/** Opens a new tab (private with `privately`) and a DevTools session on its page, once
 * its board is drawn. */
async function openLanding(privately = false) {
  const earlier = new Set((await targets()).filter((t) => t.title === "New tab").map((t) => t.id));
  await ok({ cmd: privately ? "new_private_tab" : "new_tab" });
  const target = await waitFor("a new tab page", async () => (await targets()).find((t) => t.title === "New tab" && !earlier.has(t.id)));
  const id = (await uiState()).active;
  const page = new Session(target.webSocketDebuggerUrl);
  await waitFor("its board", () => page.eval("!!document.querySelector('.board .widget')"));
  return { id, page };
}

async function close(opened) {
  opened.page.close();
  await ok({ cmd: "close_tab", id: opened.id });
}

/** The page's own call to the browser, with its token: what the browser answers. */
const call = (page, path, body) =>
  page.eval(`(async () => {
    const t = document.querySelector('meta[name="landing-token"]').content;
    const r = await fetch("https://new-tab.invalid/landing/${path}?t=" + t, ${
      body === undefined ? "{}" : `{ method: "POST", body: ${JSON.stringify(JSON.stringify(body))}, headers: { "Content-Type": "text/plain" } }`
    });
    return { status: r.status, body: await r.text() };
  })()`);

const state = async (page) => JSON.parse((await call(page, "state")).body);

/** The widgets as the page draws them: kind and the cell its style places it in. */
const drawn = (page) =>
  page.eval(`[...document.querySelectorAll(".board .widget")].map((w) => {
    const v = (n) => Number(w.style.getPropertyValue("--" + n));
    return { kind: w.dataset.kind, x: v("x"), y: v("y"), w: v("w"), h: v("h") };
  })`);

/** Puts the shared board back to the Classic preset over the photo. A preset keeps
 * notes and to-do lists, so they are removed one by one. */
async function reset(page) {
  for (const body of [{ op: "preset", preset: "classic" }, { op: "background", background: { kind: "photo" } }, { op: "density", density: "comfortable" }, { op: "align", align: "centre" }]) {
    const r = await call(page, "change", body);
    if (r.status !== 200) throw new Error(`reset ${JSON.stringify(body)}: ${r.body}`);
  }
  for (const w of (await state(page)).board.widgets.filter((w) => w.kind === "notes" || w.kind === "todo")) {
    const r = await call(page, "change", { op: "remove", id: w.id });
    if (r.status !== 200) throw new Error(`reset: removing ${w.kind}: ${r.body}`);
  }
}

const key = (page, key, code, modifiers = 0) =>
  page
    .send("Input.dispatchKeyEvent", { type: "keyDown", key, code, windowsVirtualKeyCode: { ArrowDown: 40, ArrowRight: 39, ArrowLeft: 37, ArrowUp: 38, Delete: 46 }[key] ?? 0, modifiers })
    .then(() => page.send("Input.dispatchKeyEvent", { type: "keyUp", key, code, modifiers }));

export const nothingLeavesBeforeUse = check("the new tab page asks only the browser for anything until the user acts", async () => {
  const opened = await openLanding();
  try {
    await sleep(1500);
    const requests = await opened.page.eval(`performance.getEntriesByType("resource").map((e) => e.name)`);
    const elsewhere = requests.filter((u) => !u.startsWith("https://new-tab.invalid/") && !u.startsWith("data:"));
    if (elsewhere.length) throw new Error(`requests away from the browser: ${JSON.stringify(elsewhere)}`);
    if (requests.some((u) => u.includes("/suggest?"))) throw new Error("suggestions were asked for before typing");
    const policy = await opened.page.eval(`document.querySelector("meta[http-equiv=Content-Security-Policy]").content`);
    if (!policy.startsWith("default-src 'none'; script-src https://new-tab.invalid/landing.js;") || policy.includes("unsafe")) throw new Error(`policy: ${policy}`);
    // A page in another tab cannot pass for it: a wrong token is refused.
    const forged = await opened.page.eval(`fetch("https://new-tab.invalid/landing/state?t=${"0".repeat(32)}").then((r) => r.status)`);
    if (forged !== 403) throw new Error(`a forged token got ${forged}`);
  } finally {
    await close(opened);
  }
});

export const showsTheMark = check("a new tab shows Nyzuri's mark as its favicon", async () => {
  const opened = await openLanding();
  try {
    // The page links it from the browser's origin; the tab list gets it re-encoded.
    const favicon = await waitFor("the tab's favicon", () =>
      ui.eval(`document.querySelector('.tab[data-id="${opened.id}"] img.favicon')?.src ?? null`),
    );
    if (!favicon.startsWith("data:image/png;base64,")) throw new Error(`favicon ${favicon.slice(0, 40)}`);
    const size = await ui.eval(
      `new Promise((r) => { const i = new Image(); i.onload = () => r(i.naturalWidth + "x" + i.naturalHeight); i.onerror = () => r("broken"); i.src = ${JSON.stringify(favicon)}; })`,
    );
    if (size !== "32x32") throw new Error(`a favicon of ${size}, not the 32 px mark`);
  } finally {
    await close(opened);
  }
});

export const editWithKeyboardAndPointer = check("the new tab page is edited with the keyboard and the pointer, and every new tab shows the result", async () => {
  const opened = [await openLanding()];
  let page = opened[0].page;
  try {
    await reset(page);
    // A page draws the board it was given (a data: page cannot reload itself): one
    // opened after the reset shows it.
    opened.push(await openLanding());
    page = opened.at(-1).page;
    // The board is as tall as its widgets, so that the page centres all of them.
    const hanging = await page.eval(`(() => { const b = document.querySelector(".board").getBoundingClientRect();
      return [...document.querySelectorAll(".board .widget")].filter((w) => w.getBoundingClientRect().bottom > b.bottom + 1).map((w) => w.dataset.kind); })()`);
    if (hanging.length) throw new Error(`widgets below the board's end: ${hanging.join()}`);
    await page.eval(`document.querySelector(".customize").click()`);
    await waitFor("edit mode", () => page.eval("!!document.querySelector('.edit-bar') && document.body.hasAttribute('data-editing')"));
    // The clock moves a cell down with the arrow key; the search box below it is pushed.
    await page.eval(`document.querySelector('.widget[data-kind="clock"]').focus()`);
    const before = await drawn(page);
    const clock = before.find((w) => w.kind === "clock");
    await key(page, "ArrowDown", "ArrowDown");
    await waitFor("the clock moved", async () => (await drawn(page)).find((w) => w.kind === "clock").y === clock.y + 1);
    const search = (await drawn(page)).find((w) => w.kind === "search");
    if (search.y < clock.y + 1 + clock.h) throw new Error(`the search box was not pushed: ${JSON.stringify(await drawn(page))}`);
    // Shift with an arrow resizes it, within its kind's limits.
    await key(page, "ArrowLeft", "ArrowLeft", 8);
    await waitFor("the clock narrower", async () => (await drawn(page)).find((w) => w.kind === "clock").w === clock.w - 1);
    // Dragged by the pointer one column to the right.
    const at = await page.eval(`(() => { const r = document.querySelector('.widget[data-kind="clock"]').getBoundingClientRect();
      const b = document.querySelector('.board').getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2, column: b.width / 12 }; })()`);
    await page.send("Input.dispatchMouseEvent", { type: "mousePressed", x: at.x, y: at.y, button: "left", buttons: 1, clickCount: 1 });
    for (let i = 1; i <= 6; i++) {
      await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: at.x + (at.column * i) / 6, y: at.y, button: "left", buttons: 1 });
      await sleep(30);
    }
    if (!(await page.eval(`!!document.querySelector(".ghost.shown")`))) throw new Error("no drop place shown while dragging");
    await page.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: at.x + at.column, y: at.y, button: "left", buttons: 0, clickCount: 1 });
    await waitFor("the clock dragged", async () => (await drawn(page)).find((w) => w.kind === "clock").x === clock.x + 1);
    // A to-do list is added where there is room; built-in widgets that are there already cannot be added twice.
    const added = await call(page, "change", { op: "add", kind: "todo" });
    if (added.status !== 200) throw new Error(`adding a to-do list: ${added.body}`);
    const twice = await call(page, "change", { op: "add", kind: "clock" });
    if (twice.status === 200) throw new Error("a second clock was added");
    // Too large is refused as a whole, and the board stays as it was.
    const board = (await state(page)).board.widgets;
    const big = await call(page, "change", { op: "resize", id: board.find((w) => w.kind === "clock").id, w: 12, h: 20 });
    if (big.status === 200) throw new Error("a resize past the clock's limits was taken");
    // Another new tab shows the same board, and the settings file keeps it.
    const other = await openLanding();
    opened.push(other);
    const there = await drawn(other.page);
    if (there.find((w) => w.kind === "clock").x !== clock.x + 1 || !there.some((w) => w.kind === "todo")) throw new Error(`another tab shows ${JSON.stringify(there)}`);
    await waitFor("kept in settings.json", () => JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).landing?.board?.widgets?.some((w) => w.kind === "todo"));
    await page.eval(`document.querySelector(".edit-bar .done").click()`);
    await waitFor("edit mode left", () => page.eval("!document.querySelector('.edit-bar')"));
  } finally {
    await reset(page).catch(() => {});
    for (const tab of opened) await close(tab).catch(() => {});
  }
});

export const favouritesFit = check("the favourites widget shows three bookmarks and three pinned tabs without scrolling", async () => {
  const before = new Set((await uiState()).tabs.map((t) => t.id));
  const made = [];
  const opened = [];
  try {
    for (let i = 1; i <= 3; i++) {
      await ok({ cmd: "open_tab", url: `${origin}/echo?favourite=${i}` });
      const tab = await waitFor(`tab ${i}`, async () => (await uiState()).tabs.find((t) => !before.has(t.id) && !made.includes(t.id) && t.url.includes(`favourite=${i}`)));
      made.push(tab.id);
      await ok({ cmd: "toggle_bookmark", id: tab.id });
      await ok({ cmd: "set_pinned", id: tab.id, pinned: true });
    }
    // The Classic board in every density, and the Dashboard's smaller widget in the
    // default one. A page draws the board it was given: each is seen on a new tab.
    const boards = [
      [{ op: "preset", preset: "classic" }],
      [{ op: "density", density: "compact" }],
      [{ op: "density", density: "spacious" }],
      [{ op: "density", density: "comfortable" }, { op: "preset", preset: "dashboard" }],
    ];
    for (const changes of boards) {
      const first = await openLanding();
      opened.push(first);
      for (const body of changes) {
        const r = await call(first.page, "change", body);
        if (r.status !== 200) throw new Error(`${JSON.stringify(body)}: ${r.body}`);
      }
      const shown = await openLanding();
      opened.push(shown);
      const s = await state(shown.page);
      if (s.favourites.length !== 3 || s.pinned.length !== 3) throw new Error(`the page lists ${s.favourites.length} bookmarks and ${s.pinned.length} pinned tabs, not 3 and 3`);
      const fit = await waitFor("the favourites drawn", () => shown.page.eval(`(() => { const w = document.querySelector(".list-widget.favourites");
        if (!w || w.querySelectorAll(".tile").length !== 6) return null;
        return { scroll: w.scrollHeight, client: w.clientHeight }; })()`));
      if (fit.scroll > fit.client) throw new Error(`after ${JSON.stringify(changes)} the favourites scroll: ${fit.scroll} px of content in ${fit.client}`);
    }
  } finally {
    if (opened[0]) await reset(opened[0].page).catch(() => {});
    for (const tab of opened) await close(tab).catch(() => {});
    for (const id of made) {
      await command({ cmd: "set_pinned", id, pinned: false }).catch(() => {});
      await command({ cmd: "toggle_bookmark", id }).catch(() => {});
      await command({ cmd: "close_tab", id }).catch(() => {});
    }
  }
});

export const notesKeptOnDevice = check("notes are kept in the profile and come back on the next new tab", async () => {
  const opened = [await openLanding()];
  let page = opened[0].page;
  try {
    await reset(page);
    const r = await call(page, "change", { op: "add", kind: "notes" });
    if (r.status !== 200) throw new Error(r.body);
    opened.push(await openLanding());
    page = opened.at(-1).page;
    await waitFor("the notes widget", () => page.eval(`!!document.querySelector(".notes textarea")`));
    await page.eval(`document.querySelector(".notes textarea").focus()`);
    await page.send("Input.insertText", { text: "Buy milk" });
    await waitFor("saved", () => page.eval(`document.querySelector(".notes-state").innerText.startsWith("Kept")`), 5000);
    await waitFor("in landing-notes.json", () => Object.values(JSON.parse(readFileSync(join(profile, "landing-notes.json"), "utf8")).notes).includes("Buy milk"));
    const other = await openLanding();
    opened.push(other);
    if ((await other.page.eval(`document.querySelector(".notes textarea").value`)) !== "Buy milk") throw new Error("the note did not come back");
    // Removing the widget removes its note.
    const id = (await state(page)).board.widgets.find((w) => w.kind === "notes").id;
    await call(page, "change", { op: "remove", id });
    await waitFor("the note gone", () => !Object.keys(JSON.parse(readFileSync(join(profile, "landing-notes.json"), "utf8")).notes).includes(String(id)));
  } finally {
    await reset(page).catch(() => {});
    for (const tab of opened) await close(tab).catch(() => {});
  }
});

export const privateTabsAreQuiet = check("private tabs show a quiet new tab page that nothing can change", async () => {
  const opened = await openLanding(true);
  try {
    const kinds = (await drawn(opened.page)).map((w) => w.kind).sort();
    if (kinds.join() !== "clock,search") throw new Error(`a private tab shows ${kinds.join()}`);
    if (await opened.page.eval(`!!document.querySelector(".customize")`)) throw new Error("a private tab offers to customize");
    const s = await state(opened.page);
    if (!s.quiet || s.favourites.length || s.recent.length || s.workspaces.length || Object.keys(s.notes).length) throw new Error(`a private tab is told ${JSON.stringify(s)}`);
    const changed = await call(opened.page, "change", { op: "add", kind: "notes" });
    if (changed.status !== 403) throw new Error(`a private tab changed the board: ${changed.status} ${changed.body}`);
  } finally {
    await close(opened);
  }
});

export const boardPerWorkspace = check("a workspace can have a new tab page of its own", async () => {
  const first = (await uiState()).activeWorkspace;
  const opened = [];
  let made = null;
  try {
    await ok({ cmd: "new_workspace" });
    made = await waitFor("a new workspace", async () => {
      const s = await uiState();
      return s.activeWorkspace !== first ? s.activeWorkspace : null;
    });
    let tab = await openLanding();
    opened.push(tab);
    let r = await call(tab.page, "act", { do: "own_board", own: true });
    if (r.status !== 200 || !JSON.parse(r.body).own) throw new Error(`own board: ${r.body}`);
    r = await call(tab.page, "change", { op: "preset", preset: "minimal" });
    if (r.status !== 200) throw new Error(r.body);
    tab = await openLanding();
    opened.push(tab);
    const own = (await drawn(tab.page)).map((w) => w.kind).sort().join();
    if (own !== "clock,search") throw new Error(`the workspace's page: ${own}`);
    await ok({ cmd: "switch_workspace", id: first, focus: false });
    await waitFor("back in the first workspace", async () => (await uiState()).activeWorkspace === first);
    tab = await openLanding();
    opened.push(tab);
    const shared = (await drawn(tab.page)).map((w) => w.kind);
    if (!shared.includes("favourites")) throw new Error(`the first workspace shows the other's page: ${shared.join()}`);
  } finally {
    for (const tab of opened) await close(tab).catch(() => {});
    if (made !== null) {
      await ok({ cmd: "switch_workspace", id: first, focus: false }).catch(() => {});
      await ok({ cmd: "delete_workspace", id: made }).catch(() => {});
    }
  }
});

export const animatedBackgroundRests = check("an animated background moves when allowed and rests under reduced motion", async () => {
  const opened = [await openLanding()];
  let page = opened[0].page;
  try {
    let r = await call(page, "act", { do: "motion", motion: "always" });
    if (r.status !== 200) throw new Error(`motion: ${r.body}`);
    r = await call(page, "change", { op: "background", background: { kind: "animated", style: "drift" } });
    if (r.status !== 200) throw new Error(`background: ${r.body}`);
    opened.push(await openLanding());
    page = opened.at(-1).page;
    const running = () =>
      page.eval(`document.getAnimations().filter((a) => a.effect?.target?.classList.contains("layer") && a.playState === "running").length`);
    await waitFor("the background moving", async () => (await running()) === 3);
    await page.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    await waitFor("every layer at rest", async () => (await running()) === 0, 3000);
    if (await page.eval("document.body.hasAttribute('data-moving')")) throw new Error("the page says it moves under reduced motion");
  } finally {
    await page.send("Emulation.setEmulatedMedia", { features: [] }).catch(() => {});
    await call(page, "act", { do: "motion", motion: "on_mains" }).catch(() => {});
    await reset(page).catch(() => {});
    for (const tab of opened) await close(tab).catch(() => {});
  }
});
