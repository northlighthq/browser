// The surface menus are drawn on: shown at its final size and soon after the click,
// opened under a veil of its own size, never leaving the sidebar or the top bar without
// clicks, and drawn over the page from the compact sidebar.
//
// Order: none. "the sidebar and the top bar take clicks" needs the isolated display and
// xdotool (native clicks), and puts the address field back in the sidebar, as "the
// address suggestions open under a veil" does.

import { execFileSync } from "node:child_process";
import { origin } from "../lib/fixtures.mjs";
import { sleep, findProgram, display, targets, waitFor, Session, check, ui, surf, uiState, command, stderr } from "../lib/harness.mjs";
import { centerOf, rightClick, press } from "../lib/input.mjs";
import { openMenu, menuClosed, drawnMenu, insideWindow, surfaceAway, clickRow } from "../lib/surface.mjs";

export const menuFinalSize = check("a menu is shown at its final size from its first frame", async () => {
  // The surface gets its size only on the window (CEF clips overlays to it); the menu
  // must not be shown before it has that size, nor ever be drawn larger than it ends.
  const url = `${origin}/menu.html`;
  await command({ cmd: "navigate", input: url });
  await waitFor("menu page", async () => (await uiState()).url === url);
  const pageTarget = await waitFor("menu page target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  try {
    for (const at of [{ x: 300, y: 120 }, { x: 500, y: 200 }]) {
      await surf.eval(`(() => { window.__frames = []; const f = () => { const m = document.querySelector(".menu-layer > .menu");
        const r = m?.getBoundingClientRect(); __frames.push([innerWidth, innerHeight, document.body.classList.contains("shown"),
        document.body.dataset.place ?? null, r ? [r.width, r.height] : null]); if (__frames.length < 120) requestAnimationFrame(f); };
        requestAnimationFrame(f); return true; })()`);
      await rightClick(page, at);
      await waitFor("menu drawn", () => drawnMenu());
      await sleep(400);
      const frames = await surf.eval("JSON.stringify(__frames)").then(JSON.parse);
      const place = JSON.parse(await surf.eval("document.body.dataset.place"));
      const final = await surf.eval(`(() => { const r = document.querySelector(".menu-layer > .menu").getBoundingClientRect(); return [r.width, r.height]; })()`);
      for (const [w, h, shown, , rect] of frames) {
        if (shown && (w !== place[2] || h !== place[3])) throw new Error(`shown at ${w}x${h} for a ${place[2]}x${place[3]} surface`);
        // One pixel for the spring's overshoot.
        if (shown && rect && (rect[0] > final[0] + 1 || rect[1] > final[1] + 1)) {
          throw new Error(`panel drawn at ${rect[0]}x${rect[1]}, larger than its ${final[0]}x${final[1]}`);
        }
      }
      if (!frames.some(([, , shown]) => shown)) throw new Error("no frame was recorded while shown");
      await press(surf, "Escape");
      await menuClosed();
      await surfaceAway();
    }
  } finally {
    page.close();
  }
});

/**
 * Most frames a warm menu may take from the surface asking to be shown on the window
 * (`show_surface`, once the browser placed the menu) to the frame that shows its rows
 * (`surface_drawn`): median of nine opens; see `warmMenuOnScreen`. The surface waits
 * until the browser has given it its size, then one frame (layout/surface.tsx); the
 * limit leaves a loaded browser a frame more to size it, and fails when the surface
 * waits two frames more before it reports the menu drawn.
 */
const WARM_MENU_FRAMES = 3;

export const warmMenuOnScreen = check(`a menu opened again is on screen within ${WARM_MENU_FRAMES} frames of being placed`, async () => {
  // Counted in the UI page's frames, from the surface asking the browser to show it to
  // the surface telling it that the menu is drawn (the browser uncovers it with its
  // next frame). Frames, not ms: the frames the surface waits are its own doing, while
  // the time before it is placed (the browser builds the menu, the UI page measures it)
  // and the length of each frame grow with the machine's load. The time from the
  // right-click is measured by tools/bench/surface-latency.mjs, which also reads the
  // screen (results/surface-latency-2026-12-01); here it is only reported.
  await ui.eval(`(() => {
    globalThis.__menuTimes = {};
    globalThis.__menuFrames = 0;
    globalThis.__menuTick = () => { __menuFrames++; __menuTicking = requestAnimationFrame(__menuTick); };
    globalThis.__menuTicking = requestAnimationFrame(__menuTick);
    globalThis.__menuPress = (e) => { __menuTimes.press = e.timeStamp; };
    document.addEventListener("contextmenu", __menuPress, true);
    // Every command goes through JSON.stringify on its way to the browser (bridge.ts).
    globalThis.__stringify = JSON.stringify;
    JSON.stringify = function (value, ...rest) {
      if (value?.cmd === "show_surface" && __menuTimes.shown === undefined) __menuTimes.shown = __menuFrames;
      if (value?.cmd === "surface_drawn" && __menuTimes.drawn === undefined) {
        __menuTimes.drawn = __menuFrames;
        __menuTimes.drawnAt = performance.now();
      }
      return __stringify.call(this, value, ...rest);
    };
    return true; })()`);
  try {
    const row = await centerOf(ui, ".tab.active");
    const opens = [];
    // The first open is not counted: it may be the first use of the surface.
    for (let n = 0; n < 10; n++) {
      await ui.eval("globalThis.__menuTimes = {}, true");
      await rightClick(ui, row);
      await waitFor("menu drawn", () => drawnMenu());
      const t = await waitFor("menu reported drawn", () => ui.eval("__menuTimes.drawn === undefined ? null : JSON.stringify(__menuTimes)")).then(JSON.parse);
      if (n > 0) opens.push({ frames: t.drawn - t.shown, ms: t.drawnAt - t.press });
      await press(surf, "Escape");
      await menuClosed();
      await surfaceAway();
    }
    const frames = opens.map((o) => o.frames).sort((a, b) => a - b);
    const median = frames[Math.floor(frames.length / 2)];
    if (median > WARM_MENU_FRAMES) {
      const ms = opens.map((o) => o.ms.toFixed(1)).join(", ");
      throw new Error(`median ${median} frames (${frames.join(", ")}); from the right-click ${ms} ms`);
    }
  } finally {
    await ui.eval(`(() => { document.removeEventListener("contextmenu", __menuPress, true);
      cancelAnimationFrame(__menuTicking); JSON.stringify = __stringify; return true; })()`);
  }
});

export const suggestionsOpenUnderTheirVeil = check("the address suggestions open under a veil of their own size", async () => {
  // The suggestions grow as rows arrive, so the browser may have the surface's next size
  // while the UI page still draws the veil for the one before. That veil is refused
  // ("cannot show the menu surface's veil"), and the surface used to move onto the
  // window without one, showing its first frames bare; the newer size now brings its own.
  await command({ cmd: "set_address_bar", position: "top" });
  const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
  const bar = new Session(t.webSocketDebuggerUrl);
  const clear = () => bar.eval(`(() => { const i = document.querySelector(".omnibox input");
    i.value = ""; i.dispatchEvent(new Event("input", { bubbles: true })); i.blur(); return true; })()`);
  try {
    await waitFor("address bar in the top bar", () => bar.eval("!!document.querySelector('.topbar-row .omnibox input')"));
    const from = stderr.length;
    for (let n = 0; n < 3; n++) {
      await command({ cmd: "focus_address_bar" });
      await waitFor("address bar focused", () => bar.eval("document.activeElement?.matches('.omnibox input') ?? false"));
      await bar.send("Input.dispatchKeyEvent", { type: "keyDown", key: "f", text: "f", code: "KeyF" });
      await bar.send("Input.dispatchKeyEvent", { type: "keyUp", key: "f", code: "KeyF" });
      await waitFor("suggestions shown", () => surf.eval(`document.body.classList.contains("shown") && !!document.querySelector(".dropdown-layer .suggestions")`));
      await sleep(300);
      await clear();
      await surfaceAway();
    }
    const refused = stderr.slice(from).split("\n").filter((l) => l.includes("cannot show the menu surface's veil"));
    if (refused.length) throw new Error(refused.join("; "));
  } finally {
    await clear().catch(() => {});
    bar.close();
    await command({ cmd: "set_address_bar", position: "sidebar" });
    await waitFor("address bar in the sidebar", () => ui.eval("!!document.querySelector('.omnibox input')"));
  }
});

export const clicksAfterMenuCloses = check("the sidebar and the top bar take clicks after every way a menu closes", async () => {
  // Native input: DevTools input goes straight to a page and would miss a view that no
  // longer gets the window's clicks (an overlay off the window took them once).
  if (!display) throw new Error("needs the isolated display: native clicks would go to the desktop");
  if (!findProgram("xdotool")) throw new Error("needs xdotool to click on the isolated display");
  const xdo = (...args) => execFileSync("xdotool", args.map(String), { env: { ...process.env, ...display.env } });
  const [wx, wy] = await ui.eval("[screenX, screenY]");
  const nativeClick = async (x, y, button = 1) => {
    xdo("mousemove", Math.round(wx + x), Math.round(wy + y));
    await sleep(60);
    xdo("click", button);
    await sleep(250);
  };
  // Counts presses in a document without letting them do anything.
  const swallow = (session) => session.eval(`(() => { window.__presses = 0;
    window.__swallow ??= (e) => { if (e.type === "pointerdown") window.__presses++; e.preventDefault(); e.stopImmediatePropagation(); };
    for (const t of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) addEventListener(t, window.__swallow, true); return true; })()`);
  const release = (session) => session.eval(`(() => { for (const t of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) removeEventListener(t, window.__swallow, true); return true; })()`);
  const takesClicks = async (session, points, origin) => {
    await swallow(session);
    for (const [x, y] of points) await nativeClick(origin[0] + x, origin[1] + y);
    const presses = await session.eval("window.__presses");
    await release(session);
    return presses === points.length;
  };
  const sidebarPoints = [[120, 60], [120, 200], [40, 400]];
  const url = `${origin}/menu.html`;
  await command({ cmd: "navigate", input: url });
  await waitFor("menu page", async () => (await uiState()).url === url);
  const pageTarget = await waitFor("menu page target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  const sidebarWidth = await ui.eval("innerWidth");
  try {
    if (!(await takesClicks(ui, sidebarPoints, [0, 0]))) throw new Error("the sidebar takes no clicks before any menu");
    const ways = {
      escape: async () => { xdo("key", "Escape"); await sleep(300); },
      choice: async (place) => {
        const at = await surf.eval(`(() => { const row = [...document.querySelectorAll(".menu-layer > .menu:not(.closing) .menu-item")]
          .find((r) => r.querySelector(".menu-text")?.textContent.startsWith("Copy")); const r = row.getBoundingClientRect();
          return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
        await nativeClick(place[0] + at[0], place[1] + at[1]);
      },
      "click outside": async () => nativeClick(sidebarWidth + 40, (await ui.eval("innerHeight")) - 40),
      "focus leaving": async () => { await command({ cmd: "focus_address_bar" }); await sleep(300); },
    };
    for (const [opener, open] of [
      ["sidebar", async () => rightClick(ui, await centerOf(ui, ".tab.active"))],
      ["page", async () => rightClick(page, { x: 300, y: 120 })],
    ]) {
      for (const [way, close] of Object.entries(ways)) {
        await open();
        const drawn = await waitFor(`${opener} menu drawn`, () => drawnMenu());
        if (!drawn) throw new Error(`no ${opener} menu`);
        await close(JSON.parse(await surf.eval("document.body.dataset.place")));
        await menuClosed();
        await surfaceAway();
        await ui.eval("document.activeElement?.blur?.(); true");
        if (!(await takesClicks(ui, sidebarPoints, [0, 0]))) throw new Error(`the sidebar takes no clicks after a ${opener} menu closed by ${way}`);
      }
    }
    // The top bar, after a menu of its own field.
    await command({ cmd: "set_address_bar", position: "top" });
    const barTarget = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
    const bar = new Session(barTarget.webSocketDebuggerUrl);
    try {
      await waitFor("bar laid out", async () => (await bar.eval("innerWidth")) > 100 && !!(await bar.eval("document.querySelector('.omnibox input')")));
      const barWidth = await bar.eval("innerWidth");
      // The bar's empty space is the window's title bar (a drag region, ADR 0015) and
      // takes no clicks by design: press the address field and a navigation button.
      const centerIn = (selector) => bar.call((selector) => {
        const r = document.querySelector(selector).getBoundingClientRect();
        return [r.x + r.width / 2, r.y + r.height / 2];
      }, selector);
      const barPoints = [await centerIn(".omnibox input"), await centerIn(".topbar-row .nav button:last-of-type")];
      await rightClick(bar, await centerOf(bar, ".omnibox input"));
      await waitFor("field menu drawn", () => drawnMenu());
      await nativeClick(sidebarWidth + barWidth / 2, (await ui.eval("innerHeight")) - 40);
      await menuClosed();
      await surfaceAway();
      // The bar spans the window above the sidebar (ADR 0015): place its points from
      // its own position on screen, not the sidebar's.
      const [bx, by] = await bar.eval("[screenX, screenY]");
      if (!(await takesClicks(bar, barPoints, [bx - wx, by - wy]))) throw new Error("the top bar takes no clicks after its menu closed");
      if (!(await takesClicks(ui, sidebarPoints, [0, 0]))) throw new Error("the sidebar takes no clicks after the top bar's menu closed");
    } finally {
      bar.close();
      await command({ cmd: "set_address_bar", position: "sidebar" });
    }
  } finally {
    page.close();
  }
});

export const compactMenusOverPage = check("menus in the compact sidebar are drawn over the page, so nothing cuts them off", async () => {
  await command({ cmd: "set_compact", compact: true });
  await waitFor("compact", async () => (await uiState()).compact && (await ui.eval("innerWidth")) < 100);
  // The page starts where the compact sidebar ends; read before the pointer rests on the
  // sidebar, which then peeks wide over the page.
  const sidebarWidth = await ui.eval("innerWidth");
  const id = (await uiState()).active;
  await rightClick(ui, await centerOf(ui, `.tab[data-id="${id}"]`));
  const menu = await openMenu("tab");
  if (menu.native) throw new Error("the compact sidebar's menu is native");
  const drawn = await waitFor("drawn", () => drawnMenu());
  if (!insideWindow(drawn) || drawn.right <= sidebarWidth) throw new Error(`not over the page: ${JSON.stringify(drawn)}, sidebar ${sidebarWidth}`);
  if (!(await ui.eval(`document.querySelector('.tab[data-id="${id}"]').classList.contains("menu-target")`))) throw new Error("its tab is not marked");
  if (!(await clickRow("Pin tab"))) throw new Error("no Pin tab row");
  await menuClosed();
  await waitFor("pinned", async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === true);
  await command({ cmd: "set_pinned", id, pinned: false });
  await command({ cmd: "set_compact", compact: false });
  await waitFor("wide again", async () => !(await uiState()).compact && (await ui.eval("innerWidth")) > 100);
});
