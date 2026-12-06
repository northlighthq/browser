// Keyboard navigation: F6 between the window's regions, the tab list with the arrow
// keys, Escape giving the page the focus back.
//
// Order: after the focus checks, which leave a tab of the default session active with
// the settings closed. These checks need the isolated display and xdotool
// (lib/keyboard.mjs): where the focus is can only be seen with the real keyboard. They
// leave the tab that was active active again, with its page focused, and close the
// tabs they open.

import { origin } from "../lib/fixtures.mjs";
import { sleep, targets, waitFor, Session, check, ui, uiState, command, activeTitle } from "../lib/harness.mjs";
import { nativeKeyboard } from "../lib/keyboard.mjs";
import { menuClosed, openMenu, surfaceAway } from "../lib/surface.mjs";

/** Opens `path` of the fixture server in a new tab and returns its page's session. */
const openPage = async (path, title) => {
  const url = `${origin}${path}`;
  const before = (await uiState()).tabs.length;
  await command({ cmd: "open_tab", url });
  await waitFor("the tab opened", async () => (await uiState()).tabs.length > before);
  await waitFor(`${title} loaded`, async () => (await activeTitle()) === title);
  const target = await waitFor("its page", async () => (await targets()).find((t) => t.url === url));
  return new Session(target.webSocketDebuggerUrl);
};

/** Gives the active tab's page the keyboard focus and waits until it has it. */
const focusPage = async (page) => {
  await command({ cmd: "activate", id: (await uiState()).active, focus: true });
  await waitFor("the page focused", () => page.eval("document.hasFocus()"));
};

/**
 * Where the keyboard focus is: "page", or the region of the UI page that holds the
 * focused element ("address_bar", "tab_list", ...), or "ui" for elsewhere in it.
 */
const REGION_OF_FOCUS = `(() => {
  if (!document.hasFocus()) return null;
  const el = document.activeElement;
  if (el?.closest(".omnibox-wrap")) return "address_bar";
  if (el?.closest(".pinned-grid, .list")) return "tab_list";
  if (el?.closest("section.sheet")) return "sheet";
  if (el?.closest(".find")) return "find_bar";
  return "ui";
})()`;

let topBar = null;
const focusedRegion = async (page) => {
  if (await page.eval("document.hasFocus()")) return "page";
  const inUi = await ui.eval(REGION_OF_FOCUS);
  if (inUi) return inUi;
  topBar ??= await targets().then((all) => all.find((t) => t.title === "Browser top bar")).then((t) => t && new Session(t.webSocketDebuggerUrl));
  return topBar ? topBar.eval(REGION_OF_FOCUS) : null;
};

const expectRegion = (page, expected, after) =>
  waitFor(`the focus in the ${expected} after ${after}`, async () => (await focusedRegion(page)) === expected, 5000).catch(async () => {
    throw new Error(`after ${after} the focus is in ${await focusedRegion(page)}, not the ${expected}`);
  });

export const f6CyclesRegions = check("F6 and Shift+F6 move the focus between the address bar, the tab list and the page", async () => {
  const keyboard = nativeKeyboard();
  topBar = null;
  const page = await openPage("/one.html", "Fixture One");
  try {
    await focusPage(page);
    keyboard.press("F6");
    await expectRegion(page, "address_bar", "F6 in the page");
    keyboard.press("F6");
    await expectRegion(page, "tab_list", "F6 in the address bar");
    const row = await ui.eval(`document.activeElement.matches(".row.tab.active") && document.activeElement.getAttribute("role")`);
    if (row !== "tab") throw new Error("the tab list's focus is not on the active tab");
    keyboard.press("F6");
    await expectRegion(page, "page", "F6 in the tab list");
    keyboard.press("shift+F6");
    await expectRegion(page, "tab_list", "Shift+F6 in the page");
    keyboard.press("shift+F6");
    await expectRegion(page, "address_bar", "Shift+F6 in the tab list");
    // Escape puts an edited address back; with nothing left to undo, it gives the page
    // the focus.
    keyboard.type("x");
    await sleep(200);
    keyboard.press("Escape");
    await sleep(200);
    if ((await focusedRegion(page)) !== "address_bar") throw new Error("the first Escape left the address bar");
    keyboard.press("Escape");
    await expectRegion(page, "page", "a second Escape in the address bar");
  } finally {
    await command({ cmd: "close_tab", id: (await uiState()).active });
    page.close();
  }
});

export const tabListArrows = check("the tab list is driven with the arrow keys, Enter and Escape", async () => {
  const keyboard = nativeKeyboard();
  const first = await openPage("/one.html", "Fixture One");
  const oneId = (await uiState()).active;
  const second = await openPage("/two.html", "Fixture Two");
  const twoId = (await uiState()).active;
  try {
    await focusPage(second);
    keyboard.press("F6");
    keyboard.press("F6");
    await expectRegion(second, "tab_list", "F6 twice");
    // Only the active tab is in the Tab order; the others are reached with the arrows.
    const stops = await ui.eval(`[...document.querySelectorAll(".tabs > .row.tab")].filter((r) => r.tabIndex === 0).map((r) => Number(r.dataset.id))`);
    if (stops.length !== 1 || stops[0] !== twoId) throw new Error(`the tab list's Tab stops are ${JSON.stringify(stops)}, not the active tab ${twoId}`);
    keyboard.press("Up");
    await waitFor("the previous row focused", () => ui.eval(`document.activeElement.dataset.id === "${oneId}"`), 3000);
    // Space shows the tab and keeps the focus in the list.
    keyboard.press("space");
    await waitFor("the first tab shown", async () => (await uiState()).active === oneId);
    await sleep(200);
    if ((await focusedRegion(first)) !== "tab_list") throw new Error("Space took the focus out of the tab list");
    keyboard.press("Down");
    await waitFor("the next row focused", () => ui.eval(`document.activeElement.dataset.id === "${twoId}"`), 3000);
    // Shift+F10 and the menu key open the focused tab's menu; Escape closes it and
    // leaves the focus on the row.
    for (const key of ["shift+F10", "Menu"]) {
      keyboard.press(key);
      const menu = await openMenu("tab");
      if (menu.target?.id !== twoId) throw new Error(`${key} opened the menu of ${JSON.stringify(menu.target)}, not tab ${twoId}`);
      keyboard.press("Escape");
      await menuClosed();
      await surfaceAway();
      await waitFor(`the row focused again after ${key}`, () => ui.eval(`document.hasFocus() && document.activeElement.dataset.id === "${twoId}"`), 3000);
    }
    // Enter shows the tab and gives its page the focus.
    keyboard.press("Return");
    await waitFor("the second tab shown", async () => (await uiState()).active === twoId);
    await expectRegion(second, "page", "Enter on a tab");
    // Escape from the list gives the page the focus back.
    keyboard.press("F6");
    keyboard.press("F6");
    await expectRegion(second, "tab_list", "F6 twice");
    keyboard.press("Escape");
    await expectRegion(second, "page", "Escape in the tab list");
  } finally {
    for (const id of [twoId, oneId]) await command({ cmd: "close_tab", id });
    first.close();
    second.close();
  }
});

/** Puts a collapsed selection at offset 3 of the fixture's first paragraph. */
const caretAt3 = (page) => page.eval(`(() => { const s = getSelection(); s.collapse(document.querySelector("#text").firstChild, 3); return s.focusOffset; })()`);

/** Presses Right on the real keyboard and returns where the selection's focus went. */
const afterRight = async (keyboard, page) => {
  keyboard.press("Right");
  await sleep(300);
  return page.eval("getSelection().focusOffset");
};

export const caretBrowsing = check("F7 asks, then turns caret browsing on and off in pages", async () => {
  const keyboard = nativeKeyboard();
  if ((await uiState()).settings.caretBrowsing) throw new Error("caret browsing is on before the check");
  const page = await openPage("/keys.html", "Fixture Keys");
  try {
    await focusPage(page);
    await caretAt3(page);
    if ((await afterRight(keyboard, page)) !== 3) throw new Error("Right moved the caret with caret browsing off");
    // F7 asks first; Escape leaves it off.
    keyboard.press("F7");
    await waitFor("the question", () => ui.eval(`!!document.querySelector(".caret-question") && document.hasFocus()`));
    keyboard.press("Escape");
    await waitFor("the question gone", () => ui.eval(`!document.querySelector(".caret-question")`));
    await waitFor("the page focused again", () => page.eval("document.hasFocus()"));
    if ((await uiState()).settings.caretBrowsing) throw new Error("Escape turned caret browsing on");
    // Enter turns it on: the button that takes the keyboard is "Turn on".
    keyboard.press("F7");
    await waitFor("the question", () => ui.eval(`document.activeElement?.textContent === "Turn on"`));
    keyboard.press("Return");
    await waitFor("caret browsing on", async () => (await uiState()).settings.caretBrowsing);
    await waitFor("the page focused again", () => page.eval("document.hasFocus()"));
    if (!(await uiState()).settings.caretBrowsingAsk) throw new Error("F7 stopped asking without being told");
    // In the page that was already open, without a reload.
    await caretAt3(page);
    if ((await afterRight(keyboard, page)) !== 4) throw new Error("Right did not move the caret with caret browsing on");
    // F7 turns it off without asking.
    keyboard.press("F7");
    await waitFor("caret browsing off", async () => !(await uiState()).settings.caretBrowsing);
    if (await ui.eval(`!!document.querySelector(".caret-question")`)) throw new Error("turning caret browsing off asked");
    await caretAt3(page);
    if ((await afterRight(keyboard, page)) !== 3) throw new Error("Right still moved the caret after F7 turned it off");
  } finally {
    await command({ cmd: "set_caret_browsing", on: false });
    await command({ cmd: "close_tab", id: (await uiState()).active });
    page.close();
  }
});
