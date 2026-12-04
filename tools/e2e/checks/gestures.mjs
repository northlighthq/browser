// Events, shortcuts and sidebar gestures.
//
// Order: "events are logged" looks for events that earlier checks caused (workspaces,
// settings, tabs), so it runs after them. "middle-click on empty sidebar space" creates
// a workspace of its own for the gestures (kept in `gestureSpace`), which stays shown for
// the checks up to "middle-clicking a tab", including the clipboard checks of
// security.mjs; the `cleanUpGestures` step then deletes it and, on the shared desktop,
// puts the clipboard text back.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { copy, marker } from "../lib/clipboard.mjs";
import { origin, cachedScript } from "../lib/fixtures.mjs";
import { sleep, profile, display, stderr, waitFor, check, step, ui, uiState, command, atRest, activeTitle, targets, Session } from "../lib/harness.mjs";
import { fixturePage, click } from "../lib/input.mjs";
import { emptySpace } from "../lib/sidebar.mjs";

// ------------------------------------------------------------ events, keymap, gestures
const loggedEvents = () => stderr.split("\n").filter((l) => l.startsWith("event: ")).map((l) => JSON.parse(l.slice(7)));

export const eventsLogged = check("events are logged, without addresses or titles", async () => {
  const events = loggedEvents();
  const kinds = new Set(events.map((e) => e.kind));
  for (const kind of ["browser.started", "tab.created", "tab.activated", "tab.closed", "navigation.committed", "tab.loaded", "workspace.created", "settings.changed"]) {
    if (!kinds.has(kind)) throw new Error(`no ${kind} event in ${[...kinds].join(", ")}`);
  }
  // The log holds low- and medium-grade capabilities only: locations are redacted.
  const located = events.filter((e) => e.location);
  if (!located.length || located.some((e) => e.location.url !== null || e.location.origin !== null || e.location.title !== null)) {
    throw new Error("an event carried a location");
  }
  const leaked = stderr.split("\n").filter((l) => l.startsWith("event: ") && l.includes("127.0.0.1"));
  if (leaked.length) throw new Error(`addresses in the event log: ${leaked[0]}`);
});

const keyCode = async (target, type, windowsVirtualKeyCode, modifiers) =>
  target.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode, nativeVirtualKeyCode: windowsVirtualKeyCode, modifiers });

// DevTools modifiers: Alt 1, Ctrl 2, Shift 8.
const pressCode = async (target, code, modifiers) => {
  await keyCode(target, "rawKeyDown", code, modifiers);
  await keyCode(target, "keyUp", code, modifiers);
};

const shortcutOf = async (action) => (await uiState()).shortcuts.find((x) => x.action === action);

export const shortcuts = check("shortcuts are recorded in the settings, run, conflict, and are saved", async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Shortcuts")).click(), 1`);
  await waitFor("shortcut rows", () => ui.eval("document.querySelectorAll('.shortcut').length >= 20"));
  if (!(await ui.eval(`[...document.querySelectorAll(".shortcut")].some((r) => r.textContent.includes("New tab") && r.querySelector("kbd"))`))) {
    throw new Error("New tab shows no key caps");
  }
  // The + button of "Compact sidebar on or off" waits for keys; Escape cancels.
  const plus = `[...document.querySelectorAll(".shortcut")].find((r) => r.textContent.includes("Compact sidebar")).querySelector(".chord-add")`;
  await ui.eval(`${plus}.click(), 1`);
  await waitFor("recording", async () => (await uiState()).recording === "toggle_compact" && (await ui.eval("!!document.querySelector('.chord-listening')")));
  await pressCode(ui, 0x1b, 0);
  await waitFor("cancelled", async () => (await uiState()).recording === null);
  // Recorded keys are taken by the browser, even a chord that is already bound...
  const tabsBefore = (await uiState()).tabs.length;
  await ui.eval(`${plus}.click(), 1`);
  await waitFor("recording again", async () => (await uiState()).recording === "toggle_compact");
  await pressCode(ui, 0x54, 2); // Ctrl+T, New tab's
  const notice = await waitFor("conflict", async () => (await uiState()).shortcutNotice);
  if (notice.conflict !== "new_tab" || notice.chord !== "Ctrl+T") throw new Error(`notice ${JSON.stringify(notice)}`);
  if ((await uiState()).tabs.length !== tabsBefore) throw new Error("Ctrl+T opened a tab while recording");
  // ...and a free chord is bound.
  await ui.eval(`${plus}.click(), 1`);
  await waitFor("recording a third time", async () => (await uiState()).recording === "toggle_compact");
  await pressCode(ui, 0x4b, 3); // Ctrl+Alt+K
  await waitFor("bound", async () => (await shortcutOf("toggle_compact"))?.chords.includes("Ctrl+Alt+K"));
  await waitFor("saved", () => {
    try { return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).shortcuts?.toggle_compact?.includes("Ctrl+Alt+K"); } catch { return false; }
  });
  await command({ cmd: "set_settings_open", open: false });
  await waitFor("settings closed", async () => !(await uiState()).settingsOpen);
  // The new chord runs its action, in a page too.
  const page = await fixturePage();
  await pressCode(page, 0x4b, 3);
  await waitFor("compact by shortcut", async () => (await uiState()).compact === true);
  await pressCode(ui, 0x4b, 3);
  await waitFor("wide by shortcut", async () => (await uiState()).compact === false);
  page.close();
  // A typing key is refused; a chord taken from another action with replace moves it.
  await command({ cmd: "bind_shortcut", action: "home", chord: "Q", replace: false });
  await waitFor("refused", async () => (await uiState()).shortcutNotice?.reason?.includes("types text"));
  await command({ cmd: "bind_shortcut", action: "home", chord: "Ctrl+Alt+K", replace: true });
  await waitFor("moved", async () => (await shortcutOf("home"))?.chords.includes("Ctrl+Alt+K") && !(await shortcutOf("toggle_compact"))?.chords.includes("Ctrl+Alt+K"));
  await command({ cmd: "reset_shortcuts", action: null });
  await waitFor("defaults", async () => (await uiState()).shortcuts.every((x) => !x.customized));
  if ((await shortcutOf("new_tab")).chords.join() !== "Ctrl+T") throw new Error("New tab lost Ctrl+T");
  const events = loggedEvents().filter((e) => e.kind === "settings.changed" && e.setting === "shortcuts");
  if (!events.length) throw new Error("no settings.changed event for shortcuts");
});

export const reloadBypassingCache = check("Ctrl+Shift+R, Shift+F5 and Ctrl+F5 reload without the cache; Ctrl+R keeps cached files", async () => {
  const url = `${origin}/cached.html`;
  await command({ cmd: "open_tab", url });
  const target = await waitFor("its page", async () => (await targets()).find((t) => t.url === url));
  const tab = await waitFor("its tab shown", async () => { const s = await uiState(); return s.url === url && s.active; });
  const page = new Session(target.webSocketDebuggerUrl);
  // The page's script marks each document it runs in.
  const loaded = () => waitFor("the page loaded", async () => {
    try {
      return await page.eval("window.cachedScriptRan === true && document.readyState === 'complete'");
    } catch {
      return false; // between two documents
    }
  });
  const reloadWith = async (code, modifiers) => {
    await page.eval("window.cachedScriptRan = false");
    await pressCode(page, code, modifiers);
    await loaded();
  };
  try {
    await loaded();
    const before = cachedScript.requests;
    await reloadWith(0x52, 2); // Ctrl+R
    if (cachedScript.requests !== before) throw new Error("Ctrl+R fetched the cached script again");
    for (const [name, code, modifiers] of [["Ctrl+Shift+R", 0x52, 10], ["Shift+F5", 0x74, 8], ["Ctrl+F5", 0x74, 2]]) {
      const fetched = cachedScript.requests;
      await reloadWith(code, modifiers);
      if (cachedScript.requests !== fetched + 1) throw new Error(`${name} fetched the script ${cachedScript.requests - fetched} times`);
    }
  } finally {
    page.close();
    await command({ cmd: "close_tab", id: tab });
  }
});

let savedClipboard = null;

// The gestures need empty space below the tabs: a workspace of its own has one tab.
let gestureSpace = null;

export const middleClickEmptySpace = check("middle-click on empty sidebar space opens the copied web address, or a blank tab", async () => {
  const known = new Set((await uiState()).workspaces.map((w) => w.id));
  await command({ cmd: "new_workspace" });
  gestureSpace = (await waitFor("a workspace for the gestures", async () => (await uiState()).workspaces.find((w) => !known.has(w.id)))).id;
  await waitFor("shown", async () => (await uiState()).activeWorkspace === gestureSpace);
  const room = (await emptySpace()).room;
  if (room < 40) throw new Error(`no empty space below the tabs (${room}px)`);
  // Keep the user's clipboard text, to put it back afterwards.
  await ui.eval(`document.addEventListener("mousedown", () => {
    const take = (e) => { window.__saved = e.clipboardData.getData("text/plain"); e.preventDefault(); };
    document.addEventListener("paste", take, { capture: true, once: true });
    document.execCommand("paste");
  }, { capture: true, once: true }), 1`);
  await click(ui, await emptySpace(), "left");
  savedClipboard = await ui.eval("window.__saved ?? null");
  const opened = async (want) => {
    const before = await uiState();
    await click(ui, await emptySpace(), "middle");
    return waitFor(`a new tab with ${want}`, async () => {
      const s = await uiState();
      return s.tabs.length === before.tabs.length + 1 && s.active !== before.active && s.url === want && s;
    });
  };
  const url = `${origin}/two.html#${marker}`;
  await copy(`  ${url}\n`);
  await opened(url);
  await waitFor("loaded", async () => (await activeTitle()) === "Fixture Two");
  await command({ cmd: "close_tab", id: null });
  for (const hostile of ["javascript:alert(1)", "file:///etc/passwd", `data:text/html,${marker}`, `https://user@127.0.0.1/${marker}`, `not a url ${marker}`]) {
    await copy(hostile);
    await opened("about:blank");
    await command({ cmd: "close_tab", id: null });
  }
  if (!loggedEvents().some((e) => e.kind === "gesture.sidebar_empty_middle_click")) throw new Error("no gesture event");
  if (stderr.includes(marker)) throw new Error("clipboard text reached stderr");
});

export const doubleClickEmptySpace = check("double-click on empty sidebar space opens a new tab; gestures can be turned off", async () => {
  const before = (await uiState()).tabs.length;
  const p = await emptySpace();
  await click(ui, p, "left", 1);
  await click(ui, p, "left", 2);
  await waitFor("new tab", async () => (await uiState()).tabs.length === before + 1);
  await command({ cmd: "close_tab", id: null });
  await waitFor("closed", async () => (await uiState()).tabs.length === before);
  await command({ cmd: "set_gesture", gesture: "sidebar_empty_middle_click", action: null });
  await waitFor("off", async () => (await uiState()).gestures.find((g) => g.gesture === "sidebar_empty_middle_click").action === null);
  await click(ui, await emptySpace(), "middle");
  await sleep(500);
  if ((await uiState()).tabs.length !== before) throw new Error("a gesture that is off opened a tab");
  await command({ cmd: "set_gesture", gesture: "sidebar_empty_middle_click", action: "open_tab_from_clipboard" });
  await waitFor("default again", async () => !(await uiState()).gestures.find((g) => g.gesture === "sidebar_empty_middle_click").customized);
  if (!loggedEvents().some((e) => e.kind === "gesture.sidebar_empty_double_click")) throw new Error("no double-click event");
});

export const middleClickTab = check("middle-clicking a tab closes only that tab, and double-clicking its close button opens nothing", async () => {
  // The row leaves under the pointer, so the release or second click lands on the
  // empty space it left; that must not count as a gesture there.
  const rowOf = (id) => ui.eval(`(() => { const r = document.querySelector('.list .tab[data-id="${id}"]')?.getBoundingClientRect();
    return r && { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
  const closeOf = (id) => ui.eval(`(() => { const r = document.querySelector('.list .tab[data-id="${id}"] .close')?.getBoundingClientRect();
    return r && { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
  for (const how of ["middle", "close button"]) {
    await command({ cmd: "open_tab", url: `${origin}/one.html?${how.replace(" ", "-")}` });
    const s = await waitFor("a tab to close", async () => { const x = await uiState(); return x.tabs.length >= 2 && x; });
    const before = s.tabs.length;
    const id = s.active;
    await atRest(ui);
    if (how === "middle") {
      await click(ui, await waitFor("its row", () => rowOf(id)), "middle");
    } else {
      await ui.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...(await waitFor("its row", () => rowOf(id))) });
      const p = await waitFor("its close button", () => closeOf(id));
      await click(ui, p, "left", 1);
      await click(ui, p, "left", 2);
    }
    await waitFor("closed", async () => !(await uiState()).tabs.some((t) => t.id === id));
    await sleep(600);
    const after = (await uiState()).tabs.length;
    if (after !== before - 1) throw new Error(`${how}: ${before} tabs before, ${after} after`);
  }
});

export const cleanUpGestures = step(async () => {
  // On the shared desktop, put the user's clipboard text back (other formats it held are
  // not restored); an isolated display's clipboard is the display's own.
  if (!display && savedClipboard !== null) await copy(savedClipboard).catch(() => {});
  if (gestureSpace !== null) await command({ cmd: "delete_workspace", id: gestureSpace });
});
