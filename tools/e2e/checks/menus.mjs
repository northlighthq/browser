// The browser's context menus: in the sidebar, from the keyboard, in the settings, in
// pages and in the address bar.
//
// Order: "settings items have menus" leaves the settings closed and the dark theme,
// whatever failed. "pages get the browser's menus" closes every tab that shows
// /two.html or /menu.html when it ends, whatever failed, not only the ones it opened, and
// waits until they are gone, so it needs a tab
// that shows neither, or closing the last tab ends the browser. "the page's source" closes the
// tabs it opens, the private one included.

import { origin } from "../lib/fixtures.mjs";
import { sleep, targets, waitFor, Session, check, ui, surf, uiState, command } from "../lib/harness.mjs";
import { centerOf, rightClick, press } from "../lib/input.mjs";
import { findItem, labelsOf, openMenu, menuClosed, drawnMenu, insideWindow, surfaceAway, clickRow, chooseItem } from "../lib/surface.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

export const tabMenuPins = check("a tab's context menu pins it into the tile grid", async () => {
  const id = (await uiState()).active;
  await ui.eval(`document.querySelector('.tab[data-id="${id}"]').dispatchEvent(
    new MouseEvent("contextmenu", { bubbles: true, clientX: 40, clientY: 200 })); true`);
  await waitFor("menu", () => drawnMenu());
  if (!(await clickRow("Pin tab"))) throw new Error("no Pin tab row");
  await waitFor("pinned", async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === true);
  await waitFor("tile", async () => ui.eval("!!document.querySelector('.pinned-grid .tile')"));
  await surfaceAway();
  await command({ cmd: "set_pinned", id, pinned: false });
  await waitFor("unpinned", async () => (await uiState()).tabs.every((t) => !t.pinned));
});

export const sidebarMenus = check("every part of the sidebar opens its own menu, inside the window", async () => {
  const surfaces = [
    [".tab.active", "tab"],
    [".new-tab", "new_tab_row"],
    [".switch", "workspace"],
    [".switch-caret", "switcher"],
    [".omnibox input", "address_bar"],
    // The footer's middle is the workspace switcher; the empty space below the tabs
    // is the sidebar's own.
    [".list", "sidebar_empty"],
  ];
  for (const [selector, context] of surfaces) {
    await rightClick(ui, await centerOf(ui, selector));
    const menu = await openMenu(context);
    if (menu.native) throw new Error(`the ${context} menu is native in the wide sidebar`);
    const drawn = await waitFor(`${context} menu drawn`, () => drawnMenu());
    if (drawn.role !== "menu" || !insideWindow(drawn)) throw new Error(`${context} menu: ${JSON.stringify(drawn)}`);
    // A text field's menu leaves the keyboard in the field; the others take it.
    await press(context === "address_bar" ? ui : surf, "Escape");
    await menuClosed();
    await surfaceAway();
  }
});

export const keyboardMenus = check("menus are driven from the keyboard, with submenus", async () => {
  // No pointer position: opened as with the menu key, the first row highlighted.
  await ui.eval(`document.querySelector(".footer").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); true`);
  await openMenu("sidebar_empty");
  const activeLabel = (panel) => surf.call((panel) => document.querySelector(`.menu-layer > ${panel} .menu-item.active .menu-text`)?.textContent ?? null, panel);
  if ((await waitFor("first row", () => activeLabel(".menu"))) !== "New tab") throw new Error("first row not highlighted");
  await waitFor("focus in the menu", () => surf.eval("document.hasFocus() && document.activeElement.matches('.menu')"));
  await press(surf, "t");
  if ((await activeLabel(".menu")) !== "Theme") throw new Error("type-ahead did not reach Theme");
  await press(surf, "ArrowRight");
  const sub = await waitFor("submenu", () => surf.eval(`(() => { const s = document.querySelector(".menu-layer > .menu.sub"); if (!s) return null;
    return [...s.querySelectorAll(".menu-item")].map((i) => i.getAttribute("role") + ":" + i.getAttribute("aria-checked")); })()`));
  if (sub.length !== 3 || !sub.every((r) => r.startsWith("menuitemradio:")) || sub.filter((r) => r.endsWith("true")).length !== 1) {
    throw new Error(`theme choices: ${JSON.stringify(sub)}`);
  }
  if ((await activeLabel(".menu.sub")) !== "Follow the system") throw new Error("submenu opened without its first row");
  const subDrawn = await drawnMenu(".menu-layer > .menu.sub");
  if (!subDrawn || !insideWindow(subDrawn)) throw new Error(`submenu cut off: ${JSON.stringify(subDrawn)}`);
  await press(surf, "Escape");
  await waitFor("submenu closed", async () => !(await surf.eval("!!document.querySelector('.menu-layer > .menu.sub')")) && (await activeLabel(".menu")) === "Theme");
  await press(surf, "Escape");
  await menuClosed();
  await surfaceAway();
  // The focus went back to the sidebar.
  await waitFor("focus back in the sidebar", () => ui.eval("document.hasFocus()"));
});

export const settingItemMenus = check("settings items have menus with their choices", async () => {
  try {
    await settingsMenus();
  } finally {
    // Leave the window as the next checks expect it, whatever failed.
    await command({ cmd: "set_settings_open", open: false });
    await command({ cmd: "set_follow_system_theme", follow: false });
    await command({ cmd: "set_theme", light: false });
  }
});

// The search engine is a list of its own (custom engines); the theme is a choice item.
async function settingsMenus() {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await openSettingsPage("themes");
  await waitFor("theme item", () => ui.eval(`!!document.querySelector('[data-setting="themes/theme"] > *')`));
  await rightClick(ui, await centerOf(ui, '[data-setting="themes/theme"] > *'));
  const menu = await openMenu("setting");
  const light = findItem(menu.items, "Light");
  if (!light?.radio || menu.native) throw new Error(`theme menu: ${JSON.stringify(labelsOf(menu.items))}`);
  // Chosen with a click on the drawn menu, as a user does.
  await waitFor("drawn", () => drawnMenu());
  if (!(await clickRow("Light"))) throw new Error("no Light row");
  await waitFor("theme chosen", async () => (await uiState()).light === true);
  await rightClick(ui, await centerOf(ui, ".settings-title"));
  const view = await openMenu("settings");
  await chooseItem(view, "Close settings");
  await waitFor("settings closed", async () => !(await uiState()).settingsOpen);
}

export const pageMenus = check("pages get the browser's menus, never Chromium's", async () => {
  const url = `${origin}/menu.html`;
  await command({ cmd: "open_tab", url });
  const target = await waitFor("menu page", async () => (await targets()).find((x) => x.url === url));
  const tab = await waitFor("menu tab active", async () => { const st = await uiState(); return st.url === url && st.active; });
  const page = new Session(target.webSocketDebuggerUrl);
  let failure;
  try {
    await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
    const linked = async () => (await uiState()).tabs.filter((x) => x.url === `${origin}/two.html`).length;
    const before = await linked();
    await rightClick(page, await centerOf(page, "#l"));
    let menu = await openMenu("link");
    if (menu.native) throw new Error("the page's menu is native");
    const privateEntry = findItem(menu.items, "Open link in private tab");
    if (!privateEntry?.enabled) throw new Error("the private tab entry is missing or disabled");
    if (!findItem(menu.items, "Inspect")) throw new Error("no Inspect on a throwaway profile");
    // Drawn over the page, inside the window, and chosen with a click.
    const drawn = await waitFor("page menu drawn", () => drawnMenu());
    const sidebarWidth = await ui.eval("innerWidth");
    if (!insideWindow(drawn) || drawn.left < sidebarWidth) throw new Error(`not over the page: ${JSON.stringify(drawn)}`);
    if (!(await clickRow("Open link in new tab"))) throw new Error("no Open link in new tab row");
    await menuClosed();
    await surfaceAway();
    await waitFor("link opened in a new tab", async () => (await linked()) === before + 1);
    await command({ cmd: "activate", id: tab, focus: true });
    await waitFor("back on the menu page", async () => (await uiState()).active === tab);

    // "Copy link address" goes through the UI page to the clipboard; pasting it into
    // the page's text field proves it arrived. The browser asks the UI page to copy
    // after the menu closed: paste only once the UI page has copied, or the page gets
    // what the clipboard held before.
    await ui.eval(`window.__linkCopied = false; document.addEventListener("copy", () => { window.__linkCopied = true; },
      { capture: true, once: true }); true`);
    await rightClick(page, await centerOf(page, "#l"));
    await chooseItem(await openMenu("link"), "Copy link address");
    await waitFor("link address copied", () => ui.eval("window.__linkCopied"));
    await page.eval("document.getElementById('t').focus(); true");
    for (const type of ["keyDown", "keyUp"]) {
      await page.send("Input.dispatchKeyEvent", { type, key: "v", code: "KeyV", windowsVirtualKeyCode: 86, modifiers: 2, commands: type === "keyDown" ? ["paste"] : [] });
    }
    await waitFor("link address pasted", async () => (await page.eval("document.getElementById('t').value")) === `${origin}/two.html`);

    // A text field: editing entries, run on the page by the browser.
    await rightClick(page, await centerOf(page, "#t"));
    menu = await openMenu("editable");
    for (const label of ["Undo", "Cut", "Copy", "Paste", "Select all"]) {
      if (!findItem(menu.items, label)) throw new Error(`no ${label}: ${JSON.stringify(labelsOf(menu.items))}`);
    }
    await chooseItem(menu, "Select all");
    await waitFor("all selected", () => page.eval("(() => { const t = document.getElementById('t'); return t.selectionStart === 0 && t.selectionEnd === t.value.length && t.value.length > 0; })()"));

    // Selected text offers a search with the chosen engine.
    await page.eval("getSelection().selectAllChildren(document.getElementById('p')); true");
    await rightClick(page, await centerOf(page, "#p"));
    menu = await openMenu("selection");
    if (!findItem(menu.items, "Search DuckDuckGo for “plain words”")) throw new Error(JSON.stringify(labelsOf(menu.items)));
    await command({ cmd: "close_menu", menu: menu.token });
    await menuClosed();
    await surfaceAway();

    // A web page cannot reach the surface's document by its window name.
    const tabsBefore = new Set((await uiState()).tabs.map((t) => t.id));
    const reached = await page.eval(`(() => { const w = window.open("", "browser-surface");
      if (!w) return "blocked"; let title; try { title = w.document.title; } catch { title = "cross-origin"; } w.close(); return title; })()`, true);
    if (reached === "Browser surface") throw new Error("a web page reached the surface");
    for (const t of (await uiState()).tabs.filter((x) => !tabsBefore.has(x.id))) await command({ cmd: "close_tab", id: t.id });
    await command({ cmd: "activate", id: tab, focus: true });
    await waitFor("back on the menu page again", async () => (await uiState()).active === tab);

    // The page itself.
    await page.eval("getSelection().removeAllRanges(); true");
    await rightClick(page, { x: 300, y: 5 });
    menu = await openMenu("page");
    for (const label of ["Back", "Forward", "Reload", "Copy page address"]) {
      if (!findItem(menu.items, label)) throw new Error(`no ${label}: ${JSON.stringify(labelsOf(menu.items))}`);
    }
    await command({ cmd: "close_menu", menu: menu.token });
    await menuClosed();
  } catch (e) {
    failure = e;
    throw e;
  } finally {
    page.close();
    // Also when a step failed: the link's tab forms a group with the menu page's tab,
    // and the group checks need none left. Waited for, so the next check counts tabs
    // without these.
    const ours = (x) => x.url === url || x.url === `${origin}/two.html`;
    try {
      for (const t of (await uiState()).tabs.filter(ours)) await command({ cmd: "close_tab", id: t.id });
      await waitFor("its tabs closed", async () => !(await uiState()).tabs.some(ours));
    } catch (e) {
      // Reported after the failed step's own error, which a throw here would replace.
      if (!failure) throw e;
      failure.message += `; then closing its tabs failed: ${e.message}`;
    }
  }
});

export const pageSource = check("the page menu shows the page's source in a new tab of the page's session", async () => {
  const url = `${origin}/menu.html`;
  const source = `view-source:${url}`;
  const active = async () => { const s = await uiState(); return s.tabs.find((t) => t.id === s.active); };
  for (const opened of ["open_tab", "new_private_tab"]) {
    if (opened === "open_tab") await command({ cmd: "open_tab", url });
    else {
      await command({ cmd: "new_private_tab" });
      await waitFor("private tab active", async () => (await active())?.session.kind === "private");
      await command({ cmd: "navigate", input: url });
    }
    const tab = await waitFor("menu page shown", async () => { const t = await active(); return t?.url === url && t; });
    const target = await waitFor("menu page target", async () => (await targets()).find((x) => x.url === url));
    const page = new Session(target.webSocketDebuggerUrl);
    try {
      await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
      await rightClick(page, { x: 300, y: 5 });
      await chooseItem(await openMenu("page"), "View page source");
    } finally {
      page.close();
    }
    // Chromium reports the page's own address for a source view and titles it
    // view-source: with the address shortened.
    const shown = await waitFor("source tab active", async () => {
      const t = await active();
      return t && t.id !== tab.id && t.url === url && t.title.startsWith("view-source:") && t;
    });
    if (JSON.stringify(shown.session) !== JSON.stringify(tab.session)) {
      throw new Error(`the source opened in ${JSON.stringify(shown.session)}, the page is in ${JSON.stringify(tab.session)}`);
    }
    const sourceTarget = await waitFor("source target", async () => (await targets()).find((x) => x.url === source));
    const view = new Session(sourceTarget.webSocketDebuggerUrl);
    try {
      await waitFor("the page's markup shown", () => view.eval("document.body.innerText.includes('<title>Fixture Menu</title>')"));
    } finally {
      view.close();
    }
    await surfaceAway();
    for (const id of [shown.id, tab.id]) {
      await command({ cmd: "close_tab", id });
      await waitFor(`tab ${id} closed`, async () => !(await uiState()).tabs.some((t) => t.id === id));
    }
  }
});

export const addressBarMenu = check("the address bar's menu copies the address and pastes it to go there", async () => {
  const url = `${origin}/one.html`;
  await command({ cmd: "navigate", input: url });
  await waitFor("fixture shown", async () => (await uiState()).url === url);
  await rightClick(ui, await centerOf(ui, ".omnibox input"));
  await chooseItem(await openMenu("address_bar"), "Copy page address");
  await command({ cmd: "navigate", input: `${origin}/two.html` });
  await waitFor("elsewhere", async () => (await uiState()).url === `${origin}/two.html`);
  // Paste and go: the browser pastes into the focused address bar, then the UI page
  // goes to what was pasted.
  await rightClick(ui, await centerOf(ui, ".omnibox input"));
  await chooseItem(await openMenu("address_bar"), "Paste and go");
  await waitFor("back at the copied address", async () => (await uiState()).url === url);
});

export const copyImage = check("Copy image puts the page's image on the clipboard as a PNG", async () => {
  // The fixture's origin is a loopback address, a secure context, which the copy needs
  // (navigation/copied_image.rs). Under Xvfb the clipboard is the test display's own.
  const url = `${origin}/image.html`;
  const before = (await uiState()).active;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("image page shown", async () => { const st = await uiState(); return st.active !== before && st.url === url && st.active; });
  const page = new Session((await waitFor("image page target", async () => (await targets()).find((x) => x.url === url))).webSocketDebuggerUrl);
  try {
    await waitFor("image loaded", () => page.eval("document.getElementById('i').complete && document.getElementById('i').naturalWidth === 3"));
    await rightClick(page, await centerOf(page, "#i"));
    await chooseItem(await openMenu("image"), "Copy image");
    await surfaceAway();
    await sleep(1500);
    const failed = (await uiState()).notices.find((n) => n.text.startsWith("The image was not copied"));
    if (failed) throw new Error(`the copy failed: ${failed.text}`);
    await page.eval("document.getElementById('paste').focus(); true");
    for (const type of ["keyDown", "keyUp"]) {
      await page.send("Input.dispatchKeyEvent", { type, key: "v", code: "KeyV", windowsVirtualKeyCode: 86, modifiers: 2, commands: type === "keyDown" ? ["paste"] : [] });
    }
    await waitFor("the image pasted at its size", async () => (await page.eval("document.title")) === "pasted: 3x2");
  } finally {
    page.close();
  }
  await command({ cmd: "close_tab", id: tab });
  await waitFor("image page closed", async () => !(await uiState()).tabs.some((t) => t.id === tab));
});
