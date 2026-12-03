// DevTools docked in the window: Inspect, their appearance, keys, their WebSocket
// server, following their tab, and closing with it.
//
// Order: none; the check opens its own tab and needs one other tab to switch to.

import { execFileSync } from "node:child_process";
import { connect } from "node:net";
import { origin } from "../lib/fixtures.mjs";
import { sleep, findProgram, display, stderr, allTargets, targets, waitFor, Session, check, ui, uiState, command } from "../lib/harness.mjs";
import { centerOf, rightClick } from "../lib/input.mjs";
import { openMenu, menuClosed, drawnMenu, insideWindow, surfaceAway, chooseItem } from "../lib/surface.mjs";

export const inspectDocks = check("Inspect docks DevTools in the window; they follow their tab and close with it", async () => {
  const url = `${origin}/menu.html#inspect`;
  await command({ cmd: "open_tab", url });
  const target = await waitFor("page to inspect", async () => (await targets()).find((x) => x.url === url));
  const tab = await waitFor("its tab active", async () => { const st = await uiState(); return st.url === url && st.active; });
  const page = new Session(target.webSocketDebuggerUrl);
  const devtoolsTargets = async () => (await allTargets()).filter((x) => x.url.startsWith("devtools://"));
  // Top-level windows on the browser's own X display; null when that cannot be told.
  const topWindows = () => {
    if (!display?.env.DISPLAY || !findProgram("xdotool")) return null;
    try {
      const env = { ...process.env, DISPLAY: display.env.DISPLAY };
      delete env.WAYLAND_DISPLAY;
      return execFileSync("xdotool", ["search", "--maxdepth", "1", "--onlyvisible", "--name", ""], { env })
        .toString().trim().split("\n").filter(Boolean).length;
    } catch (e) {
      return e.status === 1 ? 0 : null;
    }
  };
  const key = async (session, code, modifiers) => {
    for (const type of ["rawKeyDown", "keyUp"]) {
      await session.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode: code, nativeVirtualKeyCode: code, modifiers });
    }
  };
  const docked = async () => { const st = await uiState(); return st.dockOpen && st.tabs.find((x) => x.id === tab)?.devtools; };
  let devtools;
  try {
    await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
    const windowsBefore = topWindows();
    await rightClick(page, await centerOf(page, "#p"));
    await chooseItem(await openMenu("page"), "Inspect");
    await waitFor("DevTools in the dock", docked);
    const found = await waitFor("a DevTools target", async () => (await devtoolsTargets())[0]);
    devtools = new Session(found.webSocketDebuggerUrl);
    // They show the element under the pointer: the selected row is the paragraph's.
    const selected = `(() => { const out = []; const walk = (root) => { for (const e of root.querySelectorAll("*")) {
      if (e.shadowRoot) walk(e.shadowRoot); if (e.matches("li.selected")) out.push(e.textContent); } }; walk(document); return out.join(" | "); })()`;
    // DevTools put zero-width spaces between the parts of a tag.
    await waitFor("the paragraph selected in DevTools", async () => (await devtools.eval(selected)).replaceAll("\u200b", "").includes('id="p"'), 15000);
    // In the browser window: the same outer bounds as the UI page's, and narrower inside.
    const bounds = "JSON.stringify([screenX, screenY, outerWidth, outerHeight])";
    const [own, window] = [await devtools.eval(bounds), await ui.eval(bounds)];
    if (own !== window) throw new Error(`DevTools window ${own}, browser window ${window}`);
    if ((await devtools.eval("innerWidth")) >= (await ui.eval("outerWidth")) - (await ui.eval("innerWidth"))) {
      throw new Error("DevTools take the whole page area");
    }
    if (windowsBefore !== null && topWindows() !== windowsBefore) throw new Error(`top-level windows ${windowsBefore} -> ${topWindows()}`);
    if (windowsBefore === null) console.log("note: no xdotool or own display; the window count was not checked");

    // They have the browser's appearance (ui/devtools-theme.css), in its light and its
    // dark theme, switched live. Read from what DevTools draw with the tokens (their
    // root view's background, their text's font), so that a CEF bump that renames the
    // tokens fails here; Chromium's own dark background is rgb(40, 40, 40).
    const look = () => devtools.eval(`(() => { const view = document.querySelector(".root-view");
      return (view ? getComputedStyle(view).backgroundColor : "no root view") + " " + getComputedStyle(document.body).fontFamily; })()`);
    const expected = (light) => `${light ? "rgb(255, 255, 255)" : "rgb(31, 31, 34)"} "Inter Variable", system-ui, sans-serif`;
    const light = (await uiState()).light;
    await waitFor("DevTools in the browser's appearance", async () => (await look()) === expected(light));
    await command({ cmd: "set_theme", light: !light });
    await waitFor("DevTools in the other theme", async () => (await look()) === expected(!light));
    await command({ cmd: "set_theme", light });
    await waitFor("DevTools back in the first theme", async () => (await look()) === expected(light));
    // They follow a theme too, and so do the dock's own documents. Fjord's panel colour:
    // dark ground #151a21 mixed 27 % towards its surface #1f2630 is rgb(24, 29, 37);
    // light, its surface #fbfcfe (ui::theme::devtools_sheet).
    const fjord = light ? "rgb(251, 252, 254)" : "rgb(24, 29, 37)";
    const header = new Session((await waitFor("dock header", async () => (await targets()).find((t) => t.title === "Developer tools"))).webSocketDebuggerUrl);
    try {
      await command({ cmd: "choose_theme", id: "builtin.fjord" });
      await waitFor("DevTools in Fjord", async () => (await look()).startsWith(fjord + " "));
      await waitFor("the dock header in Fjord", async () => (await header.eval("getComputedStyle(document.body).getPropertyValue('--ground')"))
        === (light ? "rgb(233, 238, 244)" : "rgb(21, 26, 33)"));
    } finally {
      header.close();
      await command({ cmd: "choose_theme", id: "builtin.default" });
    }
    await waitFor("DevTools back in the built-in theme", async () => (await look()) === expected(light));

    // A menu opened at the page's edge reaches over the dock: it is drawn on the
    // surface, with a snapshot of DevTools under it rather than a plain edge.
    const failedBefore = stderr.split("snapshot under the menu failed").length;
    const edge = await page.eval("({ x: innerWidth - 4, y: 60 })");
    await rightClick(page, edge);
    const overDock = await openMenu("page");
    if (overDock.native) throw new Error("the menu over the dock is native");
    const drawnOver = await waitFor("menu over the dock drawn", () => drawnMenu());
    if (!insideWindow(drawnOver)) throw new Error(`menu over the dock cut off: ${JSON.stringify(drawnOver)}`);
    await sleep(600);
    await command({ cmd: "close_menu", menu: overDock.token, refocus: false });
    await menuClosed();
    await surfaceAway();
    if (stderr.split("snapshot under the menu failed").length !== failedBefore) {
      throw new Error("a snapshot under the menu over the dock failed");
    }

    // Keys in DevTools open nothing: no tab, no window, no dialog.
    const tabsBefore = (await uiState()).tabs.length;
    const pagesBefore = (await targets()).length;
    for (const code of [0x4e, 0x54, 0x53, 0x50, 0x4f]) await key(devtools, code, 2); // Ctrl+N, T, S, P, O
    await sleep(500);
    if ((await uiState()).tabs.length !== tabsBefore) throw new Error("a key in DevTools opened a tab");
    if ((await targets()).length !== pagesBefore) throw new Error("a key in DevTools opened a page");
    if (windowsBefore !== null && topWindows() !== windowsBefore) throw new Error("a key in DevTools opened a window");

    // Their WebSocket server takes only DevTools' own connection: not one from a
    // program (no DevTools origin), nor one to another path.
    const bridge = new URL(found.url).searchParams.get("ws");
    const refused = (url) => new Promise((resolve) => {
      const ws = new WebSocket(url);
      ws.onopen = () => { ws.close(); resolve(false); };
      ws.onerror = () => resolve(true);
    });
    if (!(await refused(`ws://${bridge}`))) throw new Error("a connection without DevTools' origin was accepted");
    if (!(await refused(`ws://${bridge.replace(/\/[0-9a-f]+$/, "/0")}`))) throw new Error("a connection to another path was accepted");
    if (!bridge.startsWith("127.0.0.1:")) throw new Error(`the bridge listens on ${bridge}`);

    // Another tab hides them; coming back shows them again, still open.
    const other = (await uiState()).tabs.find((x) => x.id !== tab).id;
    await command({ cmd: "activate", id: other, focus: true });
    await waitFor("dock put away", async () => !(await uiState()).dockOpen);
    if ((await devtoolsTargets()).length !== 1) throw new Error("switching tabs closed DevTools");
    await command({ cmd: "activate", id: tab, focus: true });
    await waitFor("dock back", docked);

    // F12 in the page closes them once the dock has slid out; the command opens them again.
    await key(page, 0x7b, 0);
    await waitFor("DevTools closed", async () => !(await uiState()).dockOpen && (await devtoolsTargets()).length === 0);
    // Their server is gone with them: nothing listens on its port any more.
    const port = Number(bridge.split("/")[0].split(":")[1]);
    const listening = () => new Promise((resolve) => {
      const socket = connect(port, "127.0.0.1", () => { socket.destroy(); resolve(true); });
      socket.on("error", () => resolve(false));
    });
    await waitFor("their server stopped", async () => !(await listening()));
    // What they turned on in the page ended with them: a debugger statement does not
    // pause the page (DevTools enable the debugger), so it answers at once.
    const answer = await Promise.race([page.eval("(() => { debugger; return 1; })()"), sleep(3000).then(() => "paused")]);
    if (answer !== 1) throw new Error(`the page ${answer} after DevTools closed`);
    await command({ cmd: "toggle_dev_tools" });
    await waitFor("DevTools open again", docked);
    await waitFor("their target", async () => (await devtoolsTargets()).length === 1);
  } finally {
    devtools?.close();
    page.close();
  }
  // Closing the tab closes its DevTools, and only them: the window stays.
  await command({ cmd: "close_tab", id: tab });
  await waitFor("DevTools gone with their tab", async () => (await devtoolsTargets()).length === 0);
  const st = await uiState();
  if (st.dockOpen || st.tabs.some((x) => x.id === tab)) throw new Error("the dock or the tab is still there");
  // The window's overlays outlive DevTools: a menu is still drawn on the surface.
  await rightClick(ui, await centerOf(ui, ".tab.active"));
  const menu = await openMenu("tab");
  if (menu.native) throw new Error("menus became native after DevTools closed");
  await waitFor("menu drawn", () => drawnMenu());
  await command({ cmd: "close_menu", menu: menu.token });
  await menuClosed();
  await surfaceAway();
});
