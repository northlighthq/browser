// Keyboard navigation: F6 between the window's regions, the tab list with the arrow
// keys, Escape giving the page the focus back, caret browsing, link hints in pages and
// in the interface, Vim mode and the high contrast theme (which these checks leave off,
// with Vim's default keys and the emulated contrast preference withdrawn).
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
import { openSettingsPage } from "../lib/settings.mjs";

/** Opens `path` of the fixture server in a new tab and returns its page's session. */
const openPage = async (path, title) => {
  const url = `${origin}${path}`;
  // A new tab, not a longer list: the tab a previous check closed may still be listed,
  // and its removal would cancel out the one opened here.
  const before = new Set((await uiState()).tabs.map((t) => t.id));
  await command({ cmd: "open_tab", url });
  await waitFor("the tab opened", async () => (await uiState()).tabs.some((t) => !before.has(t.id)));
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
    const region = await focusedRegion(page);
    const sheet = region === "sheet" ? ` (${await ui.eval(`document.activeElement.closest("section.sheet")?.className`)})` : "";
    throw new Error(`after ${after} the focus is in ${region}${sheet}, not the ${expected}`);
  });

export const f6CyclesRegions = check("F6 and Shift+F6 move the focus between the address bar, the tab list and the page", async () => {
  const keyboard = nativeKeyboard();
  topBar = null;
  const page = await openPage("/one.html", "Fixture One");
  try {
    // An open sheet is a region F6 visits too: close one an earlier check left open
    // (in a full run, the downloads sheet).
    await ui.eval(`document.querySelector("section.sheet:not(.closing) > header > button:last-child")?.click()`);
    await waitFor("no sheet open", () => ui.eval(`!document.querySelector("section.sheet:not(.closing)")`), 3000);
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
    // Folder rows: Up and Down visit them, Left and Right on one close and open it and
    // keep the focus there, and the tabs a closed folder hides are skipped.
    // A new group of its own: the tabs may have opened into a group an earlier check left.
    const groupsBefore = new Set((await uiState()).groups.map((x) => x.id));
    await command({ cmd: "new_group", tab: oneId });
    const g = await waitFor("a new group", async () => {
      const group = (await uiState()).tabs.find((t) => t.id === oneId)?.group;
      return group != null && !groupsBefore.has(group) ? group : null;
    });
    // Next to the first tab (tabs open next to their opener, not always at the list's
    // end), then the first before it again: the folder holds one, then two.
    await command({ cmd: "move_tab", id: twoId, before: oneId, workspace: null, group: g });
    await waitFor("the second tab in the group", async () => (await uiState()).tabs.find((t) => t.id === twoId)?.group === g);
    await command({ cmd: "move_tab", id: oneId, before: twoId, workspace: null, group: g });
    let members = [];
    await waitFor("both tabs in the group", async () => {
      members = (await uiState()).tabs.filter((t) => t.group === g).map((t) => t.id);
      return members.length === 2 && members.includes(oneId) && members.includes(twoId);
    }).catch(() => {
      throw new Error(`group ${g} holds tabs ${JSON.stringify(members)}, not ${oneId} and ${twoId}`);
    });
    await waitFor("the folder row drawn", () => ui.eval(`!!document.querySelector('.group-header[data-group="${g}"]')`));
    const collapsed = async () => (await uiState()).groups.find((x) => x.id === g)?.collapsed;
    const focusedRow = `document.activeElement.matches(".group-header") ? "folder " + document.activeElement.dataset.group : document.activeElement.dataset.id`;
    await focusPage(second);
    keyboard.press("F6");
    keyboard.press("F6");
    await expectRegion(second, "tab_list", "F6 twice with a folder");
    keyboard.press("Up");
    keyboard.press("Up");
    await waitFor("the folder row focused", async () => (await ui.eval(focusedRow)) === `folder ${g}`, 3000);
    keyboard.press("Left");
    await waitFor("Left closes the folder", async () => (await collapsed()) === true);
    keyboard.press("Down");
    await waitFor("Down past the hidden tab to the shown one", async () => (await ui.eval(focusedRow)) === String(twoId), 3000);
    keyboard.press("Up");
    await waitFor("the folder row focused again", async () => (await ui.eval(focusedRow)) === `folder ${g}`, 3000);
    keyboard.press("Right");
    await waitFor("Right opens the folder", async () => (await collapsed()) === false);
    await sleep(200);
    if ((await ui.eval(focusedRow)) !== `folder ${g}`) throw new Error("the folder row lost the focus to Right");
    keyboard.press("Escape");
    await expectRegion(second, "page", "Escape on a folder row");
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

/**
 * The labels link hints draw in `page`, read through DevTools (their shadow root is
 * closed to the page's scripts): each label's text and where it is placed, or null
 * when the page shows none.
 */
const pageLabels = async (page) => {
  const { root } = await page.send("DOM.getDocument", { depth: -1, pierce: true });
  const find = (node) => (node.localName === "link-hints" ? node : (node.children ?? []).map(find).find(Boolean));
  const host = find(root);
  if (!host) return null;
  const text = (node) => (node.nodeType === 3 ? node.nodeValue : (node.children ?? []).map(text).join(""));
  return (host.shadowRoots?.[0]?.children ?? []).map((span) => {
    const attributes = span.attributes ?? [];
    const style = attributes[attributes.indexOf("style") + 1] ?? "";
    const px = (name) => Number(new RegExp(`(?:^|;\\s*)${name}:\\s*(-?\\d+)px`).exec(style)?.[1]);
    return { label: text(span).toLowerCase(), x: px("left"), y: px("top"), nodeId: span.nodeId };
  });
};

/** The label link hints gave the element `selector` of `page`: the one at its corner. */
const labelOf = async (page, labels, selector) => {
  const [x, y] = await page.eval(
    `(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return [Math.round(Math.max(0, r.left - 4)), Math.round(Math.max(0, r.top - 4))]; })()`,
  );
  const found = labels.find((l) => Math.abs(l.x - x) <= 1 && Math.abs(l.y - y) <= 1);
  if (!found) throw new Error(`no label at ${selector} (${x}, ${y}): ${JSON.stringify(labels)}`);
  return found.label;
};

/** The labels drawn over the sidebar. */
const UI_LABELS = `[...document.querySelectorAll(".hints-layer .hint")].map((s) => s.textContent)`;

/** Shows link hints with their hotkey and returns the page's labels. */
const showHints = async (keyboard, page) => {
  keyboard.press("ctrl+shift+space");
  return waitFor("the page's labels", async () => {
    const labels = await pageLabels(page);
    return labels?.length ? labels : null;
  });
};

const noTrace = (page) => waitFor("the labels gone from the page", () => page.eval(`!document.querySelector("link-hints")`));

export const pageHints = check("link hints label a page's links, choose by typing, open new tabs with Shift and leave no trace", async () => {
  const keyboard = nativeKeyboard();
  const page = await openPage("/keys.html", "Fixture Keys");
  const tab = (await uiState()).active;
  try {
    await focusPage(page);
    const before = await page.eval("document.documentElement.outerHTML");
    const labels = await showHints(keyboard, page);
    // One label set over the page and the interface: the page's first, none repeated.
    const inUi = await waitFor("the interface's labels", async () => {
      const shown = await ui.eval(UI_LABELS);
      return shown.length ? shown : null;
    });
    const all = [...labels.map((l) => l.label), ...inUi];
    if (new Set(all).size !== all.length) throw new Error(`labels repeat: ${JSON.stringify(all)}`);
    if (labels[0].label !== "s") throw new Error(`the page's first label is ${labels[0].label}, not s`);
    const announced = await ui.eval(`document.querySelector(".hints-announce")?.textContent ?? ""`);
    if (!/^\d+ hints\. /.test(announced)) throw new Error(`the live region says ${JSON.stringify(announced)}`);
    // Escape takes every label away; the page's document is as it was.
    keyboard.press("Escape");
    await noTrace(page);
    await waitFor("the interface's labels gone", async () => (await ui.eval(UI_LABELS)).length === 0);
    if ((await page.eval("document.documentElement.outerHTML")) !== before) throw new Error("link hints left a trace in the page's document");
    // Typing a button's label presses it.
    let shown = await showHints(keyboard, page);
    keyboard.type(await labelOf(page, shown, "#press"));
    await waitFor("the button pressed", async () => (await activeTitle()) === "Fixture Keys pressed");
    await noTrace(page);
    // With Shift, a link opens in a new tab and the page stays.
    const tabs = (await uiState()).tabs.length;
    shown = await showHints(keyboard, page);
    keyboard.type((await labelOf(page, shown, "#second")).toUpperCase());
    const opened = await waitFor("the link in a new tab", async () => (await uiState()).tabs.find((t) => t.url === `${origin}/two.html`));
    if ((await uiState()).tabs.length !== tabs + 1) throw new Error("Shift did not open exactly one tab");
    await command({ cmd: "close_tab", id: opened.id });
    if ((await page.eval("location.pathname")) !== "/keys.html") throw new Error("Shift followed the link in the page too");
    await noTrace(page);
  } finally {
    await command({ cmd: "close_tab", id: tab });
    page.close();
  }
});

export const pageHintsUnderCsp = check("link hints draw and work in a page whose policy allows nothing", async () => {
  const keyboard = nativeKeyboard();
  const page = await openPage("/keys-csp.html", "Fixture Keys CSP");
  const tab = (await uiState()).active;
  try {
    await focusPage(page);
    const labels = await showHints(keyboard, page);
    const { model } = await page.send("DOM.getBoxModel", { nodeId: labels[0].nodeId });
    if (!(model.width > 8 && model.height > 8)) throw new Error(`the first label is drawn ${model.width}x${model.height}`);
    keyboard.type(await labelOf(page, labels, "#first"));
    await waitFor("the link followed", async () => (await activeTitle()) === "Fixture One");
  } finally {
    await command({ cmd: "close_tab", id: tab });
    page.close();
  }
});

export const uiHints = check("link hints reach the interface: a tab's label shows it", async () => {
  const keyboard = nativeKeyboard();
  const first = await openPage("/one.html", "Fixture One");
  const oneId = (await uiState()).active;
  const second = await openPage("/two.html", "Fixture Two");
  const twoId = (await uiState()).active;
  try {
    await focusPage(second);
    keyboard.press("ctrl+shift+space");
    const label = await waitFor("a label on the first tab's row", () =>
      ui.eval(`(() => {
        const r = document.querySelector('.tabs > .row.tab[data-id="${oneId}"]')?.getBoundingClientRect();
        if (!r) return null;
        const at = (v) => Math.round(Math.max(0, v - 2)) + "px";
        const hint = [...document.querySelectorAll(".hints-layer .hint")].find((s) => s.style.getPropertyValue("--x") === at(r.left) && s.style.getPropertyValue("--y") === at(r.top));
        return hint?.textContent ?? null;
      })()`),
    );
    keyboard.type(label);
    await waitFor("the first tab shown", async () => (await uiState()).active === oneId);
    await expectRegion(first, "page", "choosing a tab's label");
    await waitFor("the interface's labels gone", async () => (await ui.eval(UI_LABELS)).length === 0);
    // The address field's label focuses it, and its last letter is not typed into it.
    topBar ??= await targets().then((all) => all.find((t) => t.title === "Browser top bar")).then((t) => t && new Session(t.webSocketDebuggerUrl));
    const field = (await ui.eval(`!!document.querySelector(".omnibox-wrap input")`)) ? ui : topBar;
    const address = `document.querySelector(".omnibox-wrap input")`;
    const url = (await uiState()).tabs.find((t) => t.id === oneId)?.url;
    keyboard.press("ctrl+shift+space");
    const fieldLabel = await waitFor("a label on the address field", () =>
      field.eval(`(() => {
        // Any target inside the address field's wrapper focuses the field.
        const r = document.querySelector(".omnibox-wrap").getBoundingClientRect();
        const inside = (s) => {
          const x = parseFloat(s.style.getPropertyValue("--x")) + 2;
          const y = parseFloat(s.style.getPropertyValue("--y")) + 2;
          return x >= r.left - 1 && x <= r.right && y >= r.top - 1 && y <= r.bottom;
        };
        const hint = [...document.querySelectorAll(".hints-layer .hint")].find(inside);
        return hint?.textContent ?? null;
      })()`),
    );
    keyboard.type(fieldLabel);
    await expectRegion(first, "address_bar", "choosing the address field's label");
    await sleep(300);
    const after = await field.eval(`${address}.value`);
    // A focused field shows the whole address, all selected: a stray letter would replace it.
    if (after !== url) throw new Error(`the address field holds ${JSON.stringify(after)} after its label, not ${JSON.stringify(url)}`);
    keyboard.press("Escape");
    keyboard.press("Escape");
  } finally {
    for (const id of [twoId, oneId]) await command({ cmd: "close_tab", id });
    first.close();
    second.close();
  }
});

/** Presses `key` and waits until the page's scroll position satisfies `ok`. */
const scrollsTo = async (keyboard, page, key, what, ok) => {
  keyboard.press(key);
  await waitFor(`${what} after ${key}`, async () => ok(await page.eval("scrollY")), 5000).catch(async () => {
    throw new Error(`after ${key} the page is at ${await page.eval("scrollY")}, not ${what}`);
  });
};

/** Presses `key` and checks that the page did not scroll. */
const staysAt = async (keyboard, page, key, why) => {
  const before = await page.eval("scrollY");
  keyboard.press(key);
  await sleep(500);
  const after = await page.eval("scrollY");
  if (after !== before) throw new Error(`${key} scrolled the page from ${before} to ${after} ${why}`);
};

export const vimMode = check("Vim mode is off by default; on, its keys scroll pages, except in fields, in insert mode or when the page takes the key", async () => {
  const keyboard = nativeKeyboard();
  if ((await uiState()).settings.vimMode) throw new Error("Vim mode is on before the check");
  const page = await openPage("/keys.html", "Fixture Keys");
  const tab = (await uiState()).active;
  try {
    await focusPage(page);
    await staysAt(keyboard, page, "j", "with Vim mode off");
    await command({ cmd: "set_vim_mode", on: true });
    await waitFor("Vim mode on", async () => (await uiState()).settings.vimMode);
    await scrollsTo(keyboard, page, "j", "a line down", (y) => y >= 50);
    await scrollsTo(keyboard, page, "shift+g", "the bottom", (y) => y > 3000);
    keyboard.press("g");
    await scrollsTo(keyboard, page, "g", "the top", (y) => y === 0);
    const half = await page.eval("innerHeight / 2");
    await scrollsTo(keyboard, page, "d", "half a page down", (y) => Math.abs(y - half) <= 2);
    await scrollsTo(keyboard, page, "u", "the top again", (y) => y === 0);
    // A key the page takes is the page's.
    await page.eval(`addEventListener("keydown", (e) => { if (window.blockJ && e.key === "j") e.preventDefault(); }); window.blockJ = true`);
    await staysAt(keyboard, page, "j", "though the page took the key");
    await page.eval("window.blockJ = false");
    // In a field, keys type.
    await page.eval(`document.querySelector("#field").focus()`);
    await staysAt(keyboard, page, "j", "while typing in a field");
    const typed = await page.eval(`document.querySelector("#field").value`);
    if (typed !== "j") throw new Error(`the field holds ${JSON.stringify(typed)}, not "j"`);
    await page.eval("document.activeElement.blur()");
    // Insert mode: i passes keys to the page until Escape.
    keyboard.press("i");
    await waitFor("insert mode in the status", () => ui.eval(`document.querySelector(".status")?.textContent.startsWith("Insert mode") ?? false`), 3000);
    await staysAt(keyboard, page, "j", "in insert mode");
    keyboard.press("Escape");
    await scrollsTo(keyboard, page, "j", "a line down after Escape", (y) => y >= 50);
    // f shows link hints.
    keyboard.press("f");
    await waitFor("link hints from f", () => page.eval(`!!document.querySelector("link-hints")`));
    keyboard.press("Escape");
    await noTrace(page);
  } finally {
    await command({ cmd: "set_vim_mode", on: false });
    await command({ cmd: "close_tab", id: tab });
    page.close();
  }
});

/** The interface's ground colour, as the look sets it on the body. */
const GROUND = `document.body.style.getPropertyValue("--ground").trim().toLowerCase()`;

export const highContrast = check("the high contrast theme replaces the chosen one while the system asks for more contrast", async () => {
  const before = await ui.eval(GROUND);
  const emulate = (value) => ui.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-contrast", value }] });
  try {
    if ((await uiState()).settings.systemContrast) throw new Error("the system asks for more contrast before the check");
    await emulate("more");
    await waitFor("the system's ask reported", async () => (await uiState()).settings.systemContrast);
    const light = (await uiState()).light;
    await waitFor("the high contrast ground", async () => (await ui.eval(GROUND)) === (light ? "#ffffff" : "#000000"));
    // Turned off, the chosen theme comes back though the system still asks.
    await command({ cmd: "set_follow_system_contrast", follow: false });
    await waitFor("the chosen theme's ground", async () => (await ui.eval(GROUND)) === before);
    await command({ cmd: "set_follow_system_contrast", follow: true });
    await waitFor("the high contrast ground again", async () => (await ui.eval(GROUND)) !== before);
    await emulate("");
    await waitFor("the chosen theme's ground once the system stops asking", async () => (await ui.eval(GROUND)) === before);
  } finally {
    await emulate("");
    await command({ cmd: "set_follow_system_contrast", follow: true });
  }
  if ((await uiState()).settings.systemContrast) throw new Error("the system's ask was not withdrawn");
});

export const vimSettings = check("Vim keys are shown and changed in Settings, Keyboard, Vim mode, with clashes reported", async () => {
  const row = (label) =>
    `[...document.querySelectorAll(".shortcut")].find((r) => r.closest(".settings-content[data-page='vim']") && r.querySelector(".setting-label")?.textContent === ${JSON.stringify(label)})`;
  const add = (label, keys) =>
    ui.eval(`(async () => {
      ${row(label)}.querySelector(".chord-add").click();
      await new Promise((r) => setTimeout(r, 50));
      const input = ${row(label)}.querySelector(".vim-keys-input");
      input.value = ${JSON.stringify(keys)};
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      return true;
    })()`);
  const keysOf = async (action) => (await uiState()).vimKeys.find((k) => k.action === action)?.chords ?? [];
  await command({ cmd: "set_settings_open", open: true });
  try {
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await openSettingsPage("vim");
    await waitFor("the Vim rows", () => ui.eval(`${row("Scroll down")}?.querySelector("kbd.vim-keys")?.textContent === "j"`));
    await add("Scroll down", "e");
    await waitFor("e bound", async () => (await keysOf("scroll_down")).includes("e"));
    // k is Scroll up's: the row says so and offers to replace it.
    await add("Scroll down", "k");
    const notice = await waitFor("the clash", async () => (await uiState()).vimNotice);
    if (notice.conflict !== "scroll_up" || notice.chord !== "k") throw new Error(`notice ${JSON.stringify(notice)}`);
    const shown = await waitFor("the clash shown", () => ui.eval(`${row("Scroll down")}.querySelector(".shortcut-notice")?.textContent ?? false`));
    if (!shown.includes("Scroll up")) throw new Error(`the row says ${JSON.stringify(shown)}`);
    // Keys that are no Vim keys are refused.
    await add("Scroll down", " ");
    await waitFor("the refusal", async () => (await uiState()).vimNotice?.reason?.includes("not a Vim key"));
  } finally {
    await command({ cmd: "reset_vim_keys", action: null });
    await command({ cmd: "set_settings_open", open: false });
  }
  if ((await keysOf("scroll_down")).join() !== "j") throw new Error("Restore all did not bring j back");
});
